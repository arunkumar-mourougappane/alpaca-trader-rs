use crossterm::event::KeyCode;

use crate::app::{AlertField, App, Modal, OrderEntryState};

/// Result of parsing free-text input for a bulk watchlist import.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ImportPlan {
    /// New, valid, de-duplicated symbols in input order.
    pub new_symbols: Vec<String>,
    /// Entries skipped because they were already in the watchlist or repeated.
    pub duplicates: usize,
    /// Entries skipped because they are not plausible ticker symbols.
    pub invalid: usize,
}

/// Whether `s` looks like a ticker: 1–15 characters, starting with a letter,
/// then letters, digits, `.`, `-` or `/` (e.g. `BRK.B`, `BTC/USD`).
fn is_valid_symbol(s: &str) -> bool {
    let mut chars = s.chars();
    s.len() <= 15
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '/'))
}

/// Split `text` on commas, semicolons and whitespace (so `AAPL, TSLA` and
/// one-per-line both work) and sort the entries into new, duplicate and invalid.
pub(crate) fn plan_import(text: &str, existing: &[String]) -> ImportPlan {
    let mut plan = ImportPlan::default();
    let tokens = text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|t| !t.is_empty());
    for token in tokens {
        let symbol = token.to_ascii_uppercase();
        if !is_valid_symbol(&symbol) {
            plan.invalid += 1;
        } else if existing.contains(&symbol) || plan.new_symbols.contains(&symbol) {
            plan.duplicates += 1;
        } else {
            plan.new_symbols.push(symbol);
        }
    }
    plan
}

/// Status text for the outcome of copying the exported symbol list.
///
/// When the clipboard is unavailable the list itself is shown so it can still
/// be copied from the terminal.
pub(crate) fn export_status(count: usize, list: &str, copied: Result<(), String>) -> String {
    let noun = if count == 1 { "symbol" } else { "symbols" };
    match copied {
        Ok(()) => format!("Exported {count} {noun} to clipboard"),
        Err(e) => format!("{e} — {list}"),
    }
}

pub(crate) fn handle_watchlist_key(app: &mut App, key: crossterm::event::KeyEvent) {
    let len = app.watchlist.as_ref().map(|w| w.assets.len()).unwrap_or(0);

    super::handle_nav_key(
        key.code,
        len,
        &mut app.watchlist_state,
        &mut app.pending_g_at,
    );

    match key.code {
        KeyCode::Enter => {
            if let Some(symbol) = app.selected_watchlist_symbol() {
                let _ = app
                    .command_tx
                    .try_send(crate::commands::Command::FetchIntradayBars(symbol.clone()));
                app.request_news(&symbol);
                app.modal = Some(Modal::SymbolDetail(symbol));
            }
        }
        KeyCode::Char('o') => {
            let symbol = app.selected_watchlist_symbol().unwrap_or_default();
            app.modal = Some(Modal::OrderEntry(OrderEntryState::new(symbol)));
        }
        KeyCode::Char('a') => {
            if let Some(wl) = &app.watchlist {
                let id = wl.id.clone();
                app.modal = Some(Modal::AddSymbol {
                    input: String::new(),
                    watchlist_id: id,
                });
            }
        }
        // '[' / ']' — show the previous / next watchlist.
        KeyCode::Char('[') => app.cycle_watchlist(-1),
        KeyCode::Char(']') => app.cycle_watchlist(1),
        // 'I' (uppercase) — bulk-import symbols from pasted or typed text.
        KeyCode::Char('I') => match &app.watchlist {
            Some(wl) => {
                app.modal = Some(Modal::BulkImport {
                    input: String::new(),
                    watchlist_id: wl.id.clone(),
                });
            }
            None => app.push_transient_status("No watchlist loaded to import into"),
        },
        // 'E' (uppercase) — export the watchlist as a comma-separated list.
        KeyCode::Char('E') => {
            let symbols: Vec<&str> = app
                .watchlist
                .iter()
                .flat_map(|wl| wl.assets.iter().map(|a| a.symbol.as_str()))
                .collect();
            if symbols.is_empty() {
                app.push_transient_status("Watchlist is empty — nothing to export");
            } else {
                let list = symbols.join(",");
                let status = export_status(
                    symbols.len(),
                    &list,
                    crate::clipboard::copy_to_clipboard(&list),
                );
                app.push_transient_status(status);
            }
        }
        // 'A' (uppercase) — open the price-alert dialog for the selected symbol.
        // Pre-fills existing thresholds so the user can edit or clear them.
        KeyCode::Char('A') => {
            if let Some(symbol) = app.selected_watchlist_symbol() {
                let existing = app.price_alerts.get(&symbol);
                let above_input = existing
                    .and_then(|a| a.above)
                    .map(|v| format!("{:.2}", v))
                    .unwrap_or_default();
                let below_input = existing
                    .and_then(|a| a.below)
                    .map(|v| format!("{:.2}", v))
                    .unwrap_or_default();
                app.modal = Some(Modal::SetAlert {
                    symbol,
                    above_input,
                    below_input,
                    focused: AlertField::Above,
                });
            }
        }
        // 'C' (uppercase) — clear all price alerts.
        KeyCode::Char('C') => {
            if app.prefs.safety.confirm_watchlist_remove {
                app.modal = Some(Modal::Confirm {
                    message: format!("Clear all {} price alerts?", app.price_alerts.len()),
                    action: crate::app::ConfirmAction::ClearAllAlerts,
                    confirmed: false,
                });
            } else {
                let count = app.price_alerts.len();
                app.price_alerts.clear();
                app.push_transient_status(format!("Cleared all price alerts ({count})"));
            }
        }
        KeyCode::Char('d') => {
            if let (Some(symbol), Some(wl)) =
                (app.selected_watchlist_symbol(), app.watchlist.as_ref())
            {
                let watchlist_id = wl.id.clone();
                if app.prefs.safety.confirm_watchlist_remove {
                    app.modal = Some(Modal::ConfirmRemoveWatchlist {
                        symbol,
                        watchlist_id,
                    });
                } else {
                    let _ =
                        app.command_tx
                            .try_send(crate::commands::Command::RemoveFromWatchlist {
                                watchlist_id,
                                symbol,
                            });
                }
            }
        }
        KeyCode::Char('/') => {
            app.searching = true;
            app.search_query.clear();
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{export_status, plan_import};
    use crate::app::test_helpers::{make_test_app, make_watchlist};
    use crate::app::{Modal, Tab};
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn syms(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn press(app: &mut crate::app::App, code: KeyCode) {
        super::handle_watchlist_key(app, KeyEvent::new(code, KeyModifiers::NONE));
    }

    // ── plan_import ──────────────────────────────────────────────────────────

    #[test]
    fn plan_import_splits_commas_spaces_and_lines() {
        let plan = plan_import("AAPL, tsla;goog\nmsft\r\n  nvda", &[]);
        assert_eq!(plan.new_symbols, ["AAPL", "TSLA", "GOOG", "MSFT", "NVDA"]);
        assert_eq!((plan.duplicates, plan.invalid), (0, 0));
    }

    #[test]
    fn plan_import_skips_symbols_already_in_the_watchlist() {
        let plan = plan_import("AAPL, TSLA", &syms(&["AAPL"]));
        assert_eq!(plan.new_symbols, ["TSLA"]);
        assert_eq!(plan.duplicates, 1);
    }

    #[test]
    fn plan_import_skips_repeats_within_the_input_case_insensitively() {
        let plan = plan_import("tsla TSLA Tsla", &[]);
        assert_eq!(plan.new_symbols, ["TSLA"]);
        assert_eq!(plan.duplicates, 2);
    }

    #[test]
    fn plan_import_counts_invalid_entries() {
        let plan = plan_import("AAPL 123 $$$ TOOLONGSYMBOLNAME1 -X OK", &[]);
        assert_eq!(plan.new_symbols, ["AAPL", "OK"]);
        assert_eq!(plan.invalid, 4);
    }

    #[test]
    fn plan_import_accepts_class_shares_and_crypto_pairs() {
        let plan = plan_import("BRK.B, BF-B, BTC/USD", &[]);
        assert_eq!(plan.new_symbols, ["BRK.B", "BF-B", "BTC/USD"]);
        assert_eq!(plan.invalid, 0);
    }

    #[test]
    fn plan_import_of_blank_text_is_empty() {
        let plan = plan_import(" \n ,, ; ", &[]);
        assert!(plan.new_symbols.is_empty());
        assert_eq!((plan.duplicates, plan.invalid), (0, 0));
    }

    // ── export_status ────────────────────────────────────────────────────────

    #[test]
    fn export_status_reports_copy_success_with_pluralisation() {
        assert_eq!(
            export_status(1, "AAPL", Ok(())),
            "Exported 1 symbol to clipboard"
        );
        assert_eq!(
            export_status(3, "A,B,C", Ok(())),
            "Exported 3 symbols to clipboard"
        );
    }

    #[test]
    fn export_status_shows_the_list_when_the_clipboard_fails() {
        let status = export_status(2, "AAPL,TSLA", Err("Clipboard error: no display".into()));
        assert_eq!(status, "Clipboard error: no display — AAPL,TSLA");
    }

    // ── keys ─────────────────────────────────────────────────────────────────

    #[test]
    fn capital_i_opens_bulk_import_for_the_loaded_watchlist() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        press(&mut app, KeyCode::Char('I'));
        assert!(matches!(
            &app.modal,
            Some(Modal::BulkImport { input, watchlist_id })
                if input.is_empty() && watchlist_id == "11111111-1111-1111-1111-111111111111"
        ));
    }

    #[test]
    fn capital_i_without_a_watchlist_explains_why() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        press(&mut app, KeyCode::Char('I'));
        assert!(app.modal.is_none());
        assert_eq!(
            app.current_status_text(),
            "No watchlist loaded to import into"
        );
    }

    #[test]
    fn capital_e_on_an_empty_watchlist_says_nothing_to_export() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&[]));
        press(&mut app, KeyCode::Char('E'));
        assert_eq!(
            app.current_status_text(),
            "Watchlist is empty — nothing to export"
        );
    }

    #[test]
    fn capital_e_exports_the_symbols_or_shows_them_when_the_clipboard_fails() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL", "TSLA"]));
        press(&mut app, KeyCode::Char('E'));
        let status = app.current_status_text();
        // The clipboard is unavailable on headless CI, so accept either outcome.
        assert!(
            status == "Exported 2 symbols to clipboard" || status.ends_with("AAPL,TSLA"),
            "unexpected status: {status:?}"
        );
    }
}
