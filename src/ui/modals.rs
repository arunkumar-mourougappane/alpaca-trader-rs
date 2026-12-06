use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Axis, Block, BorderType, Borders, Cell, Chart, Clear, Dataset, GraphType, Paragraph, Row,
        Table,
    },
    Frame,
};

use crate::app::{
    AlertField, App, ConfirmAction, FullOrderType, Modal, OrderEntryState, OrderField,
    PrefsSection, PrefsState, TrailType,
};
use crate::config::AlpacaEnv;
use crate::types::Decimal;
use crate::ui::{charts, popup_area};

pub fn render(frame: &mut Frame, area: Rect, modal: &Modal, app: &mut App) {
    // Register the popup bounding box so the mouse handler can dismiss the modal
    // when the user clicks outside it.
    app.hit_areas.modal_popup_area = Some(match modal {
        Modal::Help => popup_area(area, 50, 90),
        Modal::About => popup_area(area, 50, 60),
        Modal::OrderEntry(_) => popup_area(area, 50, 80),
        Modal::SymbolDetail(_) => popup_area(area, 60, 92),
        Modal::Confirm { .. } => popup_area(area, 40, 25),
        Modal::ConfirmRemoveWatchlist { .. } => popup_area(area, 42, 22),
        Modal::AddSymbol { .. } => popup_area(area, 35, 20),
        Modal::BulkImport { .. } => popup_area(area, 50, 50),
        Modal::GlobalSearch { .. } => popup_area(area, 35, 20),
        Modal::PositionDetail { .. } => popup_area(area, 60, 92),
        Modal::SetAlert { .. } => popup_area(area, 42, 30),
        Modal::Preferences(_) => popup_area(area, 75, 80),
        Modal::ConfirmAccountToggle { .. } => popup_area(area, 46, 28),
        Modal::EquityChart => popup_area(area, 92, 90),
    });

    match modal {
        Modal::Help => render_help(frame, area, app),
        Modal::About => render_about(frame, area, app),
        Modal::OrderEntry(state) => render_order_entry(frame, area, state, app),
        Modal::SymbolDetail(symbol) => render_symbol_detail(frame, area, symbol, app),
        Modal::Confirm {
            message,
            action,
            confirmed,
        } => render_confirm(frame, area, message, action, *confirmed, app),
        Modal::ConfirmRemoveWatchlist { symbol, .. } => {
            render_confirm_remove_watchlist(frame, area, symbol, app)
        }
        Modal::AddSymbol { input, .. } => render_add_symbol(frame, area, input, app),
        Modal::BulkImport { input, .. } => render_bulk_import(frame, area, input, app),
        Modal::GlobalSearch { query } => render_global_search(frame, area, query, app),
        Modal::PositionDetail { symbol } => render_position_detail(frame, area, symbol, app),
        Modal::SetAlert {
            symbol,
            above_input,
            below_input,
            focused,
        } => render_set_alert(frame, area, symbol, above_input, below_input, focused, app),
        Modal::Preferences(state) => render_preferences(frame, area, state, app),
        Modal::ConfirmAccountToggle { target } => {
            render_confirm_account_toggle(frame, area, target, app)
        }
        Modal::EquityChart => crate::ui::equity_chart::render(frame, area, app),
    }
}

fn render_help(frame: &mut Frame, area: Rect, app: &App) {
    let popup = popup_area(area, 50, 90);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let block = Block::default()
        .title(" Keyboard Shortcuts ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let rows = vec![
        ("NAVIGATION", ""),
        ("1-5 or Tab", "Switch panels"),
        ("j / k  or ↑/↓", "Move cursor"),
        ("g / G", "Top / Bottom"),
        (
            "Enter",
            "Open detail (position: detail view / other: symbol chart)",
        ),
        ("Esc", "Close / Cancel"),
        ("", ""),
        ("ACTIONS", ""),
        ("o", "New order (Watchlist/Orders) / Sell position"),
        ("c", "Copy symbol (Watchlist/Positions) / Cancel order"),
        ("a", "Add symbol to watchlist"),
        ("A", "Set price alert (Watchlist)"),
        ("I / E", "Import / export symbols (Watchlist)"),
        ("[ / ]", "Previous / next watchlist (Watchlist)"),
        ("d", "Remove symbol (Watchlist) / date range (History)"),
        ("r", "Force refresh"),
        ("e", "Full-size equity chart (Account)"),
        ("/", "Search watchlist / filter history by symbol"),
        ("s", "Cycle sort column (Positions / Orders)"),
        ("S", "Toggle sort direction ▲/▼ (Positions / Orders)"),
        ("X", "Export positions / trade history to CSV"),
        ("f", "Filter orders by symbol prefix"),
        ("F", "Clear orders / trade history filters"),
        ("", ""),
        ("GLOBAL", ""),
        ("T", "Cycle theme (Default → Dark → High-contrast)"),
        ("W", "Switch paper ↔ live account"),
        ("P", "Open Preferences editor"),
        ("q / Ctrl-C", "Quit"),
        ("?", "This help screen"),
        ("A", "About this app (non-Watchlist tabs)"),
        ("Ctrl-F / /", "Global symbol search"),
    ];

    let header = Row::new(vec![
        Cell::from("Key").style(c.header_style()),
        Cell::from("Action").style(c.header_style()),
    ]);

    let table_rows: Vec<Row> = rows
        .iter()
        .map(|(k, v)| {
            if v.is_empty() {
                Row::new(vec![
                    Cell::from(*k)
                        .style(Style::default().fg(c.accent).add_modifier(Modifier::BOLD)),
                    Cell::from(""),
                ])
            } else {
                Row::new(vec![Cell::from(*k).style(c.dim_style()), Cell::from(*v)])
            }
        })
        .collect();

    let table =
        Table::new(table_rows, [Constraint::Length(18), Constraint::Min(20)]).header(header);

    frame.render_widget(table, inner);

    // Footer hint
    let footer_area = Rect {
        x: inner.x,
        y: inner.y + inner.height.saturating_sub(1),
        width: inner.width,
        height: 1,
    };
    let footer = Paragraph::new("  Press any key to close")
        .alignment(Alignment::Center)
        .style(c.dim_style());
    frame.render_widget(footer, footer_area);
}

fn render_about(frame: &mut Frame, area: Rect, app: &App) {
    let popup = popup_area(area, 50, 60);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let block = Block::default()
        .title(" About alpaca-trader-rs ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let lines = vec![
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "  alpaca-trader-rs",
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  v{}", env!("CARGO_PKG_VERSION")),
                c.accent_style(),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "  Alpaca Markets TUI trading terminal",
            c.dim_style(),
        )),
        Line::from(Span::styled(
            "  and async REST client library.",
            c.dim_style(),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "  ── Author ─────────────────────────────",
            c.accent_style(),
        )),
        Line::from("  Arunkumar Mourougappane"),
        Line::from(Span::styled("  amouroug.dev@gmail.com", c.dim_style())),
        Line::from(Span::styled(
            "  github.com/arunkumar-mourougappane",
            c.dim_style(),
        )),
        Line::from(Span::styled("  anengineersrant.com", c.dim_style())),
        Line::from(""),
        Line::from(Span::styled(
            "  ── Project ────────────────────────────",
            c.accent_style(),
        )),
        Line::from(Span::styled(
            "  github.com/arunkumar-mourougappane/",
            c.dim_style(),
        )),
        Line::from(Span::styled("    alpaca-trader-rs", c.dim_style())),
        Line::from(Span::styled("  docs.rs/alpaca-trader-rs", c.dim_style())),
        Line::from(""),
        Line::from(Span::styled(
            "  ── License ────────────────────────────",
            c.accent_style(),
        )),
        Line::from(Span::styled(
            format!("  {}", env!("CARGO_PKG_LICENSE")),
            c.dim_style(),
        )),
        Line::from(""),
    ];

    let content_area = Rect {
        x: inner.x,
        y: inner.y,
        width: inner.width,
        height: inner.height.saturating_sub(1),
    };
    let paragraph = Paragraph::new(lines);
    frame.render_widget(paragraph, content_area);

    let footer_area = Rect {
        x: inner.x,
        y: inner.y + inner.height.saturating_sub(1),
        width: inner.width,
        height: 1,
    };
    let footer = Paragraph::new("  Press any key to close")
        .alignment(Alignment::Center)
        .style(c.dim_style());
    frame.render_widget(footer, footer_area);
}

fn render_order_entry(frame: &mut Frame, area: Rect, state: &OrderEntryState, app: &mut App) {
    let popup = popup_area(area, 50, 80);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let block = Block::default()
        .title(" New Order ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let show_price = matches!(
        state.order_type,
        FullOrderType::Limit | FullOrderType::StopLimit
    );
    let show_stop_price = matches!(
        state.order_type,
        FullOrderType::Stop | FullOrderType::StopLimit
    );
    let show_trail = matches!(state.order_type, FullOrderType::TrailingStop);
    let show_ext_hours = matches!(state.order_type, FullOrderType::Limit);
    let show_bracket = matches!(
        state.order_type,
        FullOrderType::Market | FullOrderType::Limit
    );
    let show_bracket_legs = show_bracket && state.bracket;

    let v = |show: bool| Constraint::Length(if show { 1 } else { 0 });

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // [0]  Symbol
            Constraint::Length(1), // [1]  blank
            Constraint::Length(1), // [2]  Side
            Constraint::Length(1), // [3]  Type
            Constraint::Length(1), // [4]  Qty
            v(show_price),         // [5]  Price (Limit, StopLimit)
            v(show_stop_price),    // [6]  Stop Price (Stop, StopLimit)
            v(show_trail),         // [7]  Trail Amount (TrailingStop)
            v(show_trail),         // [8]  Trail Mode $ / % (TrailingStop)
            v(show_ext_hours),     // [9]  Extended Hours (Limit)
            Constraint::Length(1), // [10] TimeInForce
            v(show_bracket),       // [11] Bracket checkbox
            v(show_bracket_legs),  // [12] Take Profit
            v(show_bracket_legs),  // [13] Stop Loss
            v(show_bracket_legs),  // [14] Stop Loss Limit (optional)
            Constraint::Length(1), // [15] blank
            Constraint::Length(1), // [16] Est Total
            Constraint::Length(1), // [17] Buying Power
            Constraint::Length(1), // [18] blank
            Constraint::Length(1), // [19] Market-closed warning
            Constraint::Length(1), // [20] Submit / Cancel
            Constraint::Length(1), // [21] hint
        ])
        .split(inner);

    let market_open = app.clock.as_ref().map(|c| c.is_open).unwrap_or(true);

    // Populate hit areas for mouse click handling.
    let mut modal_fields = vec![
        (OrderField::Symbol, chunks[0]),
        (OrderField::Side, chunks[2]),
        (OrderField::OrderType, chunks[3]),
        (OrderField::Qty, chunks[4]),
        (OrderField::TimeInForce, chunks[10]),
    ];
    if show_price {
        modal_fields.push((OrderField::Price, chunks[5]));
    }
    if show_stop_price {
        modal_fields.push((OrderField::StopPrice, chunks[6]));
    }
    if show_trail {
        modal_fields.push((OrderField::TrailAmount, chunks[7]));
        modal_fields.push((OrderField::TrailMode, chunks[8]));
    }
    if show_ext_hours {
        modal_fields.push((OrderField::ExtendedHours, chunks[9]));
    }
    if show_bracket {
        modal_fields.push((OrderField::Bracket, chunks[11]));
    }
    if show_bracket_legs {
        modal_fields.push((OrderField::TakeProfit, chunks[12]));
        modal_fields.push((OrderField::StopLoss, chunks[13]));
        modal_fields.push((OrderField::StopLossLimit, chunks[14]));
    }
    app.hit_areas.modal_fields = modal_fields;
    app.hit_areas.modal_submit = Some(chunks[20]);

    let focused = |field: &OrderField| *field == state.focused_field;

    let field_style = |field: &OrderField| {
        if focused(field) {
            Style::default().fg(c.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }
    };

    // Symbol
    frame.render_widget(
        field_line(
            "Symbol",
            &format!(
                "{}{}",
                state.symbol,
                if focused(&OrderField::Symbol) {
                    "▋"
                } else {
                    ""
                }
            ),
            field_style(&OrderField::Symbol),
            c.dim_style(),
        ),
        chunks[0],
    );

    // Side
    let side_line = Line::from(vec![
        Span::styled("  Side    ", c.dim_style()),
        radio(state.side == crate::app::OrderSide::Buy, "BUY", &c),
        Span::raw("  "),
        radio(state.side == crate::app::OrderSide::Sell, "SELL", &c),
        Span::raw("  "),
        radio(
            state.side == crate::app::OrderSide::SellShort,
            "SELL SHORT",
            &c,
        ),
    ]);
    frame.render_widget(Paragraph::new(side_line), chunks[2]);

    // Type — all 5 order types
    let type_line = Line::from(vec![
        Span::styled("  Type    ", c.dim_style()),
        radio(state.order_type == FullOrderType::Market, "MARKET", &c),
        Span::raw(" "),
        radio(state.order_type == FullOrderType::Limit, "LIMIT", &c),
        Span::raw(" "),
        radio(state.order_type == FullOrderType::Stop, "STOP", &c),
        Span::raw(" "),
        radio(state.order_type == FullOrderType::StopLimit, "STOP-LMT", &c),
        Span::raw(" "),
        radio(state.order_type == FullOrderType::TrailingStop, "TRAIL", &c),
    ]);
    frame.render_widget(Paragraph::new(type_line), chunks[3]);

    // Qty
    frame.render_widget(
        field_line(
            "Qty   ",
            &format!(
                "{}{}",
                state.qty_input,
                if focused(&OrderField::Qty) { "▋" } else { "" }
            ),
            field_style(&OrderField::Qty),
            c.dim_style(),
        ),
        chunks[4],
    );

    // Limit price (Limit, StopLimit)
    if show_price {
        frame.render_widget(
            field_line(
                "Price ",
                &format!(
                    "{}{}",
                    state.price_input,
                    if focused(&OrderField::Price) {
                        "▋"
                    } else {
                        ""
                    }
                ),
                field_style(&OrderField::Price),
                c.dim_style(),
            ),
            chunks[5],
        );
    }

    // Stop price (Stop, StopLimit)
    if show_stop_price {
        frame.render_widget(
            field_line(
                "Stop  ",
                &format!(
                    "{}{}",
                    state.stop_price_input,
                    if focused(&OrderField::StopPrice) {
                        "▋"
                    } else {
                        ""
                    }
                ),
                field_style(&OrderField::StopPrice),
                c.dim_style(),
            ),
            chunks[6],
        );
    }

    // Trail Amount (TrailingStop)
    if show_trail {
        let unit = if state.trail_type == TrailType::Percent {
            "%"
        } else {
            "$"
        };
        frame.render_widget(
            field_line(
                &format!("Trail{unit} "),
                &format!(
                    "{}{}",
                    state.trail_input,
                    if focused(&OrderField::TrailAmount) {
                        "▋"
                    } else {
                        ""
                    }
                ),
                field_style(&OrderField::TrailAmount),
                c.dim_style(),
            ),
            chunks[7],
        );

        // Trail Mode toggle
        let trail_mode_line = Line::from(vec![
            Span::styled("  Trail   ", c.dim_style()),
            radio(state.trail_type == TrailType::Price, "$", &c),
            Span::raw("  "),
            radio(state.trail_type == TrailType::Percent, "%", &c),
        ]);
        frame.render_widget(Paragraph::new(trail_mode_line), chunks[8]);
    }

    // Extended Hours checkbox (Limit only)
    if show_ext_hours {
        let check = if state.extended_hours { "[x]" } else { "[ ]" };
        let ext_style = if focused(&OrderField::ExtendedHours) {
            Style::default().fg(c.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("  Ext Hrs ", c.dim_style()),
                Span::styled(check, ext_style),
                Span::styled(" Extended hours", c.dim_style()),
            ])),
            chunks[9],
        );
    }

    // TimeInForce
    let tif_line = Line::from(vec![
        Span::styled("  TIF     ", c.dim_style()),
        radio(!state.gtc_order, "DAY", &c),
        Span::raw("  "),
        radio(state.gtc_order, "GTC", &c),
    ]);
    frame.render_widget(Paragraph::new(tif_line), chunks[10]);

    // Bracket checkbox (Market and Limit only)
    if show_bracket {
        let check = if state.bracket { "[x]" } else { "[ ]" };
        let bracket_style = if focused(&OrderField::Bracket) {
            Style::default().fg(c.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("  Bracket ", c.dim_style()),
                Span::styled(check, bracket_style),
                Span::styled(" Bracket order (TP + SL legs)", c.dim_style()),
            ])),
            chunks[11],
        );
    }

    // Bracket legs (only when bracket is enabled)
    if show_bracket_legs {
        frame.render_widget(
            field_line(
                "TP $  ",
                &format!(
                    "{}{}",
                    state.take_profit_price,
                    if focused(&OrderField::TakeProfit) {
                        "▋"
                    } else {
                        ""
                    }
                ),
                field_style(&OrderField::TakeProfit),
                c.dim_style(),
            ),
            chunks[12],
        );

        frame.render_widget(
            field_line(
                "SL $  ",
                &format!(
                    "{}{}",
                    state.stop_loss_price,
                    if focused(&OrderField::StopLoss) {
                        "▋"
                    } else {
                        ""
                    }
                ),
                field_style(&OrderField::StopLoss),
                c.dim_style(),
            ),
            chunks[13],
        );

        frame.render_widget(
            field_line(
                "SL Lmt",
                &format!(
                    "{}{}",
                    state.stop_loss_limit_price,
                    if focused(&OrderField::StopLossLimit) {
                        "▋"
                    } else {
                        ""
                    }
                ),
                field_style(&OrderField::StopLossLimit),
                c.dim_style(),
            ),
            chunks[14],
        );
    }

    // Est Total (uses limit price when available)
    let est_total = estimate_total(state);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  Est. Total  ", c.dim_style()),
            Span::styled(est_total, c.bold_style()),
        ])),
        chunks[16],
    );

    // Buying power
    let bp = app
        .account
        .as_ref()
        .map(|a| format!("${}", crate::types::format_cents(a.buying_power)))
        .unwrap_or_else(|| "—".into());
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  Buying Power  ", c.dim_style()),
            Span::styled(bp, c.bold_style()),
        ])),
        chunks[17],
    );

    // Market-closed warning
    let extended_hours_ok = app
        .clock
        .as_ref()
        .map(|cl| {
            use crate::types::MarketState;
            matches!(
                cl.market_state(),
                MarketState::PreMarket | MarketState::AfterHours
            )
        })
        .unwrap_or(false);
    let ext_hours_active = state.extended_hours && show_ext_hours && extended_hours_ok;
    let market_closed_day = !market_open && !state.gtc_order && !ext_hours_active;
    if market_closed_day {
        frame.render_widget(
            Paragraph::new(Line::from(vec![Span::styled(
                "  ⚠ Market closed — switch to GTC or wait",
                Style::default().fg(c.neutral).add_modifier(Modifier::BOLD),
            )])),
            chunks[19],
        );
    }

    // Submit button
    let submit_style = if focused(&OrderField::Submit) && !market_closed_day {
        Style::default()
            .fg(c.accent)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else if market_closed_day {
        c.dim_style()
    } else {
        Style::default()
    };
    let buttons = Line::from(vec![
        Span::styled("  [ Submit Order ]", submit_style),
        Span::raw("  "),
        Span::styled("[ Esc: Cancel ]", c.dim_style()),
    ]);
    frame.render_widget(Paragraph::new(buttons), chunks[20]);

    // Hint
    frame.render_widget(
        Paragraph::new("  Tab:Next  ←/→:Cycle  Space:Toggle  Esc:Close").style(c.dim_style()),
        chunks[21],
    );

    if !state.warnings.is_empty() {
        render_preflight_warnings(frame, area, &state.warnings, app);
    }
}

/// The pre-flight warnings, drawn over the order form until confirmed.
fn render_preflight_warnings(frame: &mut Frame, area: Rect, warnings: &[String], app: &App) {
    let c = app.current_theme.colors();
    let width = (area.width * 70 / 100).max(20).min(area.width);
    let text_width = usize::from(width.saturating_sub(4)).max(1);
    // Each warning is wrapped, so count the rows it takes: "⚠ " plus its text.
    let body_rows: usize = warnings
        .iter()
        .map(|w| (w.chars().count() + 2).div_ceil(text_width))
        .sum();
    let height = u16::try_from(body_rows + 5)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    frame.render_widget(Clear, popup);

    let mut lines: Vec<Line> = warnings
        .iter()
        .map(|w| {
            Line::from(vec![
                Span::styled("⚠ ", Style::default().fg(c.neutral)),
                Span::raw(w.clone()),
            ])
        })
        .collect();
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "Enter: submit anyway    Esc: back to the order",
        c.dim_style(),
    )));
    let block = Block::default()
        .title(" Check before submitting ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(Style::default().fg(c.neutral));
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(ratatui::widgets::Wrap { trim: false }),
        popup,
    );
}

// ── Shared detail-modal helpers ───────────────────────────────────────────────

fn render_ohlcv_section(
    frame: &mut Frame,
    price_area: Rect,
    open_high_area: Rect,
    low_vol_area: Rect,
    symbol: &str,
    app: &App,
) {
    let c = app.current_theme.colors();
    let quote = app.quotes.get(symbol);
    let snapshot = app.snapshots.get(symbol);
    let daily = snapshot.and_then(|s| s.daily_bar.as_ref());
    let prev = snapshot.and_then(|s| s.prev_daily_bar.as_ref());

    let clean = |p: Option<f64>| p.filter(|&v| v > 0.0);
    let price: Option<f64> = quote
        .and_then(|q| match (clean(q.ap), clean(q.bp)) {
            (Some(a), Some(b)) => Some((a + b) / 2.0),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            _ => None,
        })
        .or_else(|| clean(daily.map(|b| b.c)));

    let change_pct: Option<f64> = price.zip(prev.map(|b| b.c)).map(|(p, pc)| {
        if pc != 0.0 {
            (p - pc) / pc * 100.0
        } else {
            0.0
        }
    });

    let price_str = price
        .map(|p| format!("${:.2}", p))
        .unwrap_or_else(|| "—".into());
    let change_str = change_pct
        .map(|c| format!("{:+.2}%", c))
        .unwrap_or_else(|| "—".into());
    let value_style = change_pct
        .map(|pct| {
            if pct >= 0.0 {
                c.positive_style()
            } else {
                c.negative_style()
            }
        })
        .unwrap_or_else(|| c.bold_style());

    let open_str = daily
        .map(|b| format!("${:.2}", b.o))
        .unwrap_or_else(|| "—".into());
    let high_str = daily
        .map(|b| format!("${:.2}", b.h))
        .unwrap_or_else(|| "—".into());
    let low_str = daily
        .map(|b| format!("${:.2}", b.l))
        .unwrap_or_else(|| "—".into());
    let vol_str = daily
        .map(|b| crate::ui::watchlist::format_volume(b.v))
        .unwrap_or_else(|| "—".into());

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  Price    ", c.dim_style()),
            Span::styled(price_str, value_style),
            Span::raw("   "),
            Span::styled("Change    ", c.dim_style()),
            Span::styled(change_str, value_style),
        ])),
        price_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  Open     ", c.dim_style()),
            Span::styled(open_str, c.bold_style()),
            Span::raw("   "),
            Span::styled("High      ", c.dim_style()),
            Span::styled(high_str, c.positive_style()),
        ])),
        open_high_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  Low      ", c.dim_style()),
            Span::styled(low_str, c.negative_style()),
            Span::raw("   "),
            Span::styled("Volume    ", c.dim_style()),
            Span::styled(vol_str, c.bold_style()),
        ])),
        low_vol_area,
    );
}

fn render_intraday_chart_section(
    frame: &mut Frame,
    label_area: Rect,
    chart_area: Rect,
    symbol: &str,
    crosshair: Option<usize>,
    app: &App,
) {
    let c = app.current_theme.colors();

    // Label row: static or crosshair tooltip
    let intraday_label: Line =
        if let (Some(ci), Some(bars)) = (crosshair, app.intraday_bars.get(symbol)) {
            if let Some(&price_cents) = bars.get(ci) {
                let price = price_cents as f64 / 100.0;
                let time = charts::bar_time_label(ci);
                Line::from(vec![
                    Span::styled("  ", c.dim_style()),
                    Span::styled(time, c.accent_style()),
                    Span::styled("  $", c.dim_style()),
                    Span::styled(format!("{:.2}", price), c.bold_style()),
                    Span::styled("  ←→ to move  Esc to clear", c.dim_style()),
                ])
            } else {
                Line::from(vec![Span::styled("  ── Intraday ──", c.dim_style())])
            }
        } else {
            Line::from(vec![Span::styled("  ── Intraday ──", c.dim_style())])
        };
    frame.render_widget(Paragraph::new(intraday_label), label_area);

    match app.intraday_bars.get(symbol) {
        None => {
            frame.render_widget(
                Paragraph::new("  Loading…").style(c.dim_style()),
                chart_area,
            );
        }
        Some(bars) if bars.is_empty() => {
            frame.render_widget(
                Paragraph::new("  No intraday data available").style(c.dim_style()),
                chart_area,
            );
        }
        Some(bars) => {
            let data_points = charts::price_points(bars);
            let n = data_points.len() as f64;
            let [y_min, y_max] = charts::y_bounds(&data_points);
            let line_color = charts::trend_color(&data_points, &c);

            let marker = app.prefs.ui.chart_marker.to_ratatui();
            let dataset = Dataset::default()
                .marker(marker)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(line_color))
                .data(&data_points);

            let crosshair_pts: Vec<(f64, f64)>;
            let mut datasets = vec![dataset];
            if let Some(ci) = crosshair {
                if ci < bars.len() {
                    let x = ci as f64;
                    crosshair_pts = (0..=16)
                        .map(|j| {
                            let y = y_min + (y_max - y_min) * j as f64 / 16.0;
                            (x, y)
                        })
                        .collect();
                    datasets.push(
                        Dataset::default()
                            .marker(marker)
                            .graph_type(GraphType::Scatter)
                            .style(Style::default().fg(c.accent))
                            .data(&crosshair_pts),
                    );
                }
            }

            let last_bar_label = charts::bar_time_label((n as usize).saturating_sub(1));
            let y_min_label = format!("{:.2}", y_min);
            let y_max_label = format!("{:.2}", y_max);
            let chart = Chart::new(datasets)
                .x_axis(
                    Axis::default()
                        .bounds([0.0, (n - 1.0).max(0.0)])
                        .labels(["09:30", last_bar_label.as_str()]),
                )
                .y_axis(
                    Axis::default()
                        .bounds([y_min, y_max])
                        .labels([y_min_label.as_str(), y_max_label.as_str()]),
                );

            frame.render_widget(chart, chart_area);
        }
    }
}

fn render_position_section(frame: &mut Frame, area: Rect, symbol: &str, app: &App) {
    let c = app.current_theme.colors();

    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    // Position summary
    let pos = app.positions.iter().find(|p| p.symbol == symbol);
    let summary_lines: Vec<Line> = if let Some(p) = pos {
        let pl = p.unrealized_pl;
        let pl_style = if pl >= crate::types::Decimal::ZERO {
            c.positive_style()
        } else {
            c.negative_style()
        };
        let plpc = p.unrealized_plpc;
        vec![
            Line::from(vec![
                Span::styled("  Qty        ", c.dim_style()),
                Span::styled(p.qty.to_string(), c.bold_style()),
            ]),
            Line::from(vec![
                Span::styled("  Avg Cost   ", c.dim_style()),
                Span::styled(format!("${}", p.avg_entry_price), c.bold_style()),
            ]),
            Line::from(vec![
                Span::styled("  Cur Price  ", c.dim_style()),
                Span::styled(format!("${}", p.current_price), c.bold_style()),
            ]),
            Line::from(vec![
                Span::styled("  Mkt Value  ", c.dim_style()),
                Span::styled(format!("${}", p.market_value), c.bold_style()),
            ]),
            Line::from(vec![
                Span::styled("  Unreal P/L ", c.dim_style()),
                Span::styled(format!("${}", crate::types::format_cents(pl)), pl_style),
            ]),
            Line::from(vec![
                Span::styled("  P/L %      ", c.dim_style()),
                Span::styled(
                    format!(
                        "{:+.2}%",
                        crate::ui::formatting::round_cents(
                            plpc * crate::types::Decimal::ONE_HUNDRED
                        )
                    ),
                    pl_style,
                ),
            ]),
            Line::from(vec![
                Span::styled("  Side       ", c.dim_style()),
                Span::styled(p.side.clone(), c.bold_style()),
            ]),
        ]
    } else {
        vec![]
    };

    let summary_block = Block::default()
        .title(" Position ")
        .borders(Borders::ALL)
        .border_style(c.dim_style());
    let summary_inner = summary_block.inner(panes[0]);
    frame.render_widget(summary_block, panes[0]);
    frame.render_widget(Paragraph::new(summary_lines), summary_inner);

    // Open orders
    let open_orders: Vec<&crate::types::Order> = app
        .orders
        .iter()
        .filter(|o| {
            o.symbol == symbol
                && matches!(
                    o.status.as_str(),
                    "new" | "pending_new" | "accepted" | "held" | "partially_filled"
                )
        })
        .collect();

    let orders_block = Block::default()
        .title(" Open Orders ")
        .borders(Borders::ALL)
        .border_style(c.dim_style());
    let orders_inner = orders_block.inner(panes[1]);
    frame.render_widget(orders_block, panes[1]);

    if open_orders.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("  No open orders", c.dim_style())),
            orders_inner,
        );
    } else {
        let rows: Vec<Row> = open_orders
            .iter()
            .map(|o| {
                let qty = o.qty.map_or_else(|| "—".to_string(), |q| q.to_string());
                let price = o
                    .limit_price
                    .map(|p| format!("${p}"))
                    .unwrap_or_else(|| "mkt".into());
                Row::new(vec![
                    Cell::from(o.side.clone()),
                    Cell::from(qty),
                    Cell::from(price),
                    Cell::from(o.status.clone()),
                ])
            })
            .collect();

        let header = Row::new(vec![
            Cell::from(Span::styled("Side", c.dim_style())),
            Cell::from(Span::styled("Qty", c.dim_style())),
            Cell::from(Span::styled("Price", c.dim_style())),
            Cell::from(Span::styled("Status", c.dim_style())),
        ]);

        frame.render_widget(
            Table::new(
                rows,
                [
                    Constraint::Length(5),
                    Constraint::Length(6),
                    Constraint::Length(8),
                    Constraint::Min(6),
                ],
            )
            .header(header),
            orders_inner,
        );
    }
}

fn render_asset_flags_section(
    frame: &mut Frame,
    exchange_area: Rect,
    tradable_area: Rect,
    fractional_area: Rect,
    asset: Option<&crate::types::Asset>,
    app: &App,
) {
    let c = app.current_theme.colors();

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  Exchange ", c.dim_style()),
            Span::styled(
                asset
                    .map(|a| a.exchange.as_str())
                    .unwrap_or("—")
                    .to_string(),
                c.bold_style(),
            ),
            Span::raw("   "),
            Span::styled("Class     ", c.dim_style()),
            Span::styled(
                asset
                    .map(|a| a.asset_class.as_str())
                    .unwrap_or("—")
                    .to_string(),
                c.bold_style(),
            ),
        ])),
        exchange_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  Tradable ", c.dim_style()),
            Span::styled(
                flag(asset.map(|a| a.tradable).unwrap_or(false)),
                c.positive_style(),
            ),
            Span::raw("   "),
            Span::styled("Shortable ", c.dim_style()),
            Span::styled(
                flag(asset.map(|a| a.shortable).unwrap_or(false)),
                c.positive_style(),
            ),
        ])),
        tradable_area,
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  Fractional ", c.dim_style()),
            Span::styled(
                flag(asset.map(|a| a.fractionable).unwrap_or(false)),
                c.positive_style(),
            ),
            Span::raw(" "),
            Span::styled("ETB       ", c.dim_style()),
            Span::styled(
                flag(asset.map(|a| a.easy_to_borrow).unwrap_or(false)),
                c.positive_style(),
            ),
        ])),
        fractional_area,
    );
}

fn detail_modal_footer(in_watchlist: bool, c: &crate::ui::theme::ThemeColors) -> Line<'static> {
    let wl_label = if in_watchlist {
        "w:\u{2212} Watchlist"
    } else {
        "w:+ Watchlist"
    };
    Line::from(vec![Span::styled(
        format!("  o:Buy  s:Sell  {}  ←→:Chart  Esc:Close", wl_label),
        c.dim_style(),
    )])
}

// ── Unified detail modal ──────────────────────────────────────────────────────

fn render_detail_modal(frame: &mut Frame, area: Rect, symbol: &str, app: &App) {
    let popup = popup_area(area, 60, 92);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let asset = app
        .watchlist
        .as_ref()
        .and_then(|w| w.assets.iter().find(|a| a.symbol == symbol));
    let name = asset.map(|a| a.name.as_str()).unwrap_or(symbol);
    let in_watchlist = asset.is_some();

    let block = Block::default()
        .title(format!(" {} — {} ", symbol, name))
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let has_position = app.positions.iter().any(|p| p.symbol == symbol);
    let pos_height: u16 = if has_position { 9 } else { 0 };
    let pos_gap: u16 = if has_position { 1 } else { 0 };

    // Layout indices:
    // [0]  blank
    // [1]  price + change%
    // [2]  open + high
    // [3]  low + volume
    // [4]  blank
    // [5]  intraday label / crosshair tooltip
    // [6]  intraday chart
    // [7]  blank
    // [8]  position + orders pane (0 height when no position)
    // [9]  gap after position pane (0 when no position)
    // [10] exchange + class
    // [11] tradable + shortable
    // [12] fractional + etb
    // [13] news label row
    // [14] news list (takes the leftover height; hidden when there is none)
    // [15] footer
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(7),
            Constraint::Length(1),
            Constraint::Length(pos_height),
            Constraint::Length(pos_gap),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(inner);

    render_ohlcv_section(frame, chunks[1], chunks[2], chunks[3], symbol, app);

    let crosshair = app.symbol_detail_crosshair;
    render_intraday_chart_section(frame, chunks[5], chunks[6], symbol, crosshair, app);

    if has_position {
        render_position_section(frame, chunks[8], symbol, app);
    }

    render_asset_flags_section(frame, chunks[10], chunks[11], chunks[12], asset, app);

    render_news_section(frame, chunks[13], chunks[14], symbol, app);

    frame.render_widget(
        Paragraph::new(detail_modal_footer(in_watchlist, &c)),
        chunks[15],
    );
}

/// Human-friendly age of an article, e.g. `"2h ago"`.
///
/// Returns an empty string when `created_at` is not a valid RFC 3339 timestamp.
fn news_age_label(created_at: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(published) = chrono::DateTime::parse_from_rfc3339(created_at) else {
        return String::new();
    };
    let secs = (now - published.with_timezone(&chrono::Utc)).num_seconds();
    match secs {
        s if s < 60 => "just now".to_string(),
        s if s < 3_600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3_600),
        s => format!("{}d ago", s / 86_400),
    }
}

/// Truncate `text` to at most `max` characters, ending with `…` when cut.
fn truncate_with_ellipsis(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let kept: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{kept}…")
}

/// News headlines for the symbol detail modal: a label row followed by a
/// scrollable list with the highlighted headline marked `▸`.
fn render_news_section(
    frame: &mut Frame,
    label_area: Rect,
    list_area: Rect,
    symbol: &str,
    app: &App,
) {
    let c = app.current_theme.colors();
    let articles = app.news_cache.get(symbol);

    let label = if articles.is_some_and(|a| !a.is_empty()) {
        "  ── News ──  j/k:Scroll  Enter:Copy link"
    } else {
        "  ── News ──"
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(label, c.dim_style()))),
        label_area,
    );

    let message = match articles {
        None if app.news_failed.contains(symbol) => Some("  News unavailable"),
        None => Some("  Fetching headlines…"),
        Some(a) if a.is_empty() => Some("  No recent news"),
        Some(_) => None,
    };
    if let Some(text) = message {
        frame.render_widget(Paragraph::new(text).style(c.dim_style()), list_area);
        return;
    }
    let Some(articles) = articles else { return };

    let height = list_area.height as usize;
    if height == 0 {
        return;
    }
    let selected = app.news_selected.min(articles.len() - 1);
    // Scroll just far enough to keep the highlighted headline in view.
    let start = (selected + 1).saturating_sub(height);
    let now = chrono::Utc::now();
    let width = list_area.width as usize;

    let lines: Vec<Line> = articles
        .iter()
        .enumerate()
        .skip(start)
        .take(height)
        .map(|(i, article)| {
            let meta: Vec<String> = [
                article.source.clone(),
                news_age_label(&article.created_at, now),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
            let suffix = if meta.is_empty() {
                String::new()
            } else {
                format!("  ({})", meta.join(", "))
            };
            // 2 leading spaces + 2-char marker.
            let room = width.saturating_sub(4 + suffix.chars().count());
            let headline = truncate_with_ellipsis(&article.headline, room.max(1));
            let (marker, style) = if i == selected {
                ("▸ ", c.bold_style())
            } else {
                ("  ", Style::default())
            };
            Line::from(vec![
                Span::raw("  "),
                Span::styled(marker, c.accent_style()),
                Span::styled(headline, style),
                Span::styled(suffix, c.dim_style()),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), list_area);
}

fn render_symbol_detail(frame: &mut Frame, area: Rect, symbol: &str, app: &App) {
    render_detail_modal(frame, area, symbol, app);
}

fn render_confirm(
    frame: &mut Frame,
    area: Rect,
    message: &str,
    _action: &ConfirmAction,
    confirmed: bool,
    app: &mut App,
) {
    let popup = popup_area(area, 40, 25);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let block = Block::default()
        .title(" Confirm ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.negative_style());

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);

    // Store button row for mouse hit-testing (left = Yes, right = No)
    app.hit_areas.modal_confirm_buttons = Some(chunks[2]);

    frame.render_widget(
        Paragraph::new(format!("  {}", message)).style(c.bold_style()),
        chunks[0],
    );

    let yes_style = if confirmed {
        Style::default()
            .fg(c.positive)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        c.positive_style()
    };
    let no_style = if !confirmed {
        Style::default()
            .fg(c.negative)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        c.negative_style()
    };

    let buttons = Line::from(vec![
        Span::styled("  [ y: Yes ]", yes_style),
        Span::raw("  "),
        Span::styled("[ n: No ]", no_style),
    ]);
    frame.render_widget(Paragraph::new(buttons), chunks[2]);
}

/// Renders the dedicated watchlist-removal confirmation dialog:
///
/// ```text
/// ┌─ Remove from Watchlist ─────────┐
/// │                                  │
/// │  Remove AAPL from watchlist?    │
/// │                                  │
/// │    [y / Enter] Yes  [n / Esc] No │
/// └──────────────────────────────────┘
/// ```
fn render_confirm_remove_watchlist(frame: &mut Frame, area: Rect, symbol: &str, app: &mut App) {
    let popup = popup_area(area, 42, 22);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let block = Block::default()
        .title(" Remove from Watchlist ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.negative_style());

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);

    // Store button row for mouse hit-testing
    app.hit_areas.modal_confirm_buttons = Some(chunks[2]);

    frame.render_widget(
        Paragraph::new(format!("  Remove {} from watchlist?", symbol)).style(c.bold_style()),
        chunks[0],
    );

    let buttons = Line::from(vec![
        Span::styled("  [y / Enter] Yes", c.positive_style()),
        Span::raw("  "),
        Span::styled("[n / Esc] No", c.negative_style()),
    ]);
    frame.render_widget(Paragraph::new(buttons), chunks[2]);
}

fn render_confirm_account_toggle(frame: &mut Frame, area: Rect, target: &AlpacaEnv, app: &mut App) {
    let popup = popup_area(area, 46, 28);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    // Switching to the live account is the risky direction — draw it in red.
    let border = match target {
        AlpacaEnv::Live => c.negative_style(),
        AlpacaEnv::Paper => c.accent_style(),
    };
    let block = Block::default()
        .title(" Switch Account ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(border);

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);

    // Store button row for mouse hit-testing
    app.hit_areas.modal_confirm_buttons = Some(chunks[2]);

    let (name, warning) = match target {
        AlpacaEnv::Paper => ("Paper Trading", "Simulated funds only."),
        AlpacaEnv::Live => ("LIVE", "Orders will use REAL money."),
    };
    let body = vec![
        Line::from(Span::styled(
            format!("  Switch to {name} account?"),
            c.bold_style(),
        )),
        Line::from(format!("  {warning}")),
        Line::from("  All pending UI state will be reset."),
    ];
    frame.render_widget(Paragraph::new(body), chunks[0]);

    let buttons = Line::from(vec![
        Span::styled("  [y / Enter] Confirm", c.positive_style()),
        Span::raw("  "),
        Span::styled("[n / Esc] Cancel", c.negative_style()),
    ]);
    frame.render_widget(Paragraph::new(buttons), chunks[2]);
}

/// Bulk watchlist import: a text area for pasted/typed symbols with a live
/// "new / duplicate / invalid" tally.
fn render_bulk_import(frame: &mut Frame, area: Rect, input: &str, app: &App) {
    let popup = popup_area(area, 50, 50);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let block = Block::default()
        .title(" Import Symbols ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);

    frame.render_widget(
        Paragraph::new("  Paste or type symbols (comma, space or one per line):")
            .style(c.dim_style()),
        chunks[0],
    );

    let mut text = format!("{input}▋");
    text.insert_str(0, "  ");
    frame.render_widget(
        Paragraph::new(text.replace('\n', "\n  "))
            .style(c.bold_style())
            .wrap(ratatui::widgets::Wrap { trim: false }),
        chunks[1],
    );

    let existing: Vec<String> = app
        .watchlist
        .iter()
        .flat_map(|wl| wl.assets.iter().map(|a| a.symbol.clone()))
        .collect();
    let plan = crate::input::watchlist::plan_import(input, &existing);
    frame.render_widget(
        Paragraph::new(format!(
            "  {} new · {} duplicate · {} invalid",
            plan.new_symbols.len(),
            plan.duplicates,
            plan.invalid
        ))
        .style(c.accent_style()),
        chunks[2],
    );

    frame.render_widget(
        Paragraph::new("  Enter:Import  Esc:Cancel").style(c.dim_style()),
        chunks[3],
    );
}

fn render_add_symbol(frame: &mut Frame, area: Rect, input: &str, app: &App) {
    let popup = popup_area(area, 35, 20);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let block = Block::default()
        .title(" Add Symbol ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);

    frame.render_widget(
        Paragraph::new("  Enter ticker symbol:").style(c.dim_style()),
        chunks[0],
    );

    let input_line = Line::from(vec![
        Span::raw("  "),
        Span::styled(input.to_string(), c.bold_style()),
        Span::styled("▋", c.accent_style()),
    ]);
    frame.render_widget(Paragraph::new(input_line), chunks[1]);

    frame.render_widget(
        Paragraph::new("  Enter:Add  Esc:Cancel").style(c.dim_style()),
        chunks[2],
    );
}

fn render_global_search(frame: &mut Frame, area: Rect, query: &str, app: &App) {
    let popup = popup_area(area, 35, 20);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let block = Block::default()
        .title(" Global Symbol Search ")
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);

    frame.render_widget(
        Paragraph::new("  Enter ticker symbol:").style(c.dim_style()),
        chunks[0],
    );

    let input_line = Line::from(vec![
        Span::raw("  "),
        Span::styled(query.to_string(), c.bold_style()),
        Span::styled("▋", c.accent_style()),
    ]);
    frame.render_widget(Paragraph::new(input_line), chunks[1]);

    frame.render_widget(
        Paragraph::new("  Enter:Open  Esc:Cancel").style(c.dim_style()),
        chunks[2],
    );
}

fn render_set_alert(
    frame: &mut Frame,
    area: Rect,
    symbol: &str,
    above_input: &str,
    below_input: &str,
    focused: &AlertField,
    app: &App,
) {
    let popup = popup_area(area, 42, 30);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    // Show a 🔔 in the title when the symbol already has an active alert.
    let has_alert = app.price_alerts.contains_key(symbol);
    let title = if has_alert {
        format!(" 🔔 Set Alert — {symbol} ")
    } else {
        format!(" Set Alert — {symbol} ")
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());

    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // [0] hint line
            Constraint::Length(1), // [1] blank
            Constraint::Length(1), // [2] Above label + input
            Constraint::Length(1), // [3] blank
            Constraint::Length(1), // [4] Below label + input
            Constraint::Length(1), // [5] blank
            Constraint::Length(1), // [6] current values / note
            Constraint::Min(0),    // [7] filler
            Constraint::Length(1), // [8] key hints
        ])
        .split(inner);

    // Instruction hint
    frame.render_widget(
        Paragraph::new("  Enter thresholds (leave blank to skip/clear):").style(c.dim_style()),
        chunks[0],
    );

    // Above threshold field
    let above_focused = *focused == AlertField::Above;
    let above_style = if above_focused {
        Style::default().fg(c.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    let above_cursor = if above_focused { "▋" } else { "" };
    let above_line = Line::from(vec![
        Span::styled("  Above  $", c.dim_style()),
        Span::styled(above_input.to_string(), above_style),
        Span::styled(above_cursor, c.accent_style()),
    ]);
    frame.render_widget(Paragraph::new(above_line), chunks[2]);

    // Below threshold field
    let below_focused = *focused == AlertField::Below;
    let below_style = if below_focused {
        Style::default().fg(c.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    let below_cursor = if below_focused { "▋" } else { "" };
    let below_line = Line::from(vec![
        Span::styled("  Below  $", c.dim_style()),
        Span::styled(below_input.to_string(), below_style),
        Span::styled(below_cursor, c.accent_style()),
    ]);
    frame.render_widget(Paragraph::new(below_line), chunks[4]);

    // Show current active alert thresholds if any
    if let Some(alert) = app.price_alerts.get(symbol) {
        let mut parts: Vec<String> = Vec::new();
        if let Some(a) = alert.above {
            parts.push(format!("above ${:.2}", a));
        }
        if let Some(b) = alert.below {
            parts.push(format!("below ${:.2}", b));
        }
        if !parts.is_empty() {
            let note = format!("  Active: {}", parts.join(", "));
            frame.render_widget(
                Paragraph::new(Span::styled(note, c.accent_style())),
                chunks[6],
            );
        }
    }

    // Key hints
    frame.render_widget(
        Paragraph::new("  Enter:Save  Tab:Switch field  Esc:Cancel").style(c.dim_style()),
        chunks[8],
    );
}

fn field_line(label: &str, value: &str, style: Style, dim_style: Style) -> Paragraph<'static> {
    Paragraph::new(Line::from(vec![
        Span::styled(format!("  {:<8}", label), dim_style),
        Span::styled(value.to_string(), style),
    ]))
}

fn radio(selected: bool, label: &str, c: &crate::ui::theme::ThemeColors) -> Span<'static> {
    let marker = if selected { "● " } else { "○ " };
    let style = if selected {
        Style::default().fg(c.accent).add_modifier(Modifier::BOLD)
    } else {
        c.dim_style()
    };
    Span::styled(format!("{}{}", marker, label), style)
}

fn flag(v: bool) -> &'static str {
    if v {
        "✓"
    } else {
        "✗"
    }
}

fn estimate_total(state: &OrderEntryState) -> String {
    let qty: Decimal = state.qty_input.trim().parse().unwrap_or_default();
    let price: Decimal = state.price_input.trim().parse().unwrap_or_default();
    if qty > Decimal::ZERO && price > Decimal::ZERO {
        format!("${}", crate::types::format_cents(qty * price))
    } else {
        "—".into()
    }
}

fn render_position_detail(frame: &mut Frame, area: Rect, symbol: &str, app: &App) {
    render_detail_modal(frame, area, symbol, app);
}

fn prefs_footer_hint(state: &PrefsState) -> String {
    if state.dropdown.is_some() {
        return "  ↑/↓:Navigate  Enter:Select  Esc:Close dropdown".to_string();
    }
    if state.editing_buf.is_some() {
        return if state.section == PrefsSection::Credentials {
            "  Type credential  Enter:Confirm  Esc:Cancel".to_string()
        } else {
            "  Type digits  Enter:Confirm  Esc:Cancel".to_string()
        };
    }
    let action = match state.section {
        PrefsSection::Credentials => "Enter:Edit  Ctrl-S:Keychain",
        PrefsSection::App => match state.field_index {
            0 => "Enter:Open dropdown  Ctrl-S:Save",
            _ => "Enter:Edit  Ctrl-S:Save",
        },
        PrefsSection::Ui => match state.field_index {
            0 | 5 | 6 => "Enter:Open dropdown  Ctrl-S:Save",
            _ => "Space/Enter:Toggle  Ctrl-S:Save",
        },
        PrefsSection::Stream => match state.field_index {
            2 => "Enter:Open dropdown  Ctrl-S:Save",
            _ => "Enter:Edit  Ctrl-S:Save",
        },
        PrefsSection::Notifications => match state.field_index {
            0 => "Space/Enter:Toggle  Ctrl-S:Save",
            _ => "Enter:Edit  Ctrl-S:Save",
        },
        PrefsSection::Safety => "Space/Enter:Toggle  Ctrl-S:Save",
        PrefsSection::Proxy => "Enter:Edit  Ctrl-S:Save",
    };
    format!("  Tab:Section  ↑/↓:Field  {action}  Esc:Cancel")
}

fn render_preferences(frame: &mut Frame, area: Rect, state: &PrefsState, app: &App) {
    let popup = popup_area(area, 75, 80);
    frame.render_widget(Clear, popup);

    let c = app.current_theme.colors();

    let title = if state.dirty {
        " Preferences ● "
    } else {
        " Preferences "
    };
    let outer_block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Double)
        .border_style(c.accent_style());
    let inner = outer_block.inner(popup);
    frame.render_widget(outer_block, popup);

    // Split inner into sidebar (left 22 cols) + field pane (rest).
    let panes = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Length(22), Constraint::Min(10)])
        .split(inner);

    // ── Sidebar ───────────────────────────────────────────────────────────────
    let sidebar_block = Block::default()
        .borders(Borders::RIGHT)
        .border_style(c.dim_style());
    let sidebar_inner = sidebar_block.inner(panes[0]);
    frame.render_widget(sidebar_block, panes[0]);

    let section_rows: Vec<Row> = PrefsSection::ALL
        .iter()
        .map(|s| {
            let label = s.label();
            if *s == state.section {
                Row::new(vec![
                    Cell::from(format!("▶ {label}")).style(c.accent_style())
                ])
            } else {
                Row::new(vec![Cell::from(format!("  {label}")).style(c.dim_style())])
            }
        })
        .collect();
    let sidebar_table = Table::new(section_rows, [Constraint::Min(18)]);
    frame.render_widget(sidebar_table, sidebar_inner);

    // ── Field pane ────────────────────────────────────────────────────────────
    let field_pane_title = if state.section == PrefsSection::Credentials {
        let active = if app.config.env == crate::config::AlpacaEnv::Live {
            "LIVE"
        } else {
            "PAPER"
        };
        format!(" Credentials  (active: {active}) ")
    } else {
        format!(" {} ", state.section.label())
    };
    let field_block = Block::default()
        .title(field_pane_title)
        .borders(Borders::NONE);
    let field_inner = field_block.inner(panes[1]);
    frame.render_widget(field_block, panes[1]);

    let fields = prefs_fields_for_section(state, app);
    let field_rows: Vec<Row> = fields
        .iter()
        .enumerate()
        .map(|(i, (label, value))| {
            let focused = i == state.field_index;
            let label_cell = Cell::from(format!("  {label:<26}")).style(c.dim_style());
            let value_cell = if focused {
                Cell::from(value.as_str()).style(c.accent_style())
            } else {
                Cell::from(value.as_str())
            };
            Row::new(vec![label_cell, value_cell])
        })
        .collect();

    let field_table = Table::new(field_rows, [Constraint::Length(30), Constraint::Min(10)]);
    frame.render_widget(field_table, field_inner);

    // ── Credential error banner ───────────────────────────────────────────────
    if let Some(ref err) = state.cred_error {
        let err_y = field_inner.y + field_inner.height.saturating_sub(3);
        let err_rect = Rect {
            x: field_inner.x,
            y: err_y,
            width: field_inner.width,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(format!("  ✗ {err}"))
                .style(Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)),
            err_rect,
        );
    }

    // ── Dropdown overlay ──────────────────────────────────────────────────────
    if let Some(dd) = &state.dropdown {
        let dd_height = dd.options.len() as u16 + 2;
        let dd_y = field_inner
            .y
            .saturating_add(state.field_index as u16)
            .saturating_add(1);
        let dd_x = field_inner.x + 30;
        let dd_rect = Rect {
            x: dd_x.min(popup.x + popup.width.saturating_sub(20)),
            y: dd_y.min(popup.y + popup.height.saturating_sub(dd_height + 1)),
            width: 18,
            height: dd_height,
        };
        frame.render_widget(Clear, dd_rect);
        let dd_block = Block::default()
            .borders(Borders::ALL)
            .border_style(c.accent_style());
        let dd_inner = dd_block.inner(dd_rect);
        frame.render_widget(dd_block, dd_rect);
        let dd_rows: Vec<Row> = dd
            .options
            .iter()
            .enumerate()
            .map(|(i, opt)| {
                if i == dd.cursor {
                    Row::new(vec![Cell::from(format!("▶ {opt}")).style(c.accent_style())])
                } else {
                    Row::new(vec![Cell::from(format!("  {opt}")).style(c.dim_style())])
                }
            })
            .collect();
        frame.render_widget(Table::new(dd_rows, [Constraint::Min(14)]), dd_inner);
    }

    // ── Footer hint ───────────────────────────────────────────────────────────
    let hint_y = inner.y + inner.height.saturating_sub(1);
    let hint_rect = Rect {
        x: inner.x,
        y: hint_y,
        width: inner.width,
        height: 1,
    };
    frame.render_widget(
        Paragraph::new(prefs_footer_hint(state)).style(c.dim_style()),
        hint_rect,
    );
}

/// Build the `(label, display_value)` pairs for the currently focused section.
fn mask_cred(state: &PrefsState, field_idx: usize, buf: &str, saved: Option<&str>) -> String {
    if state.field_index == field_idx {
        if let Some(ref edit) = state.editing_buf {
            return format!("{}▋", "*".repeat(edit.len()));
        }
    }
    if !buf.is_empty() {
        return "*".repeat(buf.len());
    }
    if let Some(s) = saved.filter(|s| !s.is_empty()) {
        return "●".repeat(s.len().min(24));
    }
    "[ not set ]".to_string()
}

fn prefs_fields_for_section(state: &PrefsState, app: &App) -> Vec<(&'static str, String)> {
    let d = &state.draft;
    match state.section {
        PrefsSection::Credentials => {
            let live_key = state
                .live_saved
                .as_ref()
                .map(|(k, _)| k.as_str())
                .or_else(|| {
                    if app.config.env == crate::config::AlpacaEnv::Live {
                        Some(app.config.key.as_str())
                    } else {
                        None
                    }
                });
            let live_secret = state
                .live_saved
                .as_ref()
                .map(|(_, s)| s.as_str())
                .or_else(|| {
                    if app.config.env == crate::config::AlpacaEnv::Live {
                        Some(app.config.secret.as_str())
                    } else {
                        None
                    }
                });
            let paper_key = state
                .paper_saved
                .as_ref()
                .map(|(k, _)| k.as_str())
                .or_else(|| {
                    if app.config.env == crate::config::AlpacaEnv::Paper {
                        Some(app.config.key.as_str())
                    } else {
                        None
                    }
                });
            let paper_secret = state
                .paper_saved
                .as_ref()
                .map(|(_, s)| s.as_str())
                .or_else(|| {
                    if app.config.env == crate::config::AlpacaEnv::Paper {
                        Some(app.config.secret.as_str())
                    } else {
                        None
                    }
                });
            vec![
                (
                    "[LIVE]  APCA-API-KEY-ID",
                    mask_cred(state, 0, &state.live_key_buf, live_key),
                ),
                (
                    "[LIVE]  APCA-API-SECRET",
                    mask_cred(state, 1, &state.live_secret_buf, live_secret),
                ),
                (
                    "[PAPER] APCA-API-KEY-ID",
                    mask_cred(state, 2, &state.paper_key_buf, paper_key),
                ),
                (
                    "[PAPER] APCA-API-SECRET",
                    mask_cred(state, 3, &state.paper_secret_buf, paper_secret),
                ),
            ]
        }
        PrefsSection::App => vec![
            ("default_env", d.app.default_env.clone()),
            (
                "refresh_interval_ms",
                edit_or_value(state, 1, d.app.refresh_interval_ms.to_string()),
            ),
        ],
        PrefsSection::Ui => vec![
            ("theme", dropdown_or_value(state, 0, d.ui.theme.clone())),
            ("show_account_panel", bool_display(d.ui.show_account_panel)),
            ("show_watchlist", bool_display(d.ui.show_watchlist)),
            ("show_positions", bool_display(d.ui.show_positions)),
            ("show_orders", bool_display(d.ui.show_orders)),
            (
                "default_equity_range",
                dropdown_or_value(state, 5, d.ui.default_equity_range.clone()),
            ),
            (
                "chart_marker",
                dropdown_or_value(state, 6, d.ui.chart_marker.as_str().to_string()),
            ),
        ],
        PrefsSection::Stream => vec![
            (
                "reconnect_max_attempts",
                edit_or_value(state, 0, d.stream.reconnect_max_attempts.to_string()),
            ),
            (
                "reconnect_backoff_base_ms",
                edit_or_value(state, 1, d.stream.reconnect_backoff_base_ms.to_string()),
            ),
            (
                "data_feed",
                dropdown_or_value(state, 2, d.stream.data_feed.as_str().to_string()),
            ),
        ],
        PrefsSection::Notifications => vec![
            (
                "fill_notifications_enabled",
                bool_display(d.notifications.fill_notifications_enabled),
            ),
            (
                "fill_notification_ttl_ms",
                edit_or_value(
                    state,
                    1,
                    d.notifications.fill_notification_ttl_ms.to_string(),
                ),
            ),
            (
                "status_message_ttl_ms",
                edit_or_value(state, 2, d.notifications.status_message_ttl_ms.to_string()),
            ),
        ],
        PrefsSection::Safety => vec![(
            "confirm_watchlist_remove",
            bool_display(d.safety.confirm_watchlist_remove),
        )],
        PrefsSection::Proxy => vec![
            (
                "http",
                edit_or_value(
                    state,
                    0,
                    d.proxy.http.clone().unwrap_or_else(|| "—".to_string()),
                ),
            ),
            (
                "socks5",
                edit_or_value(
                    state,
                    1,
                    d.proxy.socks5.clone().unwrap_or_else(|| "—".to_string()),
                ),
            ),
            (
                "no_proxy",
                edit_or_value(
                    state,
                    2,
                    d.proxy.no_proxy.clone().unwrap_or_else(|| "—".to_string()),
                ),
            ),
        ],
    }
}

fn bool_display(v: bool) -> String {
    if v {
        "[✓]".to_string()
    } else {
        "[ ]".to_string()
    }
}

fn edit_or_value(state: &PrefsState, field_idx: usize, fallback: String) -> String {
    if state.field_index == field_idx {
        if let Some(ref buf) = state.editing_buf {
            return format!("{buf}▋");
        }
    }
    fallback
}

fn dropdown_or_value(state: &PrefsState, field_idx: usize, fallback: String) -> String {
    if state.field_index == field_idx {
        if let Some(ref dd) = state.dropdown {
            return format!("{} ▾", dd.selected());
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use crate::types::{AssetId, OrderId, WatchlistId};
    use ratatui::{backend::TestBackend, Terminal};
    use rust_decimal_macros::dec;

    use super::*;
    use crate::app::test_helpers::{make_test_app, make_watchlist};

    fn render_symbol_detail_to_string(app: &mut App, symbol: &str) -> String {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_symbol_detail(frame, area, symbol, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let width = buffer.area().width as usize;
        let height = buffer.area().height as usize;
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_symbol_detail_shows_loading_when_no_bars_key() {
        let mut app = make_test_app();
        // No entry in intraday_bars → "Loading…"
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("Loading"),
            "should show Loading when intraday_bars has no entry for symbol"
        );
    }

    #[test]
    fn render_symbol_detail_shows_no_data_when_bars_empty() {
        let mut app = make_test_app();
        app.intraday_bars.insert("AAPL".into(), vec![]);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("No intraday data"),
            "should show 'No intraday data available' when bars vec is empty"
        );
    }

    #[test]
    fn render_symbol_detail_renders_line_chart_with_bars() {
        let mut app = make_test_app();
        app.intraday_bars
            .insert("AAPL".into(), vec![15000, 15050, 15100, 15080, 15120]);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        // The line chart renders something other than "Loading" or "No intraday data"
        assert!(
            !output.contains("Loading"),
            "should not show Loading when bars are present"
        );
        assert!(
            !output.contains("No intraday data"),
            "should not show no-data message when bars are present"
        );
    }

    #[test]
    fn render_symbol_detail_shows_ohlcv_labels() {
        let mut app = make_test_app();
        let output = render_symbol_detail_to_string(&mut app, "TSLA");
        assert!(output.contains("Price"), "should show Price label");
        assert!(output.contains("Open"), "should show Open label");
        assert!(output.contains("High"), "should show High label");
        assert!(output.contains("Low"), "should show Low label");
        assert!(output.contains("Volume"), "should show Volume label");
    }

    #[test]
    fn render_symbol_detail_shows_footer_actions() {
        let mut app = make_test_app();
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(output.contains("o:Buy"), "footer should contain buy action");
        assert!(
            output.contains("s:Sell"),
            "footer should contain sell action"
        );
        assert!(
            output.contains("Esc:Close"),
            "footer should contain close hint"
        );
    }

    #[test]
    fn render_symbol_detail_shows_watchlist_label_not_in_watchlist() {
        let mut app = make_test_app();
        // AAPL is not in watchlist
        app.watchlist = Some(make_watchlist(&["TSLA"]));
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("w:+"),
            "footer should show 'w:+ Watchlist' when symbol not in watchlist"
        );
    }

    #[test]
    fn render_symbol_detail_shows_watchlist_label_in_watchlist() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL", "TSLA"]));
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("w:\u{2212}") || output.contains("w:-"),
            "footer should show 'w:− Watchlist' when symbol is in watchlist"
        );
    }

    #[test]
    fn render_symbol_detail_uses_asset_name_in_title() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        // The watchlist asset name is "AAPL Corp" per make_asset
        assert!(
            output.contains("AAPL Corp"),
            "title should include asset name from watchlist"
        );
    }

    #[test]
    fn render_symbol_detail_falls_back_to_symbol_as_name() {
        let mut app = make_test_app();
        // No watchlist entry → symbol is used as name
        let output = render_symbol_detail_to_string(&mut app, "NVDA");
        assert!(
            output.contains("NVDA"),
            "title should contain symbol when no asset info available"
        );
    }

    #[test]
    fn render_symbol_detail_with_quote_shows_price() {
        use crate::types::Quote;
        let mut app = make_test_app();
        app.quotes.insert(
            "AAPL".into(),
            Quote {
                symbol: "AAPL".into(),
                ap: Some(185.50),
                bp: Some(185.40),
                ..Default::default()
            },
        );
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        // Midpoint of 185.50 + 185.40 = 185.45
        assert!(
            output.contains("185.45"),
            "should display midpoint price from quote"
        );
    }

    // ── SymbolDetail crosshair rendering ──────────────────────────────────────

    #[test]
    fn render_symbol_detail_footer_shows_arrow_hint() {
        let mut app = make_test_app();
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("←→:Chart"),
            "footer should contain crosshair hint; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_shows_static_intraday_label_without_crosshair() {
        let mut app = make_test_app();
        app.intraday_bars
            .insert("AAPL".into(), vec![15000, 15100, 15200]);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("Intraday"),
            "should show static Intraday label when no crosshair; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_shows_time_and_price_when_crosshair_active() {
        let mut app = make_test_app();
        // 3 bars: 09:30, 09:31, 09:32; bar at index 1 = $151.00
        app.intraday_bars
            .insert("AAPL".into(), vec![15100, 15100, 15200]);
        app.symbol_detail_crosshair = Some(1);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("09:31"),
            "tooltip should show time for bar 1 (09:31); got:\n{}",
            output
        );
        assert!(
            output.contains("151.00"),
            "tooltip should show price $151.00 for bar 1; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_crosshair_at_index_zero_shows_market_open() {
        let mut app = make_test_app();
        app.intraday_bars.insert("AAPL".into(), vec![17000, 17100]);
        app.symbol_detail_crosshair = Some(0);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("09:30"),
            "crosshair at 0 should show 09:30; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_crosshair_out_of_bounds_shows_static_label() {
        // Crosshair index beyond the bar slice falls back to the static label
        // (guards the inner-else branch on bars.get(ci) and the ci < bars.len() chart guard).
        let mut app = make_test_app();
        app.intraday_bars.insert("AAPL".into(), vec![15000, 15100]);
        app.symbol_detail_crosshair = Some(99); // out of bounds
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("Intraday"),
            "out-of-bounds crosshair should fall back to static label; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_chart_dynamic_x_axis_label() {
        // 3 bars → last bar is index 2 → bar_time_label(2) = "09:32" (not "16:00")
        let mut app = make_test_app();
        app.intraday_bars
            .insert("AAPL".into(), vec![15000, 15100, 15050]);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("09:32"),
            "x-axis end label should reflect last bar time (09:32), got:\n{}",
            output
        );
        assert!(
            !output.contains("16:00"),
            "x-axis end label must not be hardcoded 16:00 for partial data, got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_chart_y_axis_labels_show_price_range() {
        let mut app = make_test_app();
        // Prices: $150.00, $151.00, $152.00 → y_bounds pads by 0.1%:
        // y_min=149.85, y_max=152.15
        app.intraday_bars
            .insert("AAPL".into(), vec![15000, 15100, 15200]);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("149.85") || output.contains("152.15"),
            "y-axis should show padded price range labels; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_chart_full_day_shows_market_close_label() {
        // 391 bars (index 0–390) → bar_time_label(390) = "16:00"
        let bars: Vec<u64> = (0..391).map(|i| 15000 + i as u64).collect();
        let mut app = make_test_app();
        app.intraday_bars.insert("AAPL".into(), bars);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("16:00"),
            "full-day chart should show 16:00 as end label; got:\n{}",
            output
        );
    }

    fn render_order_entry_to_string(app: &mut App, state: crate::app::OrderEntryState) -> String {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                let modal = Modal::OrderEntry(state);
                render(frame, area, &modal, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let width = buffer.area().width as usize;
        let height = buffer.area().height as usize;
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_order_entry_buy_shows_buy_selected() {
        use crate::app::{OrderEntryState, OrderSide};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.side = OrderSide::Buy;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(output.contains("BUY"), "order entry should show BUY option");
        assert!(
            output.contains("SELL"),
            "order entry should show SELL option"
        );
        assert!(
            output.contains("SELL SHORT"),
            "order entry should show SELL SHORT option"
        );
    }

    #[test]
    fn render_order_entry_sell_short_shows_sell_short_selected() {
        use crate::app::{OrderEntryState, OrderSide};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("TSLA".into());
        state.side = OrderSide::SellShort;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("SELL SHORT"),
            "order entry with SellShort should display SELL SHORT option"
        );
    }

    fn render_about_to_string() -> String {
        let app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_about(frame, area, &app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let width = buffer.area().width as usize;
        let height = buffer.area().height as usize;
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_about_shows_app_name() {
        let output = render_about_to_string();
        assert!(
            output.contains("alpaca-trader-rs"),
            "About modal should display the app name"
        );
    }

    #[test]
    fn render_about_shows_version() {
        let output = render_about_to_string();
        let expected = format!("v{}", env!("CARGO_PKG_VERSION"));
        assert!(
            output.contains(&expected),
            "About modal should display the version"
        );
    }

    #[test]
    fn render_about_shows_author() {
        let output = render_about_to_string();
        assert!(
            output.contains("Arunkumar"),
            "About modal should display the author name"
        );
    }

    #[test]
    fn render_about_shows_license() {
        let output = render_about_to_string();
        assert!(
            output.contains("MIT"),
            "About modal should display the license"
        );
    }

    #[test]
    fn render_about_shows_close_hint() {
        let output = render_about_to_string();
        assert!(
            output.contains("Press any key to close"),
            "About modal should display close hint"
        );
    }

    #[test]
    fn render_dispatch_about_modal() {
        // Exercises the `Modal::About => render_about(frame, area)` arm in `render()`
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(frame, area, &Modal::About, &mut app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output: String = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("alpaca-trader-rs"),
            "render() with Modal::About should display app name"
        );
    }

    fn render_confirm_remove_watchlist_to_string(symbol: &str) -> String {
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_confirm_remove_watchlist(frame, area, symbol, &mut app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let width = buffer.area().width as usize;
        let height = buffer.area().height as usize;
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_confirm_remove_watchlist_shows_title() {
        let output = render_confirm_remove_watchlist_to_string("AAPL");
        assert!(
            output.contains("Remove from Watchlist"),
            "modal title should say 'Remove from Watchlist', got: {output}"
        );
    }

    #[test]
    fn render_confirm_remove_watchlist_shows_symbol() {
        let output = render_confirm_remove_watchlist_to_string("TSLA");
        assert!(
            output.contains("TSLA"),
            "modal should display the symbol being removed, got: {output}"
        );
    }

    #[test]
    fn render_confirm_remove_watchlist_shows_yes_button() {
        let output = render_confirm_remove_watchlist_to_string("AAPL");
        assert!(
            output.contains("Yes"),
            "modal should show Yes button, got: {output}"
        );
    }

    #[test]
    fn render_confirm_remove_watchlist_shows_no_button() {
        let output = render_confirm_remove_watchlist_to_string("AAPL");
        assert!(
            output.contains("No"),
            "modal should show No button, got: {output}"
        );
    }

    #[test]
    fn render_dispatch_confirm_remove_watchlist_modal() {
        // Exercises the Modal::ConfirmRemoveWatchlist arm in render()
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(
                    frame,
                    area,
                    &Modal::ConfirmRemoveWatchlist {
                        symbol: "NVDA".into(),
                        watchlist_id: WatchlistId::from_name("wl-1"),
                    },
                    &mut app,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output: String = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("NVDA"),
            "render() with Modal::ConfirmRemoveWatchlist should display the symbol"
        );
    }

    fn render_global_search_to_string(app: &mut App, query: &str) -> String {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                let modal = Modal::GlobalSearch {
                    query: query.to_string(),
                };
                render(frame, area, &modal, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_global_search_shows_title() {
        let mut app = make_test_app();
        let output = render_global_search_to_string(&mut app, "");
        assert!(
            output.contains("Global Symbol Search"),
            "modal should display 'Global Symbol Search' title"
        );
    }

    #[test]
    fn render_global_search_shows_query_text() {
        let mut app = make_test_app();
        let output = render_global_search_to_string(&mut app, "AAPL");
        assert!(
            output.contains("AAPL"),
            "modal should display the current query"
        );
    }

    #[test]
    fn render_global_search_shows_instructions() {
        let mut app = make_test_app();
        let output = render_global_search_to_string(&mut app, "");
        assert!(
            output.contains("Enter ticker symbol"),
            "modal should display entry prompt"
        );
        assert!(
            output.contains("Enter"),
            "modal footer should mention Enter key"
        );
        assert!(
            output.contains("Esc"),
            "modal footer should mention Esc key"
        );
    }

    // ── render_help ───────────────────────────────────────────────────────────

    fn render_help_to_string() -> String {
        let app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_help(frame, area, &app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_help_shows_title() {
        let output = render_help_to_string();
        assert!(
            output.contains("Keyboard Shortcuts"),
            "help modal should show 'Keyboard Shortcuts' title"
        );
    }

    #[test]
    fn render_help_shows_navigation_section() {
        let output = render_help_to_string();
        assert!(
            output.contains("NAVIGATION"),
            "help modal should show NAVIGATION section"
        );
    }

    #[test]
    fn render_help_shows_actions_section() {
        let output = render_help_to_string();
        assert!(
            output.contains("ACTIONS"),
            "help modal should show ACTIONS section"
        );
    }

    #[test]
    fn render_help_shows_global_section() {
        let output = render_help_to_string();
        assert!(
            output.contains("GLOBAL"),
            "help modal should show GLOBAL section"
        );
    }

    #[test]
    fn render_help_shows_close_hint() {
        let output = render_help_to_string();
        assert!(
            output.contains("Press any key to close"),
            "help modal should show close hint"
        );
    }

    #[test]
    fn render_help_shows_global_search_shortcut() {
        let output = render_help_to_string();
        assert!(
            output.contains("Ctrl-F"),
            "help modal should list the Ctrl-F global search shortcut"
        );
    }

    #[test]
    fn render_dispatch_help_modal() {
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(frame, area, &Modal::Help, &mut app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output: String = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("Keyboard Shortcuts"),
            "render() with Modal::Help should show shortcuts title"
        );
    }

    // ── render_confirm ────────────────────────────────────────────────────────

    fn render_confirm_to_string(message: &str, confirmed: bool) -> String {
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_confirm(
                    frame,
                    area,
                    message,
                    &ConfirmAction::CancelOrder(OrderId::from_name("id")),
                    confirmed,
                    &mut app,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_confirm_shows_title() {
        let output = render_confirm_to_string("Cancel order?", false);
        assert!(
            output.contains("Confirm"),
            "confirm modal should show 'Confirm' title"
        );
    }

    #[test]
    fn render_confirm_shows_message() {
        let output = render_confirm_to_string("Cancel order?", false);
        assert!(
            output.contains("Cancel order"),
            "confirm modal should display the message"
        );
    }

    #[test]
    fn render_confirm_shows_yes_and_no_buttons() {
        let output = render_confirm_to_string("Are you sure?", true);
        assert!(
            output.contains("Yes"),
            "confirm modal should show Yes button"
        );
        assert!(output.contains("No"), "confirm modal should show No button");
    }

    #[test]
    fn render_confirm_not_confirmed_shows_no_highlighted() {
        // confirmed=false means NO is highlighted (reversed style)
        let output = render_confirm_to_string("Are you sure?", false);
        assert!(
            output.contains("No"),
            "No button should be present when confirmed=false"
        );
    }

    #[test]
    fn render_confirm_confirmed_shows_yes_highlighted() {
        // confirmed=true means YES is highlighted (reversed style)
        let output = render_confirm_to_string("Proceed?", true);
        assert!(
            output.contains("Yes"),
            "Yes button should be present when confirmed=true"
        );
    }

    #[test]
    fn render_dispatch_confirm_modal() {
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(
                    frame,
                    area,
                    &Modal::Confirm {
                        message: "Delete?".into(),
                        action: ConfirmAction::CancelOrder(OrderId::from_name("id")),
                        confirmed: false,
                    },
                    &mut app,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output: String = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("Confirm"),
            "render() with Modal::Confirm should show Confirm title"
        );
    }

    // ── render_add_symbol ─────────────────────────────────────────────────────

    fn render_add_symbol_to_string(input: &str) -> String {
        let app = make_test_app();
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_add_symbol(frame, area, input, &app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_add_symbol_shows_title() {
        let output = render_add_symbol_to_string("");
        assert!(
            output.contains("Add Symbol"),
            "add-symbol modal should show 'Add Symbol' title"
        );
    }

    #[test]
    fn render_add_symbol_shows_input() {
        let output = render_add_symbol_to_string("MSFT");
        assert!(
            output.contains("MSFT"),
            "add-symbol modal should display the current input"
        );
    }

    #[test]
    fn render_add_symbol_shows_hints() {
        let output = render_add_symbol_to_string("");
        assert!(
            output.contains("Enter"),
            "add-symbol modal should show Enter hint"
        );
        assert!(
            output.contains("Esc"),
            "add-symbol modal should show Esc hint"
        );
    }

    #[test]
    fn render_dispatch_add_symbol_modal() {
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(
                    frame,
                    area,
                    &Modal::AddSymbol {
                        input: "GOOG".into(),
                        watchlist_id: WatchlistId::from_name("wl-1"),
                    },
                    &mut app,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output: String = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("GOOG"),
            "render() with Modal::AddSymbol should display the input symbol"
        );
    }

    // ── render_order_entry bracket section ────────────────────────────────────

    /// Like `render_order_entry_to_string` but tall enough for the bracket legs.
    fn render_order_entry_tall(app: &mut App, state: crate::app::OrderEntryState) -> String {
        let backend = TestBackend::new(120, 60);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                let modal = Modal::OrderEntry(state);
                render(frame, area, &modal, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area().height)
            .map(|row| {
                (0..buffer.area().width)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position { x: col, y: row })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_order_entry_limit_shows_unchecked_bracket_without_legs() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Limit;
        let output = render_order_entry_tall(&mut app, state);
        assert!(output.contains("Bracket order (TP + SL legs)"), "{output}");
        assert!(output.contains("[ ]"), "bracket should be unchecked");
        assert!(
            !output.contains("SL Lmt"),
            "legs hidden when bracket is off"
        );
    }

    #[test]
    fn render_order_entry_market_shows_bracket_checkbox() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Market;
        let output = render_order_entry_tall(&mut app, state);
        assert!(output.contains("Bracket order (TP + SL legs)"), "{output}");
    }

    #[test]
    fn render_order_entry_stop_order_hides_bracket() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Stop;
        state.bracket = true;
        let output = render_order_entry_tall(&mut app, state);
        assert!(!output.contains("Bracket order"), "{output}");
        assert!(!output.contains("SL Lmt"), "{output}");
    }

    #[test]
    fn render_order_entry_bracket_enabled_shows_leg_values() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Limit;
        state.bracket = true;
        state.take_profit_price = "210.50".into();
        state.stop_loss_price = "190.25".into();
        state.stop_loss_limit_price = "189.75".into();
        let output = render_order_entry_tall(&mut app, state);
        assert!(output.contains("[x]"), "bracket should be checked");
        assert!(output.contains("TP $"), "{output}");
        assert!(output.contains("210.50"), "{output}");
        assert!(output.contains("SL $"), "{output}");
        assert!(output.contains("190.25"), "{output}");
        assert!(output.contains("SL Lmt"), "{output}");
        assert!(output.contains("189.75"), "{output}");
    }

    #[test]
    fn render_order_entry_focused_bracket_leg_shows_cursor() {
        use crate::app::{FullOrderType, OrderEntryState, OrderField};
        for field in [
            OrderField::TakeProfit,
            OrderField::StopLoss,
            OrderField::StopLossLimit,
        ] {
            let mut app = make_test_app();
            let mut state = OrderEntryState::new("AAPL".into());
            state.order_type = FullOrderType::Limit;
            state.bracket = true;
            state.focused_field = field;
            let output = render_order_entry_tall(&mut app, state);
            assert!(output.contains('▋'), "focused leg should show cursor");
        }
    }

    #[test]
    fn render_order_entry_focused_bracket_checkbox_renders() {
        use crate::app::{FullOrderType, OrderEntryState, OrderField};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Market;
        state.focused_field = OrderField::Bracket;
        let output = render_order_entry_tall(&mut app, state);
        assert!(output.contains("[ ]"), "{output}");
    }

    // ── render_order_entry additional branches ────────────────────────────────

    #[test]
    fn render_order_entry_market_order_shows_no_price_field() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Market;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            !output.contains("Price"),
            "market order should not show Price field"
        );
    }

    #[test]
    fn render_order_entry_limit_order_shows_price_field() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Limit;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("Price"),
            "limit order should show Price field"
        );
    }

    #[test]
    fn render_order_entry_market_closed_day_shows_warning() {
        use crate::app::OrderEntryState;
        use crate::types::MarketClock;
        let mut app = make_test_app();
        app.clock = Some(MarketClock {
            is_open: false,
            next_open: "2026-01-01T09:30:00Z".into(),
            next_close: "2026-01-01T16:00:00Z".into(),
            timestamp: "2026-01-01T08:00:00Z".into(),
        });
        let mut state = OrderEntryState::new("AAPL".into());
        state.gtc_order = false; // DAY order + market closed → warning
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("Market closed"),
            "should show market-closed warning when market is closed and order is DAY"
        );
    }

    #[test]
    fn render_order_entry_market_closed_gtc_no_warning() {
        use crate::app::OrderEntryState;
        use crate::types::MarketClock;
        let mut app = make_test_app();
        app.clock = Some(MarketClock {
            is_open: false,
            next_open: "2026-01-01T09:30:00Z".into(),
            next_close: "2026-01-01T16:00:00Z".into(),
            timestamp: "2026-01-01T08:00:00Z".into(),
        });
        let mut state = OrderEntryState::new("AAPL".into());
        state.gtc_order = true; // GTC order → no warning even when market closed
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            !output.contains("Market closed"),
            "GTC order should not show market-closed warning"
        );
    }

    #[test]
    fn render_order_entry_shows_buying_power_from_account() {
        use crate::app::OrderEntryState;
        use crate::types::AccountInfo;
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            buying_power: dec!(50000.00),
            ..Default::default()
        });
        let state = OrderEntryState::new("AAPL".into());
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("50000"),
            "order entry should display buying power from account"
        );
    }

    #[test]
    fn render_order_entry_shows_dash_when_no_account() {
        use crate::app::OrderEntryState;
        let mut app = make_test_app();
        app.account = None;
        let state = OrderEntryState::new("TSLA".into());
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("Buying Power"),
            "order entry should show Buying Power label even without account"
        );
    }

    #[test]
    fn render_order_entry_shows_estimated_total_when_filled() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.qty_input = "10".into();
        state.price_input = "150.00".into();
        state.order_type = FullOrderType::Limit;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("1500.00"),
            "order entry should display estimated total (qty × price)"
        );
    }

    #[test]
    fn render_dispatch_order_entry_modal() {
        use crate::app::OrderEntryState;
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                let state = OrderEntryState::new("NVDA".into());
                render(frame, area, &Modal::OrderEntry(state), &mut app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output: String = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("New Order"),
            "render() with Modal::OrderEntry should show 'New Order' title"
        );
    }

    // ── New order type render tests ───────────────────────────────────────────

    #[test]
    fn render_order_entry_stop_order_shows_stop_field() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Stop;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(output.contains("Stop"), "stop order should show Stop field");
        assert!(
            !output.contains("Price "),
            "stop order should not show Limit Price field"
        );
    }

    #[test]
    fn render_order_entry_stop_limit_order_shows_both_price_fields() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::StopLimit;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("Price"),
            "stop-limit should show Price field"
        );
        assert!(output.contains("Stop"), "stop-limit should show Stop field");
    }

    #[test]
    fn render_order_entry_trailing_stop_shows_trail_field() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::TrailingStop;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("Trail"),
            "trailing stop should show Trail field"
        );
    }

    #[test]
    fn render_order_entry_limit_shows_extended_hours() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Limit;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("Ext"),
            "limit order should show Extended Hours field"
        );
    }

    #[test]
    fn render_order_entry_market_does_not_show_extended_hours() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Market;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            !output.contains("Ext"),
            "market order should not show Extended Hours field"
        );
    }

    #[test]
    fn render_order_entry_extended_hours_checked_when_enabled() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Limit;
        state.extended_hours = true;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("[x]"),
            "extended_hours=true should render [x]"
        );
    }

    #[test]
    fn render_order_entry_extended_hours_unchecked_by_default() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Limit;
        state.extended_hours = false;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("[ ]"),
            "extended_hours=false should render [ ]"
        );
    }

    #[test]
    fn render_order_entry_type_row_shows_all_five_types() {
        use crate::app::{FullOrderType, OrderEntryState};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Market;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(output.contains("MARKET"), "should show MARKET type");
        assert!(output.contains("LIMIT"), "should show LIMIT type");
        assert!(output.contains("STOP"), "should show STOP type");
        assert!(output.contains("TRAIL"), "should show TRAIL type");
    }

    #[test]
    fn render_symbol_detail_shows_ohlcv_values_from_snapshot() {
        use crate::types::{Snapshot, SnapshotBar};
        let mut app = make_test_app();
        app.snapshots.insert(
            "AAPL".into(),
            Snapshot {
                daily_bar: Some(SnapshotBar {
                    o: 180.0,
                    h: 195.0,
                    l: 178.0,
                    c: 190.0,
                    v: 1_500_000.0,
                }),
                prev_daily_bar: Some(SnapshotBar {
                    o: 179.0,
                    h: 182.0,
                    l: 177.0,
                    c: 185.0,
                    v: 1_200_000.0,
                }),
                ..Default::default()
            },
        );
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("180"),
            "should display open price from snapshot"
        );
        assert!(
            output.contains("195"),
            "should display high price from snapshot"
        );
        assert!(
            output.contains("178"),
            "should display low price from snapshot"
        );
    }

    #[test]
    fn render_symbol_detail_shows_positive_change_from_snapshot() {
        use crate::types::{Snapshot, SnapshotBar};
        let mut app = make_test_app();
        app.snapshots.insert(
            "AAPL".into(),
            Snapshot {
                daily_bar: Some(SnapshotBar {
                    o: 180.0,
                    h: 195.0,
                    l: 178.0,
                    c: 190.0,
                    v: 1_000_000.0,
                }),
                prev_daily_bar: Some(SnapshotBar {
                    c: 185.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        // 190/185 → +2.70%
        assert!(
            output.contains("+"),
            "positive change should be shown with + sign"
        );
    }

    #[test]
    fn render_symbol_detail_shows_negative_change_from_snapshot() {
        use crate::types::{Snapshot, SnapshotBar};
        let mut app = make_test_app();
        app.snapshots.insert(
            "MSFT".into(),
            Snapshot {
                daily_bar: Some(SnapshotBar {
                    o: 390.0,
                    h: 395.0,
                    l: 382.0,
                    c: 385.0,
                    v: 900_000.0,
                }),
                prev_daily_bar: Some(SnapshotBar {
                    c: 400.0,
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let output = render_symbol_detail_to_string(&mut app, "MSFT");
        // 385/400 → -3.75%
        assert!(
            output.contains("-"),
            "negative change should be shown with - sign"
        );
    }

    #[test]
    fn render_dispatch_symbol_detail_modal() {
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(frame, area, &Modal::SymbolDetail("AAPL".into()), &mut app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output: String = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("AAPL"),
            "render() with Modal::SymbolDetail should display the symbol"
        );
    }

    // ── Helper unit tests ─────────────────────────────────────────────────────

    #[test]
    fn estimate_total_returns_dash_when_qty_zero() {
        use crate::app::OrderEntryState;
        let mut state = OrderEntryState::new("X".into());
        state.qty_input = "0".into();
        state.price_input = "100.0".into();
        assert_eq!(estimate_total(&state), "—");
    }

    #[test]
    fn estimate_total_returns_dash_when_price_zero() {
        use crate::app::OrderEntryState;
        let mut state = OrderEntryState::new("X".into());
        state.qty_input = "5".into();
        state.price_input = "0".into();
        assert_eq!(estimate_total(&state), "—");
    }

    #[test]
    fn estimate_total_computes_correctly() {
        use crate::app::OrderEntryState;
        let mut state = OrderEntryState::new("X".into());
        state.qty_input = "3".into();
        state.price_input = "25.50".into();
        assert_eq!(estimate_total(&state), "$76.50");
    }

    #[test]
    fn estimate_total_returns_dash_when_unparseable() {
        use crate::app::OrderEntryState;
        let mut state = OrderEntryState::new("X".into());
        state.qty_input = "abc".into();
        state.price_input = "100".into();
        assert_eq!(estimate_total(&state), "—");
    }

    #[test]
    fn flag_returns_checkmark_for_true() {
        assert_eq!(flag(true), "✓");
    }

    #[test]
    fn flag_returns_cross_for_false() {
        assert_eq!(flag(false), "✗");
    }

    // ── render_position_detail tests ──────────────────────────────────────────

    fn make_position(symbol: &str) -> crate::types::Position {
        crate::types::Position {
            symbol: symbol.into(),
            qty: dec!(10),
            avg_entry_price: dec!(100.00),
            current_price: dec!(115.00),
            market_value: dec!(1150.00),
            unrealized_pl: dec!(150.00),
            unrealized_plpc: dec!(0.15),
            side: "long".into(),
            asset_class: "us_equity".into(),
        }
    }

    fn render_position_detail_to_string(app: &mut App, symbol: &str) -> String {
        let backend = TestBackend::new(160, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_position_detail(frame, area, symbol, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let width = buffer.area().width as usize;
        let height = buffer.area().height as usize;
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_position_detail_shows_symbol_in_title() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("AAPL"),
            "expected AAPL in title, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_asset_name_when_available() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("AAPL Corp"),
            "expected asset name in title, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_loading_when_no_bars() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        // no entry in intraday_bars → "Loading…"
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("Loading"),
            "expected Loading, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_no_data_when_bars_empty() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.intraday_bars.insert("AAPL".into(), vec![]);
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("No intraday data"),
            "expected no-data message, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_renders_chart_with_bars() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.intraday_bars
            .insert("AAPL".into(), vec![15000, 15100, 15050]);
        let output = render_position_detail_to_string(&mut app, "AAPL");
        // 3 bars → end label is "09:32" (dynamic), start label is "09:30"
        assert!(
            output.contains("09:30") || output.contains("09:32"),
            "expected dynamic chart time labels, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_chart_dynamic_x_axis_label() {
        // 3 bars → bar_time_label(2) = "09:32" (not hardcoded "16:00")
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.intraday_bars
            .insert("AAPL".into(), vec![15000, 15100, 15050]);
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("09:32"),
            "x-axis end label should reflect last bar (09:32), got: {output}"
        );
        assert!(
            !output.contains("16:00"),
            "x-axis end label must not be hardcoded 16:00 for partial data, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_chart_y_axis_labels_show_price_range() {
        // Prices: $150.00, $151.00, $150.50 → y_bounds pads by 0.1%:
        // y_min=149.85, y_max=151.15
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.intraday_bars
            .insert("AAPL".into(), vec![15000, 15100, 15050]);
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("149.85") || output.contains("151.15"),
            "y-axis should display padded price range labels; got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_position_summary() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(output.contains("Qty"), "expected Qty label, got: {output}");
        assert!(
            output.contains("Avg Cost"),
            "expected Avg Cost label, got: {output}"
        );
        assert!(
            output.contains("Mkt Value"),
            "expected Mkt Value label, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_no_position_pane_when_missing() {
        // When the symbol has no position, the position pane is hidden (height=0)
        // and the OHLCV / asset flags sections are still rendered.
        let mut app = make_test_app();
        let output = render_position_detail_to_string(&mut app, "NVDA");
        // Position pane absent → no "Position" block title
        assert!(
            !output.contains("No position data"),
            "hidden pane should not show 'No position data', got: {output}"
        );
        // The rest of the unified modal still renders
        assert!(
            output.contains("NVDA"),
            "symbol should appear in title, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_no_open_orders_when_empty() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("No open orders"),
            "expected no-orders message, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_open_orders_table() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.orders.push(crate::types::Order {
            client_order_id: None,
            id: OrderId::from_name("ord-1"),
            symbol: "AAPL".into(),
            side: "buy".into(),
            qty: Some(dec!(5)),
            notional: None,
            order_type: "limit".into(),
            limit_price: Some(dec!(110.00)),
            stop_price: None,
            status: "new".into(),
            submitted_at: None,
            filled_at: None,
            filled_qty: dec!(0),
            filled_avg_price: None,
            time_in_force: "day".into(),
        });
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("buy"),
            "expected order side 'buy', got: {output}"
        );
        assert!(
            output.contains("Side"),
            "expected Side column header, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_filters_non_open_orders() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        // filled orders should NOT appear in the open-orders pane
        app.orders.push(crate::types::Order {
            client_order_id: None,
            id: OrderId::from_name("ord-filled"),
            symbol: "AAPL".into(),
            side: "buy".into(),
            qty: Some(dec!(5)),
            notional: None,
            order_type: "market".into(),
            limit_price: None,
            stop_price: None,
            status: "filled".into(),
            submitted_at: None,
            filled_at: None,
            filled_qty: dec!(5),
            filled_avg_price: None,
            time_in_force: "day".into(),
        });
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("No open orders"),
            "filled orders should not appear in open-orders pane, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_footer_actions() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("o:Buy"),
            "expected o:Buy in footer, got: {output}"
        );
        assert!(
            output.contains("s:Sell"),
            "expected s:Sell in footer, got: {output}"
        );
        assert!(
            output.contains("Esc:Close"),
            "expected Esc:Close in footer, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_negative_pl_renders_value() {
        let mut app = make_test_app();
        app.positions.push(crate::types::Position {
            symbol: "AAPL".into(),
            qty: dec!(10),
            avg_entry_price: dec!(150.00),
            current_price: dec!(130.00),
            market_value: dec!(1300.00),
            unrealized_pl: dec!(-200.00),
            unrealized_plpc: dec!(-0.133),
            side: "long".into(),
            asset_class: "us_equity".into(),
        });
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("-200.00"),
            "expected negative P/L value in output, got: {output}"
        );
    }

    #[test]
    fn render_position_detail_market_order_shows_mkt() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.orders.push(crate::types::Order {
            client_order_id: None,
            id: OrderId::from_name("ord-mkt"),
            symbol: "AAPL".into(),
            side: "buy".into(),
            qty: Some(dec!(3)),
            notional: None,
            order_type: "market".into(),
            limit_price: None,
            stop_price: None,
            status: "new".into(),
            submitted_at: None,
            filled_at: None,
            filled_qty: dec!(0),
            filled_avg_price: None,
            time_in_force: "day".into(),
        });
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("mkt"),
            "expected 'mkt' for market order with no limit price, got: {output}"
        );
    }

    #[test]
    fn render_dispatch_position_detail_modal() {
        let mut app = make_test_app();
        app.positions.push(make_position("TSLA"));
        let backend = TestBackend::new(160, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(
                    frame,
                    area,
                    &Modal::PositionDetail {
                        symbol: "TSLA".into(),
                    },
                    &mut app,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output: String = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("TSLA"),
            "render() with Modal::PositionDetail should display the symbol"
        );
        assert!(
            app.hit_areas.modal_popup_area.is_some(),
            "render() should set modal_popup_area for PositionDetail"
        );
    }

    // ── Unified layout: position detail gains OHLCV + asset flags ────────────

    #[test]
    fn render_position_detail_shows_ohlcv_labels() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("Price"),
            "position detail should show Price label; got: {output}"
        );
        assert!(
            output.contains("Open"),
            "position detail should show Open label; got: {output}"
        );
        assert!(
            output.contains("High"),
            "position detail should show High label; got: {output}"
        );
        assert!(
            output.contains("Low"),
            "position detail should show Low label; got: {output}"
        );
        assert!(
            output.contains("Volume"),
            "position detail should show Volume label; got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_intraday_label() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("Intraday"),
            "position detail should show Intraday section label; got: {output}"
        );
    }

    #[test]
    fn render_position_detail_shows_watchlist_toggle_in_footer() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("w:+") || output.contains("w:\u{2212}"),
            "position detail footer should include watchlist toggle; got: {output}"
        );
    }

    #[test]
    fn render_position_detail_footer_shows_chart_cursor_hint() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("←→:Chart"),
            "position detail footer should contain crosshair hint; got: {output}"
        );
    }

    #[test]
    fn render_position_detail_crosshair_shows_tooltip() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        app.intraday_bars
            .insert("AAPL".into(), vec![15100, 15200, 15300]);
        app.symbol_detail_crosshair = Some(1);
        let output = render_position_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("09:31"),
            "crosshair tooltip should show bar time; got: {output}"
        );
        assert!(
            output.contains("152.00"),
            "crosshair tooltip should show bar price; got: {output}"
        );
    }

    // ── Unified layout: symbol detail gains position pane when holding ─────────

    #[test]
    fn render_symbol_detail_shows_position_pane_when_holding() {
        let mut app = make_test_app();
        app.positions.push(make_position("AAPL"));
        // Use a larger terminal so the position pane fits within the popup
        let backend = TestBackend::new(160, 50);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_symbol_detail(frame, area, "AAPL", &app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output: String = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            output.contains("Position"),
            "symbol detail should show Position pane when a position is held; got:\n{}",
            output
        );
        assert!(
            output.contains("Qty"),
            "symbol detail Position pane should show Qty; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_no_position_pane_without_holding() {
        let mut app = make_test_app();
        // No position for AAPL
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            !output.contains("No position data"),
            "hidden pane should not emit 'No position data'; got:\n{}",
            output
        );
    }

    // ── PositionDetail crosshair input handler ────────────────────────────────

    fn push_key(app: &mut App, code: crossterm::event::KeyCode) {
        use crossterm::event::{KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
        crate::input::modal::handle_modal_key(
            app,
            KeyEvent {
                code,
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Press,
                state: KeyEventState::NONE,
            },
        );
    }

    #[test]
    fn position_detail_left_initialises_crosshair_at_last_bar() {
        let mut app = make_test_app();
        app.intraday_bars.insert("TSLA".into(), vec![100, 200, 300]);
        app.modal = Some(Modal::PositionDetail {
            symbol: "TSLA".into(),
        });
        push_key(&mut app, crossterm::event::KeyCode::Left);
        assert_eq!(app.symbol_detail_crosshair, Some(2));
    }

    #[test]
    fn position_detail_right_initialises_crosshair_at_first_bar() {
        let mut app = make_test_app();
        app.intraday_bars.insert("TSLA".into(), vec![100, 200, 300]);
        app.modal = Some(Modal::PositionDetail {
            symbol: "TSLA".into(),
        });
        push_key(&mut app, crossterm::event::KeyCode::Right);
        assert_eq!(app.symbol_detail_crosshair, Some(0));
    }

    #[test]
    fn position_detail_esc_clears_active_crosshair_without_closing_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::PositionDetail {
            symbol: "TSLA".into(),
        });
        app.symbol_detail_crosshair = Some(1);
        push_key(&mut app, crossterm::event::KeyCode::Esc);
        assert!(
            app.symbol_detail_crosshair.is_none(),
            "first Esc should clear crosshair"
        );
        assert!(
            matches!(app.modal, Some(Modal::PositionDetail { .. })),
            "modal should remain open after crosshair cleared"
        );
    }

    #[test]
    fn position_detail_second_esc_closes_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::PositionDetail {
            symbol: "TSLA".into(),
        });
        // No crosshair → first Esc closes
        push_key(&mut app, crossterm::event::KeyCode::Esc);
        assert!(
            app.modal.is_none(),
            "Esc with no crosshair should close modal"
        );
    }

    // ── render_symbol_detail: quote price edge cases ──────────────────────────

    #[test]
    fn render_symbol_detail_with_ask_only_shows_ask_price() {
        use crate::types::Quote;
        let mut app = make_test_app();
        app.quotes.insert(
            "AAPL".into(),
            Quote {
                symbol: "AAPL".into(),
                ap: Some(200.00),
                bp: None,
                ..Default::default()
            },
        );
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("200.00"),
            "should display ask price when only ap is set; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_with_bid_only_shows_bid_price() {
        use crate::types::Quote;
        let mut app = make_test_app();
        app.quotes.insert(
            "AAPL".into(),
            Quote {
                symbol: "AAPL".into(),
                ap: None,
                bp: Some(199.50),
                ..Default::default()
            },
        );
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("199.50"),
            "should display bid price when only bp is set; got:\n{}",
            output
        );
    }

    #[test]
    fn render_ohlcv_section_shows_dash_when_both_ap_and_bp_none() {
        use crate::types::Quote;
        let mut app = make_test_app();
        app.quotes.insert(
            "AAPL".into(),
            Quote {
                symbol: "AAPL".into(),
                ap: None,
                bp: None,
                ..Default::default()
            },
        );
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("Price"),
            "Price label should still appear; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_change_when_prev_close_is_zero_shows_zero_percent() {
        use crate::types::{Snapshot, SnapshotBar};
        let mut app = make_test_app();
        app.snapshots.insert(
            "AAPL".into(),
            Snapshot {
                daily_bar: Some(SnapshotBar {
                    o: 100.0,
                    h: 110.0,
                    l: 90.0,
                    c: 105.0,
                    v: 500_000.0,
                }),
                prev_daily_bar: Some(SnapshotBar {
                    c: 0.0, // prev close = 0 → guard branch
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        // When prev_daily_bar.c == 0, change_pct is set to 0.0 → renders "+0.00%"
        assert!(
            output.contains("0.00"),
            "zero prev close should render 0.00% change; got:\n{}",
            output
        );
    }

    // ── render_symbol_detail: asset flags ────────────────────────────────────

    #[test]
    fn render_symbol_detail_shows_checkmark_for_true_asset_flags() {
        let mut app = make_test_app();
        // make_watchlist uses make_asset which sets all flags to true
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains('✓'),
            "should show ✓ for true asset flags; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_shows_cross_for_false_asset_flags() {
        use crate::types::{Asset, Watchlist};
        let mut app = make_test_app();
        app.watchlist = Some(Watchlist {
            id: WatchlistId::from_name("wl-1"),
            name: "Test".into(),
            assets: vec![Asset {
                id: AssetId::from_name("id-AAPL"),
                symbol: "AAPL".into(),
                name: "Apple Inc".into(),
                exchange: "NASDAQ".into(),
                asset_class: "us_equity".into(),
                tradable: false,
                shortable: false,
                fractionable: false,
                easy_to_borrow: false,
            }],
        });
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains('✗'),
            "should show ✗ for false asset flags; got:\n{}",
            output
        );
    }

    #[test]
    fn render_symbol_detail_shows_exchange_and_class_from_asset() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(
            output.contains("NASDAQ"),
            "should show exchange from asset; got:\n{}",
            output
        );
        assert!(
            output.contains("us_equity"),
            "should show asset_class from asset; got:\n{}",
            output
        );
    }

    // ── render_order_entry: trailing stop trail unit label ────────────────────

    #[test]
    fn render_order_entry_trailing_stop_percent_shows_percent_unit() {
        use crate::app::{FullOrderType, OrderEntryState, TrailType};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::TrailingStop;
        state.trail_type = TrailType::Percent;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("Trail%"),
            "TrailingStop with Percent trail type should show Trail% label; got:\n{}",
            output
        );
    }

    #[test]
    fn render_order_entry_trailing_stop_price_shows_dollar_unit() {
        use crate::app::{FullOrderType, OrderEntryState, TrailType};
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::TrailingStop;
        state.trail_type = TrailType::Price;
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("Trail$"),
            "TrailingStop with Price trail type should show Trail$ label; got:\n{}",
            output
        );
    }

    // ── render_order_entry: ext hours active suppresses market-closed warning ─

    #[test]
    fn render_order_entry_limit_ext_hours_pre_market_no_warning() {
        use crate::app::{FullOrderType, OrderEntryState};
        use crate::types::MarketClock;
        let mut app = make_test_app();
        // Pre-market: 2h before 09:30 ET
        app.clock = Some(MarketClock {
            is_open: false,
            next_open: "2026-05-13T13:30:00Z".into(),
            next_close: "2026-05-13T20:00:00Z".into(),
            timestamp: "2026-05-13T11:30:00Z".into(),
        });
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Limit;
        state.extended_hours = true;
        state.gtc_order = false; // DAY order — without ext_hours would trigger warning
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            !output.contains("Market closed"),
            "Limit + ext_hours + pre-market should NOT show market-closed warning; got:\n{}",
            output
        );
    }

    // ── render_confirm: hit area is set ───────────────────────────────────────

    #[test]
    fn render_confirm_sets_modal_confirm_buttons_hit_area() {
        let mut app = make_test_app();
        let backend = ratatui::backend::TestBackend::new(120, 40);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_confirm(
                    frame,
                    area,
                    "Cancel?",
                    &ConfirmAction::CancelOrder(OrderId::from_name("id")),
                    false,
                    &mut app,
                );
            })
            .unwrap();
        assert!(
            app.hit_areas.modal_confirm_buttons.is_some(),
            "render_confirm should set modal_confirm_buttons hit area"
        );
    }

    // ── render_confirm_remove_watchlist: hit area is set ─────────────────────

    #[test]
    fn render_confirm_remove_watchlist_sets_modal_confirm_buttons_hit_area() {
        let mut app = make_test_app();
        let backend = ratatui::backend::TestBackend::new(120, 40);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_confirm_remove_watchlist(frame, area, "AAPL", &mut app);
            })
            .unwrap();
        assert!(
            app.hit_areas.modal_confirm_buttons.is_some(),
            "render_confirm_remove_watchlist should set modal_confirm_buttons hit area"
        );
    }

    // ── render_set_alert tests ───────────────────────────────────────────────

    fn render_set_alert_to_string(
        app: &mut App,
        symbol: &str,
        above_input: &str,
        below_input: &str,
        focused: &AlertField,
    ) -> String {
        let backend = TestBackend::new(120, 50);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_set_alert(frame, area, symbol, above_input, below_input, focused, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let width = buffer.area().width as usize;
        let height = buffer.area().height as usize;
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_set_alert_shows_fields_above_focused() {
        let mut app = make_test_app();
        let output =
            render_set_alert_to_string(&mut app, "AAPL", "180.5", "170.0", &AlertField::Above);
        assert!(output.contains("Set Alert — AAPL"));
        assert!(output.contains("Above  $180.5▋"));
        assert!(output.contains("Below  $170.0"));
        assert!(output.contains("Enter:Save  Tab:Switch field  Esc:Cancel"));
    }

    #[test]
    fn render_set_alert_shows_fields_below_focused() {
        let mut app = make_test_app();
        let output =
            render_set_alert_to_string(&mut app, "AAPL", "180.5", "170.0", &AlertField::Below);
        assert!(output.contains("Above  $180.5"));
        assert!(output.contains("Below  $170.0▋"));
    }

    #[test]
    fn render_set_alert_shows_bell_in_title_when_alert_exists() {
        let mut app = make_test_app();
        app.price_alerts.insert(
            "AAPL".to_string(),
            crate::types::PriceAlert {
                above: Some(185.0),
                below: Some(165.0),
                ..Default::default()
            },
        );
        let output = render_set_alert_to_string(&mut app, "AAPL", "", "", &AlertField::Above);
        assert!(output.contains("🔔"));
        assert!(output.contains("Set Alert — AAPL"));
        assert!(output.contains("Active: above $185.00, below $165.00"));
    }

    // ── render_preferences ────────────────────────────────────────────────────

    fn render_preferences_to_string(app: &mut App, state: &PrefsState) -> String {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render_preferences(frame, area, state, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let width = buffer.area().width as usize;
        let height = buffer.area().height as usize;
        (0..height)
            .map(|row| {
                (0..width)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_preferences_shows_title() {
        let app = make_test_app();
        let state = PrefsState::new(&app.prefs);
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("Preferences"),
            "should show Preferences title"
        );
    }

    #[test]
    fn render_preferences_dirty_shows_dot_in_title() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.dirty = true;
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("Preferences ●"),
            "dirty state should show ● in title; got:\n{}",
            output
        );
    }

    #[test]
    fn render_preferences_shows_all_sections_in_sidebar() {
        let app = make_test_app();
        let state = PrefsState::new(&app.prefs);
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        for section in PrefsSection::ALL {
            assert!(
                output.contains(section.label()),
                "sidebar should contain section label '{}'; got:\n{}",
                section.label(),
                output
            );
        }
    }

    #[test]
    fn render_preferences_app_section_shows_fields() {
        let app = make_test_app();
        let state = PrefsState::new(&app.prefs);
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("default_env"),
            "should show default_env field"
        );
        assert!(
            output.contains("refresh_interval_ms"),
            "should show refresh_interval_ms field"
        );
    }

    #[test]
    fn render_preferences_ui_section_shows_fields() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(output.contains("theme"), "should show theme field");
        assert!(
            output.contains("chart_marker"),
            "should show chart_marker field"
        );
        assert!(
            output.contains("show_watchlist"),
            "should show show_watchlist field"
        );
    }

    #[test]
    fn render_preferences_bool_field_shows_checkbox() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Safety;
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("[✓]") || output.contains("[ ]"),
            "bool field should render as checkbox; got:\n{}",
            output
        );
    }

    #[test]
    fn render_preferences_footer_hint_present() {
        let app = make_test_app();
        let state = PrefsState::new(&app.prefs);
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("Ctrl-S:Save"),
            "footer should contain Ctrl-S:Save hint"
        );
    }

    #[test]
    fn render_preferences_footer_app_text_field_shows_edit_hint() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1; // refresh_interval_ms — text edit field
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("Enter:Edit"),
            "App text field hint should say Enter:Edit; got:\n{}",
            output
        );
    }

    #[test]
    fn render_preferences_footer_ui_toggle_field_shows_toggle_hint() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 1; // show_account_panel — bool toggle
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("Toggle"),
            "Ui bool field hint should mention Toggle; got:\n{}",
            output
        );
    }

    #[test]
    fn render_preferences_footer_notifications_text_field_shows_edit_hint() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        state.field_index = 1; // fill_notification_ttl_ms — text edit
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("Enter:Edit"),
            "Notifications text field hint should say Enter:Edit; got:\n{}",
            output
        );
    }

    #[test]
    fn render_preferences_credentials_title_shows_active_env() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("active:"),
            "Credentials pane title should show active env; got:\n{}",
            output
        );
    }

    #[test]
    fn render_preferences_notifications_section() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("fill_notification"),
            "should show fill_notification field"
        );
        assert!(
            output.contains("status_message_ttl"),
            "should show status_message_ttl field"
        );
    }

    #[test]
    fn render_preferences_stream_section() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("reconnect_max_attempts"),
            "should show reconnect_max_attempts"
        );
        assert!(
            output.contains("reconnect_backoff_base_ms"),
            "should show reconnect_backoff_base_ms"
        );
    }

    #[test]
    fn render_preferences_proxy_section() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(output.contains("http"), "should show http field");
        assert!(output.contains("socks5"), "should show socks5 field");
        assert!(output.contains("no_proxy"), "should show no_proxy field");
    }

    #[test]
    fn render_preferences_credentials_section_not_set() {
        let mut app = make_test_app();
        app.config.key = String::new();
        app.config.secret = String::new();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("APCA-API-KEY-ID"),
            "should show key field label"
        );
        assert!(
            output.contains("APCA-API-SECRET"),
            "should show secret field label"
        );
        assert!(
            output.contains("[ not set ]"),
            "should show [ not set ] when no saved creds"
        );
    }

    #[test]
    fn render_preferences_credentials_section_saved_creds_masked() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        // Simulate saved credentials loaded from keychain into state.
        state.live_saved = Some(("MYAPIKEY12345".to_string(), "MYSECRET98765".to_string()));
        state.paper_saved = Some(("PAPKEY12345".to_string(), "PAPSECRET98765".to_string()));
        let output = render_preferences_to_string(&mut app, &state);
        assert!(output.contains('●'), "saved key should be masked with ●");
        assert!(
            !output.contains("MYAPIKEY12345"),
            "plaintext live key must not appear"
        );
        assert!(
            !output.contains("PAPKEY12345"),
            "plaintext paper key must not appear"
        );
    }

    #[test]
    fn render_preferences_credentials_typed_buf_masked_with_asterisks() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.live_key_buf = "NEWLIVEKEY".to_string();
        state.paper_key_buf = "NEWPAPERKEY".to_string();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(output.contains("**"), "typed buf should render as *");
        assert!(
            !output.contains("NEWLIVEKEY"),
            "typed live key must not appear in plaintext"
        );
        assert!(
            !output.contains("NEWPAPERKEY"),
            "typed paper key must not appear in plaintext"
        );
    }

    #[test]
    fn render_preferences_credentials_error_banner_shown() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.cred_error = Some("API Secret is required when updating credentials".to_string());
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("API Secret is required"),
            "should show cred_error message"
        );
    }

    #[test]
    fn render_preferences_credentials_editing_shows_cursor() {
        let mut app = make_test_app();
        app.config.key = String::new();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.field_index = 0;
        state.editing_buf = Some("ABC".to_string());
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains('▋'),
            "cursor block should appear while editing"
        );
        assert!(output.contains("***"), "editing chars should be masked");
    }

    // ── Dropdown overlay render ───────────────────────────────────────────────

    #[test]
    fn render_preferences_with_open_dropdown_shows_options() {
        use crate::app::DropdownState;
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 0; // theme
        state.dropdown = Some(DropdownState::new(
            vec!["default", "dark", "high-contrast"],
            "default",
        ));
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("default") || output.contains("dark"),
            "dropdown overlay should render option text"
        );
    }

    // ── bool_display false branch ─────────────────────────────────────────────

    #[test]
    fn render_preferences_bool_false_shows_unchecked() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.draft.ui.show_watchlist = false;
        let output = render_preferences_to_string(&mut app, &state);
        assert!(output.contains("[ ]"), "false bool should render as [ ]");
    }

    // ── edit_or_value with editing_buf active ─────────────────────────────────

    #[test]
    fn render_preferences_edit_or_value_shows_buf_with_cursor() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1; // refresh_interval_ms
        state.editing_buf = Some("250".to_string());
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("250▋"),
            "edit_or_value should show buf with cursor"
        );
    }

    // ── dropdown_or_value with open dropdown ──────────────────────────────────

    #[test]
    fn render_preferences_dropdown_or_value_shows_selected_with_arrow() {
        use crate::app::DropdownState;
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 0; // theme
        state.dropdown = Some(DropdownState::new(
            vec!["default", "dark", "high-contrast"],
            "dark",
        ));
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("dark ▾"),
            "dropdown_or_value should show selected with ▾"
        );
    }

    // ── Credentials fallback to app.config for active env ─────────────────────

    #[test]
    fn render_preferences_credentials_live_env_shows_config_key_as_bullets() {
        use crate::config::AlpacaEnv;
        let mut app = make_test_app();
        app.config.env = AlpacaEnv::Live;
        app.config.key = "LIVEKEY123".to_string();
        app.config.secret = "LIVESECRET456".to_string();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        // No live_saved set — falls back to app.config.key for the live env
        let output = render_preferences_to_string(&mut app, &state);
        assert!(output.contains('●'), "live env key should render as ●");
        assert!(
            !output.contains("LIVEKEY123"),
            "plaintext key must not appear"
        );
    }

    #[test]
    fn render_preferences_credentials_inactive_env_shows_not_set() {
        use crate::config::AlpacaEnv;
        let mut app = make_test_app();
        // Active env is Paper, so Live fields have no source → [ not set ]
        app.config.env = AlpacaEnv::Paper;
        app.config.key = "PAPERKEY".to_string();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        // live_saved is None and env != Live → live key shows [ not set ]
        let output = render_preferences_to_string(&mut app, &state);
        assert!(
            output.contains("[ not set ]"),
            "inactive env live key should show [ not set ]"
        );
    }

    // ── render dispatch covers Preferences variant ────────────────────────────

    #[test]
    fn render_modal_dispatches_preferences() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut app = make_test_app();
        let state = PrefsState::new(&app.prefs);
        app.modal = Some(Modal::Preferences(state));
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                if let Some(modal) = &app.modal.clone() {
                    render(frame, area, modal, &mut app);
                }
            })
            .unwrap();
        // If we got here without panic, the Preferences dispatch path executed.
    }

    // ── render_confirm_account_toggle tests ──────────────────────────────────

    fn render_account_toggle_to_string(target: AlpacaEnv) -> (String, App) {
        let mut app = make_test_app();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(
                    frame,
                    area,
                    &Modal::ConfirmAccountToggle { target },
                    &mut app,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let output = (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        (output, app)
    }

    #[test]
    fn render_account_toggle_to_paper_shows_title_target_and_buttons() {
        let (output, _) = render_account_toggle_to_string(AlpacaEnv::Paper);
        assert!(output.contains("Switch Account"), "got: {output}");
        assert!(output.contains("Paper Trading"), "got: {output}");
        assert!(output.contains("All pending UI state will be reset"));
        assert!(output.contains("Confirm") && output.contains("Cancel"));
    }

    #[test]
    fn render_account_toggle_to_live_warns_about_real_money() {
        let (output, _) = render_account_toggle_to_string(AlpacaEnv::Live);
        assert!(output.contains("LIVE"), "got: {output}");
        assert!(output.contains("REAL money"), "got: {output}");
    }

    #[test]
    fn render_account_toggle_sets_confirm_buttons_hit_area() {
        let (_, app) = render_account_toggle_to_string(AlpacaEnv::Live);
        assert!(app.hit_areas.modal_confirm_buttons.is_some());
    }

    // ── symbol detail: news section ──────────────────────────────────────────

    fn news_article(headline: &str, source: &str, created_at: &str) -> crate::types::NewsArticle {
        crate::types::NewsArticle {
            headline: headline.into(),
            source: source.into(),
            created_at: created_at.into(),
            url: Some("https://example.com/a".into()),
        }
    }

    fn at(s: &str) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339(s)
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    #[test]
    fn news_age_label_buckets() {
        let now = at("2026-05-12T12:00:00Z");
        assert_eq!(news_age_label("2026-05-12T11:59:30Z", now), "just now");
        assert_eq!(news_age_label("2026-05-12T11:15:00Z", now), "45m ago");
        assert_eq!(news_age_label("2026-05-12T10:00:00Z", now), "2h ago");
        assert_eq!(news_age_label("2026-05-09T12:00:00Z", now), "3d ago");
    }

    #[test]
    fn news_age_label_future_timestamp_is_just_now() {
        let now = at("2026-05-12T12:00:00Z");
        assert_eq!(news_age_label("2026-05-12T12:05:00Z", now), "just now");
    }

    #[test]
    fn news_age_label_invalid_timestamp_is_empty() {
        assert_eq!(news_age_label("not a date", at("2026-05-12T12:00:00Z")), "");
    }

    #[test]
    fn truncate_with_ellipsis_cuts_only_when_needed() {
        assert_eq!(truncate_with_ellipsis("short", 10), "short");
        assert_eq!(truncate_with_ellipsis("exactly10!", 10), "exactly10!");
        assert_eq!(
            truncate_with_ellipsis("this is far too long", 8),
            "this is…"
        );
    }

    #[test]
    fn render_symbol_detail_news_shows_fetching_before_data_arrives() {
        let mut app = make_test_app();
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(output.contains("News"), "got: {output}");
        assert!(output.contains("Fetching headlines"), "got: {output}");
    }

    #[test]
    fn render_symbol_detail_news_shows_unavailable_after_failure() {
        let mut app = make_test_app();
        app.news_failed.insert("AAPL".into());
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(output.contains("News unavailable"), "got: {output}");
    }

    #[test]
    fn render_symbol_detail_news_shows_empty_state() {
        let mut app = make_test_app();
        app.news_cache.insert("AAPL".into(), vec![]);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(output.contains("No recent news"), "got: {output}");
    }

    #[test]
    fn render_symbol_detail_news_lists_headlines_with_source_and_marks_selection() {
        let mut app = make_test_app();
        let recent = (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339();
        app.news_cache.insert(
            "AAPL".into(),
            vec![
                news_article("Apple beats estimates", "Reuters", &recent),
                news_article("iPhone supply update", "Bloomberg", &recent),
            ],
        );
        app.news_selected = 1;
        let output = render_symbol_detail_to_string(&mut app, "AAPL");

        assert!(output.contains("Apple beats estimates"), "got: {output}");
        assert!(output.contains("Reuters"), "got: {output}");
        assert!(output.contains("2h ago"), "got: {output}");
        assert!(output.contains("j/k:Scroll"), "got: {output}");
        let selected_line = output
            .lines()
            .find(|l| l.contains("iPhone supply update"))
            .expect("selected headline rendered");
        assert!(selected_line.contains('▸'), "got: {selected_line}");
        let other_line = output
            .lines()
            .find(|l| l.contains("Apple beats estimates"))
            .expect("other headline rendered");
        assert!(!other_line.contains('▸'), "got: {other_line}");
    }

    #[test]
    fn render_symbol_detail_news_scrolls_to_keep_selection_visible() {
        let mut app = make_test_app();
        let articles: Vec<_> = (0..30)
            .map(|i| {
                news_article(
                    &format!("Headline number {i:02}"),
                    "src",
                    "2026-05-12T12:00:00Z",
                )
            })
            .collect();
        app.news_cache.insert("AAPL".into(), articles);
        app.news_selected = 29;
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(output.contains("Headline number 29"), "got: {output}");
        assert!(
            !output.contains("Headline number 00"),
            "top of the list should have scrolled out"
        );
    }

    #[test]
    fn render_symbol_detail_news_truncates_long_headlines_to_fit() {
        let mut app = make_test_app();
        app.news_cache.insert(
            "AAPL".into(),
            vec![news_article(
                &"word ".repeat(80),
                "Reuters",
                "2026-05-12T12:00:00Z",
            )],
        );
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        assert!(output.contains('…'), "got: {output}");
    }

    #[test]
    fn render_symbol_detail_news_omits_meta_when_source_and_age_are_unknown() {
        let mut app = make_test_app();
        let mut article = news_article("Bare headline", "", "not a timestamp");
        article.url = None;
        app.news_cache.insert("AAPL".into(), vec![article]);
        let output = render_symbol_detail_to_string(&mut app, "AAPL");
        let line = output
            .lines()
            .find(|l| l.contains("Bare headline"))
            .expect("headline rendered");
        assert!(
            !line.contains('('),
            "no source/age means no suffix, got: {line}"
        );
    }

    #[test]
    fn render_news_section_with_no_list_height_draws_nothing_and_does_not_panic() {
        let mut app = make_test_app();
        app.news_cache.insert(
            "AAPL".into(),
            vec![news_article("Hidden", "src", "2026-05-12T12:00:00Z")],
        );
        let backend = TestBackend::new(60, 5);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let label = Rect::new(0, 0, 60, 1);
                let list = Rect::new(0, 1, 60, 0);
                render_news_section(frame, label, list, "AAPL", &app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let text: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("News"), "label row still renders");
        assert!(!text.contains("Hidden"), "no list rows when height is 0");
    }

    // ── bulk import modal ────────────────────────────────────────────────────

    fn render_bulk_import_to_string(app: &mut App, input: &str) -> String {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(
                    frame,
                    area,
                    &Modal::BulkImport {
                        input: input.into(),
                        watchlist_id: WatchlistId::from_name("wl"),
                    },
                    app,
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area().height as usize)
            .map(|row| {
                (0..buffer.area().width as usize)
                    .map(|col| {
                        buffer
                            .cell(ratatui::layout::Position {
                                x: col as u16,
                                y: row as u16,
                            })
                            .map(|c| c.symbol().to_string())
                            .unwrap_or_default()
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn render_bulk_import_shows_title_hint_and_footer() {
        let mut app = make_test_app();
        let output = render_bulk_import_to_string(&mut app, "");
        assert!(output.contains("Import Symbols"), "got: {output}");
        assert!(output.contains("one per line"), "got: {output}");
        assert!(output.contains("Enter:Import"), "got: {output}");
        assert!(output.contains("0 new"), "got: {output}");
    }

    #[test]
    fn render_bulk_import_shows_typed_text_and_a_live_tally() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        let output = render_bulk_import_to_string(&mut app, "AAPL, TSLA\nGOOG\n$$");
        assert!(output.contains("TSLA"), "got: {output}");
        assert!(output.contains("GOOG"), "got: {output}");
        assert!(
            output.contains("2 new · 1 duplicate · 1 invalid"),
            "got: {output}"
        );
    }

    #[test]
    fn render_help_lists_import_export_keys() {
        let output = render_help_to_string();
        assert!(output.contains("Import / export"), "got: {output}");
    }

    #[test]
    fn render_help_lists_the_positions_export_key() {
        let output = render_help_to_string();
        assert!(output.contains("Export positions"), "got: {output}");
    }

    #[test]
    fn render_help_lists_the_watchlist_cycling_keys() {
        let output = render_help_to_string();
        assert!(
            output.contains("Previous / next watchlist"),
            "got: {output}"
        );
    }

    // ── pre-flight warning overlay ───────────────────────────────────────────

    #[test]
    fn warnings_are_drawn_over_the_form_with_how_to_proceed() {
        use crate::app::OrderEntryState;
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.warnings = vec!["3 day trades in the last 5 business days".into()];
        let output = render_order_entry_to_string(&mut app, state);
        assert!(output.contains("Check before submitting"), "{output}");
        assert!(output.contains("⚠ 3 day trades"), "{output}");
        assert!(output.contains("Enter: submit anyway"), "{output}");
        assert!(output.contains("Esc: back to the order"), "{output}");
    }

    #[test]
    fn no_overlay_is_drawn_without_warnings() {
        use crate::app::OrderEntryState;
        let mut app = make_test_app();
        let output = render_order_entry_to_string(&mut app, OrderEntryState::new("AAPL".into()));
        assert!(!output.contains("Check before submitting"));
        assert!(output.contains("Submit Order"));
    }

    #[test]
    fn long_warnings_wrap_and_stay_fully_visible() {
        use crate::app::OrderEntryState;
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        let long = "Account is flagged as a pattern day trader with equity $12345.67 under $25,000 — a same-day round trip may be rejected or restrict the account";
        state.warnings = vec![
            long.into(),
            "Estimated total $20000.00 exceeds buying power".into(),
        ];
        let output = render_order_entry_to_string(&mut app, state);
        assert!(
            output.contains("restrict the account"),
            "tail was cut:\n{output}"
        );
        assert!(output.contains("Estimated total"), "{output}");
        assert!(output.contains("Enter: submit anyway"), "{output}");
    }

    #[test]
    fn the_warning_overlay_survives_a_tiny_terminal() {
        use crate::app::OrderEntryState;
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.warnings = vec!["a warning".into()];
        let backend = TestBackend::new(24, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                render(frame, area, &Modal::OrderEntry(state), &mut app);
            })
            .unwrap();
    }

    #[test]
    fn render_preferences_stream_section_shows_the_data_feed() {
        let app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.draft.stream.data_feed = crate::config::DataFeed::Sip;
        let mut app = make_test_app();
        let output = render_preferences_to_string(&mut app, &state);
        assert!(output.contains("data_feed"), "{output}");
        assert!(output.contains("sip"), "{output}");
    }
}
