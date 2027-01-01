use crate::{policy::*, support::*};
use monero_address::MoneroAddress;
use rmcp::{model::CallToolResult, ErrorData as McpError};
use xmrtui_core::{session, wallet};

impl XmrForAgents {
    pub(crate) async fn send_inner(&self, p: SendParams) -> Result<CallToolResult, McpError> {
        // Validate everything caller-controlled before taking the
        // state lock, so a malformed call never queues behind a sync.
        let amount = match wallet::parse_xmr(&p.amount) {
            Ok(a) => a,
            Err(e) => return failed(format!("bad amount: {e}")),
        };
        let source = match p.from.as_deref() {
            None => wallet::SendSource::Aggregate,
            Some(spec) => match wallet::SendSource::parse(spec) {
                Ok(s) => s,
                Err(e) => return failed(format!("bad from: {e}")),
            },
        };
        let dest = p.address.trim();
        let parsed_dest = match MoneroAddress::from_str_with_unchecked_network(dest) {
            Ok(addr) => addr,
            Err(e) => return failed(format!("bad destination address: {e}")),
        };
        let dest_canonical = parsed_dest.to_string();

        let mut st = self.state.lock().await;
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        // Validate destination network against the open wallet before any
        // policy checks or daemon work.
        let wallet_net = st.session.as_ref().expect("checked just above").network;
        if parsed_dest.network() != wallet_net {
            return failed(format!(
                "bad destination address: expected {} address, got {}",
                session::network_name(wallet_net).to_lowercase(),
                session::network_name(parsed_dest.network()).to_lowercase(),
            ));
        }
        // Fail closed if XMRTUI_AUDIT_LOG is configured and cannot be
        // opened/tightened to 0600 before any spend or sync proceeds.
        if let Err(e) = verify_audit_log(st.audit_log.as_deref()) {
            return failed(format!("send refused: {e}"));
        }
        // Check allowlist, cooldown, and spend caps before any sync:
        // a refusal costs no daemon work, and misconfiguration refuses
        // loudly instead of failing open.
        match &st.allowlist {
            Err(e) => return failed(format!("address allowlist misconfigured: {e}")),
            Ok(Some(allowed)) if !allowed.contains(&dest_canonical) => {
                return failed(format!(
                    "send refused: destination address is not in {ALLOWLIST_ENV} / {ALLOWLIST_FILE_ENV}"
                ));
            }
            Ok(_) => {}
        }
        let cooldown = match &st.cooldown_secs {
            Ok(c) => *c,
            Err(e) => return failed(format!("send cooldown misconfigured: {e}")),
        };
        let caps = match &st.caps {
            Ok(c) => *c,
            Err(e) => return failed(format!("spend caps misconfigured: {e}")),
        };
        let now = wallet::now_unix();
        let last_send = st.last_send_unix;
        let retain_secs = wallet::SPEND_WINDOW_SECS.max(cooldown.unwrap_or(0));
        let s = st.session.as_mut().expect("checked just above");
        let ledger = match SpendLedger::for_wallet(&s.wallet.file) {
            Ok(l) => l,
            Err(e) => return failed(format!("send refused: {e}")),
        };
        let reservation_id =
            match ledger.reserve(caps, cooldown, last_send, &s.wallet.history, amount, now) {
                Ok(id) => id,
                Err(e) => return failed(format!("send refused: {e}")),
            };

        if let Err(e) = s.sync(SCAN_BATCH, SCAN_BATCHES).await {
            if let Err(rel_err) = ledger.release(&reservation_id, wallet::now_unix(), retain_secs) {
                eprintln!("xmrtui-mcp: failed to release spend reservation: {rel_err}");
            }
            return failed(format!("sync before send failed: {e}"));
        }
        let history_len_before = s.wallet.history.len();
        // Bounded like the sync that precedes it: the daemon calls in
        // a send are quick, and a hung one must not hold the state
        // lock (and every other tool) forever. A timeout here cannot
        // have broadcast — publishing is the daemon call that answers
        // last — so the agent can simply retry.
        let sent = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            s.send_from(&dest_canonical, amount, source),
        )
        .await;
        let res = match sent {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                // If send_draft broadcast and recorded a new outgoing row
                // before wallet::save failed, commit that broadcast instead
                // of releasing the reservation.
                if let Some(new_out) = s.wallet.history[history_len_before..]
                    .iter()
                    .find(|h| h.kind == wallet::EntryKind::Out)
                {
                    let commit_ts = wallet::now_unix();
                    if let Err(c_err) = ledger.commit(
                        &reservation_id,
                        new_out.tx_hash,
                        new_out.amount,
                        new_out.fee.unwrap_or(0),
                        commit_ts,
                        retain_secs,
                    ) {
                        eprintln!("xmrtui-mcp: failed to commit spend reservation: {c_err}");
                    }
                    st.last_send_unix = Some(commit_ts);
                } else if let Err(rel_err) =
                    ledger.release(&reservation_id, wallet::now_unix(), retain_secs)
                {
                    eprintln!("xmrtui-mcp: failed to release spend reservation: {rel_err}");
                }
                return failed(format!("send failed: {e}"));
            }
            Err(_) => {
                if let Err(rel_err) =
                    ledger.release(&reservation_id, wallet::now_unix(), retain_secs)
                {
                    eprintln!("xmrtui-mcp: failed to release spend reservation: {rel_err}");
                }
                return failed(
                    "send timed out after 120s — nothing was broadcast; retry".to_string(),
                );
            }
        };
        let commit_ts = wallet::now_unix();
        if let Err(c_err) = ledger.commit(
            &reservation_id,
            res.tx_hash,
            amount,
            res.fee,
            commit_ts,
            retain_secs,
        ) {
            eprintln!("xmrtui-mcp: failed to commit spend reservation: {c_err}");
        }
        st.last_send_unix = Some(commit_ts);

        json_result(serde_json::json!({
            "tx_hash": hex::encode(res.tx_hash),
            "sent_xmr": wallet::format_xmr_short(amount),
            "inputs": res.n_inputs,
            "inputs_total_xmr": wallet::format_xmr_short(res.inputs_sum),
            "change_plus_fee_xmr": wallet::format_xmr_short(
                res.inputs_sum.saturating_sub(amount)
            ),
            "source": source.label(),
        }))
    }
}
