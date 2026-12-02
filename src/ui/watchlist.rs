use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Paragraph, Row, Table},
    Frame,
};

use crate::app::App;
use crate::ui::formatting::header_cell;

/// Format a trading volume number into a compact human-readable string.
///
/// - ≥ 1 000 000  → `"28.7M"`
/// - ≥ 1 000      → `"1.2K"`
/// - otherwise    → the raw integer as a string
pub fn format_volume(v: f64) -> String {
    if v >= 1_000_000.0 {
        format!("{:.1}M", v / 1_000_000.0)
    } else if v >= 1_000.0 {
        format!("{:.1}K", v / 1_000.0)
    } else {
        format!("{}", v as u64)
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let c = app.current_theme.colors();

    if app.watchlist_unavailable {
        let text = vec![
            Line::from(""),
            Line::from(Span::styled(
                "  Watchlists are not available in paper trading mode.",
                c.dim_style(),
            )),
            Line::from(Span::styled(
                "  The Alpaca paper API does not support the /v2/watchlists endpoint.",
                c.dim_style(),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "  To use watchlists, run without the --paper flag.",
                c.dim_style(),
            )),
        ];
        let para =
            Paragraph::new(text).block(Block::default().title(" Watchlist ").borders(Borders::ALL));
        frame.render_widget(para, area);
        return;
    }

    let wl = match app.watchlist.clone() {
        Some(w) => w,
        None => {
            let title = match app.active_watchlist_name() {
                Some(name) => format!(" Watchlist: {name} "),
                None => " Watchlist ".to_string(),
            };
            let para = Paragraph::new("  Loading watchlist…")
                .style(c.dim_style())
                .block(Block::default().title(title).borders(Borders::ALL));
            frame.render_widget(para, area);
            return;
        }
    };

    let (table_area, search_area) = if app.searching {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(3)])
            .split(area);
        (chunks[0], Some(chunks[1]))
    } else {
        (area, None)
    };

    let query = app.search_query.to_lowercase();
    let filtered: Vec<_> = wl
        .assets
        .iter()
        .filter(|a| {
            if app.searching && !query.is_empty() {
                a.symbol.to_lowercase().contains(&query) || a.name.to_lowercase().contains(&query)
            } else {
                true
            }
        })
        .collect();

    let header = Row::new(vec![
        header_cell("Symbol", &c),
        header_cell("Name", &c),
        header_cell("Price", &c),
        header_cell("Change%", &c),
        header_cell("Volume", &c),
    ]);

    let rows: Vec<Row> = filtered
        .iter()
        .map(|asset| {
            let quote = app.quotes.get(&asset.symbol);
            let snapshot = app.snapshots.get(&asset.symbol);

            let clean = |p: Option<f64>| p.filter(|&v| v > 0.0);
            let current_price = quote
                .and_then(|q| clean(q.ap).or_else(|| clean(q.bp)))
                .or_else(|| {
                    snapshot.and_then(|s| {
                        s.latest_quote
                            .as_ref()
                            .and_then(|lq| clean(lq.ap).or_else(|| clean(lq.bp)))
                            .or_else(|| s.latest_trade.as_ref().and_then(|lt| clean(Some(lt.p))))
                    })
                });

            let price_text = current_price
                .map(|p| format!("${:.2}", p))
                .unwrap_or_else(|| "—".into());

            // Change% = (current - prev_close) / prev_close * 100
            let (change_text, change_style) = {
                let prev_close = snapshot
                    .and_then(|s| s.prev_daily_bar.as_ref())
                    .map(|b| b.c);
                match (current_price, prev_close) {
                    (Some(cur), Some(prev)) if prev != 0.0 => {
                        let pct = (cur - prev) / prev * 100.0;
                        let text = format!("{:+.2}%", pct);
                        let style = if pct >= 0.0 {
                            c.positive_style()
                        } else {
                            c.negative_style()
                        };
                        (text, style)
                    }
                    _ => ("—".into(), Style::default()),
                }
            };

            // Price cell style: green if up vs prev close, red if down
            let price_style = {
                let prev_close = snapshot
                    .and_then(|s| s.prev_daily_bar.as_ref())
                    .map(|b| b.c);
                match (current_price, prev_close) {
                    (Some(cur), Some(prev)) if prev != 0.0 => {
                        if cur >= prev {
                            c.positive_style()
                        } else {
                            c.negative_style()
                        }
                    }
                    _ => Style::default(),
                }
            };

            // Volume from today's daily bar
            let volume_text = snapshot
                .and_then(|s| s.daily_bar.as_ref())
                .map(|b| format_volume(b.v))
                .unwrap_or_else(|| "—".into());

            // Show 🔔 next to the symbol when a price alert is configured.
            let has_alert = app.price_alerts.contains_key(&asset.symbol);
            let symbol_text = if has_alert {
                format!("{} 🔔", asset.symbol)
            } else {
                asset.symbol.clone()
            };

            Row::new(vec![
                Cell::from(symbol_text).style(c.bold_style()),
                Cell::from(asset.name.clone()),
                Cell::from(price_text).style(price_style),
                Cell::from(change_text).style(change_style),
                Cell::from(volume_text),
            ])
        })
        .collect();

    // With more than one list, show which one this is (`[` / `]` switch).
    let position = match (app.watchlists.len(), app.active_watchlist_index()) {
        (n, Some(i)) if n > 1 => format!(" [{}/{}]", i + 1, n),
        _ => String::new(),
    };
    let title = format!(" Watchlist: {}{} ({}) ", wl.name, position, filtered.len());
    let block = c.bordered_block(&title);

    let table = Table::new(
        rows,
        [
            Constraint::Length(8),
            Constraint::Min(24),
            Constraint::Length(10),
            Constraint::Length(10),
            Constraint::Length(10),
        ],
    )
    .header(header)
    .block(block)
    .row_highlight_style(c.selected_style())
    .highlight_symbol("▶ ");

    frame.render_stateful_widget(table, table_area, &mut app.watchlist_state);

    if let Some(sa) = search_area {
        let search_line = Line::from(vec![
            Span::styled(" Search: ", c.dim_style()),
            Span::styled(app.search_query.clone(), c.bold_style()),
            Span::styled("▋", c.accent_style()),
        ]);
        let search_box = Paragraph::new(search_line).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(c.accent_style()),
        );
        frame.render_widget(search_box, sa);
    }
}

#[cfg(test)]
mod tests {
    use super::format_volume;
    use crate::app::test_helpers::{make_test_app, make_watchlist};
    use crate::types::WatchlistId;
    use crate::types::{Snapshot, SnapshotBar, SnapshotQuote, SnapshotTrade};

    // ── format_volume ─────────────────────────────────────────────────────────

    #[test]
    fn format_volume_millions() {
        assert_eq!(format_volume(28_700_000.0), "28.7M");
        assert_eq!(format_volume(1_000_000.0), "1.0M");
    }

    #[test]
    fn format_volume_thousands() {
        assert_eq!(format_volume(1_234.0), "1.2K");
        assert_eq!(format_volume(1_000.0), "1.0K");
    }

    #[test]
    fn format_volume_small() {
        assert_eq!(format_volume(999.0), "999");
        assert_eq!(format_volume(0.0), "0");
    }

    // ── price fallback render tests ───────────────────────────────────────────

    fn render_watchlist_to_string(app: &mut crate::app::App) -> String {
        crate::ui::test_helpers::render_to_string(80, 20, |frame| {
            super::render(frame, frame.area(), app);
        })
    }

    #[test]
    fn watchlist_shows_dash_when_no_quote_no_snapshot() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        // No quotes, no snapshots — price and change% must show "—"
        let output = render_watchlist_to_string(&mut app);
        assert!(output.contains('—'), "expected em-dash when no price data");
    }

    #[test]
    fn watchlist_unavailable_renders_paper_mode_message() {
        let mut app = make_test_app();
        app.watchlist_unavailable = true;
        let output = render_watchlist_to_string(&mut app);
        assert!(
            output.contains("not available in paper trading mode"),
            "expected paper mode message, got: {output}"
        );
        assert!(
            output.contains("--paper"),
            "expected hint about --paper flag, got: {output}"
        );
    }

    #[test]
    fn watchlist_unavailable_does_not_show_loading_message() {
        let mut app = make_test_app();
        app.watchlist_unavailable = true;
        let output = render_watchlist_to_string(&mut app);
        assert!(
            !output.contains("Loading watchlist"),
            "should not show loading message when unavailable"
        );
    }

    #[test]
    fn watchlist_shows_price_from_snapshot_latest_trade() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        // Only snapshot latestTrade, no real-time quote
        app.snapshots.insert(
            "AAPL".to_string(),
            Snapshot {
                latest_trade: Some(SnapshotTrade { p: 150.75 }),
                latest_quote: None,
                daily_bar: Some(SnapshotBar {
                    c: 150.75,
                    v: 1_000_000.0,
                    ..Default::default()
                }),
                prev_daily_bar: Some(SnapshotBar {
                    c: 148.0,
                    v: 900_000.0,
                    ..Default::default()
                }),
            },
        );
        let output = render_watchlist_to_string(&mut app);
        assert!(
            output.contains("$150.75"),
            "expected price from latestTrade"
        );
    }

    #[test]
    fn watchlist_shows_price_from_snapshot_latest_quote_ask() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["TSLA"]));
        // Only snapshot latestQuote (ask), no real-time quote
        app.snapshots.insert(
            "TSLA".to_string(),
            Snapshot {
                latest_trade: Some(SnapshotTrade { p: 200.0 }),
                latest_quote: Some(SnapshotQuote {
                    ap: Some(200.50),
                    bp: Some(200.25),
                }),
                daily_bar: None,
                prev_daily_bar: Some(SnapshotBar {
                    c: 195.0,
                    v: 500_000.0,
                    ..Default::default()
                }),
            },
        );
        let output = render_watchlist_to_string(&mut app);
        // Ask price from latestQuote.ap preferred over latestTrade.p
        assert!(
            output.contains("$200.50"),
            "expected ask price from latestQuote"
        );
    }

    #[test]
    fn watchlist_shows_change_pct_from_snapshot() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["NVDA"]));
        app.snapshots.insert(
            "NVDA".to_string(),
            Snapshot {
                latest_trade: Some(SnapshotTrade { p: 110.0 }),
                latest_quote: None,
                daily_bar: None,
                prev_daily_bar: Some(SnapshotBar {
                    c: 100.0,
                    v: 0.0,
                    ..Default::default()
                }),
            },
        );
        let output = render_watchlist_to_string(&mut app);
        // (110 - 100) / 100 * 100 = +10.00%
        assert!(output.contains("+10.00%"), "expected +10.00% change");
    }

    #[test]
    fn watchlist_renders_bell_icon_when_price_alert_configured() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        app.price_alerts.insert(
            "AAPL".to_string(),
            crate::types::PriceAlert {
                above: Some(150.0),
                ..Default::default()
            },
        );
        let output = render_watchlist_to_string(&mut app);
        assert!(
            output.contains("AAPL 🔔"),
            "expected AAPL 🔔 to be rendered in the watchlist, got: {output}"
        );
    }

    #[test]
    fn watchlist_loading_shows_loading_message_when_watchlist_is_none() {
        let mut app = make_test_app();
        app.watchlist = None;
        app.watchlist_unavailable = false;
        let output = render_watchlist_to_string(&mut app);
        assert!(
            output.contains("Loading watchlist"),
            "expected loading message when watchlist is None, got: {output}"
        );
    }

    #[test]
    fn watchlist_with_search_active_renders_search_box() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL", "TSLA"]));
        app.searching = true;
        app.search_query = "AAPL".to_string();
        let output = render_watchlist_to_string(&mut app);
        assert!(
            output.contains("Search:"),
            "expected search box to be rendered when searching=true, got: {output}"
        );
    }

    #[test]
    fn watchlist_shows_negative_pct_change() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["MSFT"]));
        app.snapshots.insert(
            "MSFT".to_string(),
            Snapshot {
                latest_trade: Some(SnapshotTrade { p: 90.0 }),
                latest_quote: None,
                daily_bar: None,
                prev_daily_bar: Some(SnapshotBar {
                    c: 100.0,
                    v: 0.0,
                    ..Default::default()
                }),
            },
        );
        let output = render_watchlist_to_string(&mut app);
        assert!(
            output.contains("-10.00%"),
            "expected negative pct change, got: {output}"
        );
    }

    #[test]
    fn test_e2e_set_price_alert_renders_bell() {
        use crate::update::update;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let key =
            |code: KeyCode| crate::events::Event::Input(KeyEvent::new(code, KeyModifiers::NONE));
        let shift_key =
            |code: KeyCode| crate::events::Event::Input(KeyEvent::new(code, KeyModifiers::SHIFT));

        // 1. App starts with watchlist AAPL
        let mut app = make_test_app();
        app.active_tab = crate::app::Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        app.watchlist_state.select(Some(0));

        // 2. Render watchlist - verify NO bell icon initially
        let output = render_watchlist_to_string(&mut app);
        assert!(!output.contains("AAPL 🔔"));

        // 3. Press Shift-A (uppercase A) to open SetAlert modal
        update(&mut app, shift_key(KeyCode::Char('A')));
        assert!(matches!(
            app.modal,
            Some(crate::app::Modal::SetAlert { .. })
        ));

        // 4. Input "185.00" into the active "above" field
        update(&mut app, key(KeyCode::Char('1')));
        update(&mut app, key(KeyCode::Char('8')));
        update(&mut app, key(KeyCode::Char('5')));
        update(&mut app, key(KeyCode::Char('.')));
        update(&mut app, key(KeyCode::Char('0')));
        update(&mut app, key(KeyCode::Char('0')));

        // 5. Press Enter to save the alert
        update(&mut app, key(KeyCode::Enter));

        // 6. Verify modal is closed and alert is stored in app.price_alerts
        assert!(app.modal.is_none());
        let alert = app.price_alerts.get("AAPL").expect("alert should be set");
        assert_eq!(alert.above, Some(185.0));

        // 7. Render watchlist - verify AAPL 🔔 is now rendered
        let output2 = render_watchlist_to_string(&mut app);
        assert!(
            output2.contains("AAPL 🔔"),
            "expected AAPL 🔔 in output, got:\n{}",
            output2
        );
    }

    // ── multiple watchlists ──────────────────────────────────────────────────

    fn app_with_lists(count: usize, active: usize) -> crate::app::App {
        let mut app = make_test_app();
        let lists = (0..count)
            .map(|i| crate::types::WatchlistSummary {
                id: WatchlistId::from_name(&format!("wl-{i}")),
                name: format!("List{i}"),
            })
            .collect();
        app.set_watchlists(lists);
        app.active_watchlist_id = Some(WatchlistId::from_name(&format!("wl-{active}")));
        let mut wl = make_watchlist(&["AAPL", "TSLA"]);
        wl.id = WatchlistId::from_name(&format!("wl-{active}"));
        wl.name = format!("List{active}");
        app.watchlist = Some(wl);
        app
    }

    #[test]
    fn title_shows_the_position_when_there_are_several_watchlists() {
        let mut app = app_with_lists(3, 1);
        let output = render_watchlist_to_string(&mut app);
        assert!(
            output.contains("Watchlist: List1 [2/3] (2)"),
            "got: {output}"
        );
    }

    #[test]
    fn title_is_unchanged_with_a_single_watchlist() {
        let mut app = app_with_lists(1, 0);
        let output = render_watchlist_to_string(&mut app);
        assert!(output.contains("Watchlist: List0 (2)"), "got: {output}");
        assert!(
            !output.contains('['),
            "no position marker for one list: {output}"
        );
    }

    #[test]
    fn loading_title_names_the_list_being_loaded() {
        let mut app = app_with_lists(2, 1);
        app.watchlist = None;
        let output = render_watchlist_to_string(&mut app);
        assert!(output.contains("Watchlist: List1"), "got: {output}");
        assert!(output.contains("Loading watchlist"), "got: {output}");
    }

    #[test]
    fn loading_title_is_plain_before_any_list_is_known() {
        let mut app = make_test_app();
        let output = render_watchlist_to_string(&mut app);
        assert!(output.contains("Loading watchlist"), "got: {output}");
        assert!(output.contains(" Watchlist "), "got: {output}");
    }
}
