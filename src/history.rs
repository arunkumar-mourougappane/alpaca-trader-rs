//! State of the trade history panel (tab 5).
use chrono::Utc;
use ratatui::widgets::TableState;

use crate::market_hours::eastern;
use crate::trades::{self, DateRange, Trade};
use crate::types::Order;

/// Which filter the panel is prompting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryFilter {
    /// Symbol substring, opened with `/`.
    Symbol,
    /// Date range, opened with `d`.
    Date,
}

/// An open filter prompt: the filter being edited and the text typed so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPrompt {
    /// The filter being edited.
    pub filter: HistoryFilter,
    /// Text typed so far.
    pub input: String,
    /// Why the last submit was rejected, if it was.
    pub error: Option<String>,
}

/// Closed orders, the trades derived from them, and the active filters.
#[derive(Debug, Default)]
pub struct HistoryState {
    /// Every trade, newest first, with FIFO P&L computed over the whole history.
    pub trades: Vec<Trade>,
    /// `true` once a load has finished successfully.
    pub loaded: bool,
    /// `true` while a load is in flight.
    pub loading: bool,
    /// Why the last load failed. Blocks automatic retries until `r` clears it.
    pub error: Option<String>,
    /// `true` when the load stopped at the page cap with older orders unread.
    pub truncated: bool,
    /// Symbol substring filter; empty shows every symbol.
    pub symbol_filter: String,
    /// Date range filter.
    pub date_filter: DateRange,
    /// The filter prompt, while one is open.
    pub prompt: Option<HistoryPrompt>,
    /// Row selection within [`HistoryState::visible`].
    pub table: TableState,
}

impl HistoryState {
    /// `true` when a load should be started: nothing loaded, nothing in flight,
    /// and no earlier failure waiting for the user to retry.
    pub fn needs_fetch(&self) -> bool {
        !self.loaded && !self.loading && self.error.is_none()
    }

    /// Discard the loaded data's freshness so the next visit reloads it. The
    /// trades on screen stay until the new ones arrive.
    pub fn invalidate(&mut self) {
        self.loaded = false;
        self.error = None;
    }

    /// Replace the history with trades derived from `orders`.
    pub fn set_orders(&mut self, orders: &[Order], truncated: bool) {
        self.trades = trades::build_trades(orders, &Utc);
        // Date each fill by the market's calendar, not the machine's.
        for trade in &mut self.trades {
            trade.date = eastern(trade.filled_at).date_naive();
        }
        self.truncated = truncated;
        self.loaded = true;
        self.loading = false;
        self.error = None;
        self.clamp_selection();
    }

    /// Record a failed load.
    pub fn set_error(&mut self, message: String) {
        self.loading = false;
        self.error = Some(message);
    }

    /// The trades passing the symbol and date filters, newest first.
    pub fn visible(&self) -> Vec<&Trade> {
        self.trades
            .iter()
            .filter(|t| trades::matches(t, &self.symbol_filter, &self.date_filter))
            .collect()
    }

    /// `true` when any filter narrows the table.
    pub fn is_filtered(&self) -> bool {
        !self.symbol_filter.is_empty() || !self.date_filter.is_unbounded()
    }

    /// Symbol of the selected row.
    pub fn selected_symbol(&self) -> Option<String> {
        let i = self.table.selected()?;
        self.visible().get(i).map(|t| t.symbol.clone())
    }

    /// Keep the selection on a row that exists, selecting the first when none was.
    pub fn clamp_selection(&mut self) {
        let len = self.visible().len();
        if len == 0 {
            self.table.select(None);
        } else {
            let i = self.table.selected().unwrap_or(0).min(len - 1);
            self.table.select(Some(i));
        }
    }

    /// Drop both filters.
    pub fn clear_filters(&mut self) {
        self.symbol_filter.clear();
        self.date_filter = DateRange::default();
        self.clamp_selection();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::OrderId;
    use rust_decimal_macros::dec;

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

    fn loaded() -> HistoryState {
        let mut h = HistoryState::default();
        h.set_orders(
            &[
                order("1", "AAPL", "buy", "100", "2026-03-02T15:00:00Z"),
                order("2", "AAPL", "sell", "110", "2026-03-10T15:00:00Z"),
                order("3", "TSLA", "buy", "300", "2026-03-20T15:00:00Z"),
            ],
            false,
        );
        h
    }

    #[test]
    fn a_fresh_state_needs_a_fetch() {
        assert!(HistoryState::default().needs_fetch());
    }

    #[test]
    fn no_fetch_while_loading_after_loading_or_after_a_failure() {
        let mut h = HistoryState {
            loading: true,
            ..Default::default()
        };
        assert!(!h.needs_fetch());
        h.loading = false;
        h.set_error("boom".into());
        assert!(!h.needs_fetch(), "a failure waits for the user to retry");
        let h = loaded();
        assert!(!h.needs_fetch());
    }

    #[test]
    fn invalidate_re_arms_the_fetch_and_clears_a_failure_but_keeps_trades() {
        let mut h = loaded();
        h.invalidate();
        assert!(h.needs_fetch());
        assert_eq!(h.trades.len(), 3, "old data stays on screen meanwhile");
        let mut h = HistoryState::default();
        h.set_error("boom".into());
        h.invalidate();
        assert!(h.needs_fetch());
        assert!(h.error.is_none());
    }

    #[test]
    fn set_orders_marks_loaded_and_selects_the_first_row() {
        let mut h = HistoryState {
            loading: true,
            error: Some("old".into()),
            ..Default::default()
        };
        h.set_orders(
            &[order("1", "AAPL", "buy", "100", "2026-03-02T15:00:00Z")],
            true,
        );
        assert!(h.loaded && !h.loading && h.truncated);
        assert!(h.error.is_none());
        assert_eq!(h.table.selected(), Some(0));
    }

    #[test]
    fn fills_are_dated_by_the_eastern_calendar() {
        let mut h = HistoryState::default();
        // 8 PM Eastern on the 29th is already the 30th in UTC.
        h.set_orders(
            &[order("1", "AAPL", "buy", "100", "2026-12-30T01:00:00Z")],
            false,
        );
        assert_eq!(h.trades[0].date.to_string(), "2026-12-29");
    }

    #[test]
    fn set_orders_with_nothing_leaves_no_selection() {
        let mut h = HistoryState::default();
        h.set_orders(&[], false);
        assert!(h.loaded);
        assert_eq!(h.table.selected(), None);
    }

    #[test]
    fn set_error_stops_loading() {
        let mut h = HistoryState {
            loading: true,
            ..Default::default()
        };
        h.set_error("nope".into());
        assert!(!h.loading);
        assert_eq!(h.error.as_deref(), Some("nope"));
    }

    #[test]
    fn visible_applies_both_filters() {
        let mut h = loaded();
        assert_eq!(h.visible().len(), 3);
        h.symbol_filter = "aapl".into();
        assert_eq!(h.visible().len(), 2);
        h.date_filter = DateRange::parse("2026-03-05..").unwrap();
        assert_eq!(h.visible().len(), 1);
        assert!(h.is_filtered());
    }

    #[test]
    fn is_filtered_reflects_either_filter() {
        let mut h = loaded();
        assert!(!h.is_filtered());
        h.symbol_filter = "A".into();
        assert!(h.is_filtered());
        h.symbol_filter.clear();
        h.date_filter = DateRange::parse("..2026-03-05").unwrap();
        assert!(h.is_filtered());
    }

    #[test]
    fn clamp_selection_pulls_the_cursor_back_inside_a_shrunken_list() {
        let mut h = loaded();
        h.table.select(Some(2));
        h.symbol_filter = "AAPL".into();
        h.clamp_selection();
        assert_eq!(h.table.selected(), Some(1));
        h.symbol_filter = "NOPE".into();
        h.clamp_selection();
        assert_eq!(h.table.selected(), None);
    }

    #[test]
    fn selected_symbol_follows_the_filtered_rows() {
        let mut h = loaded();
        // Newest first: TSLA buy, AAPL sell, AAPL buy.
        h.table.select(Some(0));
        assert_eq!(h.selected_symbol().as_deref(), Some("TSLA"));
        h.symbol_filter = "AAPL".into();
        h.clamp_selection();
        assert_eq!(h.selected_symbol().as_deref(), Some("AAPL"));
        h.table.select(None);
        assert_eq!(h.selected_symbol(), None);
    }

    #[test]
    fn clear_filters_restores_every_row() {
        let mut h = loaded();
        h.symbol_filter = "TSLA".into();
        h.date_filter = DateRange::parse("2026-03-01..").unwrap();
        h.clear_filters();
        assert!(!h.is_filtered());
        assert_eq!(h.visible().len(), 3);
        assert_eq!(h.table.selected(), Some(0));
    }
}
