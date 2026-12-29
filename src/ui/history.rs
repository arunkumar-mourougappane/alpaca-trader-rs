use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Cell, Paragraph, Row, Table},
    Frame,
};

use crate::app::App;
use crate::history::{HistoryFilter, HistoryPrompt};
use crate::trades::{self, Trade};
use crate::ui::formatting::{format_price, header_cell, round_cents};
use rust_decimal::Decimal;

/// A quantity without trailing zeros: `10`, `0.25`, `1.5`, to four places.
fn format_qty(qty: Decimal) -> String {
    qty.round_dp(4).normalize().to_string()
}

/// A signed dollar amount: `+$12.50`, `-$3.00`.
fn format_pnl(pnl: Decimal) -> String {
    crate::ui::account::format_pl_amount(pnl)
}

/// What the filter line shows while no prompt is open.
fn filter_summary(app: &App) -> String {
    let h = &app.history;
    let symbol = if h.symbol_filter.is_empty() {
        "all".to_string()
    } else {
        h.symbol_filter.clone()
    };
    let dates = if h.date_filter.is_unbounded() {
        "all".to_string()
    } else {
        h.date_filter.label()
    };
    format!(" Symbol: {symbol}   Dates: {dates}")
}

/// The line shown while a filter prompt is open. A rejection replaces the
/// hint, so it stays visible on a narrow terminal.
fn prompt_line(prompt: &HistoryPrompt) -> String {
    let label = match prompt.filter {
        HistoryFilter::Symbol => "Symbol",
        HistoryFilter::Date => "Dates",
    };
    let note = match (&prompt.error, prompt.filter) {
        (Some(err), _) => format!("✗ {err}"),
        (None, HistoryFilter::Symbol) => "text to match; Enter applies, Esc cancels".to_string(),
        (None, HistoryFilter::Date) => {
            "YYYY-MM-DD..YYYY-MM-DD, either end optional; Enter applies, Esc cancels".to_string()
        }
    };
    format!(" {label}: {}▏  {note}", prompt.input)
}

fn render_filter_line(frame: &mut Frame, area: Rect, app: &App) {
    let c = app.current_theme.colors();
    let line = match &app.history.prompt {
        Some(prompt) => {
            let style = if prompt.error.is_some() {
                c.negative_style()
            } else {
                c.bold_style()
            };
            Line::from(Span::styled(prompt_line(prompt), style))
        }
        None => {
            let mut spans = vec![Span::styled(filter_summary(app), c.dim_style())];
            if app.history.truncated {
                spans.push(Span::styled(
                    "   (oldest orders not loaded — totals may be off)",
                    c.negative_style(),
                ));
            }
            Line::from(spans)
        }
    };
    frame.render_widget(Paragraph::new(line), area);
}

/// A bordered message in place of the table.
fn render_message(frame: &mut Frame, area: Rect, app: &App, title: &str, text: &str) {
    let c = app.current_theme.colors();
    let para = Paragraph::new(format!("  {text}"))
        .style(c.dim_style())
        .block(c.bordered_block(title));
    frame.render_widget(para, area);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(area);
    render_filter_line(frame, chunks[0], app);
    let area = chunks[1];
    let c = app.current_theme.colors();

    if !app.history.loaded && app.history.trades.is_empty() {
        let (title, text) = match &app.history.error {
            Some(e) => (
                " Trade History ",
                format!("Could not load trade history: {e}  (r to retry)"),
            ),
            None => (" Trade History ", "Loading trade history…".to_string()),
        };
        render_message(frame, area, app, title, &text);
        return;
    }

    let rows: Vec<&Trade> = app.history.visible();
    if rows.is_empty() {
        let text = if app.history.is_filtered() {
            "No trades match the filters.  (F clears them)"
        } else {
            "No filled orders yet."
        };
        render_message(frame, area, app, " Trade History ", text);
        return;
    }

    let header = Row::new(vec![
        header_cell("Date ET", &c),
        header_cell("Symbol", &c),
        header_cell("Side", &c),
        header_cell("Qty", &c),
        header_cell("Avg Fill", &c),
        header_cell("P&L", &c),
    ]);

    let body: Vec<Row> = rows
        .iter()
        .map(|t| {
            let side_style = if t.side == "buy" {
                c.positive_style()
            } else {
                c.negative_style()
            };
            let (pnl_text, pnl_style) = match t.pnl {
                Some(p) if round_cents(p).abs() >= Decimal::new(1, 2) => (
                    format_pnl(p),
                    if p < Decimal::ZERO {
                        c.negative_style()
                    } else {
                        c.positive_style()
                    },
                ),
                Some(p) => (format_pnl(p), Style::default()),
                None => ("—".to_string(), c.dim_style()),
            };
            Row::new(vec![
                Cell::from(t.date.to_string()),
                Cell::from(t.symbol.clone()).style(c.bold_style()),
                Cell::from(t.side.to_uppercase()).style(side_style),
                Cell::from(format_qty(t.qty)),
                Cell::from(format_price(t.avg_fill)),
                Cell::from(pnl_text).style(pnl_style),
            ])
        })
        .collect();

    let total = trades::total_pnl(rows.iter().copied());
    let title = format!(
        " Trade History ({}{})  Realised P&L {} ",
        rows.len(),
        if app.history.is_filtered() {
            format!(" of {}", app.history.trades.len())
        } else {
            String::new()
        },
        format_pnl(total),
    );

    let table = Table::new(
        body,
        [
            Constraint::Length(12),
            Constraint::Length(10),
            Constraint::Length(6),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(14),
        ],
    )
    .header(header)
    .block(c.bordered_block(&title))
    .row_highlight_style(c.selected_style())
    .highlight_symbol("▶ ");

    frame.render_stateful_widget(table, area, &mut app.history.table);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_helpers::make_test_app;
    use crate::trades::DateRange;
    use crate::types::Order;
    use crate::types::OrderId;
    use crate::ui::test_helpers::render_to_string;
    use rust_decimal_macros::dec;

    fn order(id: &str, symbol: &str, side: &str, qty: &str, price: &str, at: &str) -> Order {
        Order {
            client_order_id: None,
            id: OrderId::from_name(id),
            symbol: symbol.into(),
            side: side.into(),
            qty: Some(qty.parse().unwrap()),
            notional: None,
            order_type: "market".into(),
            limit_price: None,
            stop_price: None,
            status: "filled".into(),
            submitted_at: Some(at.into()),
            filled_at: Some(at.into()),
            filled_qty: qty.parse().unwrap(),
            filled_avg_price: Some(price.parse().unwrap()),
            time_in_force: "day".into(),
        }
    }

    fn app_with_history() -> App {
        let mut app = make_test_app();
        app.history.set_orders(
            &[
                order("1", "AAPL", "buy", "10", "100", "2026-03-02T12:00:00Z"),
                order("2", "AAPL", "sell", "10", "110", "2026-03-10T12:00:00Z"),
                order("3", "TSLA", "buy", "2.5", "300", "2026-03-20T12:00:00Z"),
            ],
            false,
        );
        app
    }

    fn draw(app: &mut App) -> String {
        render_to_string(110, 14, |f| render(f, f.area(), app))
    }

    // ── formatting helpers ───────────────────────────────────────────────────

    #[test]
    fn qty_drops_trailing_zeros_but_keeps_fractions() {
        assert_eq!(format_qty(dec!(10)), "10");
        assert_eq!(format_qty(dec!(10.000)), "10");
        assert_eq!(format_qty(dec!(2.5)), "2.5");
        assert_eq!(format_qty(dec!(0.1234)), "0.1234");
        assert_eq!(format_qty(dec!(0.12345678)), "0.1235");
    }

    #[test]
    fn pnl_is_signed_with_a_dollar_sign() {
        assert_eq!(format_pnl(dec!(12.5)), "+$12.50");
        assert_eq!(format_pnl(dec!(-3)), "-$3.00");
        assert_eq!(format_pnl(dec!(0)), "+$0.00");
    }

    #[test]
    fn pnl_that_rounds_to_zero_has_no_minus_sign() {
        assert_eq!(format_pnl(dec!(-0.004)), "+$0.00");
    }

    // ── states ───────────────────────────────────────────────────────────────

    #[test]
    fn before_the_first_load_the_panel_says_it_is_loading() {
        let mut app = make_test_app();
        assert!(draw(&mut app).contains("Loading trade history"));
    }

    #[test]
    fn a_failed_load_shows_the_reason_and_how_to_retry() {
        let mut app = make_test_app();
        app.history
            .set_error("GET /orders (closed) was rejected".into());
        let out = draw(&mut app);
        assert!(out.contains("Could not load trade history"), "{out}");
        assert!(out.contains("rejected"), "{out}");
        assert!(out.contains("r to retry"), "{out}");
    }

    #[test]
    fn with_no_fills_the_panel_says_so() {
        let mut app = make_test_app();
        app.history.set_orders(&[], false);
        assert!(draw(&mut app).contains("No filled orders yet"));
    }

    #[test]
    fn filters_that_hide_everything_say_so_and_point_at_the_fix() {
        let mut app = app_with_history();
        app.history.symbol_filter = "NOPE".into();
        let out = draw(&mut app);
        assert!(out.contains("No trades match the filters"), "{out}");
        assert!(out.contains("F clears"), "{out}");
    }

    #[test]
    fn a_reload_keeps_showing_the_old_trades() {
        let mut app = app_with_history();
        app.history.invalidate();
        app.history.loading = true;
        let out = draw(&mut app);
        assert!(out.contains("AAPL"), "{out}");
        assert!(!out.contains("Loading trade history"), "{out}");
    }

    // ── table ────────────────────────────────────────────────────────────────

    #[test]
    fn the_table_shows_every_column_newest_trade_first() {
        let mut app = app_with_history();
        let out = draw(&mut app);
        for col in ["Date", "Symbol", "Side", "Qty", "Avg Fill", "P&L"] {
            assert!(out.contains(col), "missing {col} in:\n{out}");
        }
        let tsla = out.find("TSLA").expect("TSLA row");
        let sell = out.find("SELL").expect("SELL row");
        assert!(tsla < sell, "newest first:\n{out}");
        assert!(out.contains("2026-03-10"), "{out}");
        assert!(out.contains("$110.00"), "{out}");
        assert!(out.contains("2.5"), "fractional qty:\n{out}");
    }

    #[test]
    fn realised_pnl_is_shown_on_closing_trades_and_a_dash_on_openers() {
        let mut app = app_with_history();
        let out = draw(&mut app);
        assert!(out.contains("+$100.00"), "{out}");
        assert!(out.contains('—'), "{out}");
    }

    #[test]
    fn the_title_totals_the_realised_pnl() {
        let mut app = app_with_history();
        let out = draw(&mut app);
        assert!(out.contains("Trade History (3)"), "{out}");
        assert!(out.contains("Realised P&L +$100.00"), "{out}");
    }

    #[test]
    fn a_losing_total_is_negative_in_the_title() {
        let mut app = make_test_app();
        app.history.set_orders(
            &[
                order("1", "AAPL", "buy", "1", "100", "2026-03-02T12:00:00Z"),
                order("2", "AAPL", "sell", "1", "90", "2026-03-03T12:00:00Z"),
            ],
            false,
        );
        let out = draw(&mut app);
        assert!(out.contains("Realised P&L -$10.00"), "{out}");
        assert!(out.contains("-$10.00"), "{out}");
    }

    #[test]
    fn a_filtered_title_says_how_many_of_the_total_are_shown() {
        let mut app = app_with_history();
        app.history.symbol_filter = "TSLA".into();
        let out = draw(&mut app);
        assert!(out.contains("Trade History (1 of 3)"), "{out}");
        assert!(!out.contains("AAPL"), "filtered rows stay hidden:\n{out}");
    }

    #[test]
    fn a_break_even_trade_shows_zero_not_a_sign_flip() {
        let mut app = make_test_app();
        app.history.set_orders(
            &[
                order("1", "AAPL", "buy", "1", "100", "2026-03-02T12:00:00Z"),
                order("2", "AAPL", "sell", "1", "100", "2026-03-03T12:00:00Z"),
            ],
            false,
        );
        assert!(draw(&mut app).contains("+$0.00"));
    }

    // ── filter line ──────────────────────────────────────────────────────────

    #[test]
    fn the_filter_line_shows_what_is_applied() {
        let mut app = app_with_history();
        let out = draw(&mut app);
        assert!(out.contains("Symbol: all"), "{out}");
        assert!(out.contains("Dates: all"), "{out}");

        app.history.symbol_filter = "AAPL".into();
        app.history.date_filter = DateRange::parse("2026-03-01..2026-03-31").unwrap();
        let out = draw(&mut app);
        assert!(out.contains("Symbol: AAPL"), "{out}");
        assert!(out.contains("Dates: 2026-03-01..2026-03-31"), "{out}");
    }

    #[test]
    fn an_open_symbol_prompt_shows_the_text_typed_so_far() {
        let mut app = app_with_history();
        app.history.prompt = Some(HistoryPrompt {
            filter: HistoryFilter::Symbol,
            input: "AAP".into(),
            error: None,
        });
        let out = draw(&mut app);
        assert!(out.contains("Symbol: AAP▏"), "{out}");
        assert!(out.contains("Enter applies"), "{out}");
    }

    #[test]
    fn an_open_date_prompt_explains_the_format_and_shows_a_rejection() {
        let mut app = app_with_history();
        app.history.prompt = Some(HistoryPrompt {
            filter: HistoryFilter::Date,
            input: "2026-13-01".into(),
            error: Some("'2026-13-01' is not a date (use YYYY-MM-DD)".into()),
        });
        let out = draw(&mut app);
        assert!(out.contains("Dates: 2026-13-01▏"), "{out}");
        assert!(out.contains("✗ '2026-13-01' is not a date"), "{out}");
        assert!(
            !out.contains("either end optional"),
            "error replaces the hint"
        );

        app.history.prompt.as_mut().unwrap().error = None;
        let out = draw(&mut app);
        assert!(out.contains("YYYY-MM-DD..YYYY-MM-DD"), "{out}");
    }

    #[test]
    fn a_truncated_history_warns_that_older_orders_are_missing() {
        let mut app = app_with_history();
        app.history.truncated = true;
        assert!(draw(&mut app).contains("oldest orders not loaded"));
        app.history.truncated = false;
        assert!(!draw(&mut app).contains("oldest orders not loaded"));
    }

    #[test]
    fn rendering_into_a_tiny_area_does_not_panic() {
        let mut app = app_with_history();
        render_to_string(20, 3, |f| render(f, f.area(), &mut app));
        render_to_string(5, 1, |f| render(f, f.area(), &mut app));
    }
}
