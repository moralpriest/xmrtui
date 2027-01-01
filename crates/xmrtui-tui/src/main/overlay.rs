use super::*;

/// Prompt owns the keyboard unless a field is focused.
/// Returns true when the app should exit.
/// Route a key event to whichever modal overlay [`App::active_overlay`]
/// reports. Exhaustive over [`tui::OverlayKind`] so a new overlay cannot be
/// added without wiring its key handling.
pub(super) fn handle_overlay_key(
    ctx: &Ctx,
    app: &mut App,
    overlay: tui::OverlayKind,
    code: KeyCode,
    mods: KeyModifiers,
) -> bool {
    use tui::OverlayKind;
    match overlay {
        OverlayKind::Seed => match code {
            KeyCode::Esc => app.cancel_seed_card(),
            KeyCode::Enter => submit_seed(ctx, app),
            KeyCode::Char('c' | 'C') if app.seed_words.is_some() => copy_seed(ctx, app),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        },
        OverlayKind::Donate => match code {
            KeyCode::Esc => app.cancel_donate_card(),
            KeyCode::Enter => submit_donate(ctx, app),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char('c' | 'C')
                if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && app
                        .donate_card
                        .as_ref()
                        .is_some_and(|d| d.amount.is_empty()) =>
            {
                copy_donate(ctx)
            }
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.type_char(c)
            }
            _ => {}
        },
        OverlayKind::Request => match code {
            KeyCode::Esc => app.cancel_request_card(),
            KeyCode::Enter => submit_request(ctx, app),
            KeyCode::Up => app.step_receive(-1),
            KeyCode::Down => app.step_receive(1),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) => app.type_char(c),
            _ => {}
        },
        OverlayKind::ContactAdd => match code {
            KeyCode::Esc => app.cancel_contact_add(),
            KeyCode::Enter => submit_contact_add(ctx, app),
            KeyCode::Tab | KeyCode::Down => app.cycle_focus(),
            KeyCode::BackTab | KeyCode::Up => app.cycle_focus_back(),
            KeyCode::Backspace => app.backspace(),
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.type_char(c)
            }
            _ => {}
        },
        OverlayKind::Contact => match code {
            KeyCode::Esc => app.cancel_contact_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.contact_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.contact_picker_move(1),
            KeyCode::Home => app.contact_picker_move(-PAGE_JUMP),
            KeyCode::End => app.contact_picker_move(PAGE_JUMP),
            KeyCode::Char('a' | 'A') => app.open_contact_add(),
            KeyCode::Enter => contact_enter(ctx, app),
            _ => {}
        },
        OverlayKind::Asset => match code {
            KeyCode::Esc => {
                if !app.asset_picker_escape() {
                    app.cancel_asset_picker();
                }
            }
            KeyCode::Up | KeyCode::Char('k') => app.asset_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.asset_picker_move(1),
            KeyCode::PageUp => app.asset_picker_move(-PAGE_JUMP),
            KeyCode::PageDown => app.asset_picker_move(PAGE_JUMP),
            KeyCode::Home => app.asset_picker_goto(0),
            KeyCode::End => app.asset_picker_goto(usize::MAX),
            KeyCode::Enter => asset_enter(ctx, app),
            KeyCode::Backspace => app.asset_picker_backspace(),
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.asset_picker_type(c)
            }
            _ => {}
        },
        OverlayKind::Payout => match code {
            KeyCode::Esc => app.cancel_payout_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.payout_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.payout_picker_move(1),
            KeyCode::Home => app.payout_picker_move(-PAGE_JUMP),
            KeyCode::End => app.payout_picker_move(PAGE_JUMP),
            KeyCode::Enter => payout_enter(ctx, app),
            _ => {}
        },
        OverlayKind::Fiat => match code {
            KeyCode::Esc => {
                if !app.fiat_picker_escape() {
                    app.cancel_fiat_picker();
                }
            }
            KeyCode::Up => app.fiat_picker_move(-1),
            KeyCode::Down => app.fiat_picker_move(1),
            KeyCode::PageUp => app.fiat_picker_move(-FIAT_PAGE),
            KeyCode::PageDown => app.fiat_picker_move(FIAT_PAGE),
            KeyCode::Home => app.fiat_picker_goto(0),
            KeyCode::End => app.fiat_picker_goto(usize::MAX),
            KeyCode::Enter => fiat_enter(ctx, app),
            KeyCode::Backspace => app.fiat_picker_backspace(),
            KeyCode::Char('p' | 'P') if app.fiat_command_letter('p') => pin_fiat(ctx, app),
            KeyCode::Char('s' | 'S') if app.fiat_command_letter('s') => sort_fiat(ctx, app),
            KeyCode::Char(c) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                app.fiat_picker_type(c)
            }
            _ => {}
        },
        OverlayKind::Keys => {
            if app.keys_card.is_some() {
                match code {
                    KeyCode::Esc | KeyCode::Enter => app.cancel_keys_card(),
                    KeyCode::Char('v') => {
                        if let Some(k) = app.keys_card.as_ref() {
                            let view_hex = k.view_hex.clone();
                            copy_osc52(&view_hex);
                            app.arm_clipboard_clear();
                            toast(ctx, "copied private view key (auto-clears in 30s)");
                        }
                    }
                    KeyCode::Char('b') => match backup_wallet(ctx, None) {
                        Ok(msg) => app.note(Severity::Info, msg),
                        Err(e) => app.note(Severity::Err, e),
                    },
                    KeyCode::Char('s') => {
                        if let Some(k) = app.keys_card.as_ref() {
                            if let Some(spend) = k.spend_hex.clone() {
                                copy_osc52(&spend);
                                app.arm_clipboard_clear();
                                toast(ctx, "copied private spend key (auto-clears in 30s)");
                            } else {
                                toast_err(ctx, "watch-only wallet has no spend key");
                            }
                        }
                    }
                    _ => {}
                }
            } else {
                match code {
                    KeyCode::Esc => app.cancel_keys_card(),
                    KeyCode::Enter => submit_keys(ctx, app),
                    KeyCode::Backspace => app.backspace(),
                    KeyCode::Char(c) => app.type_char(c),
                    _ => {}
                }
            }
        }
        OverlayKind::Account => match code {
            KeyCode::Esc => app.cancel_account_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.account_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.account_picker_move(1),
            KeyCode::Home => app.account_picker_move(-PAGE_JUMP),
            KeyCode::End => app.account_picker_move(PAGE_JUMP),
            KeyCode::Enter => apply_account_picker(ctx, app),
            KeyCode::Char('d' | 'D') | KeyCode::Delete => {
                if let Some(idx) = app.selected_account_picker() {
                    account_cmd(ctx, app, Some("delete".to_string()), Some(idx.to_string()));
                }
            }
            _ => {}
        },
        OverlayKind::Lang => match code {
            KeyCode::Esc => app.cancel_lang_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.lang_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.lang_picker_move(1),
            KeyCode::Home => app.lang_picker_move(-PAGE_JUMP),
            KeyCode::End => app.lang_picker_move(PAGE_JUMP),
            KeyCode::Enter => {
                if let Some(lang) = app.take_lang_picker() {
                    i18n::save_current();
                    toast(ctx, format!("language: {} ({})", lang.name(), lang.code()));
                }
            }
            _ => {}
        },
        OverlayKind::Theme => match code {
            KeyCode::Esc => app.cancel_theme_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.theme_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.theme_picker_move(1),
            KeyCode::Home => app.theme_picker_move(-PAGE_JUMP),
            KeyCode::End => app.theme_picker_move(PAGE_JUMP),
            KeyCode::Enter => keep_theme(ctx, app),
            _ => {}
        },
        OverlayKind::Fee => match code {
            KeyCode::Esc => app.cancel_fee_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.fee_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.fee_picker_move(1),
            KeyCode::Home => app.fee_picker_move(-PAGE_JUMP),
            KeyCode::End => app.fee_picker_move(PAGE_JUMP),
            KeyCode::Enter => fee_enter(ctx, app),
            _ => {}
        },
        OverlayKind::Network => match code {
            KeyCode::Esc => app.cancel_network_picker(),
            KeyCode::Up | KeyCode::Char('k') => app.network_picker_move(-1),
            KeyCode::Down | KeyCode::Char('j') => app.network_picker_move(1),
            KeyCode::Home => app.network_picker_move(-PAGE_JUMP),
            KeyCode::End => app.network_picker_move(PAGE_JUMP),
            KeyCode::Enter => network_enter(ctx, app),
            _ => {}
        },
    }
    false
}
