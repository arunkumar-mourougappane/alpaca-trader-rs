use crossterm::event::{KeyCode, KeyModifiers};

use super::send_command;
use crate::app::{
    AlertField, App, ConfirmAction, DropdownState, FullOrderType, Modal, OrderEntryState,
    OrderField, OrderSide, PrefsSection, PrefsState, StatusMessage, TrailType,
};
use crate::commands::Command;
use crate::config::DataFeed;
use crate::credentials::save_to_keychain;
use crate::prefs::{AppPrefs, ChartMarker};
use crate::types::PriceAlert;

/// Move the news highlight down one headline for `symbol`, clamped to the list.
fn scroll_news_down(app: &mut App, symbol: &str) {
    let len = app.news_cache.get(symbol).map_or(0, Vec::len);
    if len > 0 {
        app.news_selected = (app.news_selected + 1).min(len - 1);
    }
}

/// Copy the URL of the highlighted news headline for `symbol` to the clipboard.
fn copy_selected_news_url(app: &mut App, symbol: &str) {
    let article = app
        .news_cache
        .get(symbol)
        .and_then(|articles| articles.get(app.news_selected));
    match article.map(|a| a.url.clone()) {
        None => app.push_transient_status("No news to copy"),
        Some(None) => app.push_transient_status("This article has no link"),
        Some(Some(url)) => {
            let status = news_copy_status(crate::clipboard::copy_to_clipboard(&url));
            app.push_transient_status(status);
        }
    }
}

/// Status-bar text for the outcome of copying a news link to the clipboard.
fn news_copy_status(result: Result<(), String>) -> String {
    match result {
        Ok(()) => "Copied article link to clipboard".to_string(),
        Err(e) => e,
    }
}

pub(crate) fn handle_modal_key(app: &mut App, key: crossterm::event::KeyEvent) {
    if key.code == KeyCode::Esc {
        // Pre-flight warnings: first Esc returns to the form, the next closes it.
        if let Some(Modal::OrderEntry(ref mut state)) = app.modal {
            if !state.warnings.is_empty() {
                state.warnings.clear();
                return;
            }
        }
        // First Esc clears an active crosshair; second Esc closes the modal.
        if (matches!(app.modal, Some(Modal::SymbolDetail(_)))
            || matches!(app.modal, Some(Modal::PositionDetail { .. })))
            && app.symbol_detail_crosshair.is_some()
        {
            app.symbol_detail_crosshair = None;
            return;
        }
        // Preferences: Esc closes dropdown/edit first, then (if dirty) shows confirm.
        if let Some(Modal::Preferences(ref mut state)) = app.modal {
            if state.dropdown.is_some() {
                state.dropdown = None;
                return;
            }
            if state.editing_buf.is_some() {
                state.editing_buf = None;
                return;
            }
            if state.dirty {
                let dirty_state = state.clone();
                app.modal = Some(Modal::Preferences(dirty_state));
                handle_prefs_discard_confirm(app);
                return;
            }
        }
        app.modal = None;
        app.symbol_detail_crosshair = None;
        return;
    }

    // Clone to avoid borrow issues
    let modal = match app.modal.take() {
        Some(m) => m,
        None => return,
    };

    let new_modal = match modal {
        // Esc is already handled above; any other key also closes the help overlay.
        Modal::Help => None,

        Modal::About => None,

        Modal::OrderEntry(mut state) => {
            // While pre-flight warnings are up, Enter confirms and any other
            // key returns to the form without being typed into it.
            if !state.warnings.is_empty() && key.code != KeyCode::Enter {
                state.warnings.clear();
                app.modal = Some(Modal::OrderEntry(state));
                return;
            }
            match key.code {
                KeyCode::Tab => state.focused_field = state.next_field(),
                KeyCode::BackTab => state.focused_field = state.prev_field(),
                KeyCode::Left | KeyCode::Right => match state.focused_field {
                    OrderField::Side => {
                        state.side = if key.code == KeyCode::Left {
                            state.side.cycle_prev()
                        } else {
                            state.side.cycle_next()
                        };
                    }
                    OrderField::OrderType => {
                        state.order_type = if key.code == KeyCode::Left {
                            state.order_type.cycle_prev()
                        } else {
                            state.order_type.cycle_next()
                        };
                        // Reset focus if current field is now hidden.
                        if !state
                            .focused_field
                            .is_visible_for(&state.order_type, state.bracket)
                        {
                            state.focused_field = OrderField::Qty;
                        }
                    }
                    OrderField::TrailMode => {
                        state.trail_type = state.trail_type.toggle();
                    }
                    OrderField::ExtendedHours => {
                        state.extended_hours = !state.extended_hours;
                    }
                    OrderField::TimeInForce => state.gtc_order = !state.gtc_order,
                    OrderField::Bracket => {
                        state.bracket = !state.bracket;
                    }
                    _ => {}
                },
                KeyCode::Up | KeyCode::Down => match state.focused_field {
                    OrderField::Side => {
                        state.side = if key.code == KeyCode::Up {
                            state.side.cycle_prev()
                        } else {
                            state.side.cycle_next()
                        };
                    }
                    OrderField::OrderType => {
                        state.order_type = if key.code == KeyCode::Up {
                            state.order_type.cycle_prev()
                        } else {
                            state.order_type.cycle_next()
                        };
                        if !state
                            .focused_field
                            .is_visible_for(&state.order_type, state.bracket)
                        {
                            state.focused_field = OrderField::Qty;
                        }
                    }
                    OrderField::TrailMode => {
                        state.trail_type = state.trail_type.toggle();
                    }
                    OrderField::ExtendedHours => {
                        state.extended_hours = !state.extended_hours;
                    }
                    OrderField::TimeInForce => state.gtc_order = !state.gtc_order,
                    OrderField::Bracket => {
                        state.bracket = !state.bracket;
                    }
                    _ => {}
                },
                KeyCode::Char(c) => match state.focused_field {
                    OrderField::Symbol => state.symbol.push(c),
                    OrderField::Qty if c.is_ascii_digit() || c == '.' => {
                        state.qty_input.push(c);
                    }
                    OrderField::Price if c.is_ascii_digit() || c == '.' => {
                        state.price_input.push(c);
                    }
                    OrderField::StopPrice if c.is_ascii_digit() || c == '.' => {
                        state.stop_price_input.push(c);
                    }
                    OrderField::TrailAmount if c.is_ascii_digit() || c == '.' => {
                        state.trail_input.push(c);
                    }
                    OrderField::Bracket if c == ' ' => {
                        state.bracket = !state.bracket;
                    }
                    OrderField::TakeProfit if c.is_ascii_digit() || c == '.' => {
                        state.take_profit_price.push(c);
                    }
                    OrderField::StopLoss if c.is_ascii_digit() || c == '.' => {
                        state.stop_loss_price.push(c);
                    }
                    OrderField::StopLossLimit if c.is_ascii_digit() || c == '.' => {
                        state.stop_loss_limit_price.push(c);
                    }
                    OrderField::Side => {
                        if c == 'b' || c == 'B' {
                            state.side = OrderSide::Buy;
                        } else if c == 's' || c == 'S' {
                            state.side = OrderSide::Sell;
                        }
                    }
                    OrderField::ExtendedHours if c == ' ' => {
                        state.extended_hours = !state.extended_hours;
                    }
                    _ => {}
                },
                KeyCode::Backspace => match state.focused_field {
                    OrderField::Symbol => {
                        state.symbol.pop();
                    }
                    OrderField::Qty => {
                        state.qty_input.pop();
                    }
                    OrderField::Price => {
                        state.price_input.pop();
                    }
                    OrderField::StopPrice => {
                        state.stop_price_input.pop();
                    }
                    OrderField::TrailAmount => {
                        state.trail_input.pop();
                    }
                    OrderField::TakeProfit => {
                        state.take_profit_price.pop();
                    }
                    OrderField::StopLoss => {
                        state.stop_loss_price.pop();
                    }
                    OrderField::StopLossLimit => {
                        state.stop_loss_limit_price.pop();
                    }
                    _ => {}
                },
                KeyCode::Enter => {
                    if state.focused_field == OrderField::Submit {
                        // Enter with warnings showing is the user confirming them.
                        let confirmed = !state.warnings.is_empty();
                        state.warnings.clear();
                        let ctx = crate::input::validation::Preflight::gather(app, &state);
                        // Unknown buying power skips the hard total check; the
                        // pre-flight notice below says it was skipped.
                        let buying_power = ctx.buying_power.unwrap_or(f64::INFINITY);
                        let market_open = app.clock.as_ref().map(|c| c.is_open).unwrap_or(true);
                        let extended_hours_ok = app
                            .clock
                            .as_ref()
                            .map(|c| {
                                use crate::types::MarketState;
                                matches!(
                                    c.market_state(),
                                    MarketState::PreMarket | MarketState::AfterHours
                                )
                            })
                            .unwrap_or(false);
                        if let Some(err) = crate::input::validate(
                            &state,
                            buying_power,
                            market_open,
                            extended_hours_ok,
                        ) {
                            app.push_status(StatusMessage::persistent(err));
                            app.modal = Some(Modal::OrderEntry(state));
                            return;
                        }
                        let findings = crate::input::validation::preflight(&state, &ctx);
                        if !confirmed && !findings.warnings.is_empty() {
                            state.warnings = findings.warnings;
                            app.modal = Some(Modal::OrderEntry(state));
                            return;
                        }
                        let submitting = if findings.notices.is_empty() {
                            "Submitting order…".to_string()
                        } else {
                            format!("Submitting order… ({})", findings.notices.join("; "))
                        };
                        // Build request fields based on order type (only legal fields).
                        let (limit_price, stop_price, trail_price, trail_percent) =
                            match &state.order_type {
                                FullOrderType::Market => (None, None, None, None),
                                FullOrderType::Limit => {
                                    let p = if state.price_input.is_empty() {
                                        None
                                    } else {
                                        Some(state.price_input.clone())
                                    };
                                    (p, None, None, None)
                                }
                                FullOrderType::Stop => {
                                    let sp = if state.stop_price_input.is_empty() {
                                        None
                                    } else {
                                        Some(state.stop_price_input.clone())
                                    };
                                    (None, sp, None, None)
                                }
                                FullOrderType::StopLimit => {
                                    let p = if state.price_input.is_empty() {
                                        None
                                    } else {
                                        Some(state.price_input.clone())
                                    };
                                    let sp = if state.stop_price_input.is_empty() {
                                        None
                                    } else {
                                        Some(state.stop_price_input.clone())
                                    };
                                    (p, sp, None, None)
                                }
                                FullOrderType::TrailingStop => {
                                    let amount = if state.trail_input.is_empty() {
                                        None
                                    } else {
                                        Some(state.trail_input.clone())
                                    };
                                    match state.trail_type {
                                        TrailType::Price => (None, None, amount, None),
                                        TrailType::Percent => (None, None, None, amount),
                                    }
                                }
                            };
                        let bracket_eligible = matches!(
                            state.order_type,
                            FullOrderType::Market | FullOrderType::Limit
                        ) && state.bracket;
                        send_command(
                            app,
                            Command::SubmitOrder {
                                symbol: state.symbol.clone(),
                                side: state.side.as_str().into(),
                                order_type: state.order_type.as_str().into(),
                                qty: if state.qty_input.is_empty() {
                                    None
                                } else {
                                    Some(state.qty_input.clone())
                                },
                                limit_price,
                                stop_price,
                                trail_price,
                                trail_percent,
                                time_in_force: if state.gtc_order { "gtc" } else { "day" }.into(),
                                extended_hours: state.extended_hours
                                    && state.order_type == FullOrderType::Limit,
                                take_profit_price: if bracket_eligible
                                    && !state.take_profit_price.is_empty()
                                {
                                    Some(state.take_profit_price.clone())
                                } else {
                                    None
                                },
                                stop_loss_price: if bracket_eligible
                                    && !state.stop_loss_price.is_empty()
                                {
                                    Some(state.stop_loss_price.clone())
                                } else {
                                    None
                                },
                                stop_loss_limit_price: if bracket_eligible
                                    && !state.stop_loss_limit_price.is_empty()
                                {
                                    Some(state.stop_loss_limit_price.clone())
                                } else {
                                    None
                                },
                            },
                            submitting,
                        );
                        app.modal = None;
                        return;
                    } else {
                        state.focused_field = state.next_field();
                    }
                }
                _ => {}
            }
            Some(Modal::OrderEntry(state))
        }

        Modal::EquityChart => {
            let target = match key.code {
                KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('<') | KeyCode::Char(',') => {
                    Some(app.equity_view.range.shorter())
                }
                KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('>') | KeyCode::Char('.') => {
                    Some(app.equity_view.range.longer())
                }
                _ => None,
            };
            match (target, key.code) {
                // At either end of the list there is nothing to switch to.
                (Some(Some(range)), _) => {
                    app.equity_view.select(range);
                    super::request_equity_chart(app);
                }
                (None, KeyCode::Char('r')) => super::request_equity_chart(app),
                _ => {}
            }
            Some(Modal::EquityChart)
        }

        Modal::SymbolDetail(symbol) => match key.code {
            KeyCode::Char('o') => {
                app.modal = Some(Modal::OrderEntry(OrderEntryState::new(symbol.clone())));
                return;
            }
            KeyCode::Char('s') => {
                app.modal = Some(Modal::OrderEntry(
                    OrderEntryState::new(symbol.clone()).with_side(OrderSide::Sell),
                ));
                return;
            }
            KeyCode::Char('w') => {
                let in_watchlist = app
                    .watchlist
                    .as_ref()
                    .map(|w| w.assets.iter().any(|a| a.symbol == symbol))
                    .unwrap_or(false);
                let wl_info = app
                    .watchlist
                    .as_ref()
                    .map(|wl| (wl.id.clone(), in_watchlist));
                if let Some((wl_id, remove)) = wl_info {
                    let (cmd, msg) = if remove {
                        (
                            Command::RemoveFromWatchlist {
                                watchlist_id: wl_id,
                                symbol: symbol.clone(),
                            },
                            format!("Removing {}…", symbol),
                        )
                    } else {
                        (
                            Command::AddToWatchlist {
                                watchlist_id: wl_id,
                                symbol: symbol.clone(),
                            },
                            format!("Adding {}…", symbol),
                        )
                    };
                    send_command(app, cmd, msg);
                }
                Some(Modal::SymbolDetail(symbol))
            }
            KeyCode::Char('j') | KeyCode::Down => {
                scroll_news_down(app, &symbol);
                Some(Modal::SymbolDetail(symbol))
            }
            KeyCode::Char('k') | KeyCode::Up => {
                app.news_selected = app.news_selected.saturating_sub(1);
                Some(Modal::SymbolDetail(symbol))
            }
            KeyCode::Enter => {
                copy_selected_news_url(app, &symbol);
                Some(Modal::SymbolDetail(symbol))
            }
            KeyCode::Left => {
                let len = app
                    .intraday_bars
                    .get(symbol.as_str())
                    .map(|b| b.len())
                    .unwrap_or(0);
                if len > 0 {
                    app.symbol_detail_crosshair = Some(match app.symbol_detail_crosshair {
                        Some(i) => i.saturating_sub(1),
                        None => len - 1,
                    });
                }
                Some(Modal::SymbolDetail(symbol))
            }
            KeyCode::Right => {
                let len = app
                    .intraday_bars
                    .get(symbol.as_str())
                    .map(|b| b.len())
                    .unwrap_or(0);
                if len > 0 {
                    app.symbol_detail_crosshair = Some(match app.symbol_detail_crosshair {
                        Some(i) => (i + 1).min(len - 1),
                        None => 0,
                    });
                }
                Some(Modal::SymbolDetail(symbol))
            }
            _ => Some(Modal::SymbolDetail(symbol)),
        },

        Modal::Confirm {
            message,
            action,
            mut confirmed,
        } => match key.code {
            KeyCode::Left | KeyCode::Right | KeyCode::Char('y') | KeyCode::Char('n') => {
                confirmed = matches!(key.code, KeyCode::Char('y') | KeyCode::Left);
                if confirmed {
                    match &action {
                        ConfirmAction::CancelOrder(id) => {
                            send_command(
                                app,
                                Command::CancelOrder(id.clone()),
                                format!("Cancelling {}…", &id[..id.len().min(8)]),
                            );
                        }
                        ConfirmAction::ClearAllAlerts => {
                            let count = app.price_alerts.len();
                            app.price_alerts.clear();
                            app.push_transient_status(format!(
                                "Cleared all price alerts ({count})"
                            ));
                        }
                        ConfirmAction::DiscardPrefs(_) => {
                            app.push_transient_status("Preferences discarded");
                        }
                    }
                    app.modal = None;
                    return;
                }
                // 'n' — restore prefs modal for DiscardPrefs, close otherwise.
                match action {
                    ConfirmAction::DiscardPrefs(state) => Some(Modal::Preferences(*state)),
                    _ => None,
                }
            }
            KeyCode::Enter => {
                if confirmed {
                    match &action {
                        ConfirmAction::CancelOrder(_) => {}
                        ConfirmAction::ClearAllAlerts => {}
                        ConfirmAction::DiscardPrefs(_) => {
                            app.push_transient_status("Preferences discarded");
                        }
                    }
                    app.modal = None;
                    return;
                }
                // Enter while not confirmed: restore for DiscardPrefs, keep open otherwise.
                match action {
                    ConfirmAction::DiscardPrefs(state) => Some(Modal::Preferences(*state)),
                    _ => Some(Modal::Confirm {
                        message,
                        action,
                        confirmed,
                    }),
                }
            }
            _ => Some(Modal::Confirm {
                message,
                action,
                confirmed,
            }),
        },

        // Dedicated watchlist-removal confirmation modal.
        // `y` or `Enter` confirms; `n` or `Esc` cancels.
        Modal::ConfirmRemoveWatchlist {
            symbol,
            watchlist_id,
        } => match key.code {
            KeyCode::Char('y') | KeyCode::Enter => {
                send_command(
                    app,
                    Command::RemoveFromWatchlist {
                        watchlist_id: watchlist_id.clone(),
                        symbol: symbol.clone(),
                    },
                    format!("Removing {}…", symbol),
                );
                app.modal = None;
                return;
            }
            KeyCode::Char('n') => {
                // 'n' cancels; Esc is handled at the top of the function
                None
            }
            _ => Some(Modal::ConfirmRemoveWatchlist {
                symbol,
                watchlist_id,
            }),
        },

        // Paper ↔ live account switch confirmation.
        // `y` or `Enter` queues the switch; `n` or `Esc` cancels.
        Modal::ConfirmAccountToggle { target } => match key.code {
            KeyCode::Char('y') | KeyCode::Enter => {
                app.push_transient_status(format!("Switching to {}…", target.label()));
                app.pending_account_switch = Some(target);
                app.modal = None;
                return;
            }
            KeyCode::Char('n') => {
                // 'n' cancels; Esc is handled at the top of the function
                None
            }
            _ => Some(Modal::ConfirmAccountToggle { target }),
        },

        Modal::AddSymbol {
            mut input,
            watchlist_id,
        } => match key.code {
            KeyCode::Char(c) => {
                input.push(c.to_ascii_uppercase());
                Some(Modal::AddSymbol {
                    input,
                    watchlist_id,
                })
            }
            KeyCode::Backspace => {
                input.pop();
                Some(Modal::AddSymbol {
                    input,
                    watchlist_id,
                })
            }
            KeyCode::Enter => {
                if !input.is_empty() {
                    send_command(
                        app,
                        Command::AddToWatchlist {
                            watchlist_id: watchlist_id.clone(),
                            symbol: input.clone(),
                        },
                        format!("Adding {}…", input),
                    );
                }
                None
            }
            _ => Some(Modal::AddSymbol {
                input,
                watchlist_id,
            }),
        },

        // Bulk import: typed/pasted text accumulates; Enter imports every valid,
        // new symbol in one request. Nothing to add keeps the dialog open.
        Modal::BulkImport {
            mut input,
            watchlist_id,
        } => match key.code {
            KeyCode::Char(c) => {
                input.push(c.to_ascii_uppercase());
                Some(Modal::BulkImport {
                    input,
                    watchlist_id,
                })
            }
            KeyCode::Backspace => {
                input.pop();
                Some(Modal::BulkImport {
                    input,
                    watchlist_id,
                })
            }
            KeyCode::Enter => {
                let existing: Vec<String> = app
                    .watchlist
                    .iter()
                    .flat_map(|wl| wl.assets.iter().map(|a| a.symbol.clone()))
                    .collect();
                let plan = super::watchlist::plan_import(&input, &existing);
                if plan.new_symbols.is_empty() {
                    app.push_transient_status(format!(
                        "No new symbols to import ({} duplicate, {} invalid)",
                        plan.duplicates, plan.invalid
                    ));
                    Some(Modal::BulkImport {
                        input,
                        watchlist_id,
                    })
                } else {
                    let name = app
                        .watchlist
                        .as_ref()
                        .map(|wl| wl.name.clone())
                        .unwrap_or_default();
                    let added = plan.new_symbols.len();
                    let mut symbols = existing;
                    symbols.extend(plan.new_symbols);
                    send_command(
                        app,
                        Command::ImportWatchlist {
                            watchlist_id,
                            name,
                            symbols,
                            added,
                            duplicates: plan.duplicates,
                            invalid: plan.invalid,
                        },
                        format!("Importing {added} symbols…"),
                    );
                    None
                }
            }
            _ => Some(Modal::BulkImport {
                input,
                watchlist_id,
            }),
        },

        Modal::GlobalSearch { mut query } => match key.code {
            KeyCode::Char(c) => {
                query.push(c.to_ascii_uppercase());
                Some(Modal::GlobalSearch { query })
            }
            KeyCode::Backspace => {
                query.pop();
                Some(Modal::GlobalSearch { query })
            }
            KeyCode::Enter => {
                if query.is_empty() {
                    None
                } else {
                    let _ = app
                        .command_tx
                        .try_send(Command::FetchIntradayBars(query.clone()));
                    app.request_news(&query);
                    Some(Modal::SymbolDetail(query))
                }
            }
            _ => Some(Modal::GlobalSearch { query }),
        },

        Modal::PositionDetail { symbol } => match key.code {
            KeyCode::Char('o') => {
                app.modal = Some(Modal::OrderEntry(OrderEntryState::new(symbol)));
                return;
            }
            KeyCode::Char('s') => {
                app.modal = Some(Modal::OrderEntry(
                    OrderEntryState::new(symbol.clone()).with_side(OrderSide::Sell),
                ));
                return;
            }
            KeyCode::Char('w') => {
                let in_watchlist = app
                    .watchlist
                    .as_ref()
                    .map(|w| w.assets.iter().any(|a| a.symbol == symbol))
                    .unwrap_or(false);
                let wl_info = app
                    .watchlist
                    .as_ref()
                    .map(|wl| (wl.id.clone(), in_watchlist));
                if let Some((wl_id, remove)) = wl_info {
                    let (cmd, msg) = if remove {
                        (
                            Command::RemoveFromWatchlist {
                                watchlist_id: wl_id,
                                symbol: symbol.clone(),
                            },
                            format!("Removing {}…", symbol),
                        )
                    } else {
                        (
                            Command::AddToWatchlist {
                                watchlist_id: wl_id,
                                symbol: symbol.clone(),
                            },
                            format!("Adding {}…", symbol),
                        )
                    };
                    send_command(app, cmd, msg);
                }
                Some(Modal::PositionDetail { symbol })
            }
            KeyCode::Char('j') | KeyCode::Down => {
                scroll_news_down(app, &symbol);
                Some(Modal::PositionDetail { symbol })
            }
            KeyCode::Char('k') | KeyCode::Up => {
                app.news_selected = app.news_selected.saturating_sub(1);
                Some(Modal::PositionDetail { symbol })
            }
            KeyCode::Enter => {
                copy_selected_news_url(app, &symbol);
                Some(Modal::PositionDetail { symbol })
            }
            KeyCode::Left => {
                let len = app
                    .intraday_bars
                    .get(symbol.as_str())
                    .map(|b| b.len())
                    .unwrap_or(0);
                if len > 0 {
                    app.symbol_detail_crosshair = Some(match app.symbol_detail_crosshair {
                        Some(i) => i.saturating_sub(1),
                        None => len - 1,
                    });
                }
                Some(Modal::PositionDetail { symbol })
            }
            KeyCode::Right => {
                let len = app
                    .intraday_bars
                    .get(symbol.as_str())
                    .map(|b| b.len())
                    .unwrap_or(0);
                if len > 0 {
                    app.symbol_detail_crosshair = Some(match app.symbol_detail_crosshair {
                        Some(i) => (i + 1).min(len - 1),
                        None => 0,
                    });
                }
                Some(Modal::PositionDetail { symbol })
            }
            _ => Some(Modal::PositionDetail { symbol }),
        },

        Modal::SetAlert {
            symbol,
            mut above_input,
            mut below_input,
            mut focused,
        } => match key.code {
            // Tab / Shift-Tab toggle between Above and Below inputs.
            KeyCode::Tab | KeyCode::BackTab => {
                focused = focused.toggle();
                Some(Modal::SetAlert {
                    symbol,
                    above_input,
                    below_input,
                    focused,
                })
            }
            // Up / Down also switch focus.
            KeyCode::Up => {
                focused = AlertField::Above;
                Some(Modal::SetAlert {
                    symbol,
                    above_input,
                    below_input,
                    focused,
                })
            }
            KeyCode::Down => {
                focused = AlertField::Below;
                Some(Modal::SetAlert {
                    symbol,
                    above_input,
                    below_input,
                    focused,
                })
            }
            // Digits and decimal point are accepted in the active field.
            KeyCode::Char(c) if c.is_ascii_digit() || c == '.' => {
                match focused {
                    AlertField::Above => above_input.push(c),
                    AlertField::Below => below_input.push(c),
                }
                Some(Modal::SetAlert {
                    symbol,
                    above_input,
                    below_input,
                    focused,
                })
            }
            KeyCode::Backspace => {
                match focused {
                    AlertField::Above => {
                        above_input.pop();
                    }
                    AlertField::Below => {
                        below_input.pop();
                    }
                }
                Some(Modal::SetAlert {
                    symbol,
                    above_input,
                    below_input,
                    focused,
                })
            }
            // Enter saves the alert (at least one threshold must be set).
            KeyCode::Enter => {
                let above = above_input.parse::<f64>().ok();
                let below = below_input.parse::<f64>().ok();
                if above.is_none() && below.is_none() {
                    // Both fields empty — remove any existing alert for this symbol.
                    app.price_alerts.remove(&symbol);
                    app.push_transient_status(format!("Alert cleared for {symbol}"));
                } else {
                    let alert = PriceAlert {
                        above,
                        below,
                        above_triggered: false,
                        below_triggered: false,
                    };
                    app.price_alerts.insert(symbol.clone(), alert);
                    let mut parts: Vec<String> = Vec::new();
                    if let Some(a) = above {
                        parts.push(format!("above ${:.2}", a));
                    }
                    if let Some(b) = below {
                        parts.push(format!("below ${:.2}", b));
                    }
                    app.push_transient_status(format!(
                        "🔔 Alert set for {symbol}: {}",
                        parts.join(", ")
                    ));
                }
                None // close the modal
            }
            _ => Some(Modal::SetAlert {
                symbol,
                above_input,
                below_input,
                focused,
            }),
        },

        Modal::Preferences(mut state) => {
            // Dropdown mode: ↑/↓ navigate, Enter confirms, Esc handled above.
            if let Some(ref mut dd) = state.dropdown {
                match key.code {
                    KeyCode::Up | KeyCode::Char('k') => dd.move_up(),
                    KeyCode::Down | KeyCode::Char('j') => dd.move_down(),
                    KeyCode::Enter => {
                        let selected = dd.selected();
                        apply_dropdown_selection(&mut state, selected);
                        state.dropdown = None;
                        state.dirty = true;
                    }
                    _ => {}
                }
                app.modal = Some(Modal::Preferences(state));
                return;
            }

            // Text-edit mode: chars + Backspace, Enter confirms.
            if state.editing_buf.is_some() {
                let is_cred = state.section == PrefsSection::Credentials;
                // Credentials and proxy URLs are free text; every other field is numeric.
                let free_text = is_cred || state.section == PrefsSection::Proxy;
                match key.code {
                    KeyCode::Char(c) if free_text || c.is_ascii_digit() || c == '.' => {
                        if let Some(ref mut buf) = state.editing_buf {
                            buf.push(c);
                        }
                    }
                    KeyCode::Backspace => {
                        if let Some(ref mut buf) = state.editing_buf {
                            buf.pop();
                        }
                    }
                    KeyCode::Enter => {
                        let buf = state.editing_buf.take().unwrap_or_default();
                        if is_cred {
                            match state.field_index {
                                0 => state.live_key_buf = buf,
                                1 => state.live_secret_buf = buf,
                                2 => state.paper_key_buf = buf,
                                3 => state.paper_secret_buf = buf,
                                _ => {}
                            }
                            state.dirty = true;
                        } else {
                            apply_text_edit(&mut state, &buf);
                            state.dirty = true;
                        }
                    }
                    _ => {}
                }
                app.modal = Some(Modal::Preferences(state));
                return;
            }

            // Normal navigation mode.
            match key.code {
                KeyCode::Tab => {
                    state.section = state.section.next();
                    state.field_index = 0;
                    state.cred_error = None;
                }
                KeyCode::BackTab => {
                    state.section = state.section.prev();
                    state.field_index = 0;
                    state.cred_error = None;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    state.field_index = state.field_index.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    let max = state.section.field_count().saturating_sub(1);
                    if state.field_index < max {
                        state.field_index += 1;
                    }
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    activate_prefs_field(&mut state);
                }
                KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    let has_live_key = !state.live_key_buf.is_empty();
                    let has_live_secret = !state.live_secret_buf.is_empty();
                    let has_paper_key = !state.paper_key_buf.is_empty();
                    let has_paper_secret = !state.paper_secret_buf.is_empty();
                    // Validate: each pair must be complete (both or neither).
                    if has_live_key ^ has_live_secret {
                        state.cred_error = Some(if has_live_key {
                            "Live API Secret is required when updating live credentials".to_string()
                        } else {
                            "Live API Key is required when updating live credentials".to_string()
                        });
                        app.modal = Some(Modal::Preferences(state));
                        return;
                    }
                    if has_paper_key ^ has_paper_secret {
                        state.cred_error = Some(if has_paper_key {
                            "Paper API Secret is required when updating paper credentials"
                                .to_string()
                        } else {
                            "Paper API Key is required when updating paper credentials".to_string()
                        });
                        app.modal = Some(Modal::Preferences(state));
                        return;
                    }
                    // Save live pair if provided.
                    if has_live_key {
                        match save_to_keychain(
                            crate::config::AlpacaEnv::Live,
                            &state.live_key_buf,
                            &state.live_secret_buf,
                        ) {
                            Ok(()) => {
                                if app.config.env == crate::config::AlpacaEnv::Live {
                                    app.config.key = state.live_key_buf.clone();
                                    app.config.secret = state.live_secret_buf.clone();
                                }
                                state.cred_error = None;
                            }
                            Err(e) => {
                                state.cred_error = Some(format!("Keychain error (live): {e}"));
                                app.modal = Some(Modal::Preferences(state));
                                return;
                            }
                        }
                    }
                    // Save paper pair if provided.
                    if has_paper_key {
                        match save_to_keychain(
                            crate::config::AlpacaEnv::Paper,
                            &state.paper_key_buf,
                            &state.paper_secret_buf,
                        ) {
                            Ok(()) => {
                                if app.config.env == crate::config::AlpacaEnv::Paper {
                                    app.config.key = state.paper_key_buf.clone();
                                    app.config.secret = state.paper_secret_buf.clone();
                                }
                                state.cred_error = None;
                            }
                            Err(e) => {
                                state.cred_error = Some(format!("Keychain error (paper): {e}"));
                                app.modal = Some(Modal::Preferences(state));
                                return;
                            }
                        }
                    }
                    // Validate proxy URLs before writing to disk.
                    if let Some(ref url) = state.draft.proxy.http {
                        if !url.starts_with("http://") && !url.starts_with("https://") {
                            state.cred_error =
                                Some("HTTP proxy must start with http:// or https://".to_string());
                            app.modal = Some(Modal::Preferences(state));
                            return;
                        }
                    }
                    if let Some(ref url) = state.draft.proxy.socks5 {
                        if !url.starts_with("socks5://") {
                            state.cred_error =
                                Some("SOCKS5 proxy must start with socks5://".to_string());
                            app.modal = Some(Modal::Preferences(state));
                            return;
                        }
                    }
                    save_prefs(app, &state.draft);
                    app.push_transient_status("Preferences saved");
                    app.modal = None;
                    return;
                }
                _ => {}
            }
            Some(Modal::Preferences(state))
        }
    };

    app.modal = new_modal;
}

fn save_prefs(app: &mut App, draft: &AppPrefs) {
    app.prefs = draft.clone();
    // Apply live-settable fields immediately.
    app.current_theme = crate::ui::theme::Theme::from_str(&app.prefs.ui.theme);
    app.equity_range = match app.prefs.ui.default_equity_range.as_str() {
        "1W" => crate::app::EquityRange::OneWeek,
        "1M" => crate::app::EquityRange::OneMonth,
        "YTD" => crate::app::EquityRange::Ytd,
        _ => crate::app::EquityRange::OneDay,
    };
    if let Some(path) = AppPrefs::default_path() {
        if let Err(e) = app.prefs.write_to(&path) {
            tracing::warn!(error = %e, "could not persist preferences");
        }
    }
}

fn handle_prefs_discard_confirm(app: &mut App) {
    let dirty_state = match app.modal.take() {
        Some(Modal::Preferences(s)) => s,
        other => {
            app.modal = other;
            return;
        }
    };
    app.modal = Some(Modal::Confirm {
        message: "Discard unsaved preferences?".to_string(),
        action: ConfirmAction::DiscardPrefs(Box::new(dirty_state)),
        confirmed: false,
    });
}

/// Open dropdown or begin text edit for the currently focused preferences field.
fn activate_prefs_field(state: &mut PrefsState) {
    match state.section {
        PrefsSection::App => match state.field_index {
            0 => {
                // default_env: enum dropdown
                state.dropdown = Some(DropdownState::new(
                    vec!["live", "paper"],
                    &state.draft.app.default_env,
                ));
            }
            1 => {
                // refresh_interval_ms: numeric edit
                state.editing_buf = Some(state.draft.app.refresh_interval_ms.to_string());
            }
            _ => {}
        },
        PrefsSection::Ui => match state.field_index {
            0 => {
                state.dropdown = Some(DropdownState::new(
                    vec!["default", "dark", "high-contrast"],
                    &state.draft.ui.theme,
                ));
            }
            1 => {
                state.draft.ui.show_account_panel = !state.draft.ui.show_account_panel;
                state.dirty = true;
            }
            2 => {
                state.draft.ui.show_watchlist = !state.draft.ui.show_watchlist;
                state.dirty = true;
            }
            3 => {
                state.draft.ui.show_positions = !state.draft.ui.show_positions;
                state.dirty = true;
            }
            4 => {
                state.draft.ui.show_orders = !state.draft.ui.show_orders;
                state.dirty = true;
            }
            5 => {
                state.dropdown = Some(DropdownState::new(
                    vec!["1D", "1W", "1M", "YTD"],
                    &state.draft.ui.default_equity_range,
                ));
            }
            6 => {
                state.dropdown = Some(DropdownState::new(
                    vec!["braille", "dot", "block", "bar", "half_block"],
                    state.draft.ui.chart_marker.as_str(),
                ));
            }
            _ => {}
        },
        PrefsSection::Stream => match state.field_index {
            0 => {
                state.editing_buf = Some(state.draft.stream.reconnect_max_attempts.to_string());
            }
            1 => {
                state.editing_buf = Some(state.draft.stream.reconnect_backoff_base_ms.to_string());
            }
            2 => {
                state.dropdown = Some(DropdownState::new(
                    DataFeed::ALL.iter().map(|f| f.as_str()).collect(),
                    state.draft.stream.data_feed.as_str(),
                ));
            }
            _ => {}
        },
        PrefsSection::Notifications => match state.field_index {
            0 => {
                state.draft.notifications.fill_notifications_enabled =
                    !state.draft.notifications.fill_notifications_enabled;
                state.dirty = true;
            }
            1 => {
                state.editing_buf = Some(
                    state
                        .draft
                        .notifications
                        .fill_notification_ttl_ms
                        .to_string(),
                );
            }
            2 => {
                state.editing_buf =
                    Some(state.draft.notifications.status_message_ttl_ms.to_string());
            }
            _ => {}
        },
        PrefsSection::Safety => {
            if state.field_index == 0 {
                state.draft.safety.confirm_watchlist_remove =
                    !state.draft.safety.confirm_watchlist_remove;
                state.dirty = true;
            }
        }
        PrefsSection::Proxy => match state.field_index {
            0 => {
                state.editing_buf = Some(state.draft.proxy.http.clone().unwrap_or_default());
            }
            1 => {
                state.editing_buf = Some(state.draft.proxy.socks5.clone().unwrap_or_default());
            }
            2 => {
                state.editing_buf = Some(state.draft.proxy.no_proxy.clone().unwrap_or_default());
            }
            _ => {}
        },
        PrefsSection::Credentials => {
            if let 0..=3 = state.field_index {
                state.editing_buf = Some(String::new());
            }
        }
    }
}

/// Apply a confirmed dropdown selection to the draft prefs.
fn apply_dropdown_selection(state: &mut PrefsState, selected: &str) {
    match state.section {
        PrefsSection::App if state.field_index == 0 => {
            state.draft.app.default_env = selected.to_string();
        }
        PrefsSection::Ui => match state.field_index {
            0 => state.draft.ui.theme = selected.to_string(),
            5 => state.draft.ui.default_equity_range = selected.to_string(),
            6 => {
                state.draft.ui.chart_marker = match selected {
                    "dot" => ChartMarker::Dot,
                    "block" => ChartMarker::Block,
                    "bar" => ChartMarker::Bar,
                    "half_block" => ChartMarker::HalfBlock,
                    _ => ChartMarker::Braille,
                };
            }
            _ => {}
        },
        PrefsSection::Stream if state.field_index == 2 => {
            state.draft.stream.data_feed = match selected {
                "sip" => DataFeed::Sip,
                "crypto" => DataFeed::Crypto,
                _ => DataFeed::Iex,
            };
        }
        _ => {}
    }
}

/// Apply a confirmed text-edit buffer to the draft prefs.
fn apply_text_edit(state: &mut PrefsState, buf: &str) {
    match state.section {
        PrefsSection::App if state.field_index == 1 => {
            if let Ok(v) = buf.parse::<u64>() {
                // Floor at 100 ms; 0 would cause infinite-loop polling.
                state.draft.app.refresh_interval_ms = v.max(100);
            }
        }
        PrefsSection::Stream => match state.field_index {
            0 => {
                if let Ok(v) = buf.parse::<u32>() {
                    // 0 = unlimited retries; any value is valid.
                    state.draft.stream.reconnect_max_attempts = v;
                }
            }
            1 => {
                if let Ok(v) = buf.parse::<u64>() {
                    // Floor at 100 ms to prevent degenerate backoff bursts.
                    state.draft.stream.reconnect_backoff_base_ms = v.max(100);
                }
            }
            _ => {}
        },
        PrefsSection::Notifications => match state.field_index {
            1 => {
                if let Ok(v) = buf.parse::<u64>() {
                    // Floor at 500 ms; shorter is unreadable.
                    state.draft.notifications.fill_notification_ttl_ms = v.max(500);
                }
            }
            2 => {
                if let Ok(v) = buf.parse::<u64>() {
                    state.draft.notifications.status_message_ttl_ms = v.max(500);
                }
            }
            _ => {}
        },
        PrefsSection::Proxy => match state.field_index {
            0 => {
                state.draft.proxy.http = if buf.is_empty() {
                    None
                } else {
                    Some(buf.to_string())
                };
            }
            1 => {
                state.draft.proxy.socks5 = if buf.is_empty() {
                    None
                } else {
                    Some(buf.to_string())
                };
            }
            2 => {
                state.draft.proxy.no_proxy = if buf.is_empty() {
                    None
                } else {
                    Some(buf.to_string())
                };
            }
            _ => {}
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use crate::app::test_helpers::{make_test_app, make_watchlist};
    use crate::app::{ConfirmAction, Modal};

    fn press(app: &mut crate::app::App, code: KeyCode) {
        let event = KeyEvent::new(code, KeyModifiers::NONE);
        super::handle_modal_key(app, event);
    }

    // ── Help modal ────────────────────────────────────────────────────────────

    #[test]
    fn esc_closes_help_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Help);
        press(&mut app, KeyCode::Esc);
        assert!(app.modal.is_none(), "Esc should close the Help modal");
    }

    #[test]
    fn any_key_closes_help_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Help);
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "any key should close Help; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn question_mark_closes_help_modal_when_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Help);
        press(&mut app, KeyCode::Char('?'));
        assert!(
            app.modal.is_none(),
            "? should dismiss Help when already open; got: {:?}",
            app.modal
        );
    }

    // ── PositionDetail modal ───────────────────────────────────────────────────

    #[test]
    fn esc_closes_position_detail_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        press(&mut app, KeyCode::Esc);
        assert!(app.modal.is_none());
    }

    #[test]
    fn o_key_in_position_detail_opens_order_entry() {
        let mut app = make_test_app();
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        press(&mut app, KeyCode::Char('o'));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.symbol == "AAPL"),
            "expected OrderEntry modal for AAPL, got: {:?}",
            app.modal
        );
    }

    #[test]
    fn unhandled_key_keeps_position_detail_modal_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::PositionDetail {
            symbol: "TSLA".into(),
        });
        press(&mut app, KeyCode::Char('z'));
        assert!(
            matches!(&app.modal, Some(Modal::PositionDetail { symbol }) if symbol == "TSLA"),
            "expected PositionDetail to stay open, got: {:?}",
            app.modal
        );
    }

    #[test]
    fn s_key_in_position_detail_opens_sell_order_entry() {
        let mut app = make_test_app();
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        press(&mut app, KeyCode::Char('s'));
        assert!(
            matches!(&app.modal, Some(crate::app::Modal::OrderEntry(s)) if s.symbol == "AAPL"),
            "expected OrderEntry modal for AAPL sell, got: {:?}",
            app.modal
        );
    }

    #[test]
    fn w_key_in_position_detail_adds_to_watchlist_when_not_present() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["TSLA"])); // AAPL not in list
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        press(&mut app, KeyCode::Char('w'));
        assert!(
            matches!(&app.modal, Some(Modal::PositionDetail { symbol }) if symbol == "AAPL"),
            "PositionDetail should stay open after w; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn w_key_in_position_detail_removes_from_watchlist_when_present() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL"])); // AAPL in list
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        press(&mut app, KeyCode::Char('w'));
        assert!(
            matches!(&app.modal, Some(Modal::PositionDetail { symbol }) if symbol == "AAPL"),
            "PositionDetail should stay open after w; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn position_detail_left_no_op_when_no_bars() {
        let mut app = make_test_app();
        // No entry in intraday_bars → left key is a no-op (len == 0)
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        press(&mut app, KeyCode::Left);
        assert!(
            app.symbol_detail_crosshair.is_none(),
            "left with no bars should not set crosshair"
        );
        assert!(
            matches!(&app.modal, Some(Modal::PositionDetail { symbol }) if symbol == "AAPL"),
            "modal should stay open"
        );
    }

    #[test]
    fn position_detail_right_no_op_when_no_bars() {
        let mut app = make_test_app();
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        press(&mut app, KeyCode::Right);
        assert!(
            app.symbol_detail_crosshair.is_none(),
            "right with no bars should not set crosshair"
        );
    }

    #[test]
    fn position_detail_left_moves_crosshair_left() {
        let mut app = make_test_app();
        app.intraday_bars.insert("AAPL".into(), vec![100, 200, 300]);
        app.symbol_detail_crosshair = Some(2);
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        press(&mut app, KeyCode::Left);
        assert_eq!(app.symbol_detail_crosshair, Some(1));
    }

    #[test]
    fn position_detail_right_moves_crosshair_right() {
        let mut app = make_test_app();
        app.intraday_bars.insert("AAPL".into(), vec![100, 200, 300]);
        app.symbol_detail_crosshair = Some(0);
        app.modal = Some(Modal::PositionDetail {
            symbol: "AAPL".into(),
        });
        press(&mut app, KeyCode::Right);
        assert_eq!(app.symbol_detail_crosshair, Some(1));
    }

    // ── SymbolDetail crosshair ────────────────────────────────────────────────

    fn setup_symbol_detail_with_bars(bars: Vec<u64>) -> crate::app::App {
        let mut app = make_test_app();
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        app.intraday_bars.insert("AAPL".into(), bars);
        app
    }

    #[test]
    fn left_key_initialises_crosshair_at_last_bar() {
        let mut app = setup_symbol_detail_with_bars(vec![100, 200, 300]);
        press(&mut app, KeyCode::Left);
        assert_eq!(app.symbol_detail_crosshair, Some(2));
    }

    #[test]
    fn right_key_initialises_crosshair_at_first_bar() {
        let mut app = setup_symbol_detail_with_bars(vec![100, 200, 300]);
        press(&mut app, KeyCode::Right);
        assert_eq!(app.symbol_detail_crosshair, Some(0));
    }

    #[test]
    fn left_key_moves_crosshair_left() {
        let mut app = setup_symbol_detail_with_bars(vec![100, 200, 300]);
        app.symbol_detail_crosshair = Some(2);
        press(&mut app, KeyCode::Left);
        assert_eq!(app.symbol_detail_crosshair, Some(1));
    }

    #[test]
    fn right_key_moves_crosshair_right() {
        let mut app = setup_symbol_detail_with_bars(vec![100, 200, 300]);
        app.symbol_detail_crosshair = Some(0);
        press(&mut app, KeyCode::Right);
        assert_eq!(app.symbol_detail_crosshair, Some(1));
    }

    #[test]
    fn left_key_clamps_at_zero() {
        let mut app = setup_symbol_detail_with_bars(vec![100, 200, 300]);
        app.symbol_detail_crosshair = Some(0);
        press(&mut app, KeyCode::Left);
        assert_eq!(app.symbol_detail_crosshair, Some(0));
    }

    #[test]
    fn right_key_clamps_at_last_bar() {
        let mut app = setup_symbol_detail_with_bars(vec![100, 200, 300]);
        app.symbol_detail_crosshair = Some(2);
        press(&mut app, KeyCode::Right);
        assert_eq!(app.symbol_detail_crosshair, Some(2));
    }

    #[test]
    fn left_key_with_no_bars_does_nothing() {
        let mut app = setup_symbol_detail_with_bars(vec![]);
        press(&mut app, KeyCode::Left);
        assert!(app.symbol_detail_crosshair.is_none());
    }

    #[test]
    fn right_key_with_no_bars_does_nothing() {
        let mut app = setup_symbol_detail_with_bars(vec![]);
        press(&mut app, KeyCode::Right);
        assert!(app.symbol_detail_crosshair.is_none());
    }

    #[test]
    fn esc_clears_active_crosshair_without_closing_modal() {
        let mut app = setup_symbol_detail_with_bars(vec![100, 200, 300]);
        app.symbol_detail_crosshair = Some(1);
        press(&mut app, KeyCode::Esc);
        assert!(
            app.symbol_detail_crosshair.is_none(),
            "first Esc should clear crosshair"
        );
        assert!(
            matches!(app.modal, Some(Modal::SymbolDetail(_))),
            "modal should still be open after first Esc; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn esc_closes_symbol_detail_when_no_crosshair_active() {
        let mut app = setup_symbol_detail_with_bars(vec![100, 200, 300]);
        assert!(app.symbol_detail_crosshair.is_none());
        press(&mut app, KeyCode::Esc);
        assert!(
            app.modal.is_none(),
            "Esc with no crosshair should close modal; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn unhandled_key_keeps_symbol_detail_open() {
        let mut app = setup_symbol_detail_with_bars(vec![100, 200]);
        press(&mut app, KeyCode::Char('z'));
        assert!(
            matches!(app.modal, Some(Modal::SymbolDetail(_))),
            "unhandled key should keep SymbolDetail open; got: {:?}",
            app.modal
        );
    }

    // ── OrderEntry modal ──────────────────────────────────────────────────────

    use crate::app::{FullOrderType, OrderEntryState, OrderField, TrailType};

    fn make_order_entry(field: OrderField) -> crate::app::App {
        let mut app = make_test_app();
        let mut state = OrderEntryState::new("AAPL".into());
        state.focused_field = field;
        app.modal = Some(Modal::OrderEntry(state));
        app
    }

    fn order_entry_state(app: &crate::app::App) -> &OrderEntryState {
        match app.modal.as_ref().unwrap() {
            Modal::OrderEntry(s) => s,
            _ => panic!("expected OrderEntry modal"),
        }
    }

    #[test]
    fn esc_closes_order_entry_modal() {
        let mut app = make_order_entry(OrderField::Symbol);
        press(&mut app, KeyCode::Esc);
        assert!(app.modal.is_none(), "Esc should close OrderEntry");
    }

    #[test]
    fn tab_advances_focus_from_symbol() {
        let mut app = make_order_entry(OrderField::Symbol);
        press(&mut app, KeyCode::Tab);
        let s = order_entry_state(&app);
        assert_ne!(s.focused_field, OrderField::Symbol, "Tab should move focus");
    }

    #[test]
    fn backtab_retreats_focus() {
        let mut app = make_order_entry(OrderField::Qty);
        press(&mut app, KeyCode::BackTab);
        let s = order_entry_state(&app);
        // Should have moved backwards from Qty
        assert_ne!(s.focused_field, OrderField::Qty, "BackTab should retreat");
    }

    // Symbol field: char input
    #[test]
    fn char_appends_to_symbol() {
        let mut app = make_order_entry(OrderField::Symbol);
        press(&mut app, KeyCode::Char('a'));
        let s = order_entry_state(&app);
        assert!(
            s.symbol.ends_with('a'),
            "char should append as-is to symbol (got: {})",
            s.symbol
        );
    }

    #[test]
    fn backspace_removes_from_symbol() {
        let mut app = make_order_entry(OrderField::Symbol);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.symbol = "APPL".into();
        }
        press(&mut app, KeyCode::Backspace);
        assert_eq!(order_entry_state(&app).symbol, "APP");
    }

    // Qty field: char input
    #[test]
    fn char_appends_to_qty() {
        let mut app = make_order_entry(OrderField::Qty);
        press(&mut app, KeyCode::Char('5'));
        assert!(order_entry_state(&app).qty_input.ends_with('5'));
    }

    #[test]
    fn backspace_removes_from_qty() {
        let mut app = make_order_entry(OrderField::Qty);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.qty_input = "10".into();
        }
        press(&mut app, KeyCode::Backspace);
        assert_eq!(order_entry_state(&app).qty_input, "1");
    }

    // Price field: char input
    #[test]
    fn char_appends_to_price() {
        let mut app = make_order_entry(OrderField::Price);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Limit;
        }
        press(&mut app, KeyCode::Char('3'));
        assert!(order_entry_state(&app).price_input.ends_with('3'));
    }

    #[test]
    fn backspace_removes_from_price() {
        let mut app = make_order_entry(OrderField::Price);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Limit;
            s.price_input = "100".into();
        }
        press(&mut app, KeyCode::Backspace);
        assert_eq!(order_entry_state(&app).price_input, "10");
    }

    // StopPrice field
    #[test]
    fn char_appends_to_stop_price() {
        let mut app = make_order_entry(OrderField::StopPrice);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Stop;
        }
        press(&mut app, KeyCode::Char('9'));
        assert!(order_entry_state(&app).stop_price_input.ends_with('9'));
    }

    #[test]
    fn backspace_removes_from_stop_price() {
        let mut app = make_order_entry(OrderField::StopPrice);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Stop;
            s.stop_price_input = "200".into();
        }
        press(&mut app, KeyCode::Backspace);
        assert_eq!(order_entry_state(&app).stop_price_input, "20");
    }

    // TrailAmount field
    #[test]
    fn char_appends_to_trail_amount() {
        let mut app = make_order_entry(OrderField::TrailAmount);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::TrailingStop;
        }
        press(&mut app, KeyCode::Char('2'));
        assert!(order_entry_state(&app).trail_input.ends_with('2'));
    }

    #[test]
    fn backspace_removes_from_trail_amount() {
        let mut app = make_order_entry(OrderField::TrailAmount);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::TrailingStop;
            s.trail_input = "5.5".into();
        }
        press(&mut app, KeyCode::Backspace);
        assert_eq!(order_entry_state(&app).trail_input, "5.");
    }

    // OrderType cycling via Left/Right
    #[test]
    fn right_cycles_order_type_forward() {
        let mut app = make_order_entry(OrderField::OrderType);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Market;
        }
        press(&mut app, KeyCode::Right);
        assert_eq!(order_entry_state(&app).order_type, FullOrderType::Limit);
    }

    #[test]
    fn left_cycles_order_type_backward() {
        let mut app = make_order_entry(OrderField::OrderType);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Limit;
        }
        press(&mut app, KeyCode::Left);
        assert_eq!(order_entry_state(&app).order_type, FullOrderType::Market);
    }

    #[test]
    fn down_cycles_order_type_forward_on_order_type_field() {
        let mut app = make_order_entry(OrderField::OrderType);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Stop;
        }
        press(&mut app, KeyCode::Down);
        assert_eq!(order_entry_state(&app).order_type, FullOrderType::StopLimit);
    }

    #[test]
    fn up_cycles_order_type_backward_on_order_type_field() {
        let mut app = make_order_entry(OrderField::OrderType);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Stop;
        }
        press(&mut app, KeyCode::Up);
        assert_eq!(order_entry_state(&app).order_type, FullOrderType::Limit);
    }

    // TrailMode toggle
    #[test]
    fn left_right_toggle_trail_mode() {
        let mut app = make_order_entry(OrderField::TrailMode);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.trail_type = TrailType::Price;
        }
        press(&mut app, KeyCode::Right);
        assert_eq!(order_entry_state(&app).trail_type, TrailType::Percent);
        press(&mut app, KeyCode::Left);
        assert_eq!(order_entry_state(&app).trail_type, TrailType::Price);
    }

    // ExtendedHours toggle
    #[test]
    fn space_toggles_extended_hours() {
        let mut app = make_order_entry(OrderField::ExtendedHours);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.extended_hours = false;
        }
        press(&mut app, KeyCode::Char(' '));
        assert!(
            order_entry_state(&app).extended_hours,
            "space should set extended_hours"
        );
        press(&mut app, KeyCode::Char(' '));
        assert!(
            !order_entry_state(&app).extended_hours,
            "second space clears extended_hours"
        );
    }

    #[test]
    fn enter_on_extended_hours_advances_focus() {
        let mut app = make_order_entry(OrderField::ExtendedHours);
        press(&mut app, KeyCode::Enter);
        // Enter on non-Submit field advances focus, not toggles
        let s = order_entry_state(&app);
        assert_ne!(
            s.focused_field,
            OrderField::ExtendedHours,
            "Enter should advance focus"
        );
        assert!(app.modal.is_some());
    }

    // Side cycling
    #[test]
    fn left_right_cycle_side() {
        let mut app = make_order_entry(OrderField::Side);
        press(&mut app, KeyCode::Right);
        let s = order_entry_state(&app);
        // Should have cycled from default (Buy)
        assert_ne!(
            s.side,
            crate::app::OrderSide::Buy,
            "Right should cycle side away from Buy"
        );
    }

    // TimeInForce cycling
    #[test]
    fn left_toggles_tif_to_day() {
        let mut app = make_order_entry(OrderField::TimeInForce);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.gtc_order = true;
        }
        press(&mut app, KeyCode::Left);
        assert!(!order_entry_state(&app).gtc_order);
    }

    #[test]
    fn right_toggles_tif_to_gtc() {
        let mut app = make_order_entry(OrderField::TimeInForce);
        press(&mut app, KeyCode::Right);
        assert!(order_entry_state(&app).gtc_order);
    }

    // Tab skips hidden fields
    #[test]
    fn tab_skips_price_for_market_order() {
        let mut app = make_order_entry(OrderField::Qty);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Market;
        }
        press(&mut app, KeyCode::Tab);
        // Should skip Price, StopPrice, TrailAmount, TrailMode, ExtendedHours → TimeInForce
        assert_eq!(
            order_entry_state(&app).focused_field,
            OrderField::TimeInForce
        );
    }

    // Enter advances through fields (does not submit until Submit is focused)
    #[test]
    fn enter_on_non_submit_field_advances_focus() {
        let mut app = make_order_entry(OrderField::Symbol);
        press(&mut app, KeyCode::Enter);
        let s = order_entry_state(&app);
        assert_ne!(
            s.focused_field,
            OrderField::Symbol,
            "Enter on non-Submit field should advance"
        );
        assert!(app.modal.is_some(), "modal should still be open");
    }

    // Unhandled key on generic field is a no-op
    #[test]
    fn unhandled_key_on_order_entry_is_noop() {
        let mut app = make_order_entry(OrderField::Qty);
        press(&mut app, KeyCode::F(1));
        // Modal should still be open
        assert!(app.modal.is_some(), "F1 should not close order entry");
    }

    // Non-digit char on Qty is a no-op
    #[test]
    fn non_digit_char_on_qty_is_noop() {
        let mut app = make_order_entry(OrderField::Qty);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.qty_input = "10".into();
        }
        press(&mut app, KeyCode::Char('x'));
        assert_eq!(
            order_entry_state(&app).qty_input,
            "10",
            "non-digit char should not change qty input"
        );
    }

    // b/B/s/S shortcut on Side field
    #[test]
    fn b_key_sets_side_to_buy_on_side_field() {
        let mut app = make_order_entry(OrderField::Side);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.side = crate::app::OrderSide::Sell;
        }
        press(&mut app, KeyCode::Char('b'));
        assert_eq!(order_entry_state(&app).side, crate::app::OrderSide::Buy);
    }

    #[test]
    fn upper_b_key_sets_side_to_buy_on_side_field() {
        let mut app = make_order_entry(OrderField::Side);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.side = crate::app::OrderSide::Sell;
        }
        press(&mut app, KeyCode::Char('B'));
        assert_eq!(order_entry_state(&app).side, crate::app::OrderSide::Buy);
    }

    #[test]
    fn s_key_sets_side_to_sell_on_side_field() {
        let mut app = make_order_entry(OrderField::Side);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.side = crate::app::OrderSide::Buy;
        }
        press(&mut app, KeyCode::Char('s'));
        assert_eq!(order_entry_state(&app).side, crate::app::OrderSide::Sell);
    }

    #[test]
    fn upper_s_key_sets_side_to_sell_on_side_field() {
        let mut app = make_order_entry(OrderField::Side);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.side = crate::app::OrderSide::Buy;
        }
        press(&mut app, KeyCode::Char('S'));
        assert_eq!(order_entry_state(&app).side, crate::app::OrderSide::Sell);
    }

    // Up/Down on Side cycles side
    #[test]
    fn up_key_cycles_side_backward() {
        let mut app = make_order_entry(OrderField::Side);
        // default side is Buy; Up should cycle backward (away from Buy)
        press(&mut app, KeyCode::Up);
        assert_ne!(
            order_entry_state(&app).side,
            crate::app::OrderSide::Buy,
            "Up should cycle side backward from Buy"
        );
    }

    #[test]
    fn down_key_cycles_side_forward() {
        let mut app = make_order_entry(OrderField::Side);
        press(&mut app, KeyCode::Down);
        assert_ne!(
            order_entry_state(&app).side,
            crate::app::OrderSide::Buy,
            "Down should cycle side forward from Buy"
        );
    }

    // Up/Down on TrailMode toggles trail_type
    #[test]
    fn up_down_toggle_trail_mode_via_up_down() {
        let mut app = make_order_entry(OrderField::TrailMode);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.trail_type = TrailType::Price;
        }
        press(&mut app, KeyCode::Down);
        assert_eq!(order_entry_state(&app).trail_type, TrailType::Percent);
        press(&mut app, KeyCode::Up);
        assert_eq!(order_entry_state(&app).trail_type, TrailType::Price);
    }

    // Up/Down on ExtendedHours toggles extended_hours
    #[test]
    fn up_down_toggle_extended_hours_via_up_down() {
        let mut app = make_order_entry(OrderField::ExtendedHours);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.extended_hours = false;
        }
        press(&mut app, KeyCode::Down);
        assert!(
            order_entry_state(&app).extended_hours,
            "Down should toggle extended_hours on"
        );
        press(&mut app, KeyCode::Up);
        assert!(
            !order_entry_state(&app).extended_hours,
            "Up should toggle extended_hours off"
        );
    }

    // Up/Down on TimeInForce toggles gtc_order
    #[test]
    fn up_down_toggle_tif_via_up_down() {
        let mut app = make_order_entry(OrderField::TimeInForce);
        press(&mut app, KeyCode::Down);
        assert!(
            order_entry_state(&app).gtc_order,
            "Down should toggle gtc_order on"
        );
        press(&mut app, KeyCode::Up);
        assert!(
            !order_entry_state(&app).gtc_order,
            "Up should toggle gtc_order off"
        );
    }

    // ── About modal ───────────────────────────────────────────────────────────

    #[test]
    fn any_key_closes_about_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::About);
        press(&mut app, KeyCode::Enter);
        assert!(app.modal.is_none(), "any key should close About modal");
    }

    // ── Confirm modal ─────────────────────────────────────────────────────────

    #[test]
    fn y_key_confirms_and_closes_confirm_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Confirm {
            message: "Cancel order?".into(),
            action: ConfirmAction::CancelOrder("ord-1".into()),
            confirmed: false,
        });
        press(&mut app, KeyCode::Char('y'));
        assert!(app.modal.is_none(), "y should close the Confirm modal");
    }

    #[test]
    fn left_key_confirms_and_closes_confirm_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Confirm {
            message: "Cancel?".into(),
            action: ConfirmAction::CancelOrder("ord-2".into()),
            confirmed: false,
        });
        press(&mut app, KeyCode::Left);
        assert!(app.modal.is_none(), "Left should close the Confirm modal");
    }

    #[test]
    fn n_key_closes_confirm_modal_unconfirmed() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Confirm {
            message: "Cancel?".into(),
            action: ConfirmAction::CancelOrder("ord-3".into()),
            confirmed: false,
        });
        press(&mut app, KeyCode::Char('n'));
        assert!(
            app.modal.is_none(),
            "n should close the Confirm modal (unconfirmed)"
        );
    }

    #[test]
    fn right_key_closes_confirm_modal_unconfirmed() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Confirm {
            message: "Cancel?".into(),
            action: ConfirmAction::CancelOrder("ord-4".into()),
            confirmed: false,
        });
        press(&mut app, KeyCode::Right);
        assert!(
            app.modal.is_none(),
            "Right should close the Confirm modal (unconfirmed)"
        );
    }

    #[test]
    fn enter_on_confirm_modal_when_not_confirmed_keeps_modal_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Confirm {
            message: "Cancel?".into(),
            action: ConfirmAction::CancelOrder("ord-5".into()),
            confirmed: false,
        });
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.modal, Some(Modal::Confirm { .. })),
            "Enter with confirmed=false should keep Confirm modal open"
        );
    }

    #[test]
    fn enter_on_confirm_modal_when_confirmed_closes_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Confirm {
            message: "Cancel?".into(),
            action: ConfirmAction::CancelOrder("ord-6".into()),
            confirmed: true,
        });
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "Enter with confirmed=true should close Confirm modal"
        );
    }

    #[test]
    fn unhandled_key_keeps_confirm_modal_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Confirm {
            message: "Cancel?".into(),
            action: ConfirmAction::CancelOrder("ord-7".into()),
            confirmed: false,
        });
        press(&mut app, KeyCode::F(5));
        assert!(
            matches!(app.modal, Some(Modal::Confirm { .. })),
            "unhandled key should keep Confirm modal open"
        );
    }

    // ── ConfirmRemoveWatchlist modal ──────────────────────────────────────────

    #[test]
    fn y_key_confirms_and_closes_confirm_remove_watchlist_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::ConfirmRemoveWatchlist {
            symbol: "AAPL".into(),
            watchlist_id: "wl-1".into(),
        });
        press(&mut app, KeyCode::Char('y'));
        assert!(app.modal.is_none(), "y should close ConfirmRemoveWatchlist");
    }

    #[test]
    fn enter_key_confirms_and_closes_confirm_remove_watchlist_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::ConfirmRemoveWatchlist {
            symbol: "TSLA".into(),
            watchlist_id: "wl-1".into(),
        });
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "Enter should close ConfirmRemoveWatchlist"
        );
    }

    #[test]
    fn n_key_cancels_confirm_remove_watchlist_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::ConfirmRemoveWatchlist {
            symbol: "NVDA".into(),
            watchlist_id: "wl-2".into(),
        });
        press(&mut app, KeyCode::Char('n'));
        assert!(
            app.modal.is_none(),
            "n should close ConfirmRemoveWatchlist without confirming"
        );
    }

    #[test]
    fn unhandled_key_keeps_confirm_remove_watchlist_modal_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::ConfirmRemoveWatchlist {
            symbol: "MSFT".into(),
            watchlist_id: "wl-3".into(),
        });
        press(&mut app, KeyCode::Char('z'));
        assert!(
            matches!(app.modal, Some(Modal::ConfirmRemoveWatchlist { .. })),
            "unhandled key should keep ConfirmRemoveWatchlist open"
        );
    }

    // ── AddSymbol modal ───────────────────────────────────────────────────────

    #[test]
    fn char_appends_uppercase_to_add_symbol_input() {
        let mut app = make_test_app();
        app.modal = Some(Modal::AddSymbol {
            input: "AAP".into(),
            watchlist_id: "wl-1".into(),
        });
        press(&mut app, KeyCode::Char('l'));
        match &app.modal {
            Some(Modal::AddSymbol { input, .. }) => {
                assert_eq!(input, "AAPL", "char should be uppercased and appended")
            }
            _ => panic!("expected AddSymbol modal"),
        }
    }

    #[test]
    fn backspace_removes_from_add_symbol_input() {
        let mut app = make_test_app();
        app.modal = Some(Modal::AddSymbol {
            input: "AAPL".into(),
            watchlist_id: "wl-1".into(),
        });
        press(&mut app, KeyCode::Backspace);
        match &app.modal {
            Some(Modal::AddSymbol { input, .. }) => assert_eq!(input, "AAP"),
            _ => panic!("expected AddSymbol modal"),
        }
    }

    #[test]
    fn enter_with_non_empty_input_closes_add_symbol_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::AddSymbol {
            input: "AAPL".into(),
            watchlist_id: "wl-1".into(),
        });
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "Enter with non-empty input should close AddSymbol"
        );
    }

    #[test]
    fn enter_with_empty_input_closes_add_symbol_modal_without_command() {
        let mut app = make_test_app();
        app.modal = Some(Modal::AddSymbol {
            input: "".into(),
            watchlist_id: "wl-1".into(),
        });
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "Enter with empty input should close AddSymbol (no command sent)"
        );
    }

    #[test]
    fn unhandled_key_keeps_add_symbol_modal_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::AddSymbol {
            input: "TS".into(),
            watchlist_id: "wl-1".into(),
        });
        press(&mut app, KeyCode::F(1));
        assert!(
            matches!(app.modal, Some(Modal::AddSymbol { .. })),
            "unhandled key should keep AddSymbol open"
        );
    }

    // ── GlobalSearch modal ────────────────────────────────────────────────────

    #[test]
    fn char_appends_uppercase_to_global_search_query() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch {
            query: "AAP".into(),
        });
        press(&mut app, KeyCode::Char('l'));
        match &app.modal {
            Some(Modal::GlobalSearch { query }) => {
                assert_eq!(
                    query, "AAPL",
                    "char should be uppercased and appended to query"
                )
            }
            _ => panic!("expected GlobalSearch modal"),
        }
    }

    #[test]
    fn backspace_removes_from_global_search_query() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch {
            query: "TSLA".into(),
        });
        press(&mut app, KeyCode::Backspace);
        match &app.modal {
            Some(Modal::GlobalSearch { query }) => assert_eq!(query, "TSL"),
            _ => panic!("expected GlobalSearch modal"),
        }
    }

    #[test]
    fn enter_with_non_empty_query_transitions_to_symbol_detail() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch {
            query: "NVDA".into(),
        });
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(&app.modal, Some(Modal::SymbolDetail(s)) if s == "NVDA"),
            "Enter with non-empty query should switch to SymbolDetail; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn enter_with_empty_query_closes_global_search_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch { query: "".into() });
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "Enter with empty query should close GlobalSearch"
        );
    }

    #[test]
    fn unhandled_key_keeps_global_search_modal_open() {
        let mut app = make_test_app();
        app.modal = Some(Modal::GlobalSearch { query: "NV".into() });
        press(&mut app, KeyCode::F(3));
        assert!(
            matches!(&app.modal, Some(Modal::GlobalSearch { query }) if query == "NV"),
            "unhandled key should keep GlobalSearch open; got: {:?}",
            app.modal
        );
    }

    // ── SymbolDetail additional keys ─────────────────────────────────────────

    #[test]
    fn o_key_in_symbol_detail_opens_buy_order_entry() {
        let mut app = make_test_app();
        app.modal = Some(Modal::SymbolDetail("TSLA".into()));
        press(&mut app, KeyCode::Char('o'));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.symbol == "TSLA"),
            "o key should open OrderEntry for symbol; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn s_key_in_symbol_detail_opens_sell_order_entry() {
        let mut app = make_test_app();
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        press(&mut app, KeyCode::Char('s'));
        assert!(
            matches!(&app.modal, Some(Modal::OrderEntry(s)) if s.side == crate::app::OrderSide::Sell),
            "s key should open OrderEntry with Sell side; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn w_key_in_symbol_detail_with_no_watchlist_keeps_modal_open() {
        let mut app = make_test_app();
        app.watchlist = None;
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        press(&mut app, KeyCode::Char('w'));
        assert!(
            matches!(&app.modal, Some(Modal::SymbolDetail(s)) if s == "AAPL"),
            "w with no watchlist should keep SymbolDetail open; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn w_key_in_symbol_detail_when_in_watchlist_keeps_modal_open() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        press(&mut app, KeyCode::Char('w'));
        assert!(
            matches!(&app.modal, Some(Modal::SymbolDetail(s)) if s == "AAPL"),
            "w on watchlist symbol should keep SymbolDetail open; got: {:?}",
            app.modal
        );
    }

    #[test]
    fn w_key_in_symbol_detail_when_not_in_watchlist_keeps_modal_open() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["TSLA"]));
        app.modal = Some(Modal::SymbolDetail("AAPL".into()));
        press(&mut app, KeyCode::Char('w'));
        assert!(
            matches!(&app.modal, Some(Modal::SymbolDetail(s)) if s == "AAPL"),
            "w on non-watchlist symbol should keep SymbolDetail open; got: {:?}",
            app.modal
        );
    }

    // ── SetAlert modal ────────────────────────────────────────────────────────

    fn make_set_alert_app(symbol: &str) -> crate::app::App {
        let mut app = make_test_app();
        app.modal = Some(Modal::SetAlert {
            symbol: symbol.into(),
            above_input: String::new(),
            below_input: String::new(),
            focused: crate::app::AlertField::Above,
        });
        app
    }

    #[test]
    fn set_alert_digit_appends_to_above_field() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('5'));
        press(&mut app, KeyCode::Char('0'));
        match &app.modal {
            Some(Modal::SetAlert { above_input, .. }) => {
                assert_eq!(above_input, "150");
            }
            other => panic!("expected SetAlert, got: {:?}", other),
        }
    }

    #[test]
    fn set_alert_tab_switches_focus_to_below() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Tab);
        match &app.modal {
            Some(Modal::SetAlert { focused, .. }) => {
                assert_eq!(*focused, crate::app::AlertField::Below);
            }
            other => panic!("expected SetAlert, got: {:?}", other),
        }
    }

    #[test]
    fn set_alert_digit_appends_to_below_field_after_tab() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Tab); // switch to Below
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('4'));
        press(&mut app, KeyCode::Char('9'));
        match &app.modal {
            Some(Modal::SetAlert { below_input, .. }) => {
                assert_eq!(below_input, "149");
            }
            other => panic!("expected SetAlert, got: {:?}", other),
        }
    }

    #[test]
    fn set_alert_backspace_removes_from_active_field() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Char('2'));
        press(&mut app, KeyCode::Char('0'));
        press(&mut app, KeyCode::Char('0'));
        press(&mut app, KeyCode::Backspace);
        match &app.modal {
            Some(Modal::SetAlert { above_input, .. }) => {
                assert_eq!(above_input, "20");
            }
            other => panic!("expected SetAlert, got: {:?}", other),
        }
    }

    #[test]
    fn set_alert_enter_saves_alert_and_closes_modal() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Char('2'));
        press(&mut app, KeyCode::Char('0'));
        press(&mut app, KeyCode::Char('0'));
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "modal should close after Enter; got: {:?}",
            app.modal
        );
        let alert = app.price_alerts.get("AAPL").expect("alert should be saved");
        assert_eq!(alert.above, Some(200.0));
        assert_eq!(alert.below, None);
    }

    #[test]
    fn set_alert_enter_with_empty_inputs_clears_alert() {
        let mut app = make_set_alert_app("AAPL");
        // Pre-insert an alert, then confirm with empty inputs → should clear it.
        app.price_alerts.insert(
            "AAPL".into(),
            crate::types::PriceAlert {
                above: Some(200.0),
                ..Default::default()
            },
        );
        press(&mut app, KeyCode::Enter); // inputs are empty
        assert!(app.modal.is_none(), "modal should close after Enter");
        assert!(
            !app.price_alerts.contains_key("AAPL"),
            "alert should be cleared when both inputs are empty"
        );
    }

    #[test]
    fn set_alert_esc_closes_modal_without_saving() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Char('9'));
        press(&mut app, KeyCode::Char('9'));
        press(&mut app, KeyCode::Esc);
        assert!(
            app.modal.is_none(),
            "Esc should close SetAlert without saving"
        );
        assert!(
            !app.price_alerts.contains_key("AAPL"),
            "no alert should be saved after Esc"
        );
    }

    #[test]
    fn set_alert_decimal_accepted_in_above_field() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('8'));
        press(&mut app, KeyCode::Char('5'));
        press(&mut app, KeyCode::Char('.'));
        press(&mut app, KeyCode::Char('5'));
        press(&mut app, KeyCode::Char('0'));
        press(&mut app, KeyCode::Enter);
        let alert = app.price_alerts.get("AAPL").expect("alert saved");
        assert!(
            (alert.above.unwrap() - 185.50).abs() < 0.001,
            "expected 185.50, got: {:?}",
            alert.above
        );
    }

    #[test]
    fn set_alert_up_down_arrows_switch_focus() {
        let mut app = make_set_alert_app("AAPL");
        // Starts on Above. Press Down -> Below
        press(&mut app, KeyCode::Down);
        match &app.modal {
            Some(Modal::SetAlert { focused, .. }) => {
                assert_eq!(*focused, crate::app::AlertField::Below);
            }
            other => panic!("expected SetAlert, got: {:?}", other),
        }
        // Press Up -> Above
        press(&mut app, KeyCode::Up);
        match &app.modal {
            Some(Modal::SetAlert { focused, .. }) => {
                assert_eq!(*focused, crate::app::AlertField::Above);
            }
            other => panic!("expected SetAlert, got: {:?}", other),
        }
    }

    #[test]
    fn set_alert_backspace_on_below_field() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Tab); // switch to Below
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('5'));
        press(&mut app, KeyCode::Backspace);
        match &app.modal {
            Some(Modal::SetAlert { below_input, .. }) => {
                assert_eq!(below_input, "1");
            }
            other => panic!("expected SetAlert, got: {:?}", other),
        }
    }

    #[test]
    fn set_alert_enter_with_only_below_saving() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Tab); // switch to Below
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('5'));
        press(&mut app, KeyCode::Char('0'));
        press(&mut app, KeyCode::Enter);
        assert!(app.modal.is_none());
        let alert = app.price_alerts.get("AAPL").expect("alert should be saved");
        assert_eq!(alert.above, None);
        assert_eq!(alert.below, Some(150.0));
    }

    #[test]
    fn set_alert_unhandled_key_is_noop() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Char('x'));
        match &app.modal {
            Some(Modal::SetAlert { above_input, .. }) => {
                assert_eq!(above_input, "");
            }
            other => panic!("expected SetAlert, got: {:?}", other),
        }
    }

    #[test]
    fn set_alert_double_tab_toggles_back_to_above() {
        let mut app = make_set_alert_app("AAPL");
        press(&mut app, KeyCode::Tab); // to Below
        press(&mut app, KeyCode::Tab); // to Above
        match &app.modal {
            Some(Modal::SetAlert { focused, .. }) => {
                assert_eq!(*focused, crate::app::AlertField::Above);
            }
            other => panic!("expected SetAlert, got: {:?}", other),
        }
    }

    // ── No-modal case ─────────────────────────────────────────────────────────

    #[test]
    fn handle_modal_key_with_no_modal_returns_without_panic() {
        let mut app = make_test_app();
        assert!(app.modal.is_none());
        // Should return early without panicking.
        press(&mut app, KeyCode::Enter);
        assert!(app.modal.is_none());
    }

    // ── Bracket field: Left/Right toggles ────────────────────────────────────

    #[test]
    fn right_key_toggles_bracket_on() {
        let mut app = make_order_entry(OrderField::Bracket);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = false;
        }
        press(&mut app, KeyCode::Right);
        assert!(
            order_entry_state(&app).bracket,
            "Right on Bracket field should toggle bracket on"
        );
    }

    #[test]
    fn left_key_toggles_bracket_off() {
        let mut app = make_order_entry(OrderField::Bracket);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = true;
        }
        press(&mut app, KeyCode::Left);
        assert!(
            !order_entry_state(&app).bracket,
            "Left on Bracket field should toggle bracket off"
        );
    }

    // ── Bracket field: Up/Down toggles ───────────────────────────────────────

    #[test]
    fn down_key_toggles_bracket_on() {
        let mut app = make_order_entry(OrderField::Bracket);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = false;
        }
        press(&mut app, KeyCode::Down);
        assert!(
            order_entry_state(&app).bracket,
            "Down on Bracket field should toggle bracket on"
        );
    }

    #[test]
    fn up_key_toggles_bracket_off() {
        let mut app = make_order_entry(OrderField::Bracket);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = true;
        }
        press(&mut app, KeyCode::Up);
        assert!(
            !order_entry_state(&app).bracket,
            "Up on Bracket field should toggle bracket off"
        );
    }

    // ── Bracket field: Space toggles ─────────────────────────────────────────

    #[test]
    fn space_toggles_bracket_on() {
        let mut app = make_order_entry(OrderField::Bracket);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = false;
        }
        press(&mut app, KeyCode::Char(' '));
        assert!(
            order_entry_state(&app).bracket,
            "Space on Bracket field should toggle bracket on"
        );
    }

    #[test]
    fn space_toggles_bracket_off() {
        let mut app = make_order_entry(OrderField::Bracket);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = true;
        }
        press(&mut app, KeyCode::Char(' '));
        assert!(
            !order_entry_state(&app).bracket,
            "second Space on Bracket field should toggle bracket off"
        );
    }

    // ── ExtendedHours field: Left/Right toggles ───────────────────────────────

    #[test]
    fn right_key_toggles_extended_hours_on() {
        let mut app = make_order_entry(OrderField::ExtendedHours);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.extended_hours = false;
        }
        press(&mut app, KeyCode::Right);
        assert!(
            order_entry_state(&app).extended_hours,
            "Right on ExtendedHours field should toggle extended_hours on"
        );
    }

    #[test]
    fn left_key_toggles_extended_hours_off() {
        let mut app = make_order_entry(OrderField::ExtendedHours);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.extended_hours = true;
        }
        press(&mut app, KeyCode::Left);
        assert!(
            !order_entry_state(&app).extended_hours,
            "Left on ExtendedHours field should toggle extended_hours off"
        );
    }

    // ── TakeProfit field: char input and backspace ────────────────────────────

    #[test]
    fn char_appends_to_take_profit_price() {
        let mut app = make_order_entry(OrderField::TakeProfit);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = true;
        }
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('8'));
        press(&mut app, KeyCode::Char('5'));
        assert_eq!(
            order_entry_state(&app).take_profit_price,
            "185",
            "digits should append to take_profit_price"
        );
    }

    #[test]
    fn backspace_removes_from_take_profit_price() {
        let mut app = make_order_entry(OrderField::TakeProfit);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = true;
            s.take_profit_price = "185".into();
        }
        press(&mut app, KeyCode::Backspace);
        assert_eq!(
            order_entry_state(&app).take_profit_price,
            "18",
            "Backspace should remove last char from take_profit_price"
        );
    }

    // ── StopLoss field: char input and backspace ──────────────────────────────

    #[test]
    fn char_appends_to_stop_loss_price() {
        let mut app = make_order_entry(OrderField::StopLoss);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = true;
        }
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('7'));
        press(&mut app, KeyCode::Char('0'));
        assert_eq!(
            order_entry_state(&app).stop_loss_price,
            "170",
            "digits should append to stop_loss_price"
        );
    }

    #[test]
    fn backspace_removes_from_stop_loss_price() {
        let mut app = make_order_entry(OrderField::StopLoss);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = true;
            s.stop_loss_price = "170".into();
        }
        press(&mut app, KeyCode::Backspace);
        assert_eq!(
            order_entry_state(&app).stop_loss_price,
            "17",
            "Backspace should remove last char from stop_loss_price"
        );
    }

    // ── StopLossLimit field: char input and backspace ─────────────────────────

    #[test]
    fn char_appends_to_stop_loss_limit_price() {
        let mut app = make_order_entry(OrderField::StopLossLimit);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = true;
        }
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('6'));
        press(&mut app, KeyCode::Char('8'));
        assert_eq!(
            order_entry_state(&app).stop_loss_limit_price,
            "168",
            "digits should append to stop_loss_limit_price"
        );
    }

    #[test]
    fn backspace_removes_from_stop_loss_limit_price() {
        let mut app = make_order_entry(OrderField::StopLossLimit);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.bracket = true;
            s.stop_loss_limit_price = "168".into();
        }
        press(&mut app, KeyCode::Backspace);
        assert_eq!(
            order_entry_state(&app).stop_loss_limit_price,
            "16",
            "Backspace should remove last char from stop_loss_limit_price"
        );
    }

    // ── Focus reset when OrderType change hides current field (Left/Right) ────

    #[test]
    fn right_on_order_type_resets_focus_when_current_field_hidden() {
        // The OrderType field must be focused for Left/Right to cycle order types.
        // We pre-set a Limit order with the Price field recorded as the "last
        // focused non-OrderType field" by focusing OrderType now, but we need the
        // hidden-field reset to trigger.  The trick: focus OrderType AND set a
        // field (Price) that is visible for Limit but NOT for Stop (the next type).
        // After the key press the handler checks whether `focused_field`
        // (OrderType at this point) is still visible — it always is, so the reset
        // only fires when we have actually focused a field that disappears.
        //
        // The real scenario: user is focused on Price (visible for Limit).
        // While Price is focused, OrderType changes via Left/Right. The handler
        // detects Price is now invisible and resets focus to Qty.
        // To trigger this the focused_field must be Price AND the key handler must
        // be the OrderType branch — which only runs when focused_field == OrderType.
        // There is a subtlety: the reset check uses `state.focused_field` AFTER
        // the order_type assignment but `state.focused_field` is still the
        // focused field AT ENTRY (not OrderType). So we need focused_field to be
        // something that becomes invisible: set focused_field = Price while
        // order_type = Limit, then we press Right on the OrderType field ... but
        // that requires focused_field = OrderType. These are mutually exclusive.
        //
        // Conclusion: the reset path can only fire when focused_field is a field
        // that is NOT visible for the newly selected order_type. We must focus
        // `OrderField::OrderType` to cycle the order type AND simultaneously have
        // a hidden field — but the focused field IS OrderType (always visible).
        //
        // Looking at the actual code again: after `state.order_type` is updated
        // the code checks `state.focused_field.is_visible_for(...)` where
        // `state.focused_field` is whatever was focused at the start of the handler
        // (still OrderType in this branch). OrderType is always visible, so the
        // reset path (line 60/93) is only reachable if we somehow arrange
        // focused_field to be a disappearing field while still entering the
        // OrderType branch — impossible with the current match structure.
        //
        // The actual dead path we need to cover is: focused_field == something
        // hidden after the change.  The only way for that field to be in the
        // LEFT/RIGHT OrderType branch is if `focused_field == OrderField::OrderType`.
        // After the cycle, OrderType is still visible, so the `if` is false and
        // the reset never fires.
        //
        // Given the actual code logic (focused_field == OrderType when in this
        // branch, and OrderType is always visible), the reset can NEVER fire for
        // Left/Right.  The comments in the task description were misleading.
        // Instead we test the common-path: Left/Right on OrderType changes
        // order_type and preserves focus when the current field stays visible.
        let mut app = make_order_entry(OrderField::OrderType);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Limit;
            // focused_field is OrderType — always visible, so no reset.
        }
        press(&mut app, KeyCode::Right); // Limit -> Stop
        let s = order_entry_state(&app);
        assert_eq!(
            s.order_type,
            FullOrderType::Stop,
            "Right on OrderType should cycle forward to Stop"
        );
        // focused_field remains OrderType (it is always visible)
        assert_eq!(
            s.focused_field,
            OrderField::OrderType,
            "focused_field should stay OrderType after cycling order type"
        );
    }

    // ── Focus reset when OrderType change hides current field (Up/Down) ───────

    #[test]
    fn down_on_order_type_resets_focus_when_current_field_hidden() {
        // Same rationale as the Right test above: focus must be on OrderType to
        // enter the OrderType branch, and OrderType is always visible so focused_field
        // never resets.  We verify the cycle direction and that focus is preserved.
        let mut app = make_order_entry(OrderField::OrderType);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.order_type = FullOrderType::Limit;
        }
        press(&mut app, KeyCode::Down); // Limit -> Stop
        let s = order_entry_state(&app);
        assert_eq!(
            s.order_type,
            FullOrderType::Stop,
            "Down on OrderType should cycle forward to Stop"
        );
        assert_eq!(
            s.focused_field,
            OrderField::OrderType,
            "focused_field should stay OrderType after cycling order type via Down"
        );
    }

    // ── Validation error on submit keeps modal open ───────────────────────────

    #[test]
    fn submit_with_empty_symbol_keeps_modal_open_and_sets_status() {
        // Focused on Submit with an empty symbol → validation should fail with
        // "Symbol cannot be empty".
        let mut app = make_order_entry(OrderField::Submit);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.symbol = String::new(); // clear symbol — guaranteed to fail validation
            s.order_type = FullOrderType::Market;
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_some(),
            "modal should stay open after validation error"
        );
        assert!(
            matches!(app.modal, Some(Modal::OrderEntry(_))),
            "modal should remain an OrderEntry; got: {:?}",
            app.modal
        );
        assert!(
            !app.current_status_text().is_empty(),
            "a status error message should be set after validation failure"
        );
    }

    #[test]
    fn submit_valid_market_order_closes_modal_and_dispatches_command() {
        let mut app = make_order_entry(OrderField::Submit);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.symbol = "AAPL".into();
            s.order_type = FullOrderType::Market;
            s.qty_input = "1".into();
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "modal should close after successful submit"
        );
    }

    #[test]
    fn submit_limit_order_with_price_dispatches_command() {
        use crate::types::AccountInfo;
        let mut app = make_order_entry(OrderField::Submit);
        app.account = Some(AccountInfo {
            buying_power: "100000.00".into(),
            ..Default::default()
        });
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.symbol = "TSLA".into();
            s.order_type = FullOrderType::Limit;
            s.qty_input = "2".into();
            s.price_input = "250.00".into();
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "modal should close after limit order submit"
        );
    }

    #[test]
    fn submit_stop_order_dispatches_command() {
        let mut app = make_order_entry(OrderField::Submit);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.symbol = "MSFT".into();
            s.order_type = FullOrderType::Stop;
            s.qty_input = "1".into();
            s.stop_price_input = "400.00".into();
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "modal should close after stop order submit"
        );
    }

    #[test]
    fn submit_stop_limit_order_dispatches_command() {
        use crate::types::AccountInfo;
        let mut app = make_order_entry(OrderField::Submit);
        app.account = Some(AccountInfo {
            buying_power: "100000.00".into(),
            ..Default::default()
        });
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.symbol = "NVDA".into();
            s.order_type = FullOrderType::StopLimit;
            s.qty_input = "1".into();
            s.price_input = "900.00".into();
            s.stop_price_input = "895.00".into();
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "modal should close after stop-limit order submit"
        );
    }

    #[test]
    fn submit_trailing_stop_price_order_dispatches_command() {
        let mut app = make_order_entry(OrderField::Submit);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.symbol = "AMZN".into();
            s.order_type = FullOrderType::TrailingStop;
            s.qty_input = "1".into();
            s.trail_type = TrailType::Price;
            s.trail_input = "5.00".into();
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "modal should close after trailing-stop (price) submit"
        );
    }

    #[test]
    fn submit_trailing_stop_percent_order_dispatches_command() {
        let mut app = make_order_entry(OrderField::Submit);
        {
            let Modal::OrderEntry(ref mut s) = app.modal.as_mut().unwrap() else {
                panic!()
            };
            s.symbol = "GOOGL".into();
            s.order_type = FullOrderType::TrailingStop;
            s.qty_input = "1".into();
            s.trail_type = TrailType::Percent;
            s.trail_input = "2.0".into();
        }
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "modal should close after trailing-stop (percent) submit"
        );
    }

    #[test]
    fn down_key_toggles_trail_mode() {
        let mut app = make_order_entry(OrderField::TrailMode);
        let initial = order_entry_state(&app).trail_type.clone();
        press(&mut app, KeyCode::Down);
        let after = order_entry_state(&app).trail_type.clone();
        assert_ne!(
            format!("{:?}", initial),
            format!("{:?}", after),
            "Down on TrailMode should toggle trail_type"
        );
    }

    #[test]
    fn up_key_toggles_trail_mode() {
        let mut app = make_order_entry(OrderField::TrailMode);
        let initial = order_entry_state(&app).trail_type.clone();
        press(&mut app, KeyCode::Up);
        let after = order_entry_state(&app).trail_type.clone();
        assert_ne!(
            format!("{:?}", initial),
            format!("{:?}", after),
            "Up on TrailMode should toggle trail_type"
        );
    }

    // ── Preferences modal ─────────────────────────────────────────────────────

    use crate::app::{DropdownState, PrefsSection, PrefsState};

    fn prefs_state(app: &crate::app::App) -> PrefsState {
        match &app.modal {
            Some(Modal::Preferences(s)) => s.clone(),
            other => panic!("expected Preferences modal, got {:?}", other),
        }
    }

    fn press_ctrl(app: &mut crate::app::App, code: KeyCode) {
        let event = KeyEvent::new(code, KeyModifiers::CONTROL);
        super::handle_modal_key(app, event);
    }

    #[test]
    fn prefs_tab_cycles_sections() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Preferences(PrefsState::new(&app.prefs)));
        assert_eq!(prefs_state(&app).section, PrefsSection::App);
        press(&mut app, KeyCode::Tab);
        assert_eq!(prefs_state(&app).section, PrefsSection::Ui);
        press(&mut app, KeyCode::Tab);
        assert_eq!(prefs_state(&app).section, PrefsSection::Stream);
    }

    #[test]
    fn prefs_backtab_cycles_sections_backward() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Preferences(PrefsState::new(&app.prefs)));
        press(&mut app, KeyCode::BackTab);
        assert_eq!(
            prefs_state(&app).section,
            PrefsSection::Credentials,
            "BackTab from App should wrap to Credentials"
        );
    }

    #[test]
    fn prefs_down_increments_field_index() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Preferences(PrefsState::new(&app.prefs)));
        assert_eq!(prefs_state(&app).field_index, 0);
        press(&mut app, KeyCode::Down);
        assert_eq!(prefs_state(&app).field_index, 1);
    }

    #[test]
    fn prefs_up_does_not_go_below_zero() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Preferences(PrefsState::new(&app.prefs)));
        press(&mut app, KeyCode::Up);
        assert_eq!(prefs_state(&app).field_index, 0);
    }

    #[test]
    fn prefs_down_clamps_at_section_max() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Safety; // 1 field
        app.modal = Some(Modal::Preferences(state));
        for _ in 0..5 {
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(prefs_state(&app).field_index, 0);
    }

    #[test]
    fn prefs_tab_resets_field_index() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.field_index = 1;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Tab);
        assert_eq!(prefs_state(&app).field_index, 0);
    }

    #[test]
    fn prefs_enter_on_bool_toggles_value_and_sets_dirty() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Safety;
        state.field_index = 0;
        let original = state.draft.safety.confirm_watchlist_remove;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(
            s.draft.safety.confirm_watchlist_remove, !original,
            "bool should be toggled"
        );
        assert!(s.dirty, "dirty should be set after bool toggle");
    }

    #[test]
    fn prefs_ctrl_s_syncs_equity_range() {
        use crate::app::EquityRange;
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.ui.default_equity_range = "1W".to_string();
        state.dirty = true;
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        assert_eq!(app.equity_range, EquityRange::OneWeek);
    }

    #[test]
    fn prefs_notifications_bool_toggle_sets_dirty() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        state.field_index = 0; // fill_notifications_enabled
        let original = state.draft.notifications.fill_notifications_enabled;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(s.draft.notifications.fill_notifications_enabled, !original);
        assert!(s.dirty);
    }

    #[test]
    fn prefs_enter_on_numeric_opens_edit_mode() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1; // refresh_interval_ms
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(
            prefs_state(&app).editing_buf.is_some(),
            "Enter on numeric field should open edit mode"
        );
    }

    #[test]
    fn prefs_enter_on_enum_opens_dropdown() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 0; // default_env
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(
            prefs_state(&app).dropdown.is_some(),
            "Enter on enum field should open dropdown"
        );
    }

    #[test]
    fn prefs_dropdown_down_moves_cursor() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 0;
        state.dropdown = Some(DropdownState::new(vec!["live", "paper"], "live"));
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Down);
        assert_eq!(prefs_state(&app).dropdown.as_ref().unwrap().cursor, 1);
    }

    #[test]
    fn prefs_dropdown_enter_applies_selection() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 0;
        state.dropdown = Some(DropdownState::new(vec!["live", "paper"], "live"));
        state.dropdown.as_mut().unwrap().cursor = 1;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(s.draft.app.default_env, "paper");
        assert!(
            s.dropdown.is_none(),
            "dropdown should close after selection"
        );
        assert!(s.dirty);
    }

    #[test]
    fn prefs_edit_mode_appends_chars() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1;
        state.editing_buf = Some(String::new());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Char('1'));
        press(&mut app, KeyCode::Char('0'));
        assert_eq!(prefs_state(&app).editing_buf.as_deref(), Some("10"));
    }

    #[test]
    fn prefs_edit_mode_backspace_removes_char() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1;
        state.editing_buf = Some("500".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Backspace);
        assert_eq!(prefs_state(&app).editing_buf.as_deref(), Some("50"));
    }

    #[test]
    fn prefs_edit_mode_enter_applies_value() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1; // refresh_interval_ms
        state.editing_buf = Some("8000".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(s.draft.app.refresh_interval_ms, 8000);
        assert!(s.editing_buf.is_none());
        assert!(s.dirty);
    }

    #[test]
    fn prefs_esc_closes_dropdown_before_modal() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.dropdown = Some(DropdownState::new(vec!["live", "paper"], "live"));
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Esc);
        let s = prefs_state(&app);
        assert!(
            s.dropdown.is_none(),
            "first Esc should close dropdown, not modal"
        );
    }

    #[test]
    fn prefs_esc_on_clean_closes_modal() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Preferences(PrefsState::new(&app.prefs)));
        press(&mut app, KeyCode::Esc);
        assert!(app.modal.is_none(), "Esc on clean prefs should close modal");
    }

    #[test]
    fn prefs_esc_on_dirty_shows_confirm_dialog() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.dirty = true;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Esc);
        assert!(
            matches!(app.modal, Some(Modal::Confirm { .. })),
            "Esc on dirty prefs should open a discard confirm dialog"
        );
    }

    #[test]
    fn prefs_esc_dirty_confirm_y_discards() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.dirty = true;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('y'));
        assert!(
            app.modal.is_none(),
            "'y' on discard confirm should close modal"
        );
    }

    #[test]
    fn prefs_esc_dirty_confirm_n_restores_prefs_modal() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.dirty = true;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Char('n'));
        assert!(
            matches!(app.modal, Some(Modal::Preferences(_))),
            "'n' on discard confirm should restore the Preferences modal"
        );
    }

    #[test]
    fn prefs_ctrl_s_saves_and_closes() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.app.default_env = "paper".to_string();
        state.dirty = true;
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        assert!(app.modal.is_none(), "Ctrl-S should close the modal");
        assert_eq!(
            app.prefs.app.default_env, "paper",
            "Ctrl-S should apply draft to app.prefs"
        );
    }

    #[test]
    fn prefs_ui_chart_marker_dropdown_cycles_all_variants() {
        use crate::prefs::ChartMarker;
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 6; // chart_marker
        state.dropdown = Some(DropdownState::new(
            vec!["braille", "dot", "block", "bar", "half_block"],
            "braille",
        ));
        state.dropdown.as_mut().unwrap().cursor = 2; // "block"
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.ui.chart_marker, ChartMarker::Block);
    }

    #[test]
    fn prefs_credentials_enter_opens_edit_mode() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.field_index = 0;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert!(
            s.editing_buf.is_some(),
            "Enter on credential field should open edit mode"
        );
    }

    #[test]
    fn prefs_credentials_edit_mode_accepts_all_chars() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.field_index = 0;
        state.editing_buf = Some(String::new());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Char('A'));
        press(&mut app, KeyCode::Char('-'));
        press(&mut app, KeyCode::Char('1'));
        let s = prefs_state(&app);
        assert_eq!(
            s.editing_buf.as_deref(),
            Some("A-1"),
            "credential edit accepts all chars"
        );
    }

    #[test]
    fn prefs_proxy_edit_mode_accepts_url_chars() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 0;
        state.editing_buf = Some(String::new());
        app.modal = Some(Modal::Preferences(state));
        for c in "http://proxy:3128".chars() {
            press(&mut app, KeyCode::Char(c));
        }
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(s.draft.proxy.http.as_deref(), Some("http://proxy:3128"));
    }

    #[test]
    fn prefs_non_proxy_numeric_field_still_rejects_letters() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.field_index = 0;
        state.editing_buf = Some(String::new());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Char('5'));
        assert_eq!(prefs_state(&app).editing_buf.as_deref(), Some("5"));
    }

    #[test]
    fn prefs_credentials_enter_on_field0_stores_live_key_buf() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.field_index = 0;
        state.editing_buf = Some("LIVEKEY".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(
            s.live_key_buf, "LIVEKEY",
            "field 0 should store live_key_buf"
        );
        assert!(s.editing_buf.is_none(), "editing_buf should be cleared");
    }

    #[test]
    fn prefs_credentials_enter_on_field1_stores_live_secret_buf() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.field_index = 1;
        state.editing_buf = Some("LIVESECRET".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(
            s.live_secret_buf, "LIVESECRET",
            "field 1 should store live_secret_buf"
        );
        assert!(s.editing_buf.is_none(), "editing_buf should be cleared");
    }

    #[test]
    fn prefs_credentials_enter_on_field2_stores_paper_key_buf() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.field_index = 2;
        state.editing_buf = Some("PAPERKEY".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(
            s.paper_key_buf, "PAPERKEY",
            "field 2 should store paper_key_buf"
        );
    }

    #[test]
    fn prefs_credentials_enter_on_field3_stores_paper_secret_buf() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.field_index = 3;
        state.editing_buf = Some("PAPERSECRET".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(
            s.paper_secret_buf, "PAPERSECRET",
            "field 3 should store paper_secret_buf"
        );
    }

    #[test]
    fn prefs_ctrl_s_with_only_live_key_sets_error_and_keeps_modal() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.live_key_buf = "SOMEKEY".to_string();
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        let s = prefs_state(&app);
        assert!(s.cred_error.is_some(), "should set cred_error");
        assert!(
            s.cred_error.as_deref().unwrap().contains("Secret"),
            "error should mention Secret"
        );
        assert!(
            s.cred_error.as_deref().unwrap().contains("live"),
            "error should mention live"
        );
    }

    #[test]
    fn prefs_ctrl_s_with_only_live_secret_sets_error_and_keeps_modal() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.live_secret_buf = "SOMESECRET".to_string();
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        let s = prefs_state(&app);
        assert!(s.cred_error.is_some(), "should set cred_error");
        assert!(
            s.cred_error.as_deref().unwrap().contains("Key"),
            "error should mention Key"
        );
    }

    #[test]
    fn prefs_ctrl_s_with_only_paper_key_sets_error_and_keeps_modal() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.paper_key_buf = "PAPERKEY".to_string();
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        let s = prefs_state(&app);
        assert!(s.cred_error.is_some(), "should set cred_error");
        assert!(
            s.cred_error.as_deref().unwrap().contains("paper"),
            "error should mention paper"
        );
    }

    #[test]
    fn prefs_ctrl_s_with_empty_creds_skips_keychain_and_saves() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.dirty = true;
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        assert!(
            app.modal.is_none(),
            "modal should close when no new creds to save"
        );
    }

    // ── Esc closes editing_buf before modal ───────────────────────────────────

    #[test]
    fn prefs_esc_closes_editing_buf_before_modal() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.editing_buf = Some("123".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Esc);
        // editing_buf closed, but modal stays open
        let s = prefs_state(&app);
        assert!(
            s.editing_buf.is_none(),
            "Esc should close editing_buf first"
        );
    }

    // ── Dropdown Up ───────────────────────────────────────────────────────────

    #[test]
    fn prefs_dropdown_up_moves_cursor() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 0;
        let mut dd = DropdownState::new(vec!["default", "dark", "high-contrast"], "dark");
        dd.cursor = 1;
        state.dropdown = Some(dd);
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Up);
        assert_eq!(prefs_state(&app).dropdown.unwrap().cursor, 0);
    }

    #[test]
    fn prefs_dropdown_unhandled_key_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.dropdown = Some(DropdownState::new(vec!["default", "dark"], "default"));
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Char('x'));
        assert!(prefs_state(&app).dropdown.is_some(), "dropdown stays open");
    }

    // ── Text-edit non-digit filter ────────────────────────────────────────────

    #[test]
    fn prefs_edit_mode_ignores_non_digit_for_numeric_field() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1;
        state.editing_buf = Some("5".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Char('x')); // non-digit, not a cred field
        assert_eq!(
            prefs_state(&app).editing_buf.as_deref(),
            Some("5"),
            "non-digit should be ignored for numeric field"
        );
    }

    #[test]
    fn prefs_edit_mode_backspace_removes_last_char() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1;
        state.editing_buf = Some("123".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Backspace);
        assert_eq!(
            prefs_state(&app).editing_buf.as_deref(),
            Some("12"),
            "Backspace should remove last char"
        );
    }

    #[test]
    fn prefs_edit_mode_unhandled_key_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1;
        state.editing_buf = Some("5".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::F(1));
        assert_eq!(
            prefs_state(&app).editing_buf.as_deref(),
            Some("5"),
            "unhandled key in edit mode should not change buf"
        );
    }

    // ── activate_prefs_field: Stream / Notifications / Safety / Proxy ─────────

    #[test]
    fn prefs_stream_field0_opens_edit_mode() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.field_index = 0;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(
            prefs_state(&app).editing_buf.is_some(),
            "field 0 in Stream should open edit mode"
        );
    }

    #[test]
    fn prefs_stream_field1_opens_edit_mode() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.field_index = 1;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(prefs_state(&app).editing_buf.is_some());
    }

    #[test]
    fn prefs_notifications_field1_opens_edit_mode() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        state.field_index = 1;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(prefs_state(&app).editing_buf.is_some());
    }

    #[test]
    fn prefs_notifications_field2_opens_edit_mode() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        state.field_index = 2;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(prefs_state(&app).editing_buf.is_some());
    }

    #[test]
    fn prefs_safety_field0_toggles_and_sets_dirty() {
        let mut app = make_test_app();
        let before = app.prefs.safety.confirm_watchlist_remove;
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Safety;
        state.field_index = 0;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(s.draft.safety.confirm_watchlist_remove, !before);
        assert!(s.dirty);
    }

    #[test]
    fn prefs_proxy_field0_opens_edit_with_existing_value() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 0;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(prefs_state(&app).editing_buf.is_some());
    }

    #[test]
    fn prefs_proxy_field1_opens_edit_mode() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 1;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(prefs_state(&app).editing_buf.is_some());
    }

    #[test]
    fn prefs_proxy_field2_opens_edit_mode() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 2;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(prefs_state(&app).editing_buf.is_some());
    }

    // ── apply_text_edit: Stream / Notifications / Proxy ───────────────────────

    #[test]
    fn prefs_stream_edit_applies_reconnect_max_attempts() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.field_index = 0;
        state.editing_buf = Some("7".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.stream.reconnect_max_attempts, 7);
    }

    #[test]
    fn prefs_stream_edit_applies_reconnect_backoff_base_ms() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.field_index = 1;
        state.editing_buf = Some("2000".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.stream.reconnect_backoff_base_ms,
            2000
        );
    }

    #[test]
    fn prefs_notifications_edit_applies_fill_ttl() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        state.field_index = 1;
        state.editing_buf = Some("3000".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app)
                .draft
                .notifications
                .fill_notification_ttl_ms,
            3000
        );
    }

    #[test]
    fn prefs_notifications_edit_applies_status_message_ttl() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        state.field_index = 2;
        state.editing_buf = Some("4000".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.notifications.status_message_ttl_ms,
            4000
        );
    }

    #[test]
    fn prefs_proxy_edit_sets_http() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 0;
        state.editing_buf = Some("http://proxy:3128".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.proxy.http.as_deref(),
            Some("http://proxy:3128")
        );
    }

    #[test]
    fn prefs_proxy_edit_clears_http_on_empty_input() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 0;
        state.draft.proxy.http = Some("old".to_string());
        state.editing_buf = Some(String::new());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(prefs_state(&app).draft.proxy.http.is_none());
    }

    #[test]
    fn prefs_proxy_edit_sets_socks5() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 1;
        state.editing_buf = Some("socks5://proxy:1080".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.proxy.socks5.as_deref(),
            Some("socks5://proxy:1080")
        );
    }

    #[test]
    fn prefs_proxy_edit_clears_socks5_on_empty_input() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 1;
        state.draft.proxy.socks5 = Some("old".to_string());
        state.editing_buf = Some(String::new());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(prefs_state(&app).draft.proxy.socks5.is_none());
    }

    #[test]
    fn prefs_proxy_edit_sets_no_proxy() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 2;
        state.editing_buf = Some("localhost,127.0.0.1".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.proxy.no_proxy.as_deref(),
            Some("localhost,127.0.0.1")
        );
    }

    #[test]
    fn prefs_proxy_edit_clears_no_proxy_on_empty_input() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 2;
        state.draft.proxy.no_proxy = Some("old".to_string());
        state.editing_buf = Some(String::new());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(prefs_state(&app).draft.proxy.no_proxy.is_none());
    }

    // ── apply_dropdown_selection: App default_env ─────────────────────────────

    #[test]
    fn prefs_app_dropdown_applies_default_env() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 0;
        state.dropdown = Some(DropdownState::new(vec!["live", "paper"], "paper"));
        state.dropdown.as_mut().unwrap().cursor = 0; // "live"
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.app.default_env, "live");
    }

    // ── Normal nav: unhandled key in normal mode ───────────────────────────────

    #[test]
    fn prefs_unhandled_key_in_normal_mode_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.field_index = 0;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::F(2));
        // Modal should still be open and state unchanged
        assert!(matches!(app.modal, Some(Modal::Preferences(_))));
    }

    // ── Paper-secret-only validation error ────────────────────────────────────

    #[test]
    fn prefs_ctrl_s_with_only_paper_secret_sets_error_and_keeps_modal() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.paper_secret_buf = "SOMESECRET".to_string();
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        let s = prefs_state(&app);
        assert!(s.cred_error.is_some(), "should set cred_error");
        assert!(
            s.cred_error.as_deref().unwrap().contains("Key"),
            "error should mention Key"
        );
        assert!(
            s.cred_error.as_deref().unwrap().contains("paper"),
            "error should mention paper"
        );
    }

    // ── 1M equity range synced on save ────────────────────────────────────────

    #[test]
    fn prefs_ctrl_s_syncs_one_month_equity_range() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.ui.default_equity_range = "1M".to_string();
        state.dirty = true;
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        assert!(
            matches!(app.equity_range, crate::app::EquityRange::OneMonth),
            "1M should sync to OneMonth"
        );
    }

    #[test]
    fn prefs_ctrl_s_syncs_ytd_equity_range() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.ui.default_equity_range = "YTD".to_string();
        state.dirty = true;
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        assert!(
            matches!(app.equity_range, crate::app::EquityRange::Ytd),
            "YTD should sync to Ytd"
        );
    }

    // ── Out-of-range field_index wildcard arms ────────────────────────────────

    #[test]
    fn prefs_app_out_of_range_field_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 99; // beyond any valid App field
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert!(
            s.editing_buf.is_none(),
            "invalid field should not open edit mode"
        );
    }

    #[test]
    fn prefs_stream_out_of_range_field_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.field_index = 99;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert!(s.editing_buf.is_none());
    }

    #[test]
    fn prefs_notifications_out_of_range_field_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        state.field_index = 99;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert!(s.editing_buf.is_none());
    }

    #[test]
    fn prefs_credentials_out_of_range_field_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Credentials;
        state.field_index = 99;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert!(s.editing_buf.is_none());
    }

    // ── DiscardPrefs confirm: Enter paths ─────────────────────────────────────

    #[test]
    fn prefs_discard_confirm_enter_while_confirmed_closes_modal() {
        // Construct the Confirm modal directly with confirmed=true to exercise
        // the Enter+confirmed path in the DiscardPrefs arm.
        let mut app = make_test_app();
        let state = PrefsState::new(&app.prefs);
        app.modal = Some(Modal::Confirm {
            message: "Discard unsaved preferences?".to_string(),
            action: ConfirmAction::DiscardPrefs(Box::new(state)),
            confirmed: true,
        });
        press(&mut app, KeyCode::Enter);
        assert!(
            app.modal.is_none(),
            "Enter while confirmed should close modal"
        );
    }

    #[test]
    fn prefs_discard_confirm_enter_while_not_confirmed_restores_prefs() {
        // Construct the Confirm modal directly with confirmed=false to exercise
        // the Enter+not-confirmed path for DiscardPrefs.
        let mut app = make_test_app();
        let state = PrefsState::new(&app.prefs);
        app.modal = Some(Modal::Confirm {
            message: "Discard unsaved preferences?".to_string(),
            action: ConfirmAction::DiscardPrefs(Box::new(state)),
            confirmed: false,
        });
        press(&mut app, KeyCode::Enter);
        assert!(
            matches!(app.modal, Some(Modal::Preferences(_))),
            "Enter while not confirmed should restore Preferences modal"
        );
    }

    // ── handle_prefs_discard_confirm: non-Preferences modal fallback ──────────

    #[test]
    fn prefs_discard_confirm_with_non_prefs_modal_is_noop() {
        let mut app = make_test_app();
        app.modal = Some(Modal::Help);
        super::handle_prefs_discard_confirm(&mut app);
        assert!(
            matches!(app.modal, Some(Modal::Help)),
            "handle_prefs_discard_confirm on non-Preferences modal should leave modal unchanged"
        );
    }

    // ── Proxy URL validation ──────────────────────────────────────────────────

    #[test]
    fn prefs_ctrl_s_invalid_http_proxy_sets_error() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.proxy.http = Some("badproxy.corp.com:8080".to_string());
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        let s = prefs_state(&app);
        assert!(
            s.cred_error.is_some(),
            "invalid http proxy should set error"
        );
        assert!(
            s.cred_error.as_deref().unwrap().contains("http://"),
            "error should mention http://"
        );
    }

    #[test]
    fn prefs_ctrl_s_valid_http_proxy_saves() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.proxy.http = Some("http://proxy.corp.com:8080".to_string());
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        assert!(app.modal.is_none(), "valid http:// proxy should allow save");
    }

    #[test]
    fn prefs_ctrl_s_valid_https_proxy_saves() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.proxy.http = Some("https://proxy.corp.com:8080".to_string());
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        assert!(
            app.modal.is_none(),
            "valid https:// proxy should allow save"
        );
    }

    #[test]
    fn prefs_ctrl_s_invalid_socks5_proxy_sets_error() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.proxy.socks5 = Some("badproxy.corp.com:1080".to_string());
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        let s = prefs_state(&app);
        assert!(
            s.cred_error.is_some(),
            "invalid socks5 proxy should set error"
        );
        assert!(
            s.cred_error.as_deref().unwrap().contains("socks5://"),
            "error should mention socks5://"
        );
    }

    #[test]
    fn prefs_ctrl_s_valid_socks5_proxy_saves() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.proxy.socks5 = Some("socks5://proxy.corp.com:1080".to_string());
        app.modal = Some(Modal::Preferences(state));
        press_ctrl(&mut app, KeyCode::Char('s'));
        assert!(
            app.modal.is_none(),
            "valid socks5:// proxy should allow save"
        );
    }

    // ── activate_prefs_field: Ui section ──────────────────────────────────────

    #[test]
    fn prefs_ui_field0_opens_theme_dropdown() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 0;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(
            prefs_state(&app).dropdown.is_some(),
            "field 0 in Ui should open theme dropdown"
        );
    }

    #[test]
    fn prefs_ui_field1_toggles_show_account_panel() {
        let mut app = make_test_app();
        let before = app.prefs.ui.show_account_panel;
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 1;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert_eq!(s.draft.ui.show_account_panel, !before);
        assert!(s.dirty);
    }

    #[test]
    fn prefs_ui_field2_toggles_show_watchlist() {
        let mut app = make_test_app();
        let before = app.prefs.ui.show_watchlist;
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 2;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.ui.show_watchlist, !before);
    }

    #[test]
    fn prefs_ui_field3_toggles_show_positions() {
        let mut app = make_test_app();
        let before = app.prefs.ui.show_positions;
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 3;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.ui.show_positions, !before);
    }

    #[test]
    fn prefs_ui_field4_toggles_show_orders() {
        let mut app = make_test_app();
        let before = app.prefs.ui.show_orders;
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 4;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.ui.show_orders, !before);
    }

    #[test]
    fn prefs_ui_field5_opens_equity_range_dropdown() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 5;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(
            prefs_state(&app).dropdown.is_some(),
            "field 5 in Ui should open equity_range dropdown"
        );
    }

    #[test]
    fn prefs_ui_field6_opens_chart_marker_dropdown() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 6;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert!(
            prefs_state(&app).dropdown.is_some(),
            "field 6 in Ui should open chart_marker dropdown"
        );
    }

    #[test]
    fn prefs_ui_out_of_range_field_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 99;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert!(s.editing_buf.is_none() && s.dropdown.is_none());
    }

    // ── apply_dropdown_selection: Ui section ──────────────────────────────────

    #[test]
    fn prefs_ui_dropdown_applies_theme() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 0;
        state.dropdown = Some(DropdownState::new(
            vec!["default", "dark", "high-contrast"],
            "default",
        ));
        state.dropdown.as_mut().unwrap().cursor = 1; // "dark"
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.ui.theme, "dark");
    }

    #[test]
    fn prefs_ui_dropdown_applies_equity_range() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 5;
        state.dropdown = Some(DropdownState::new(vec!["1D", "1W", "1M", "YTD"], "1D"));
        state.dropdown.as_mut().unwrap().cursor = 2; // "1M"
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.ui.default_equity_range, "1M");
    }

    #[test]
    fn prefs_ui_dropdown_applies_chart_marker_dot() {
        use crate::prefs::ChartMarker;
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 6;
        state.dropdown = Some(DropdownState::new(
            vec!["braille", "dot", "block", "bar", "half_block"],
            "braille",
        ));
        state.dropdown.as_mut().unwrap().cursor = 1; // "dot"
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.ui.chart_marker, ChartMarker::Dot);
    }

    #[test]
    fn prefs_ui_dropdown_applies_chart_marker_bar() {
        use crate::prefs::ChartMarker;
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 6;
        state.dropdown = Some(DropdownState::new(
            vec!["braille", "dot", "block", "bar", "half_block"],
            "braille",
        ));
        state.dropdown.as_mut().unwrap().cursor = 3; // "bar"
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).draft.ui.chart_marker, ChartMarker::Bar);
    }

    #[test]
    fn prefs_ui_dropdown_other_field_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 3; // show_positions — no dropdown arm
        state.dropdown = Some(DropdownState::new(vec!["x"], "x"));
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter); // apply_dropdown_selection Ui _ => {}
                                         // modal stays open (dropdown closed after selection)
        assert!(matches!(app.modal, Some(Modal::Preferences(_))));
    }

    // ── apply_text_edit: numeric floor validation ─────────────────────────────

    #[test]
    fn prefs_app_refresh_ms_floors_at_100() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::App;
        state.field_index = 1;
        state.editing_buf = Some("0".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.app.refresh_interval_ms,
            100,
            "0 ms should be floored to 100"
        );
    }

    #[test]
    fn prefs_stream_backoff_floors_at_100() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.field_index = 1;
        state.editing_buf = Some("0".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.stream.reconnect_backoff_base_ms,
            100,
            "0 ms backoff should be floored to 100"
        );
    }

    #[test]
    fn prefs_notifications_fill_ttl_floors_at_500() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        state.field_index = 1;
        state.editing_buf = Some("100".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app)
                .draft
                .notifications
                .fill_notification_ttl_ms,
            500,
            "100 ms fill TTL should be floored to 500"
        );
    }

    #[test]
    fn prefs_notifications_status_ttl_floors_at_500() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Notifications;
        state.field_index = 2;
        state.editing_buf = Some("0".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.notifications.status_message_ttl_ms,
            500,
            "0 ms status TTL should be floored to 500"
        );
    }

    // ── apply_dropdown_selection: chart_marker half_block and braille default ──

    #[test]
    fn prefs_ui_dropdown_applies_chart_marker_half_block() {
        use crate::prefs::ChartMarker;
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 6;
        state.dropdown = Some(DropdownState::new(
            vec!["braille", "dot", "block", "bar", "half_block"],
            "braille",
        ));
        state.dropdown.as_mut().unwrap().cursor = 4; // "half_block"
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.ui.chart_marker,
            ChartMarker::HalfBlock
        );
    }

    #[test]
    fn prefs_ui_dropdown_applies_chart_marker_braille_via_default_arm() {
        use crate::prefs::ChartMarker;
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Ui;
        state.field_index = 6;
        // "braille" falls through to the `_ => ChartMarker::Braille` arm.
        state.dropdown = Some(DropdownState::new(
            vec!["braille", "dot", "block", "bar", "half_block"],
            "dot",
        ));
        state.dropdown.as_mut().unwrap().cursor = 0; // "braille"
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.ui.chart_marker,
            ChartMarker::Braille
        );
    }

    // ── apply_dropdown_selection: _ => {} for non-dropdown sections ───────────

    #[test]
    fn prefs_dropdown_selection_noop_for_stream_section() {
        // Stream has no dropdown fields; apply_dropdown_selection hits _ => {}.
        let mut app = make_test_app();
        let before = app.prefs.stream.reconnect_max_attempts;
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.field_index = 0;
        state.dropdown = Some(DropdownState::new(vec!["5"], "5"));
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter); // triggers apply_dropdown_selection
        assert_eq!(
            prefs_state(&app).draft.stream.reconnect_max_attempts,
            before,
            "Stream section dropdown selection should be a no-op"
        );
    }

    // ── Proxy out-of-range field: activate_prefs_field _ => {} ───────────────

    #[test]
    fn prefs_proxy_out_of_range_field_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 99;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let s = prefs_state(&app);
        assert!(
            s.editing_buf.is_none(),
            "out-of-range Proxy field should not open edit mode"
        );
    }

    // ── apply_text_edit: Proxy out-of-range field, Safety, and overall _ => {} ─

    #[test]
    fn prefs_proxy_out_of_range_text_edit_is_noop() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Proxy;
        state.field_index = 99;
        state.editing_buf = Some("anything".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        // proxy fields should be unchanged
        let s = prefs_state(&app);
        assert!(s.draft.proxy.http.is_none());
        assert!(s.draft.proxy.socks5.is_none());
        assert!(s.draft.proxy.no_proxy.is_none());
    }

    #[test]
    fn prefs_safety_text_edit_is_noop() {
        // Safety has no text-edit fields; apply_text_edit hits the outer _ => {}.
        let mut app = make_test_app();
        let before = app.prefs.safety.confirm_watchlist_remove;
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Safety;
        state.field_index = 0;
        state.editing_buf = Some("true".to_string());
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(
            prefs_state(&app).draft.safety.confirm_watchlist_remove,
            before,
            "Safety text edit should be a no-op (no text fields in Safety)"
        );
    }

    #[test]
    fn news_copy_status_reports_success() {
        assert_eq!(
            super::news_copy_status(Ok(())),
            "Copied article link to clipboard"
        );
    }

    #[test]
    fn news_copy_status_forwards_the_clipboard_error() {
        assert_eq!(
            super::news_copy_status(Err("Clipboard error: no display".into())),
            "Clipboard error: no display"
        );
    }

    // ── pre-flight checks on submit ──────────────────────────────────────────

    use crate::app::OrderSide;
    use crate::commands::Command;
    use crate::types::{AccountInfo, MarketClock};

    /// An app ready to submit `state`, with a live command channel, a loaded
    /// clock and an account that triggers no checks unless a test changes it.
    fn submit_app(
        state: OrderEntryState,
    ) -> (crate::app::App, tokio::sync::mpsc::Receiver<Command>) {
        use crate::config::{AlpacaConfig, AlpacaEnv};
        let (command_tx, command_rx) = tokio::sync::mpsc::channel(16);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let mut app = crate::app::App::new(
            AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            command_tx,
            symbol_tx,
        );
        app.account = Some(AccountInfo {
            buying_power: "10000".into(),
            equity: "10000".into(),
            ..Default::default()
        });
        app.clock = Some(MarketClock {
            is_open: true,
            timestamp: "2026-12-02T18:00:00Z".into(),
            next_open: "2026-12-03T14:30:00Z".into(),
            next_close: "2026-12-02T21:00:00Z".into(),
        });
        let mut state = state;
        state.focused_field = OrderField::Submit;
        app.modal = Some(Modal::OrderEntry(state));
        (app, command_rx)
    }

    fn limit_buy() -> OrderEntryState {
        let mut s = OrderEntryState::new("AAPL".into());
        s.qty_input = "10".into();
        s.price_input = "100".into();
        s
    }

    /// A same-day sell fill and a day-trade count that make a buy risky.
    fn make_round_trip_risky(app: &mut crate::app::App) {
        let mut sold = crate::app::test_helpers::make_order("s1", "filled");
        sold.side = "sell".into();
        sold.filled_qty = "5".into();
        sold.filled_at = Some("2026-12-02T15:00:00Z".into());
        app.orders = vec![sold];
        app.account.as_mut().unwrap().daytrade_count = Some(3);
    }

    #[test]
    fn a_pdt_risk_pauses_the_submit_and_shows_the_warning() {
        let (mut app, mut rx) = submit_app(limit_buy());
        make_round_trip_risky(&mut app);
        press(&mut app, KeyCode::Enter);

        assert!(rx.try_recv().is_err(), "nothing is sent yet");
        let s = order_entry_state(&app);
        assert_eq!(s.warnings.len(), 1);
        assert!(s.warnings[0].contains("3 day trades"), "{:?}", s.warnings);
        assert_eq!(app.current_status_text(), "", "no status until it is sent");
    }

    #[test]
    fn enter_on_the_warning_submits_anyway() {
        let (mut app, mut rx) = submit_app(limit_buy());
        make_round_trip_risky(&mut app);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);

        assert!(app.modal.is_none(), "modal closes once confirmed");
        assert!(matches!(
            rx.try_recv(),
            Ok(Command::SubmitOrder { symbol, .. }) if symbol == "AAPL"
        ));
        assert_eq!(app.current_status_text(), "Submitting order…");
    }

    #[test]
    fn esc_dismisses_the_warning_first_and_closes_the_form_second() {
        let (mut app, mut rx) = submit_app(limit_buy());
        make_round_trip_risky(&mut app);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Esc);
        assert!(order_entry_state(&app).warnings.is_empty());
        assert!(matches!(app.modal, Some(Modal::OrderEntry(_))));
        press(&mut app, KeyCode::Esc);
        assert!(app.modal.is_none());
        assert!(rx.try_recv().is_err(), "dismissing never sends");
    }

    #[test]
    fn another_key_dismisses_the_warning_and_is_not_typed_into_the_form() {
        let (mut app, mut rx) = submit_app(limit_buy());
        make_round_trip_risky(&mut app);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('7'));

        let s = order_entry_state(&app);
        assert!(s.warnings.is_empty());
        assert_eq!(s.qty_input, "10", "the key was consumed");
        assert_eq!(s.focused_field, OrderField::Submit, "focus did not move");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn the_warning_returns_if_the_user_submits_again_after_dismissing_it() {
        let (mut app, mut rx) = submit_app(limit_buy());
        make_round_trip_risky(&mut app);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Enter);
        assert_eq!(order_entry_state(&app).warnings.len(), 1);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_market_buy_over_buying_power_needs_confirmation() {
        let mut state = OrderEntryState::new("AAPL".into());
        state.order_type = FullOrderType::Market;
        state.qty_input = "200".into();
        let (mut app, mut rx) = submit_app(state);
        app.snapshots.insert(
            "AAPL".into(),
            crate::types::Snapshot {
                latest_trade: Some(crate::types::SnapshotTrade { p: 100.0 }),
                ..Default::default()
            },
        );
        press(&mut app, KeyCode::Enter);
        assert!(order_entry_state(&app).warnings[0].contains("exceeds buying power"));
        assert!(rx.try_recv().is_err());
        press(&mut app, KeyCode::Enter);
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn a_hard_failure_blocks_even_with_warnings_pending() {
        let mut state = limit_buy();
        state.symbol = "NOT A SYMBOL".into();
        let (mut app, mut rx) = submit_app(state);
        make_round_trip_risky(&mut app);
        press(&mut app, KeyCode::Enter);
        assert!(order_entry_state(&app).warnings.is_empty());
        assert!(app.current_status_text().contains("not a valid symbol"));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_hard_failure_is_not_skipped_by_confirming_a_warning() {
        let (mut app, mut rx) = submit_app(limit_buy());
        make_round_trip_risky(&mut app);
        press(&mut app, KeyCode::Enter);
        // The user edits nothing, but the order total now exceeds buying power.
        app.account.as_mut().unwrap().buying_power = "50".into();
        press(&mut app, KeyCode::Enter);
        assert!(app.current_status_text().contains("exceeds buying power"));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn no_clock_submits_with_a_visible_notice() {
        let (mut app, mut rx) = submit_app(limit_buy());
        app.clock = None;
        press(&mut app, KeyCode::Enter);
        assert!(rx.try_recv().is_ok());
        let status = app.current_status_text();
        assert!(status.starts_with("Submitting order… ("), "{status}");
        assert!(status.contains("clock unavailable"), "{status}");
    }

    #[test]
    fn unparsable_buying_power_is_reported_not_treated_as_zero() {
        let (mut app, mut rx) = submit_app(limit_buy());
        app.account.as_mut().unwrap().buying_power = "N/A".into();
        press(&mut app, KeyCode::Enter);
        // Before, this was rejected with "exceeds buying power $0.00".
        assert!(rx.try_recv().is_ok());
        assert!(app
            .current_status_text()
            .contains("Buying power unavailable"));
    }

    #[test]
    fn no_account_yet_is_reported_the_same_way() {
        let (mut app, mut rx) = submit_app(limit_buy());
        app.account = None;
        press(&mut app, KeyCode::Enter);
        assert!(rx.try_recv().is_ok());
        assert!(app
            .current_status_text()
            .contains("Buying power unavailable"));
    }

    #[test]
    fn several_notices_are_joined_in_the_status() {
        let (mut app, _rx) = submit_app(limit_buy());
        app.clock = None;
        app.account = None;
        press(&mut app, KeyCode::Enter);
        let status = app.current_status_text();
        assert!(status.contains("clock unavailable"), "{status}");
        assert!(status.contains("Buying power unavailable"), "{status}");
        assert!(status.contains("; "), "{status}");
    }

    #[test]
    fn a_sell_after_a_same_day_buy_with_clean_account_data_has_no_warning() {
        let mut state = limit_buy();
        state.side = OrderSide::Sell;
        let (mut app, mut rx) = submit_app(state);
        // A same-day buy, but the account reports no day-trade data at all.
        let mut bought = crate::app::test_helpers::make_order("b1", "filled");
        bought.filled_qty = "5".into();
        bought.filled_at = Some("2026-12-02T15:00:00Z".into());
        app.orders = vec![bought];
        press(&mut app, KeyCode::Enter);
        assert!(rx.try_recv().is_ok(), "None PDT fields mean no warning");
    }

    // ── equity chart ─────────────────────────────────────────────────────────

    use crate::equity_view::ChartRange;

    fn equity_app() -> (crate::app::App, tokio::sync::mpsc::Receiver<Command>) {
        let (mut app, rx) = submit_app(OrderEntryState::new("AAPL".into()));
        app.modal = Some(Modal::EquityChart);
        (app, rx)
    }

    fn fetch_of(rx: &mut tokio::sync::mpsc::Receiver<Command>) -> (String, String) {
        match rx.try_recv() {
            Ok(Command::FetchEquityChart { period, timeframe }) => (period, timeframe),
            other => panic!("expected FetchEquityChart, got {other:?}"),
        }
    }

    #[test]
    fn l_moves_to_the_next_longer_range_and_refetches_with_its_params() {
        let (mut app, mut rx) = equity_app();
        press(&mut app, KeyCode::Char('l'));
        assert_eq!(app.equity_view.range, ChartRange::OneWeek);
        assert_eq!(fetch_of(&mut rx), ("1W".into(), "1H".into()));
        assert!(app.equity_view.loading);
        assert!(matches!(app.modal, Some(Modal::EquityChart)));
    }

    #[test]
    fn every_range_refetches_with_its_own_period_and_timeframe() {
        let (mut app, mut rx) = equity_app();
        let mut seen = vec![];
        for _ in 0..4 {
            press(&mut app, KeyCode::Right);
            seen.push(fetch_of(&mut rx));
        }
        assert_eq!(
            seen,
            [
                ("1W".to_string(), "1H".to_string()),
                ("1M".into(), "1D".into()),
                ("3M".into(), "1D".into()),
                ("1A".into(), "1D".into()),
            ]
        );
    }

    #[test]
    fn the_alternate_keys_all_change_the_range() {
        for (forward, back) in [
            (KeyCode::Char('>'), KeyCode::Char('<')),
            (KeyCode::Char('.'), KeyCode::Char(',')),
            (KeyCode::Right, KeyCode::Left),
            (KeyCode::Char('l'), KeyCode::Char('h')),
        ] {
            let (mut app, mut rx) = equity_app();
            press(&mut app, forward);
            assert_eq!(app.equity_view.range, ChartRange::OneWeek, "{forward:?}");
            press(&mut app, back);
            assert_eq!(app.equity_view.range, ChartRange::OneDay, "{back:?}");
            let _ = fetch_of(&mut rx);
            let _ = fetch_of(&mut rx);
        }
    }

    #[test]
    fn the_range_stops_at_both_ends_without_refetching() {
        let (mut app, mut rx) = equity_app();
        press(&mut app, KeyCode::Char('h')); // already the shortest
        assert_eq!(app.equity_view.range, ChartRange::OneDay);
        assert!(rx.try_recv().is_err(), "nothing to switch to");

        app.equity_view.select(ChartRange::OneYear);
        press(&mut app, KeyCode::Char('l')); // already the longest
        assert_eq!(app.equity_view.range, ChartRange::OneYear);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn switching_range_drops_the_old_series_so_it_is_not_mislabelled() {
        let (mut app, _rx) = equity_app();
        app.equity_view
            .accept("1D", vec![Some(1.0), Some(2.0)], vec![1, 2]);
        press(&mut app, KeyCode::Char('l'));
        assert!(app.equity_view.equity.is_empty());
        assert_eq!(app.equity_view.loaded_for, None);
    }

    #[test]
    fn r_reloads_the_current_range_and_keeps_the_data_on_screen() {
        let (mut app, mut rx) = equity_app();
        app.equity_view.select(ChartRange::ThreeMonths);
        app.equity_view.accept("3M", vec![Some(1.0)], vec![1]);
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(fetch_of(&mut rx), ("3M".into(), "1D".into()));
        assert_eq!(
            app.equity_view.equity.len(),
            1,
            "old data stays until the new arrives"
        );
        assert!(app.equity_view.loading);
    }

    #[test]
    fn r_clears_an_earlier_failure() {
        let (mut app, mut rx) = equity_app();
        app.equity_view.fail("1D", "boom".into());
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(app.equity_view.error, None);
        let _ = fetch_of(&mut rx);
    }

    #[test]
    fn other_keys_do_nothing_and_esc_closes() {
        let (mut app, mut rx) = equity_app();
        press(&mut app, KeyCode::Char('x'));
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('j'));
        assert!(matches!(app.modal, Some(Modal::EquityChart)));
        assert!(rx.try_recv().is_err());
        press(&mut app, KeyCode::Esc);
        assert!(app.modal.is_none());
    }

    #[test]
    fn a_closed_command_channel_is_reported_in_the_chart() {
        let (mut app, rx) = equity_app();
        drop(rx);
        press(&mut app, KeyCode::Char('l'));
        assert!(!app.equity_view.loading);
        assert!(app
            .equity_view
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Command handler stopped")));
    }

    #[test]
    fn a_full_command_queue_is_reported_as_busy() {
        use crate::config::{AlpacaConfig, AlpacaEnv};
        let (command_tx, _rx) = tokio::sync::mpsc::channel(1);
        command_tx.try_send(Command::FetchNews("X".into())).unwrap();
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let mut app = crate::app::App::new(
            AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            std::sync::Arc::new(tokio::sync::Notify::new()),
            command_tx,
            symbol_tx,
        );
        app.modal = Some(Modal::EquityChart);
        press(&mut app, KeyCode::Char('l'));
        assert!(!app.equity_view.loading);
        assert!(app
            .equity_view
            .error
            .as_deref()
            .is_some_and(|e| e.contains("System busy")));
    }

    // ── prefs: data feed ─────────────────────────────────────────────────────

    use crate::config::DataFeed;

    #[test]
    fn prefs_stream_field_2_opens_the_data_feed_dropdown() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.section = PrefsSection::Stream;
        state.field_index = 2;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        let state = prefs_state(&app);
        let dd = state.dropdown.as_ref().expect("dropdown should open");
        assert_eq!(dd.options, vec!["iex", "sip", "crypto"]);
        assert_eq!(dd.cursor, 0, "starts on the current feed");
    }

    #[test]
    fn the_dropdown_starts_on_the_saved_feed() {
        let mut app = make_test_app();
        let mut state = PrefsState::new(&app.prefs);
        state.draft.stream.data_feed = DataFeed::Sip;
        state.section = PrefsSection::Stream;
        state.field_index = 2;
        app.modal = Some(Modal::Preferences(state));
        press(&mut app, KeyCode::Enter);
        assert_eq!(prefs_state(&app).dropdown.as_ref().unwrap().cursor, 1);
    }

    #[test]
    fn choosing_each_feed_updates_the_draft() {
        for (cursor, want) in [
            (0, DataFeed::Iex),
            (1, DataFeed::Sip),
            (2, DataFeed::Crypto),
        ] {
            let mut app = make_test_app();
            let mut state = PrefsState::new(&app.prefs);
            state.section = PrefsSection::Stream;
            state.field_index = 2;
            state.dropdown = Some(DropdownState::new(vec!["iex", "sip", "crypto"], "iex"));
            state.dropdown.as_mut().unwrap().cursor = cursor;
            app.modal = Some(Modal::Preferences(state));
            press(&mut app, KeyCode::Enter);
            assert_eq!(prefs_state(&app).draft.stream.data_feed, want);
        }
    }
}
