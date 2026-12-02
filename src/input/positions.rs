use crossterm::event::KeyCode;

use crate::app::{App, Modal, OrderEntryState, OrderSide};

/// Write a CSV snapshot of the current positions and report where it went.
fn export_snapshot(app: &mut App) {
    let status = match crate::export::export_positions(
        &app.prefs.export,
        &app.positions,
        chrono::Local::now(),
    ) {
        Ok(path) => format!(
            "Exported {} position{} to {}",
            app.positions.len(),
            if app.positions.len() == 1 { "" } else { "s" },
            crate::export::display_path(&path, dirs::home_dir().as_deref())
        ),
        Err(e) => format!("Export failed: {e:#}"),
    };
    app.push_transient_status(status);
}

pub(crate) fn handle_positions_key(app: &mut App, key: crossterm::event::KeyEvent) {
    let len = app.positions.len();

    super::handle_nav_key(
        key.code,
        len,
        &mut app.positions_state,
        &mut app.pending_g_at,
    );

    match key.code {
        KeyCode::Enter => {
            if let Some(symbol) = app.selected_position_symbol() {
                let _ = app
                    .command_tx
                    .try_send(crate::commands::Command::FetchIntradayBars(symbol.clone()));
                app.request_news(&symbol);
                app.modal = Some(Modal::PositionDetail { symbol });
            }
        }
        KeyCode::Char('o') => {
            let symbol = app.selected_position_symbol().unwrap_or_default();
            app.modal = Some(Modal::OrderEntry(
                OrderEntryState::new(symbol).with_side(OrderSide::Sell),
            ));
        }
        KeyCode::Char('s') => {
            app.positions_sort.col = app.positions_sort.col.cycle();
        }
        KeyCode::Char('S') => {
            app.positions_sort.toggle_dir();
        }
        // 'X' (uppercase) — export the positions to a timestamped CSV file.
        KeyCode::Char('X') => export_snapshot(app),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use rust_decimal_macros::dec;

    use crate::app::test_helpers::make_test_app;
    use crate::app::{PositionSortCol, SortDir};
    use crate::types::Position;

    fn press(app: &mut crate::app::App, code: KeyCode) {
        let event = KeyEvent::new(code, KeyModifiers::NONE);
        super::handle_positions_key(app, event);
    }

    fn make_position(symbol: &str) -> Position {
        Position {
            symbol: symbol.into(),
            qty: dec!(10),
            avg_entry_price: dec!(100.00),
            current_price: dec!(110.00),
            market_value: dec!(1100.00),
            unrealized_pl: dec!(100.00),
            unrealized_plpc: dec!(0.10),
            side: "long".into(),
            asset_class: "us_equity".into(),
        }
    }

    #[test]
    fn s_key_cycles_positions_sort_column() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        assert_eq!(app.positions_sort.col, PositionSortCol::None);
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.positions_sort.col, PositionSortCol::Symbol);
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(app.positions_sort.col, PositionSortCol::Qty);
    }

    #[test]
    fn shift_s_toggles_positions_sort_direction() {
        let mut app = make_test_app();
        assert_eq!(app.positions_sort.dir, SortDir::Asc);
        let event = crossterm::event::KeyEvent::new(
            KeyCode::Char('S'),
            crossterm::event::KeyModifiers::SHIFT,
        );
        super::handle_positions_key(&mut app, event);
        assert_eq!(app.positions_sort.dir, SortDir::Desc);
    }

    #[test]
    fn s_key_wraps_back_to_none_after_full_cycle() {
        let mut app = make_test_app();
        // cycle through all 6 sortable columns + back to None
        for _ in 0..7 {
            press(&mut app, KeyCode::Char('s'));
        }
        assert_eq!(app.positions_sort.col, PositionSortCol::None);
    }

    #[test]
    fn o_key_opens_sell_order_modal() {
        let mut app = make_test_app();
        app.positions.push(make_position("TSLA"));
        app.positions_state.select(Some(0));
        press(&mut app, KeyCode::Char('o'));
        assert!(app.modal.is_some(), "expected modal after pressing o");
    }

    #[test]
    fn enter_key_opens_position_detail_modal() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.positions_state.select(Some(0));
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(&app.modal, Some(crate::app::Modal::PositionDetail { symbol }) if symbol == "AAPL"),
            "expected PositionDetail modal for AAPL, got: {:?}",
            app.modal
        );
    }

    #[test]
    fn enter_key_with_no_selection_does_nothing() {
        let mut app = make_test_app();
        press(&mut app, KeyCode::Enter);
        assert!(app.modal.is_none());
    }

    #[test]
    fn j_key_moves_selection_down() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.positions.push(make_position("TSLA"));
        app.positions_state.select(Some(0));
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.positions_state.selected(), Some(1));
    }

    #[test]
    fn k_key_moves_selection_up() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.positions.push(make_position("TSLA"));
        app.positions_state.select(Some(1));
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.positions_state.selected(), Some(0));
    }

    #[test]
    fn capital_g_jumps_to_last_row() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.positions.push(make_position("TSLA"));
        app.positions.push(make_position("NVDA"));
        app.positions_state.select(Some(0));
        press(&mut app, KeyCode::Char('G'));
        assert_eq!(app.positions_state.selected(), Some(2));
    }

    #[test]
    fn unhandled_key_does_nothing() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        press(&mut app, KeyCode::Char('z'));
        assert!(app.modal.is_none());
    }
}
