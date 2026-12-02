//! Commands sent across the sync/async boundary from the UI to the async handler task.
use rust_decimal::Decimal;

use crate::types::{OrderId, WatchlistId};

/// Commands sent from `update()` (sync) to the async command-handler task.
///
/// This enum bridges the sync/async boundary for all mutation operations
/// initiated from key-press handlers in the UI layer.
#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Command {
    /// Submit a new order to the broker.
    SubmitOrder {
        /// Ticker symbol to trade (e.g., `"AAPL"`).
        symbol: String,
        /// Order direction: `"buy"` or `"sell"`.
        side: String,
        /// Execution type: `"market"`, `"limit"`, `"stop"`, `"stop_limit"`, `"trailing_stop"`.
        order_type: String,
        /// Whole-share quantity; `None` when using notional.
        qty: Option<Decimal>,
        /// Limit price for limit and stop-limit orders; `None` otherwise.
        limit_price: Option<Decimal>,
        /// Stop trigger price for stop and stop-limit orders; `None` otherwise.
        stop_price: Option<Decimal>,
        /// Dollar trail amount for trailing-stop orders; `None` otherwise.
        trail_price: Option<Decimal>,
        /// Percentage trail for trailing-stop orders; `None` otherwise.
        trail_percent: Option<Decimal>,
        /// Time-in-force: `"day"` or `"gtc"`.
        time_in_force: String,
        /// Allow execution during extended hours; only valid for limit/day orders.
        extended_hours: bool,
        /// Take-profit limit price for bracket orders; `None` for simple orders.
        take_profit_price: Option<Decimal>,
        /// Stop-loss stop price for bracket orders; `None` for simple orders.
        stop_loss_price: Option<Decimal>,
        /// Stop-loss limit price for bracket orders (makes it a stop-limit leg); `None` for market SL.
        stop_loss_limit_price: Option<Decimal>,
    },
    /// Cancel an open order identified by its Alpaca order ID.
    CancelOrder(OrderId),
    /// Add a symbol to a watchlist.
    AddToWatchlist {
        /// UUID of the target watchlist.
        watchlist_id: WatchlistId,
        /// Ticker symbol to add.
        symbol: String,
    },
    /// Remove a symbol from a watchlist.
    RemoveFromWatchlist {
        /// UUID of the target watchlist.
        watchlist_id: WatchlistId,
        /// Ticker symbol to remove.
        symbol: String,
    },
    /// Add many symbols to a watchlist in one `PUT /watchlists/{id}` request.
    ImportWatchlist {
        /// UUID of the target watchlist.
        watchlist_id: WatchlistId,
        /// Current name of the watchlist (the PUT replaces name and symbols).
        name: String,
        /// The complete symbol list after the import: existing symbols first,
        /// then the new ones.
        symbols: Vec<String>,
        /// Number of new symbols being added.
        added: usize,
        /// Entries skipped because they were already present or repeated.
        duplicates: usize,
        /// Entries skipped because they are not valid ticker symbols.
        invalid: usize,
    },
    /// Fetch intraday (1-minute) bars for the given ticker to populate the sparkline.
    FetchIntradayBars(String),
    /// Fetch recent news headlines for the given ticker (symbol detail modal).
    FetchNews(String),
    /// Fetch every closed order, page by page, for the trade history panel.
    FetchTradeHistory,
    /// Fetch the full equity series for the equity chart view, keeping `None`
    /// points and timestamps (unlike [`Command::FetchPortfolioHistory`]).
    FetchEquityChart {
        /// Alpaca `period` query param (e.g., `"1D"`, `"3M"`, `"1A"`).
        period: String,
        /// Alpaca `timeframe` query param (e.g., `"5Min"`, `"1H"`, `"1D"`).
        timeframe: String,
    },
    /// Fetch portfolio equity history for the given Alpaca API parameters.
    FetchPortfolioHistory {
        /// Alpaca `period` query param (e.g., `"1D"`, `"1W"`, `"1M"`, `"YTD"`).
        period: String,
        /// Alpaca `timeframe` query param (e.g., `"1Min"`, `"1H"`, `"1D"`).
        timeframe: String,
    },
}
