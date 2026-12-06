use crossterm::event::{KeyCode, KeyEvent};

use crate::app::App;
use crate::history::{HistoryFilter, HistoryPrompt};
use crate::trades::DateRange;

/// Longest text a filter prompt accepts; a date range is 23 characters.
const MAX_PROMPT_LEN: usize = 32;

/// Write the trades the table currently shows to a CSV file and report where it went.
fn export_visible(app: &mut App) {
    let rows = app.history.visible();
    let count = rows.len();
    let status = match crate::export::export_trades(&app.prefs.export, &rows, chrono::Local::now())
    {
        Ok(path) => format!(
            "Exported {count} trade{} to {}",
            if count == 1 { "" } else { "s" },
            crate::export::display_path(&path, dirs::home_dir().as_deref())
        ),
        Err(e) => format!("Export failed: {e:#}"),
    };
    app.push_transient_status(status);
}

/// Open the prompt for `filter`, pre-filled with what is applied now.
fn open_prompt(app: &mut App, filter: HistoryFilter) {
    let input = match filter {
        HistoryFilter::Symbol => app.history.symbol_filter.clone(),
        HistoryFilter::Date => app.history.date_filter.label(),
    };
    app.history.prompt = Some(HistoryPrompt {
        filter,
        input,
        error: None,
    });
}

/// `true` for a character a filter prompt of this kind accepts.
fn accepts(filter: HistoryFilter, c: char) -> bool {
    match filter {
        HistoryFilter::Symbol => c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '/'),
        HistoryFilter::Date => c.is_ascii_digit() || matches!(c, '-' | '.' | ' '),
    }
}

/// Handle a key while a filter prompt is open.
///
/// `Enter` applies the filter (a date range that does not parse keeps the
/// prompt open with the reason), `Esc` abandons it, and an empty filter
/// clears it.
fn handle_prompt_key(app: &mut App, key: KeyEvent) {
    let Some(prompt) = app.history.prompt.as_mut() else {
        return;
    };
    match key.code {
        KeyCode::Esc => app.history.prompt = None,
        KeyCode::Backspace => {
            prompt.input.pop();
            prompt.error = None;
        }
        KeyCode::Char(c) if accepts(prompt.filter, c) && prompt.input.len() < MAX_PROMPT_LEN => {
            prompt.input.push(match prompt.filter {
                HistoryFilter::Symbol => c.to_ascii_uppercase(),
                HistoryFilter::Date => c,
            });
            prompt.error = None;
        }
        KeyCode::Enter => match prompt.filter {
            HistoryFilter::Symbol => {
                app.history.symbol_filter = prompt.input.trim().to_string();
                app.history.prompt = None;
                app.history.clamp_selection();
            }
            HistoryFilter::Date => match DateRange::parse(&prompt.input) {
                Ok(range) => {
                    app.history.date_filter = range;
                    app.history.prompt = None;
                    app.history.clamp_selection();
                }
                Err(e) => prompt.error = Some(e),
            },
        },
        _ => {}
    }
}

pub(crate) fn handle_history_key(app: &mut App, key: KeyEvent) {
    if app.history.prompt.is_some() {
        handle_prompt_key(app, key);
        return;
    }

    let len = app.history.visible().len();
    super::handle_nav_key(key.code, len, &mut app.history.table, &mut app.pending_g_at);

    match key.code {
        KeyCode::Char('/') => open_prompt(app, HistoryFilter::Symbol),
        KeyCode::Char('d') => open_prompt(app, HistoryFilter::Date),
        KeyCode::Char('F') => app.history.clear_filters(),
        KeyCode::Esc if app.history.is_filtered() => app.history.clear_filters(),
        // 'X' (uppercase) — export the rows on screen, filters applied.
        KeyCode::Char('X') => export_visible(app),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use crate::types::OrderId;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rust_decimal_macros::dec;

    use crate::app::test_helpers::make_test_app;
    use crate::app::App;
    use crate::history::HistoryFilter;
    use crate::types::Order;

    fn press(app: &mut App, code: KeyCode) {
        super::handle_history_key(app, KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    fn order(id: &str, symbol: &str, side: &str, price: &str, at: &str) -> Order {
        Order {
            client_order_id: None,
            id: OrderId::from_name(id),
            symbol: symbol.into(),
            side: side.into(),
            qty: Some(dec!(1)),
            notional: None,
            order_type: "market".into(),
            limit_price: None,
            stop_price: None,
            status: "filled".into(),
            submitted_at: Some(at.into()),
            filled_at: Some(at.into()),
            filled_qty: dec!(1),
            filled_avg_price: Some(price.parse().unwrap()),
            time_in_force: "day".into(),
        }
    }

    /// Three trades: AAPL buy (Mar 2), AAPL sell (Mar 10), TSLA buy (Mar 20).
    fn app_with_history() -> App {
        let mut app = make_test_app();
        app.history.set_orders(
            &[
                order("1", "AAPL", "buy", "100", "2026-03-02T12:00:00Z"),
                order("2", "AAPL", "sell", "110", "2026-03-10T12:00:00Z"),
                order("3", "TSLA", "buy", "300", "2026-03-20T12:00:00Z"),
            ],
            false,
        );
        app
    }

    // ── navigation ───────────────────────────────────────────────────────────

    #[test]
    fn j_and_k_move_the_selection_within_the_rows() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.history.table.selected(), Some(1));
        press(&mut app, KeyCode::Char('j'));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(
            app.history.table.selected(),
            Some(2),
            "stops at the last row"
        );
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.history.table.selected(), Some(1));
    }

    #[test]
    fn navigation_follows_the_filtered_length() {
        let mut app = app_with_history();
        app.history.symbol_filter = "TSLA".into();
        app.history.clamp_selection();
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.history.table.selected(), Some(0));
    }

    // ── symbol filter ────────────────────────────────────────────────────────

    #[test]
    fn slash_opens_the_symbol_prompt_prefilled_with_the_current_filter() {
        let mut app = app_with_history();
        app.history.symbol_filter = "AAPL".into();
        press(&mut app, KeyCode::Char('/'));
        let p = app.history.prompt.as_ref().unwrap();
        assert_eq!(p.filter, HistoryFilter::Symbol);
        assert_eq!(p.input, "AAPL");
    }

    #[test]
    fn typing_a_symbol_uppercases_it_and_enter_narrows_the_table() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "aapl");
        assert_eq!(app.history.prompt.as_ref().unwrap().input, "AAPL");
        press(&mut app, KeyCode::Enter);
        assert!(app.history.prompt.is_none());
        assert_eq!(app.history.symbol_filter, "AAPL");
        assert_eq!(app.history.visible().len(), 2);
    }

    #[test]
    fn the_symbol_prompt_accepts_class_share_and_crypto_punctuation() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "brk.b-x/y");
        assert_eq!(app.history.prompt.as_ref().unwrap().input, "BRK.B-X/Y");
    }

    #[test]
    fn the_symbol_prompt_ignores_characters_symbols_cannot_hold() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "A,B C!");
        assert_eq!(app.history.prompt.as_ref().unwrap().input, "ABC");
    }

    #[test]
    fn backspace_deletes_and_a_blank_symbol_clears_the_filter() {
        let mut app = app_with_history();
        app.history.symbol_filter = "AAPL".into();
        press(&mut app, KeyCode::Char('/'));
        for _ in 0..4 {
            press(&mut app, KeyCode::Backspace);
        }
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.history.symbol_filter, "");
        assert_eq!(app.history.visible().len(), 3);
    }

    #[test]
    fn escape_abandons_the_prompt_without_applying_it() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "tsla");
        press(&mut app, KeyCode::Esc);
        assert!(app.history.prompt.is_none());
        assert_eq!(app.history.symbol_filter, "");
        assert_eq!(app.history.visible().len(), 3);
    }

    #[test]
    fn the_prompt_swallows_navigation_and_filter_keys() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('/'));
        // 'd' and 'j' are typed, not interpreted as shortcuts.
        type_text(&mut app, "dj");
        assert_eq!(app.history.prompt.as_ref().unwrap().input, "DJ");
        assert_eq!(app.history.table.selected(), Some(0));
    }

    #[test]
    fn the_prompt_is_length_capped() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, &"A".repeat(100));
        assert_eq!(app.history.prompt.as_ref().unwrap().input.len(), 32);
    }

    #[test]
    fn applying_a_filter_that_hides_the_cursor_row_reselects_a_visible_one() {
        let mut app = app_with_history();
        app.history.table.select(Some(2));
        press(&mut app, KeyCode::Char('/'));
        type_text(&mut app, "TSLA");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.history.table.selected(), Some(0));
    }

    #[test]
    fn unrelated_keys_inside_the_prompt_do_nothing() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('/'));
        press(&mut app, KeyCode::Tab);
        press(&mut app, KeyCode::Left);
        assert!(app.history.prompt.is_some());
        assert_eq!(app.history.prompt.as_ref().unwrap().input, "");
    }

    // ── date filter ──────────────────────────────────────────────────────────

    #[test]
    fn d_opens_the_date_prompt_prefilled_with_the_current_range() {
        let mut app = app_with_history();
        app.history.date_filter = crate::trades::DateRange::parse("2026-03-05..").unwrap();
        press(&mut app, KeyCode::Char('d'));
        let p = app.history.prompt.as_ref().unwrap();
        assert_eq!(p.filter, HistoryFilter::Date);
        assert_eq!(p.input, "2026-03-05..");
    }

    #[test]
    fn a_date_range_narrows_the_table_to_those_days() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('d'));
        type_text(&mut app, "2026-03-05..2026-03-15");
        press(&mut app, KeyCode::Enter);
        assert!(app.history.prompt.is_none());
        let rows = app.history.visible();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].side, "sell");
    }

    #[test]
    fn a_bad_date_keeps_the_prompt_open_with_the_reason() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('d'));
        type_text(&mut app, "2026-13-01");
        press(&mut app, KeyCode::Enter);
        let p = app.history.prompt.as_ref().expect("prompt stays open");
        assert!(p.error.as_deref().unwrap().contains("2026-13-01"));
        assert!(app.history.date_filter.is_unbounded());
    }

    #[test]
    fn editing_after_a_date_error_clears_the_message() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('d'));
        type_text(&mut app, "2026-13-01");
        press(&mut app, KeyCode::Enter);
        assert!(app.history.prompt.as_ref().unwrap().error.is_some());
        press(&mut app, KeyCode::Backspace);
        assert!(app.history.prompt.as_ref().unwrap().error.is_none());
    }

    #[test]
    fn the_date_prompt_ignores_letters() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Char('d'));
        type_text(&mut app, "20x26");
        assert_eq!(app.history.prompt.as_ref().unwrap().input, "2026");
    }

    #[test]
    fn a_blank_date_clears_the_range() {
        let mut app = app_with_history();
        app.history.date_filter = crate::trades::DateRange::parse("2026-03-05..").unwrap();
        press(&mut app, KeyCode::Char('d'));
        for _ in 0..12 {
            press(&mut app, KeyCode::Backspace);
        }
        press(&mut app, KeyCode::Enter);
        assert!(app.history.date_filter.is_unbounded());
        assert_eq!(app.history.visible().len(), 3);
    }

    #[test]
    fn prompt_keys_without_an_open_prompt_change_nothing() {
        let mut app = app_with_history();
        super::handle_prompt_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        );
        assert!(app.history.prompt.is_none());
        assert_eq!(app.history.visible().len(), 3);
    }

    // ── clearing ─────────────────────────────────────────────────────────────

    #[test]
    fn shift_f_clears_both_filters() {
        let mut app = app_with_history();
        app.history.symbol_filter = "TSLA".into();
        app.history.date_filter = crate::trades::DateRange::parse("2026-03-05..").unwrap();
        press(&mut app, KeyCode::Char('F'));
        assert!(!app.history.is_filtered());
    }

    #[test]
    fn escape_clears_filters_when_there_are_some() {
        let mut app = app_with_history();
        app.history.symbol_filter = "TSLA".into();
        press(&mut app, KeyCode::Esc);
        assert!(!app.history.is_filtered());
    }

    #[test]
    fn escape_with_no_filters_is_a_no_op() {
        let mut app = app_with_history();
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.history.visible().len(), 3);
        assert!(app.history.prompt.is_none());
    }

    // ── export ───────────────────────────────────────────────────────────────

    fn status(app: &App) -> String {
        app.current_status_text().to_string()
    }

    #[test]
    fn x_with_no_trades_reports_the_failure() {
        let mut app = make_test_app();
        press(&mut app, KeyCode::Char('X'));
        assert_eq!(status(&app), "Export failed: no trades to export");
    }

    #[test]
    fn x_exports_only_the_filtered_rows() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = app_with_history();
        app.prefs.export.csv_snapshot_dir = Some(tmp.path().to_path_buf());
        app.history.symbol_filter = "AAPL".into();
        press(&mut app, KeyCode::Char('X'));

        let s = status(&app);
        assert!(s.starts_with("Exported 2 trades to "), "{s}");
        let files: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 1);
        let csv = std::fs::read_to_string(&files[0]).unwrap();
        assert!(csv.contains("AAPL"));
        assert!(!csv.contains("TSLA"), "filtered-out rows stay out: {csv}");
    }

    #[test]
    fn x_honours_the_date_range_too() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = app_with_history();
        app.prefs.export.csv_snapshot_dir = Some(tmp.path().to_path_buf());
        app.history.date_filter = crate::trades::DateRange::parse("2026-03-15..").unwrap();
        press(&mut app, KeyCode::Char('X'));
        let s = status(&app);
        assert!(s.starts_with("Exported 1 trade to "), "{s}");
    }

    #[test]
    fn x_exports_nothing_when_the_filters_hide_every_row() {
        let mut app = app_with_history();
        app.history.symbol_filter = "NOPE".into();
        press(&mut app, KeyCode::Char('X'));
        assert_eq!(status(&app), "Export failed: no trades to export");
    }
}
