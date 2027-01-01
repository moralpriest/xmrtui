use std::sync::Arc;

use crate::{policy::*, support::*};
use monero_address::{AddressType, MoneroAddress};
use rmcp::{
    handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_handler, tool_router,
    ErrorData as McpError, ServerHandler,
};
use tokio::sync::Mutex;
use xmrtui_core::{
    session::{self, Session},
    swap::{self, Rail, SwapRouter},
    wallet,
};

fn parse_swap_request(
    from: &str,
    to: Option<&str>,
    amount: f64,
    rail: Option<&str>,
) -> Result<(String, String, Rail), String> {
    let from = from.trim().to_lowercase();
    let to = to_ticker(to);
    if from == to {
        return Err("from and to are the same ticker".to_string());
    }
    if !amount.is_finite() || amount <= 0.0 {
        return Err("amount must be a positive number".to_string());
    }
    let rail = swap::parse_rail(rail)?;
    Ok((from, to, rail))
}

async fn quote_rate(
    swaps: &SwapRouter,
    rail: Rail,
    from: &str,
    to: &str,
    amount: f64,
) -> Result<swap::Rate, String> {
    swaps
        .quote(
            rail,
            from,
            to,
            &swap::ticker_net(from),
            &swap::ticker_net(to),
            amount,
            swap::RateMode::Floating,
        )
        .await
        .map_err(|error| format!("quote failed: {error}"))
}

#[tool_router]
impl XmrForAgents {
    pub(crate) async fn new() -> Self {
        // The swap client works with no wallet at all, so build it first
        // and let a wallet failure stay contained.
        swap::load_key_from_dotenv();
        let swaps = SwapRouter::from_env();
        let session = Session::from_env().await;
        let caps = wallet::SpendCaps::from_env();
        let allowlist = load_allowlist_from_env();
        let cooldown_secs = load_cooldown_from_env();
        let audit_log = load_audit_log_from_env();
        let reads = reads_enabled();
        Self {
            state: Arc::new(Mutex::new(State {
                session,
                reads,
                caps,
                allowlist,
                cooldown_secs,
                last_send_unix: None,
                audit_log,
                swaps,
            })),
        }
    }

    #[tool(
        description = "Report this wallet's Monero address and balance in XMR. Syncs toward the chain tip first (bounded), so the numbers reflect the chain rather than whenever the wallet was last opened."
    )]
    async fn get_balance(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().await;
        let caps = caps_json(&st.caps);
        let s = match read_session_mut(&mut st) {
            Ok(session) => session,
            Err(error) => return failed(error),
        };

        // A sync failure is reported but does not suppress the balances:
        // stale numbers with a warning beat no answer at all.
        let mut new_outputs = 0u64;
        let mut sync_error = None;
        match s.sync(SCAN_BATCH, SCAN_BATCHES).await {
            Ok((n, _reached)) => new_outputs = n,
            Err(e) => sync_error = Some(e),
        }

        let tip = s.tip;
        let scanned = s.wallet.scanned;
        // A near-tip pass can be current while older history is still
        // missing, and then the balance is only provisional: an agent
        // must not treat it as final, so say so explicitly.
        let partial = s.wallet.is_partial();
        let mut out = serde_json::json!({
            "address": s.address(),
            "network": session::network_name(s.network),
            "caps": caps,
            "balance_xmr": wallet::format_xmr_short(s.balance()),
            "unlocked_xmr": wallet::format_xmr_short(s.unlocked_balance()),
            "scanned_height": scanned,
            "chain_height": tip,
            "synced": tip > 0 && !partial && scanned >= tip,
            "partial": partial,
            "new_outputs": new_outputs,
        });
        if let Some(e) = sync_error {
            out["sync_error"] = serde_json::Value::String(e);
        }
        json_result(out)
    }

    #[tool(
        description = "Report this wallet's main Monero address. Deterministic from the keys: no sync, no network, so it answers even when the daemon is down."
    )]
    async fn get_address(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        let s = match read_session(&st) {
            Ok(session) => session,
            Err(error) => return failed(error),
        };
        json_result(serde_json::json!({
            "address": s.address(),
            "network": session::network_name(s.network),
            "caps": caps_json(&st.caps),
        }))
    }

    #[tool(
        description = "List every address this wallet can receive on: the main address, then subaddresses 0/1.. up to the highest one handed out or already used on chain. Each entry carries its label (\"main\", \"sub 3 rent\") and unspent balance. Syncs first (bounded) so balances and the used range are current; a sync failure is reported alongside the last-known data rather than instead of it."
    )]
    async fn list_addresses(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().await;
        let s = match read_session_mut(&mut st) {
            Ok(session) => session,
            Err(error) => return failed(error),
        };
        let sync_error = sync_lenient(s).await;

        let w = &s.wallet;
        // Balances only name addresses holding unspent coins; the list
        // itself runs to the highest index handed out or used, which
        // is the range a caller choosing where to be paid needs.
        let holdings: std::collections::HashMap<(u32, u32), u64> = w
            .address_balances()
            .into_iter()
            .map(|b| (b.subaddress.unwrap_or((0, 0)), b.amount))
            .collect();
        let top = w
            .known_subaddresses()
            .max(holdings.keys().map(|&(_, m)| m).max().unwrap_or(0));

        let mut rows = Vec::with_capacity((top as usize) + 1);
        let push = |account: u32, minor: u32, rows: &mut Vec<serde_json::Value>| {
            let index = (minor > 0).then_some((account, minor));
            let name = w.label_of(index).map(str::to_string);
            rows.push(serde_json::json!({
                "label": wallet::sub_label_named(index, name.as_deref()),
                "account": account,
                "minor": minor,
                "address": w.address_for(index).unwrap_or_default(),
                "name": name,
                "balance_xmr": wallet::format_xmr_short(
                    holdings.get(&(account, minor)).copied().unwrap_or(0)
                ),
            }));
        };
        push(0, 0, &mut rows);
        for minor in 1..=top {
            push(0, minor, &mut rows);
        }

        let mut out = serde_json::json!({
            "network": session::network_name(s.network),
            "known_subaddresses": top,
            "partial": s.wallet.is_partial(),
            "scanned_height": s.wallet.scanned,
            "chain_height": s.tip,
            "addresses": rows,
        });
        if let Some(e) = sync_error {
            out["sync_error"] = serde_json::Value::String(e);
        }
        json_result(out)
    }

    #[tool(
        description = "Hand out the next subaddress on account 0 and return it. The cursor moves and the wallet file is saved immediately, so the same address is never handed to two payers. Syncs first so an index already used on chain (by another wallet) is not reissued. Normally free; past the scanned lookahead the range widens and the scan cursor rewinds to the restore height (\"widened\": true) — call get_balance to catch up before relying on balances."
    )]
    async fn new_subaddress(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().await;
        let s = match read_session_mut(&mut st) {
            Ok(session) => session,
            Err(error) => return failed(error),
        };
        let sync_error = sync_lenient(s).await;

        let before = s.wallet.subaddress_lookahead;
        let (account, minor) = s.wallet.new_subaddress();
        let widened = s.wallet.subaddress_lookahead != before;
        let index = Some((account, minor));
        let name = s.wallet.label_of(index).map(str::to_string);
        let mut out = serde_json::json!({
            "address": s.wallet.address_for(index).unwrap_or_default(),
            "label": wallet::sub_label_named(index, name.as_deref()),
            "account": account,
            "minor": minor,
            "name": name,
            "widened": widened,
            // Only present when the widening rewound the scan.
            "rescanned_from": widened.then_some(s.wallet.restore_height),
        });
        // Saved at once, widened or not: a payer told 0/3 must be told
        // the same thing tomorrow, and the next payer must not get it.
        if let Err(e) = wallet::save(&s.wallet) {
            out["save_error"] = serde_json::Value::String(format!(
                "address issued but the wallet file was not saved: {e}"
            ));
        }
        if let Some(e) = sync_error {
            out["sync_error"] = serde_json::Value::String(e);
        }
        json_result(out)
    }

    #[tool(
        description = "List transactions newest first (pending sends first), with direction, amount, height, time, label, note, fee when this wallet built the send, and the subaddress involved. limit defaults to 50 and caps at 500; kind narrows to \"in\" or \"out\". Syncs first (bounded); a sync failure is reported alongside the last-known history."
    )]
    async fn list_transactions(
        &self,
        Parameters(p): Parameters<ListTransactionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let kind = match parse_kind(&p.kind) {
            Ok(k) => k,
            Err(e) => return failed(e),
        };
        let limit = clamp_limit(p.limit);

        let mut st = self.state.lock().await;
        let s = match read_session_mut(&mut st) {
            Ok(session) => session,
            Err(error) => return failed(error),
        };
        let sync_error = sync_lenient(s).await;

        let w = &s.wallet;
        let mut entries: Vec<&wallet::HistoryEntry> = w
            .history
            .iter()
            .filter(|h| kind.is_none_or(|k| h.kind == k))
            .collect();
        // The TUI's order: pending first, then newest block time, then
        // height, tx hash last so equal rows never swap between calls.
        entries.sort_by(|a, b| {
            time_key(b)
                .cmp(&time_key(a))
                .then(b.height.cmp(&a.height))
                .then(a.tx_hash.cmp(&b.tx_hash))
        });
        let total = entries.len();
        let rows: Vec<serde_json::Value> = entries
            .iter()
            .take(limit)
            .map(|h| entry_json(w, h))
            .collect();

        let mut out = serde_json::json!({
            "total": total,
            "returned": rows.len(),
            "partial": w.is_partial(),
            "scanned_height": w.scanned,
            "chain_height": s.tip,
            "transactions": rows,
        });
        if let Some(e) = sync_error {
            out["sync_error"] = serde_json::Value::String(e);
        }
        json_result(out)
    }

    #[tool(
        description = "Return this wallet's private keys: main address, network, view key, spend key (null for a watch-only wallet), and view_only. No sync or network. Sensitive: the spend key moves funds and the view key sees every payment, so call only when the owner asked for a key export and never repeat the output in logs."
    )]
    async fn get_keys(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        let s = match read_session(&st) {
            Ok(session) => session,
            Err(error) => return failed(error),
        };
        let view_only = s.wallet.keys.is_view_only();
        json_result(serde_json::json!({
            "address": s.address(),
            "network": session::network_name(s.network),
            "view_key": s.wallet.keys.view_hex().to_string(),
            "spend_key": (!view_only).then(|| s.wallet.keys.spend_hex().to_string()),
            "view_only": view_only,
            "warning": if view_only {
                "watch-only wallet: spend_key is null and key images cannot be exported from it"
            } else {
                "private keys: anyone with spend_key can move the funds and anyone with view_key can see every payment"
            },
        }))
    }

    #[tool(
        description = "Return the per-transaction secret key for a transaction this wallet built, so a recipient can verify the payment. txid is the 64-hex transaction hash. No sync. Only outgoing sends made by this wallet have a tx key; incoming payments return an error because only the sender knew the key."
    )]
    async fn get_tx_key(
        &self,
        Parameters(p): Parameters<TxKeyParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        let s = match read_session(&st) {
            Ok(session) => session,
            Err(error) => return failed(error),
        };
        let hash = match parse_hash32(&p.txid, "transaction id") {
            Ok(h) => h,
            Err(e) => return failed(e),
        };
        let Some(tx_key) = s.wallet.tx_key_hex(&hash) else {
            return failed(
                "no tx key for this transaction — only sends this wallet built store one, and incoming payments have none",
            );
        };
        let mut out = serde_json::json!({
            "tx_hash": hex::encode(hash),
            "tx_key": tx_key,
            "usage": "give the recipient <txid> <tx_key> <address>; they can verify the payment without this wallet",
        });
        if let Some(h) = s.wallet.history.iter().find(|h| h.tx_hash == hash) {
            out["transaction"] = entry_json(&s.wallet, h);
        }
        json_result(out)
    }

    #[tool(
        description = "Verify a payment proof: check that tx_key and address really paid an amount in transaction txid, without the sender's wallet. Re-derives the outputs and opens the chain's commitments, so a wrong key cannot invent an amount. Returns the amount in XMR, height (null while pending), confirmations, pending, address and network. Needs a connected daemon."
    )]
    async fn check_tx_key(
        &self,
        Parameters(p): Parameters<CheckTxKeyParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        let s = match read_session(&st) {
            Ok(session) => session,
            Err(error) => return failed(error),
        };
        let hash = match parse_hash32(&p.txid, "transaction id") {
            Ok(h) => h,
            Err(e) => return failed(e),
        };
        // Snapshot what the network call needs and drop the lock: a slow
        // node must not block every other tool while this waits.
        let (daemon, daemon_url, network, network_name) = {
            (
                s.daemon.clone(),
                s.daemon_url.clone(),
                s.network,
                session::network_name(s.network),
            )
        };
        drop(st);
        let tx_hash = hex::encode(hash);
        let res = match wallet::check_tx_key(
            &daemon,
            &daemon_url,
            &tx_hash,
            p.tx_key.trim(),
            p.address.trim(),
            network,
        )
        .await
        {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        json_result(serde_json::json!({
            "tx_hash": tx_hash,
            "address": p.address.trim(),
            "network": network_name,
            "amount_xmr": wallet::format_xmr_short(res.amount),
            "height": res.height,
            "confirmations": res.confirmations,
            "pending": res.height.is_none(),
        }))
    }

    #[tool(
        description = "Quote a swap into or out of XMR. Default rail cyphergoat: a non-custodial aggregator — lists the providers behind the best rate with each one's identity-verification level, so the caller can weigh KYC risk before committing. Rail ghostswap: GhostSwap directly, a single counterparty that holds the deposit during the swap; its one quote is the answer and its level is 'may ask'. A level is a rating, not a promise. Read-only: creates nothing."
    )]
    async fn quote_swap(
        &self,
        Parameters(p): Parameters<QuoteParams>,
    ) -> Result<CallToolResult, McpError> {
        let (from, to, rail) =
            match parse_swap_request(&p.from, p.to.as_deref(), p.amount, p.rail.as_deref()) {
                Ok(request) => request,
                Err(error) => return failed(error),
            };
        let st = self.state.lock().await;
        if let Err(e) = st.swaps.require_ready(rail) {
            return failed(e);
        }
        let rate = match quote_rate(&st.swaps, rail, &from, &to, p.amount).await {
            Ok(rate) => rate,
            Err(error) => return failed(error),
        };

        let quotes: Vec<serde_json::Value> = rate
            .quotes
            .iter()
            .map(|q| {
                serde_json::json!({
                    "provider": q.provider,
                    "amount_to": q.amount_to,
                    "kyc_level": q.kyc_level,
                    "kyc_risk": q.kyc_note(),
                })
            })
            .collect();

        json_result(serde_json::json!({
            "from": from,
            "to": to,
            "network_from": swap::ticker_net(&from),
            "network_to": swap::ticker_net(&to),
            "amount_from": rate.amount_from,
            "amount_to_best": rate.amount_to,
            "best_provider": rate.provider,
            "rail": rail.name(),
            "quotes": quotes,
            "note": SwapRouter::note(rail),
        }))
    }

    #[tool(
        description = "Create a swap on the chosen rail (default cyphergoat) and return the deposit address and the exact amount to send. The swap only advances once funds are sent to that address, so the result is an instruction, not a completed trade. On the ghostswap rail, provider must be omitted: GhostSwap is the single counterparty, there is no provider to pin."
    )]
    async fn create_swap(
        &self,
        Parameters(p): Parameters<CreateSwapParams>,
    ) -> Result<CallToolResult, McpError> {
        let (from, to, rail) =
            match parse_swap_request(&p.from, p.to.as_deref(), p.amount, p.rail.as_deref()) {
                Ok(request) => request,
                Err(error) => return failed(error),
            };
        // GhostSwap is a direct counterparty with no provider to pin:
        // refuse it here — before the lock and before any network call — rather
        // than silently ignoring it once a quote is already half-made.
        if rail != Rail::CypherGoat && p.provider.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            return failed(format!(
                "provider only applies to the cyphergoat rail — {} is a single counterparty, omit provider",
                rail.name()
            ));
        }
        let st = self.state.lock().await;
        if let Err(e) = st.swaps.require_ready(rail) {
            return failed(e);
        }

        // Payout defaults to this wallet when `payout_address` is omitted.
        let wallet_addr = st.session.as_ref().map(|s| s.address()).unwrap_or_default();
        let payout = p
            .payout_address
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| wallet_addr.clone());
        if payout.is_empty() {
            return failed("no payout address — pass payout_address, or open a wallet");
        }

        let rate = match quote_rate(&st.swaps, rail, &from, &to, p.amount).await {
            Ok(rate) => rate,
            Err(error) => return failed(error),
        };
        let provider = p
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| rate.provider.clone());

        let trade = match st
            .swaps
            .create(
                rail,
                &rate.trade_id,
                &from,
                &to,
                &swap::ticker_net(&from),
                &swap::ticker_net(&to),
                rate.amount_from,
                &payout,
                &provider,
                rate.rate_mode,
            )
            .await
        {
            Ok(t) => t,
            Err(e) => return failed(format!("create failed: {e}")),
        };

        json_result(serde_json::json!({
            "trade_id": trade.trade_id,
            "status": trade.status.label(),
            "send_exactly": format!("{} {}", trade.amount_from, trade.ticker_from),
            "deposit_address": trade.deposit_addr,
            "deposit_memo": trade.deposit_memo,
            "payout_address": trade.payout_addr,
            "you_receive": format!("{} {}", trade.amount_to, trade.ticker_to),
            "provider": trade.provider,
            "rail": rail.name(),
            "note": SwapRouter::note(rail),
        }))
    }

    #[tool(
        description = "Read a swap's status. With order_id, ask the rail that made the order (cyphergoat default, or ghostswap) for its live status. Without order_id, list the recent orders saved by the TUI (newest first; metadata only — no addresses; empty when /set swap-save is off). Read-only: creates nothing and changes no saved order."
    )]
    async fn swap_status(
        &self,
        Parameters(p): Parameters<SwapStatusParams>,
    ) -> Result<CallToolResult, McpError> {
        let id = p
            .order_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match id {
            Some(id) => {
                let rail = match swap::parse_rail(p.rail.as_deref()) {
                    Ok(r) => r,
                    Err(e) => return failed(e),
                };
                let st = self.state.lock().await;
                if let Err(e) = st.swaps.require_ready(rail) {
                    return failed(e);
                }
                match st.swaps.status(rail, id).await {
                    Ok(trade) => json_result(serde_json::json!({
                        "order_id": trade.trade_id,
                        "rail": rail.name(),
                        "status": trade.status.as_str(),
                        "status_label": trade.status.label(),
                        "done": trade.status.done(),
                        "from": trade.ticker_from,
                        "to": trade.ticker_to,
                        "amount_from": trade.amount_from,
                        "amount_to": trade.amount_to,
                        "provider": trade.provider,
                        "deposit_address": trade.deposit_addr,
                    })),
                    Err(e) => failed(format!("status failed: {e}")),
                }
            }
            None => {
                if p.rail.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                    return failed(
                        "rail only applies with order_id — omit it to list saved orders",
                    );
                }
                let enabled = swap::swap_save_enabled();
                let saved = self
                    .state
                    .lock()
                    .await
                    .session
                    .as_ref()
                    .map(|s| s.wallet.swap_history.clone())
                    .unwrap_or_default();
                let orders: Vec<serde_json::Value> = saved
                    .iter()
                    .map(|o| {
                        serde_json::json!({
                            "order_id": o.trade_id,
                            "rail": o.rail.name(),
                            "rate_mode": o.rate_mode.as_str(),
                            "status": o.status.as_str(),
                            "status_label": o.status.label(),
                            "done": o.status.done(),
                            "from": o.ticker_from,
                            "to": o.ticker_to,
                            "amount_from": o.amount_from,
                            "amount_to": o.amount_to,
                            "created_at": o.created_at,
                        })
                    })
                    .collect();
                json_result(serde_json::json!({
                    "saving": if enabled { "on" } else { "off" },
                    "orders": orders,
                    "note": if enabled {
                        "Saved orders are metadata only: no addresses are stored. /set swap-save off clears them and stops saving."
                    } else {
                        "Saved orders are off — no orders are kept on disk."
                    },
                }))
            }
        }
    }

    #[tool(
        description = "Validate a Monero address locally (base58 checksum, network, and address type: standard, subaddress, or integrated). Read-only, no sync, no network, and works even when wallet reads are disabled."
    )]
    async fn validate_address(
        &self,
        Parameters(p): Parameters<ValidateAddressParams>,
    ) -> Result<CallToolResult, McpError> {
        let trimmed = p.address.trim();
        let expected_net = match p
            .network
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(n) => match parse_network_name(n) {
                Ok(net) => Some(net),
                Err(e) => return failed(e),
            },
            None => {
                let st = self.state.lock().await;
                st.session.as_ref().ok().map(|s| s.network)
            }
        };

        match MoneroAddress::from_str_with_unchecked_network(trimmed) {
            Ok(parsed) => {
                let net = parsed.network();
                let kind = match parsed.kind() {
                    AddressType::Legacy
                    | AddressType::Featured {
                        subaddress: false,
                        payment_id: None,
                        ..
                    } => "standard",
                    AddressType::Subaddress
                    | AddressType::Featured {
                        subaddress: true, ..
                    } => "subaddress",
                    AddressType::LegacyIntegrated(_)
                    | AddressType::Featured {
                        payment_id: Some(_),
                        ..
                    } => "integrated",
                };
                let mut out = serde_json::json!({
                    "valid": true,
                    "network": session::network_name(net),
                    "kind": kind,
                });
                if let Some(exp) = expected_net {
                    out["expected_network"] =
                        serde_json::Value::String(session::network_name(exp).to_string());
                    out["network_matches"] = serde_json::Value::Bool(net == exp);
                }
                json_result(out)
            }
            Err(e) => json_result(serde_json::json!({
                "valid": false,
                "error": e.to_string(),
            })),
        }
    }

    #[tool(
        description = "Send XMR from this wallet. Optional from selects the source (empty/all = whole wallet with change to main; main = main address only; N = account 0 subaddress N; account/minor for another account); change returns to the source. The amount is checked against the server's spend caps, optional address allowlist, and optional send cooldown before anything is synced, then the wallet syncs so the 10-block spend lock is evaluated against the current tip, and the transaction is built, signed, published and persisted. Returns the transaction hash."
    )]
    async fn send(
        &self,
        Parameters(p): Parameters<SendParams>,
    ) -> Result<CallToolResult, McpError> {
        let audit_args = serde_json::json!({
            "address": p.address.trim(),
            "amount": p.amount,
            "from": p.from,
        });
        let result = self.send_inner(p).await;
        let audit_path = self.state.lock().await.audit_log.clone();
        write_audit(audit_path.as_deref(), "send", audit_args, &result);
        result
    }
}

#[tool_handler(
    name = "xmrtui",
    instructions = "A private Monero wallet and a non-custodial CypherGoat swap rail, plus a GhostSwap rail (rail: \"ghostswap\" on quote_swap/create_swap, needs GHOSTSWAP_PUBLIC_KEY and GHOSTSWAP_SECRET; GhostSwap is the counterparty and holds the deposit mid-swap, unlike CypherGoat which holds nothing). Wallet read tools (get_balance, get_address, list_addresses, list_transactions, new_subaddress, get_keys, get_tx_key, check_tx_key) are disabled unless the owner set XMRTUI_MCP_READS=1, and must not be called repeatedly to build a profile of the wallet; get_keys exposes private keys and must only be called when the owner asked for a key export. quote_swap and swap_status are read-only and need no such opt-in. swap_status lists saved orders (metadata only, empty when /set swap-save is off) or checks one live by order_id. create_swap creates an order that funds a deposit address; send moves real XMR and cannot be undone. send is bounded by owner-set caps (XMRTUI_MAX_SEND per send, XMRTUI_DAILY_CAP per rolling 24h, broadcast sends only) and REFUSES ALL sends when neither cap is set unless the owner set XMRTUI_ALLOW_UNCAPPED_SEND=1: get_balance reports them under caps, and a send over a cap (or with no caps) is refused with an error naming it — plan amounts around the caps rather than retrying larger sends."
)]
impl ServerHandler for XmrForAgents {}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
