use super::*;

pub(super) fn handle_key(ctx: &Ctx, app: &mut App, code: KeyCode, mods: KeyModifiers) -> bool {
    if mods.contains(KeyModifiers::CONTROL) {
        // The send form's two chords. They only mean something while
        // that form has the keyboard, so no other screen changes under
        // them.
        // A sweep has no rows to add: its amount comes from the wallet,
        // so `^A` would turn the form into something it is not.
        if app.pane == Pane::Send
            && app.focus.is_some()
            && app.send_confirm.is_none()
            && !app.sweeping
        {
            match code {
                KeyCode::Char('a' | 'A') => {
                    if app.s_multi {
                        app.add_send_row();
                    } else {
                        app.open_multi_send();
                    }
                    return false;
                }
                KeyCode::Char('d' | 'D') if app.s_multi => {
                    app.del_send_row();
                    return false;
                }
                _ => {}
            }
        }
        // `^O` is the address book where an address is what the screen
        // wants next: the send form's destination and the receive pane's
        // clipboard. A chord, because the send form's fields take letters.
        if app.unlocked
            && matches!(app.pane, Pane::Send | Pane::Receive)
            && app.contact_picker.is_none()
            && app.fiat_picker.is_none()
            && app.theme_picker.is_none()
            && app.fee_picker.is_none()
            && app.network_picker.is_none()
            && app.pw_change.is_none()
            && matches!(code, KeyCode::Char('o' | 'O'))
        {
            app.open_contact_picker();
            return false;
        }
        // On the swap pane the three address actions are chords, not
        // letters: the payout field is where an address is typed, so a
        // bare `n`, `r` or `a` has to reach the buffer.
        if app.unlocked
            && app.pane == Pane::Swap
            && app.fiat_picker.is_none()
            && app.theme_picker.is_none()
            && app.fee_picker.is_none()
            && app.network_picker.is_none()
        {
            match code {
                KeyCode::Char('n' | 'N') => {
                    if app.swap.to.eq_ignore_ascii_case("xmr") {
                        issue_subaddress(ctx, app, true);
                    } else {
                        toast_err(
                            ctx,
                            format!(
                                "a subaddress pays XMR — receive to is {}",
                                app.swap.to.to_uppercase()
                            ),
                        );
                    }
                    return false;
                }
                KeyCode::Char('r' | 'R') => {
                    name_subaddress_prompt(ctx, app);
                    return false;
                }
                KeyCode::Char('a' | 'A') => {
                    let msg = app.toggle_payout_addr();
                    toast(ctx, msg);
                    return false;
                }
                _ => {}
            }
        }
        // `^L` locks rather than redraws: the terminal repaints on its
        // own, and the key is the fastest way to put the keys away. `^W`
        // closes back to the wallet list instead of asking for the same
        // file's password.
        if matches!(code, KeyCode::Char('l' | 'L')) {
            lock_wallet(ctx, app);
            return false;
        }
        if matches!(code, KeyCode::Char('w' | 'W')) {
            close_wallet(ctx, app);
            return false;
        }
        // The fiat list's two chords belong to the list, not the app: the
        // generic control handler below would return before the picker
        // ever saw them, leaving the hint's `^s`/`^p` dead.
        if app.fiat_picker.is_some() {
            match code {
                KeyCode::Char('p' | 'P') => {
                    pin_fiat(ctx, app);
                    return false;
                }
                KeyCode::Char('s' | 'S') => {
                    sort_fiat(ctx, app);
                    return false;
                }
                _ => {}
            }
        }
        // Ctrl+V reads the clipboard in-process. A terminal's own paste
        // key goes through the multiplexer first (herdr, tmux, screen),
        // and when that layer drops the bracketed-paste markers the seed
        // arrives as a burst of keystrokes instead of one paste.
        // On the donation card `c` is an amount character (`10 cad`), so
        // copying the fixed address moves to the conventional chord.
        if app.donate_card.is_some() && matches!(code, KeyCode::Char('c' | 'C')) {
            copy_donate(ctx);
            return false;
        }
        return match code {
            KeyCode::Char('v' | 'V') => {
                paste_clipboard(ctx, app);
                false
            }
            _ => code == KeyCode::Char('c'),
        };
    }
    // The seed gate takes the whole keyboard: Enter acknowledges, and
    // nothing may navigate away from an unbacked-up seed.
    if app.pending_backup.is_some() {
        match code {
            KeyCode::Enter => {
                app.pending_backup = None;
                app.backup_passphrase = false;
            }
            KeyCode::Char('c' | 'C') => {
                if let Some(words) = app.pending_backup.clone() {
                    copy_words(ctx, app, &words);
                }
            }
            _ => {}
        }
        return false;
    }
    // Naming an address is typing, not commanding: the buffer is the
    // label, so no shortcut may fire and Enter is the save. esc leaves
    // the stored name untouched.
    if app.naming.is_some() || app.out_naming.is_some() {
        match code {
            KeyCode::Esc => {
                app.cancel_name();
                app.cancel_output_name();
            }
            KeyCode::Enter => commit_name(ctx, app),
            KeyCode::Backspace => {
                app.prompt.pop();
                app.menu_sel = 0;
            }
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.prompt.push(c);
                app.menu_sel = 0;
            }
            _ => {}
        }
        return false;
    }
    // `/local` → `o`: the node's config file. A modal because every key is
    // either a row to walk or a character of the value being typed — `q`
    // must not quit while an address is half-entered.
    if app.node_opts.is_some() {
        let editing = app.node_opts.as_ref().is_some_and(|o| o.edit.is_some());
        match code {
            KeyCode::Esc => {
                if editing {
                    app.opts_cancel_edit();
                } else {
                    app.close_node_opts();
                }
            }
            KeyCode::Enter => {
                if editing {
                    app.opts_commit();
                } else {
                    app.opts_start_edit();
                }
            }
            KeyCode::Up | KeyCode::Char('k') if !editing => app.opts_move(-1),
            KeyCode::Down | KeyCode::Char('j') if !editing => app.opts_move(1),
            KeyCode::Home if !editing => app.opts_move(-(i32::MAX / 2)),
            KeyCode::End if !editing => app.opts_move(i32::MAX / 2),
            KeyCode::Backspace if editing => app.opts_backspace(),
            KeyCode::Char(c)
                if editing && !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                app.opts_type(c)
            }
            _ => {}
        }
        return false;
    }
    // The Add node card is modal too: its fields are editing buffers, so
    // no shortcut may fire while it is open.
    if app.add_node.is_some() {
        match code {
            KeyCode::Esc => app.cancel_add_node(),
            KeyCode::Enter => submit_add_node(ctx, app),
            KeyCode::Tab => app.cycle_focus(),
            KeyCode::BackTab => app.cycle_focus_back(),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.type_char(c)
            }
            _ => {}
        }
        return false;
    }
    // The password card is a modal too, and stricter than the rest: the
    // buffer holds the file password, so no shortcut may fire while it
    // is open. Enter is the only key that writes.
    if app.pw_change.is_some() {
        match code {
            KeyCode::Esc => app.cancel_password_change(),
            KeyCode::Enter => submit_password_change(ctx, app),
            KeyCode::Tab => app.cycle_focus(),
            KeyCode::BackTab => app.cycle_focus_back(),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        }
        return false;
    }
    if app.delete_account_card.is_some() {
        match code {
            KeyCode::Esc => app.cancel_delete_account_card(),
            KeyCode::Enter => submit_delete_account(ctx, app),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        }
        return false;
    }
    // Deleting or renaming a wallet file asks for its password first, so
    // the card is modal until the password is typed or esc drops it.
    if app.wallet_file_card.is_some() {
        match code {
            KeyCode::Esc => app.cancel_wallet_file_card(),
            KeyCode::Enter => submit_wallet_file(app),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        }
        return false;
    }
    if let Some(overlay) = app.active_overlay() {
        return handle_overlay_key(ctx, app, overlay, code, mods);
    }
    match code {
        KeyCode::Esc => {
            if app.pane == Pane::Swap && app.swap.history_open {
                app.swap.history_open = false;
            } else if !app.close() {
                close_wallet(ctx, app);
            }
            false
        }
        // `?` is not a second door. It opens the same palette `/` does.
        KeyCode::Char('?') if idle(app) => {
            app.prompt = "/".to_string();
            app.menu_sel = 0;
            false
        }
        // `q` quits cleanly (saving first) when nothing is being typed into
        // and the debug console is not waiting for a plain command.
        KeyCode::Char('q')
            if idle(app) && !mods.intersects(KeyModifiers::ALT) && app.pane != Pane::Debug =>
        {
            true
        }
        // `w` closes the wallet to the wallet list, the same as `^W`.
        // The debug console keeps its letters for its own commands.
        KeyCode::Char('w') if app.unlocked && idle(app) && app.pane != Pane::Debug => {
            close_wallet(ctx, app);
            false
        }
        // `o` is the detail view's way out to a block explorer, and only
        // there: on a form it is a letter in an address.
        KeyCode::Char('o') if idle(app) && app.pane == Pane::Balance && app.show_tx => {
            open_explorer(ctx, app);
            false
        }
        // `p` copies the proof a recipient can check, in the order
        // `check_tx_key` takes it: txid, key, address.
        KeyCode::Char('p') if idle(app) && app.pane == Pane::Balance && app.show_tx => {
            copy_tx_proof(ctx, app);
            false
        }
        // The swap card advertises `c copy address` while its fields keep
        // the keyboard, so `c` cannot wait for `idle`. Paying the deposit
        // is the whole point of the card; the one place the letter must
        // still type is the payout address, where `c` is part of an
        // address rather than an action.
        KeyCode::Char('c')
            if app.pane == Pane::Swap
                && app.swap.trade.is_some()
                && app.prompt.is_empty()
                && app.naming.is_none()
                && app.out_naming.is_none()
                && app.focus != Some(tui::Focus::SwPayout) =>
        {
            copy_key(ctx, app);
            false
        }
        // `r` re-quotes on the swap form when the amount is still a plain
        // number; once fiat words are being typed (`50 eur`) the letter
        // belongs to the field. A pointer field keeps its letters too. A
        // live trade is left alone: its deposit address is the one thing
        // a new quote would throw away, and Enter already refreshes its
        // status.
        KeyCode::Char('r')
            if app.unlocked
                && app.pane == Pane::Swap
                && !swap_trade_live(app)
                && (idle(app)
                    || (app.focus == Some(tui::Focus::SwAmount)
                        && !app.swap.amount.is_empty()
                        && app
                            .swap
                            .amount
                            .chars()
                            .all(|c| c.is_ascii_digit() || c == '.')))
                && app.prompt.is_empty()
                && app.asset_picker.is_none()
                && app.payout_picker.is_none() =>
        {
            swap_quote(ctx, app);
            false
        }
        // `g` switches which service new quotes are asked of. Allowed
        // whenever not typing a payout address or fiat letters in the
        // amount field (`50 gbp`), so pressing `g` on `/swap` works
        // without having to press Esc first. A live trade keeps the rail
        // that made it either way.
        KeyCode::Char('g')
            if app.unlocked
                && app.pane == Pane::Swap
                && !app.swap.history_open
                && !swap_trade_live(app)
                && app.prompt.is_empty()
                && app.naming.is_none()
                && app.out_naming.is_none()
                && !app.menu_open()
                && app.asset_picker.is_none()
                && app.payout_picker.is_none()
                && app.focus != Some(tui::Focus::SwPayout)
                && (app.focus != Some(tui::Focus::SwAmount)
                    || app
                        .swap
                        .amount
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.')) =>
        {
            toggle_swap_rail(ctx, app);
            false
        }
        // `f` on the swap pane toggles Floating vs Fixed rate.
        KeyCode::Char('f')
            if app.unlocked
                && app.pane == Pane::Swap
                && !app.swap.history_open
                && !swap_trade_live(app)
                && app.prompt.is_empty()
                && app.naming.is_none()
                && app.out_naming.is_none()
                && !app.menu_open()
                && app.asset_picker.is_none()
                && app.payout_picker.is_none()
                && app.focus != Some(tui::Focus::SwPayout)
                && (app.focus != Some(tui::Focus::SwAmount)
                    || app
                        .swap
                        .amount
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.')) =>
        {
            toggle_swap_rate_mode(ctx, app);
            false
        }
        // `h` on the swap pane toggles the encrypted swap history view.
        KeyCode::Char('h')
            if app.unlocked
                && app.pane == Pane::Swap
                && app.prompt.is_empty()
                && app.naming.is_none()
                && app.out_naming.is_none()
                && !app.menu_open()
                && app.asset_picker.is_none()
                && app.payout_picker.is_none()
                && app.focus != Some(tui::Focus::SwPayout)
                && (app.focus != Some(tui::Focus::SwAmount)
                    || app
                        .swap
                        .amount
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '.')) =>
        {
            app.swap.history_open = !app.swap.history_open;
            if app.swap.history_open {
                app.focus = None;
                app.swap.history_sel = app
                    .swap
                    .history_sel
                    .min(app.swap.history.len().saturating_sub(1));
            }
            false
        }
        // Navigation inside the swap history view.
        KeyCode::Up | KeyCode::Char('k')
            if app.unlocked && app.pane == Pane::Swap && app.swap.history_open =>
        {
            app.swap.history_sel = app.swap.history_sel.saturating_sub(1);
            false
        }
        KeyCode::Down | KeyCode::Char('j')
            if app.unlocked && app.pane == Pane::Swap && app.swap.history_open =>
        {
            if !app.swap.history.is_empty() {
                app.swap.history_sel =
                    (app.swap.history_sel + 1).min(app.swap.history.len().saturating_sub(1));
            }
            false
        }
        KeyCode::Enter if app.unlocked && app.pane == Pane::Swap && app.swap.history_open => {
            if let Some(order) = app.swap.history.get(app.swap.history_sel).cloned() {
                let trade = order.to_trade();
                if let Ok(mut sh) = ctx.shared.lock() {
                    sh.swap_trade = Some(trade);
                    sh.swap_msg.clear();
                }
                app.swap.history_open = false;
                app.focus = None;
                swap_refresh(ctx);
            }
            false
        }
        KeyCode::Char('d') | KeyCode::Backspace
            if app.unlocked && app.pane == Pane::Swap && app.swap.history_open =>
        {
            if let Some(order) = app.swap.history.get(app.swap.history_sel).cloned() {
                let rail = order.rail;
                let id = order.trade_id.clone();
                swap::remove_saved_order_from(&mut app.swap.history, rail, &id);
                app.swap.history_sel = app
                    .swap
                    .history_sel
                    .min(app.swap.history.len().saturating_sub(1));
                let wallet_arc = ctx.shared.lock().ok().and_then(|sh| sh.wallet.clone());
                let shared = ctx.shared.clone();
                let id_for_task = id.clone();
                ctx.rt.spawn(async move {
                    if let Some(w_arc) = wallet_arc {
                        let mut w = w_arc.lock().await;
                        if swap::remove_saved_order_from(&mut w.swap_history, rail, &id_for_task) {
                            let updated = w.swap_history.clone();
                            let _ = wallet::save(&w);
                            if let Ok(mut s) = shared.lock() {
                                s.swap_history = updated;
                            }
                        }
                    }
                });
                toast(ctx, format!("removed swap {id} from history"));
            }
            false
        }
        // One key each for the three things the shelf is for. The
        // highlighted file is already the subject, so none of them asks
        // for a name to be typed first.
        KeyCode::Char('c') if welcome_idle(app) => {
            open_unlock_form(app, tui::UnlockMode::Create);
            false
        }
        KeyCode::Char('r') if welcome_idle(app) => {
            rename_shelf_wallet(app);
            false
        }
        KeyCode::Char('d') if welcome_idle(app) => {
            delete_shelf_wallet(app);
            false
        }
        // On the debug console `c` starts `clear`, so the copy shortcut
        // stays off that screen.
        KeyCode::Char('c') if idle(app) && app.pane != Pane::Debug => {
            copy_key(ctx, app);
            false
        }
        // `n` is the receive pane's one action: hand out the next
        // subaddress, so two payers are not told the same address.
        KeyCode::Char('n') if idle(app) && app.pane == Pane::Receive => {
            issue_subaddress(ctx, app, false);
            false
        }
        // `r` in the Node pane re-tests every listed node. It works
        // locked too: finding a fast node is a reason to open the picker
        // before a wallet exists.
        KeyCode::Char('r')
            if idle(app)
                && (app.lock_pane == Some(Pane::Node)
                    || (app.unlocked && app.pane == Pane::Node)) =>
        {
            nodes_test(ctx, app);
            false
        }
        // `n` in the Node pane filters the list to one network. It works
        // locked too, like `r`: the network a pick would move to is the
        // reason the picker is open.
        KeyCode::Char('n')
            if idle(app)
                && (app.lock_pane == Some(Pane::Node)
                    || (app.unlocked && app.pane == Pane::Node)) =>
        {
            app.cycle_node_net();
            false
        }
        // `a` in the Node pane opens the Add node card: a custom host and
        // optional login, never credentials typed into the URL field.
        KeyCode::Char('a')
            if idle(app)
                && !app.show_help
                && (app.lock_pane == Some(Pane::Node)
                    || (app.unlocked && app.pane == Pane::Node)) =>
        {
            app.open_add_node();
            false
        }
        // `r` names the address on screen, the same as the shelf's rename
        // key. Only on the receive pane: elsewhere `r` is a letter.
        // `/local` has two keys of its own: `o` for the node's settings and
        // `x` to stop the child. Stopping is explicit on purpose — no other
        // action (a connect, a lock, leaving the pane) may end a sync.
        KeyCode::Char('o') if idle(app) && app.pane == Pane::Local => {
            app.open_node_opts();
            false
        }
        KeyCode::Char('x') if idle(app) && app.pane == Pane::Local => {
            local_stop(ctx);
            false
        }
        // `s` on `/local` installs the node as a systemd user service; once
        // it is installed the same key reports it instead of rewriting it.
        KeyCode::Char('s') if idle(app) && app.pane == Pane::Local => {
            let network = app.network_name().to_string();
            let action = if local::service_installed(&network) {
                None
            } else {
                Some("install".to_string())
            };
            run_service(ctx, network, action);
            false
        }
        // `b` on `/local` starts (or stops) a mainnet P2P node bootstrap send.
        KeyCode::Char('b') if idle(app) && app.pane == Pane::Local => {
            let active = ctx
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .bootstrap_stop
                .is_some();
            let action = if active {
                Some("stop".to_string())
            } else {
                Some("send".to_string())
            };
            run_bootstrap(ctx, app, action, None);
            false
        }
        KeyCode::Char('r') if idle(app) && app.pane == Pane::Receive => {
            name_subaddress_prompt(ctx, app);
            false
        }
        // `a` asks for an amount on the receive pane: a card with the
        // number, the address, and the QR it would produce.
        KeyCode::Char('a') if idle(app) && app.pane == Pane::Receive => {
            app.open_request_card(None);
            false
        }
        // On the coin list `f` and `s` are the two actions the pane is
        // for, so they act on the highlighted output instead of toggling
        // fiat or stealth. Every other screen keeps those two toggles.
        KeyCode::Char('f') if idle(app) && app.pane == Pane::Outputs => {
            freeze_output(ctx, app);
            false
        }
        KeyCode::Char('s') if idle(app) && app.pane == Pane::Outputs => {
            pick_output(ctx, app);
            false
        }
        KeyCode::Char('r') if idle(app) && app.pane == Pane::Outputs => {
            rename_output(ctx, app);
            false
        }
        // The two display toggles get a key each. They change what the
        // screen shows and nothing about the wallet, so they work from any
        // pane and while locked — a price in the title is as revealing as
        // a balance when the screen is being shared.
        KeyCode::Char('f') if idle(app) => {
            toggle_fiat(ctx, app);
            false
        }
        KeyCode::Char('s') if idle(app) => {
            let msg = app.toggle_stealth();
            toast(ctx, msg);
            false
        }
        // A taken name does not advance: leaving the field is where the
        // form learns the rest of it cannot be submitted.
        KeyCode::Tab => {
            if app.unlock_name_taken() {
                say_name_taken(app);
            } else if can_cycle_pane(app) && app.fields().is_empty() {
                app.cycle_pane(1);
            } else {
                app.cycle_focus();
            }
            false
        }
        KeyCode::BackTab => {
            if app.unlock_name_taken() {
                say_name_taken(app);
            } else if can_cycle_pane(app) && app.fields().is_empty() {
                app.cycle_pane(-1);
            } else {
                app.cycle_focus_back();
            }
            false
        }
        KeyCode::Left if can_cycle_pane(app) => {
            app.cycle_pane(-1);
            false
        }
        KeyCode::Right if can_cycle_pane(app) => {
            app.cycle_pane(1);
            false
        }
        KeyCode::Backspace => {
            if app.focus.is_some() {
                app.backspace();
            } else {
                app.prompt.pop();
                app.menu_sel = 0;
            }
            false
        }
        KeyCode::Up => {
            app.nav(-1);
            false
        }
        KeyCode::Down => {
            app.nav(1);
            false
        }
        KeyCode::PageUp => {
            app.page(-1);
            false
        }
        KeyCode::PageDown => {
            app.page(1);
            false
        }
        KeyCode::Home => {
            app.nav(-PAGE_JUMP);
            false
        }
        KeyCode::End => {
            app.nav(PAGE_JUMP);
            false
        }
        KeyCode::Enter => action_enter(ctx, app),
        KeyCode::Char(c) => {
            // A digit on the swap form is the amount, whatever the cursor
            // was on: the pair and receive-to are picked from lists, so
            // there is nothing else a number typed there could mean.
            if swap_amount_digit(app, c) {
                app.focus = Some(tui::Focus::SwAmount);
                app.type_char(c);
            // A `/` typed into an empty field opens the command palette
            // from any form (unlock, send, swap, node). A field with text
            // in it keeps the character: passwords, `account/minor` specs,
            // and daemon URLs may all contain slashes.
            } else if c == '/' && app.prompt.is_empty() && app.field_empty() {
                app.focus = None;
                app.prompt.push(c);
                app.menu_sel = 0;
            } else if app.focus.is_some() {
                app.type_char(c);
            } else if app.unlocked && app.prompt.is_empty() && c == '`' {
                app.debug_drawer = !app.debug_drawer;
            } else if app.unlocked
                && app.pane == Pane::Miner
                && app.focus.is_none()
                && app.prompt.is_empty()
                && c == 'p'
            {
                let next = match app.miner_pool.as_deref() {
                    None => Some(tui::POPULAR_POOLS[0].1.to_string()),
                    Some(cur) => {
                        let idx = tui::POPULAR_POOLS.iter().position(|(_, a)| *a == cur);
                        match idx {
                            Some(i) if i + 1 < tui::POPULAR_POOLS.len() => {
                                Some(tui::POPULAR_POOLS[i + 1].1.to_string())
                            }
                            _ => None,
                        }
                    }
                };
                app.miner_pool = next.clone();
                ctx.shared
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .miner_pool = next.clone();
                let msg = match next.as_deref() {
                    None => "miner mode: solo (daemon)".to_string(),
                    Some(addr) => {
                        let name = tui::POPULAR_POOLS
                            .iter()
                            .find(|(_, a)| *a == addr)
                            .map(|(n, _)| *n)
                            .unwrap_or(addr);
                        format!("miner pool: {name} ({addr})")
                    }
                };
                toast(ctx, &msg);
            } else if app.unlocked && app.prompt.is_empty() && matches!(c, '1'..='8') {
                let target = match c {
                    '1' => Pane::Balance,
                    '2' => Pane::Send,
                    '3' => Pane::Receive,
                    '4' => Pane::Swap,
                    '5' => Pane::Outputs,
                    '6' => Pane::Node,
                    '7' => Pane::Local,
                    '8' => Pane::Miner,
                    _ => unreachable!(),
                };
                app.set_pane(target);
            } else {
                app.prompt.push(c);
                app.menu_sel = 0;
            }
            false
        }
        _ => false,
    }
}
