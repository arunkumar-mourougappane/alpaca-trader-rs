use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local};
use ratatui::layout::Rect;

/// The watchlist the user has selected, shared with the REST poller.
///
/// The poller runs in its own task, so it reads the selection from here at the
/// start of every poll. `None` means "no preference": the first list is used.
#[derive(Debug, Clone, Default)]
pub struct WatchlistSelection(Arc<Mutex<Option<WatchlistId>>>);

impl WatchlistSelection {
    /// The selected watchlist id, if any.
    pub fn get(&self) -> Option<WatchlistId> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Select the watchlist with this id (or none).
    pub fn set(&self, id: Option<WatchlistId>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = id;
    }
}

/// Maximum number of status messages held in the queue at once.
const STATUS_QUEUE_CAP: usize = 5;

/// The least time a message gets after the one ahead of it leaves the footer.
const STATUS_MIN_ON_SCREEN: Duration = Duration::from_secs(2);

/// Shown from startup (or an account switch) until the first refresh completes.
pub const LOADING_STATUS: &str = "Loading…";

/// Shown while a manual refresh runs.
pub const REFRESHING_STATUS: &str = "Refreshing…";

/// Minimum gap between equity-history samples pushed from streaming quotes.
///
/// Prevents flooding `equity_history` when many quotes arrive in rapid succession.
const EQUITY_STREAM_INTERVAL: Duration = Duration::from_secs(1);

///
/// Transient messages (e.g. "Order submitted", "Refreshing…") carry a TTL and are
/// cleared automatically on the next `Tick` after they expire. Persistent messages (errors,
/// "Loading…") set `expires_at = None` so they stay until replaced.
#[derive(Clone, Debug)]
pub struct StatusMessage {
    pub text: String,
    pub expires_at: Option<Instant>,
}

impl StatusMessage {
    /// Creates a transient message that auto-dismisses after the given duration.
    pub fn with_ttl(text: impl Into<String>, ttl: Duration) -> Self {
        Self {
            text: text.into(),
            expires_at: Some(Instant::now() + ttl),
        }
    }

    /// Creates a persistent message that stays until explicitly replaced.
    pub fn persistent(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            expires_at: None,
        }
    }
}

impl Default for StatusMessage {
    fn default() -> Self {
        Self::persistent("")
    }
}

/// Allow `PartialEq` comparisons against string literals in tests.
impl PartialEq<str> for StatusMessage {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for StatusMessage {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl PartialEq<String> for StatusMessage {
    fn eq(&self, other: &String) -> bool {
        self.text == *other
    }
}

impl PartialEq<StatusMessage> for StatusMessage {
    fn eq(&self, other: &StatusMessage) -> bool {
        self.text == other.text
    }
}

#[cfg(test)]
pub(crate) mod test_helpers {
    use super::*;
    use crate::config::{AlpacaConfig, AlpacaEnv};
    use crate::types::WatchlistId;
    use crate::types::{Asset, Order, Watchlist};
    use crate::types::{AssetId, OrderId};
    use rust_decimal_macros::dec;

    pub fn make_test_app() -> App {
        let (command_tx, _) = tokio::sync::mpsc::channel(1);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        App::new(
            AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            crate::prefs::AppPrefs::default(),
            Arc::new(tokio::sync::Notify::new()),
            command_tx,
            symbol_tx,
        )
    }

    pub fn make_order(id: &str, status: &str) -> Order {
        Order {
            client_order_id: None,
            id: OrderId::from_name(id),
            symbol: "AAPL".into(),
            side: "buy".into(),
            qty: Some(dec!(10)),
            notional: None,
            order_type: "limit".into(),
            limit_price: None,
            stop_price: None,
            status: status.into(),
            submitted_at: None,
            filled_at: None,
            filled_qty: dec!(0),
            filled_avg_price: None,
            time_in_force: "day".into(),
        }
    }

    pub fn make_asset(symbol: &str) -> Asset {
        Asset {
            id: AssetId::from_name(&format!("id-{symbol}")),
            symbol: symbol.into(),
            name: format!("{symbol} Corp"),
            exchange: "NASDAQ".into(),
            asset_class: "us_equity".into(),
            tradable: true,
            shortable: true,
            fractionable: true,
            easy_to_borrow: true,
        }
    }

    /// The ID `make_watchlist` gives every watchlist.
    pub fn test_watchlist_id() -> WatchlistId {
        "11111111-1111-1111-1111-111111111111"
            .parse()
            .expect("a valid UUID")
    }

    pub fn make_watchlist(symbols: &[&str]) -> Watchlist {
        Watchlist {
            id: test_watchlist_id(),
            name: "Test".into(),
            assets: symbols.iter().map(|s| make_asset(s)).collect(),
        }
    }
}

use ratatui::widgets::TableState;
use tokio::sync::{mpsc, watch, Notify};

use crate::commands::Command;
use crate::config::{AlpacaConfig, AlpacaEnv};
use crate::prefs::AppPrefs;
use crate::types::{
    AccountInfo, Decimal, MarketClock, NewsArticle, Order, OrderId, Position, PriceAlert, Quote,
    Snapshot, Watchlist, WatchlistId, WatchlistSummary,
};
use crate::ui::theme::Theme;

/// `amount` in whole cents, rounded, for the equity sparkline. `None` when it
/// is negative or too large for a `u64`.
pub(crate) fn to_cents(amount: Decimal) -> Option<u64> {
    use rust_decimal::prelude::ToPrimitive;
    use rust_decimal::RoundingStrategy::MidpointAwayFromZero;
    (amount * Decimal::ONE_HUNDRED)
        .round_dp_with_strategy(0, MidpointAwayFromZero)
        .to_u64()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tab {
    Account,
    Watchlist,
    Positions,
    Orders,
    History,
}

impl Tab {
    pub fn index(&self) -> usize {
        match self {
            Tab::Account => 0,
            Tab::Watchlist => 1,
            Tab::Positions => 2,
            Tab::Orders => 3,
            Tab::History => 4,
        }
    }

    pub fn from_index(i: usize) -> Self {
        match i {
            0 => Tab::Account,
            1 => Tab::Watchlist,
            2 => Tab::Positions,
            3 => Tab::Orders,
            _ => Tab::History,
        }
    }

    pub fn next(&self) -> Self {
        Tab::from_index((self.index() + 1) % 5)
    }

    pub fn prev(&self) -> Self {
        Tab::from_index((self.index() + 4) % 5)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OrdersSubTab {
    Open,
    Filled,
    Cancelled,
}

/// The side of an order: buy, sell (close long), or sell short (open short).
#[derive(Debug, Clone, PartialEq)]
pub enum OrderSide {
    Buy,
    Sell,
    SellShort,
}

impl OrderSide {
    /// Returns the next side in the cycle (used by left/right toggle in the order form).
    pub fn cycle_next(&self) -> Self {
        match self {
            OrderSide::Buy => OrderSide::Sell,
            OrderSide::Sell => OrderSide::SellShort,
            OrderSide::SellShort => OrderSide::Buy,
        }
    }

    /// Returns the previous side in the cycle.
    pub fn cycle_prev(&self) -> Self {
        match self {
            OrderSide::Buy => OrderSide::SellShort,
            OrderSide::Sell => OrderSide::Buy,
            OrderSide::SellShort => OrderSide::Sell,
        }
    }

    /// The wire value sent to the Alpaca API.
    pub fn as_str(&self) -> &'static str {
        match self {
            OrderSide::Buy => "buy",
            OrderSide::Sell => "sell",
            OrderSide::SellShort => "sell_short",
        }
    }
}

/// Extended order execution type for the order entry form.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum FullOrderType {
    /// Market order — executes immediately at the best available price.
    Market,
    /// Limit order — executes only at the specified limit price or better.
    #[default]
    Limit,
    /// Stop order — triggers a market order when the stop price is reached.
    Stop,
    /// Stop-limit order — triggers a limit order when the stop price is reached.
    StopLimit,
    /// Trailing stop — follows the price by a fixed dollar amount or percentage.
    TrailingStop,
}

impl FullOrderType {
    /// The wire string sent to the Alpaca API (`type` field).
    pub fn as_str(&self) -> &'static str {
        match self {
            FullOrderType::Market => "market",
            FullOrderType::Limit => "limit",
            FullOrderType::Stop => "stop",
            FullOrderType::StopLimit => "stop_limit",
            FullOrderType::TrailingStop => "trailing_stop",
        }
    }

    /// Returns the next type in the cycle (Market → Limit → Stop → StopLimit → TrailingStop → Market).
    pub fn cycle_next(&self) -> Self {
        match self {
            FullOrderType::Market => FullOrderType::Limit,
            FullOrderType::Limit => FullOrderType::Stop,
            FullOrderType::Stop => FullOrderType::StopLimit,
            FullOrderType::StopLimit => FullOrderType::TrailingStop,
            FullOrderType::TrailingStop => FullOrderType::Market,
        }
    }

    /// Returns the previous type in the cycle.
    pub fn cycle_prev(&self) -> Self {
        match self {
            FullOrderType::Market => FullOrderType::TrailingStop,
            FullOrderType::Limit => FullOrderType::Market,
            FullOrderType::Stop => FullOrderType::Limit,
            FullOrderType::StopLimit => FullOrderType::Stop,
            FullOrderType::TrailingStop => FullOrderType::StopLimit,
        }
    }
}

/// Whether a trailing stop is defined by dollar amount or percentage.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum TrailType {
    /// Dollar amount trail (e.g., $5.00).
    #[default]
    Price,
    /// Percentage trail (e.g., 2.0%).
    Percent,
}

impl TrailType {
    /// Toggle between the two variants.
    pub fn toggle(&self) -> Self {
        match self {
            TrailType::Price => TrailType::Percent,
            TrailType::Percent => TrailType::Price,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OrderField {
    Symbol,
    Side,
    OrderType,
    Qty,
    /// Limit price — visible for [`FullOrderType::Limit`] and [`FullOrderType::StopLimit`].
    Price,
    /// Stop trigger price — visible for [`FullOrderType::Stop`] and [`FullOrderType::StopLimit`].
    StopPrice,
    /// Trail dollar/percent amount — visible for [`FullOrderType::TrailingStop`].
    TrailAmount,
    /// Toggle between $ and % trail — visible for [`FullOrderType::TrailingStop`].
    TrailMode,
    /// Extended-hours trading flag — visible for [`FullOrderType::Limit`] only.
    ExtendedHours,
    TimeInForce,
    /// Bracket order checkbox — visible for Market and Limit order types, non-short sides.
    Bracket,
    /// Take-profit limit price — visible when bracket is enabled.
    TakeProfit,
    /// Stop-loss stop price — visible when bracket is enabled.
    StopLoss,
    /// Stop-loss limit price (optional) — visible when bracket is enabled.
    StopLossLimit,
    Submit,
}

impl OrderField {
    pub fn next(&self) -> Self {
        match self {
            OrderField::Symbol => OrderField::Side,
            OrderField::Side => OrderField::OrderType,
            OrderField::OrderType => OrderField::Qty,
            OrderField::Qty => OrderField::Price,
            OrderField::Price => OrderField::StopPrice,
            OrderField::StopPrice => OrderField::TrailAmount,
            OrderField::TrailAmount => OrderField::TrailMode,
            OrderField::TrailMode => OrderField::ExtendedHours,
            OrderField::ExtendedHours => OrderField::TimeInForce,
            OrderField::TimeInForce => OrderField::Bracket,
            OrderField::Bracket => OrderField::TakeProfit,
            OrderField::TakeProfit => OrderField::StopLoss,
            OrderField::StopLoss => OrderField::StopLossLimit,
            OrderField::StopLossLimit => OrderField::Submit,
            OrderField::Submit => OrderField::Symbol,
        }
    }

    pub fn prev(&self) -> Self {
        match self {
            OrderField::Symbol => OrderField::Submit,
            OrderField::Side => OrderField::Symbol,
            OrderField::OrderType => OrderField::Side,
            OrderField::Qty => OrderField::OrderType,
            OrderField::Price => OrderField::Qty,
            OrderField::StopPrice => OrderField::Price,
            OrderField::TrailAmount => OrderField::StopPrice,
            OrderField::TrailMode => OrderField::TrailAmount,
            OrderField::ExtendedHours => OrderField::TrailMode,
            OrderField::TimeInForce => OrderField::ExtendedHours,
            OrderField::Bracket => OrderField::TimeInForce,
            OrderField::TakeProfit => OrderField::Bracket,
            OrderField::StopLoss => OrderField::TakeProfit,
            OrderField::StopLossLimit => OrderField::StopLoss,
            OrderField::Submit => OrderField::StopLossLimit,
        }
    }

    /// Returns whether this field is shown for the given order type and bracket state.
    pub fn is_visible_for(&self, order_type: &FullOrderType, bracket: bool) -> bool {
        match self {
            OrderField::Symbol
            | OrderField::Side
            | OrderField::OrderType
            | OrderField::Qty
            | OrderField::TimeInForce
            | OrderField::Submit => true,
            OrderField::Price => {
                matches!(order_type, FullOrderType::Limit | FullOrderType::StopLimit)
            }
            OrderField::StopPrice => {
                matches!(order_type, FullOrderType::Stop | FullOrderType::StopLimit)
            }
            OrderField::TrailAmount | OrderField::TrailMode => {
                matches!(order_type, FullOrderType::TrailingStop)
            }
            OrderField::ExtendedHours => matches!(order_type, FullOrderType::Limit),
            OrderField::Bracket => {
                matches!(order_type, FullOrderType::Market | FullOrderType::Limit)
            }
            OrderField::TakeProfit | OrderField::StopLoss | OrderField::StopLossLimit => {
                matches!(order_type, FullOrderType::Market | FullOrderType::Limit) && bracket
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct OrderEntryState {
    pub symbol: String,
    pub side: OrderSide,
    pub order_type: FullOrderType,
    pub gtc_order: bool, // true = GTC, false = DAY
    pub qty_input: String,
    pub price_input: String,
    pub stop_price_input: String,
    pub trail_input: String,
    pub trail_type: TrailType,
    pub extended_hours: bool,
    pub focused_field: OrderField,
    pub bracket: bool,
    pub take_profit_price: String,
    pub stop_loss_price: String,
    pub stop_loss_limit_price: String,
    /// Pre-flight warnings awaiting confirmation. While non-empty the order
    /// form shows them over the form; `Enter` submits anyway and any other key
    /// returns to the form.
    pub warnings: Vec<String>,
}

impl OrderEntryState {
    pub fn new(symbol: String) -> Self {
        Self {
            symbol,
            side: OrderSide::Buy,
            order_type: FullOrderType::Limit,
            gtc_order: false,
            qty_input: String::new(),
            price_input: String::new(),
            stop_price_input: String::new(),
            trail_input: String::new(),
            trail_type: TrailType::Price,
            extended_hours: false,
            focused_field: OrderField::Qty,
            bracket: false,
            take_profit_price: String::new(),
            stop_loss_price: String::new(),
            stop_loss_limit_price: String::new(),
            warnings: Vec::new(),
        }
    }

    /// Builder method to set the order side, allowing one-liner construction.
    pub fn with_side(mut self, side: OrderSide) -> Self {
        self.side = side;
        self
    }

    /// Advance focus to the next field that is visible for the current order type and bracket state.
    pub fn next_field(&self) -> OrderField {
        let mut f = self.focused_field.next();
        // Submit is always visible, so this loop always terminates.
        while !f.is_visible_for(&self.order_type, self.bracket) {
            f = f.next();
        }
        f
    }

    /// Retreat focus to the previous field that is visible for the current order type and bracket state.
    pub fn prev_field(&self) -> OrderField {
        let mut f = self.focused_field.prev();
        while !f.is_visible_for(&self.order_type, self.bracket) {
            f = f.prev();
        }
        f
    }
}

/// Section tabs in the [`Modal::Preferences`] dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefsSection {
    App,
    Ui,
    Stream,
    Notifications,
    Safety,
    Proxy,
    Credentials,
}

impl PrefsSection {
    pub const ALL: &'static [PrefsSection] = &[
        Self::App,
        Self::Ui,
        Self::Stream,
        Self::Notifications,
        Self::Safety,
        Self::Proxy,
        Self::Credentials,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::App => "App",
            Self::Ui => "UI",
            Self::Stream => "Stream",
            Self::Notifications => "Notifications",
            Self::Safety => "Safety",
            Self::Proxy => "Proxy",
            Self::Credentials => "Credentials",
        }
    }

    pub fn field_count(self) -> usize {
        match self {
            Self::App => 2,
            Self::Ui => 7,
            Self::Stream => 3,
            Self::Notifications => 3,
            Self::Safety => 1,
            Self::Proxy => 3,
            Self::Credentials => 4,
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|s| *s == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

/// Open dropdown overlay state for [`PrefsState`].
#[derive(Debug, Clone)]
pub struct DropdownState {
    pub options: Vec<&'static str>,
    pub cursor: usize,
}

impl DropdownState {
    pub fn new(options: Vec<&'static str>, current: &str) -> Self {
        let cursor = options.iter().position(|o| *o == current).unwrap_or(0);
        Self { options, cursor }
    }

    pub fn move_up(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
        }
    }

    pub fn move_down(&mut self) {
        if self.cursor + 1 < self.options.len() {
            self.cursor += 1;
        }
    }

    pub fn selected(&self) -> &'static str {
        self.options[self.cursor]
    }
}

/// Buffered state for the in-app preferences editor ([`Modal::Preferences`]).
#[derive(Debug, Clone)]
pub struct PrefsState {
    /// Working copy; applied to `App::prefs` and saved to disk on `Ctrl-S`.
    pub draft: crate::prefs::AppPrefs,
    /// Which section column is focused in the sidebar.
    pub section: PrefsSection,
    /// Which row within the current section has focus.
    pub field_index: usize,
    /// When `Some`, a dropdown is open for the focused enum field.
    pub dropdown: Option<DropdownState>,
    /// When `Some`, a numeric/string field is being edited in-place.
    pub editing_buf: Option<String>,
    /// `true` when `draft` differs from the original prefs at open time.
    pub dirty: bool,
    /// New live API key typed (empty = no change).
    pub live_key_buf: String,
    /// New live API secret typed (empty = no change).
    pub live_secret_buf: String,
    /// New paper API key typed (empty = no change).
    pub paper_key_buf: String,
    /// New paper API secret typed (empty = no change).
    pub paper_secret_buf: String,
    /// Previously-saved live credentials loaded from keychain at modal open.
    pub live_saved: Option<(String, String)>,
    /// Previously-saved paper credentials loaded from keychain at modal open.
    pub paper_saved: Option<(String, String)>,
    /// Validation or keychain error from the last Ctrl-S attempt.
    pub cred_error: Option<String>,
}

impl PrefsState {
    pub fn new(current: &crate::prefs::AppPrefs) -> Self {
        Self {
            draft: current.clone(),
            section: PrefsSection::App,
            field_index: 0,
            dropdown: None,
            editing_buf: None,
            dirty: false,
            live_key_buf: String::new(),
            live_secret_buf: String::new(),
            paper_key_buf: String::new(),
            paper_secret_buf: String::new(),
            live_saved: None,
            paper_saved: None,
            cred_error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ConfirmAction {
    CancelOrder(OrderId),
    ClearAllAlerts,
    DiscardPrefs(Box<PrefsState>),
}

/// Focusable input field in the [`Modal::SetAlert`] dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum AlertField {
    /// "Above" threshold input.
    Above,
    /// "Below" threshold input.
    Below,
}

impl AlertField {
    /// Toggle to the other field.
    pub fn toggle(&self) -> Self {
        match self {
            AlertField::Above => AlertField::Below,
            AlertField::Below => AlertField::Above,
        }
    }
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Modal {
    Help,
    About,
    OrderEntry(OrderEntryState),
    SymbolDetail(String),
    Confirm {
        message: String,
        action: ConfirmAction,
        confirmed: bool,
    },
    /// Dedicated confirmation dialog for removing a symbol from the watchlist.
    ///
    /// Shows a focused modal with `[y] Yes` / `[n / Esc] No` buttons.
    /// On confirmation the `RemoveFromWatchlist` command is dispatched.
    ConfirmRemoveWatchlist {
        symbol: String,
        watchlist_id: WatchlistId,
    },
    AddSymbol {
        input: String,
        watchlist_id: WatchlistId,
    },
    /// Bulk watchlist import: a free-text area for comma/space/newline-separated
    /// symbols.
    ///
    /// Triggered by `I` on the Watchlist tab. Typed or pasted text accumulates in
    /// `input`; `Enter` adds every valid, new symbol in a single request and
    /// `Esc` cancels.
    BulkImport {
        /// Raw text typed or pasted so far.
        input: String,
        /// UUID of the watchlist the symbols will be added to.
        watchlist_id: WatchlistId,
    },
    /// Floating search input for looking up any ticker symbol globally.
    ///
    /// User types a symbol and presses `Enter` to open [`Modal::SymbolDetail`]
    /// for that symbol (fetching intraday bars) without adding it to the watchlist.
    /// `Esc` dismisses without action.
    GlobalSearch {
        /// The symbol characters typed so far (uppercased).
        query: String,
    },
    /// Dedicated position detail view for a held position.
    ///
    /// Shows an intraday chart, position P/L summary, and related open orders
    /// for the symbol. `Esc` dismisses; `o` opens a new order for the symbol.
    PositionDetail {
        /// Ticker symbol whose position is being viewed.
        symbol: String,
    },
    /// Price alert configuration dialog for a watchlist symbol.
    ///
    /// The user enters optional upper and/or lower price thresholds.
    /// On `Enter`/Save the thresholds are stored in [`App::price_alerts`].
    /// On `Esc` the dialog is dismissed without changes.
    SetAlert {
        /// The watchlist symbol this alert applies to.
        symbol: String,
        /// Text currently typed in the "above" price field.
        above_input: String,
        /// Text currently typed in the "below" price field.
        below_input: String,
        /// Which input field currently has keyboard focus.
        focused: AlertField,
    },
    /// In-app preferences editor.
    ///
    /// Triggered by `P`; edits a draft copy of [`AppPrefs`] across six
    /// sections. `Ctrl-S` saves to `config.toml`; `Esc` discards.
    Preferences(PrefsState),
    /// Confirmation dialog for switching between the paper and live accounts.
    ///
    /// Triggered by `W`. `y` / `Enter` confirms and queues the switch in
    /// [`App::pending_account_switch`]; `n` / `Esc` dismisses without action.
    ConfirmAccountToggle {
        /// The environment that will become active if the user confirms.
        target: AlpacaEnv,
    },
    /// Full-size equity curve with a range selector, period return and
    /// high/low markers. Its data lives in [`App::equity_view`].
    ///
    /// Opened with `e` on the Account tab; `h`/`l`, `<`/`>` or `←`/`→` change
    /// the range, `r` reloads and `Esc` closes.
    EquityChart,
}

/// Date range for the equity-history chart.
///
/// Controls both the API query parameters (`period` / `timeframe`) sent to
/// Alpaca and the x-axis labels shown in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EquityRange {
    /// Intraday (current trading day), 1-minute bars.
    #[default]
    OneDay,
    /// Past week, hourly bars.
    OneWeek,
    /// Past month, daily bars.
    OneMonth,
    /// Year-to-date, daily bars.
    Ytd,
}

impl EquityRange {
    /// Cycle to the next range in order: 1D → 1W → 1M → YTD → 1D.
    pub fn cycle(self) -> Self {
        match self {
            Self::OneDay => Self::OneWeek,
            Self::OneWeek => Self::OneMonth,
            Self::OneMonth => Self::Ytd,
            Self::Ytd => Self::OneDay,
        }
    }

    /// Short label shown in the chart title (e.g., `"1D"`, `"1W"`).
    pub fn label(self) -> &'static str {
        match self {
            Self::OneDay => "1D",
            Self::OneWeek => "1W",
            Self::OneMonth => "1M",
            Self::Ytd => "YTD",
        }
    }

    /// `(period, timeframe)` query parameters for the Alpaca portfolio history API.
    pub fn api_params(self) -> (&'static str, &'static str) {
        match self {
            Self::OneDay => ("1D", "1Min"),
            Self::OneWeek => ("1W", "1H"),
            Self::OneMonth => ("1M", "1D"),
            Self::Ytd => ("YTD", "1D"),
        }
    }

    /// `[start_label, end_label]` for the chart x-axis.
    pub fn x_labels(self) -> [&'static str; 2] {
        match self {
            Self::OneDay => ["09:30", "16:00"],
            Self::OneWeek => ["Mon", "Fri"],
            Self::OneMonth => ["Day 1", "Day 30"],
            Self::Ytd => ["Jan", "Today"],
        }
    }
}

/// Sort direction used by [`SortState`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum SortDir {
    /// Ascending order (A → Z, lowest → highest).
    #[default]
    Asc,
    /// Descending order (Z → A, highest → lowest).
    Desc,
}

/// Sortable column in the Positions table.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum PositionSortCol {
    /// No explicit sort; positions are shown in API-returned order.
    #[default]
    None,
    Symbol,
    Qty,
    AvgCost,
    MarketValue,
    UnrealizedPl,
    Pct,
}

impl PositionSortCol {
    /// Advance to the next column in the cycle, wrapping back to `None`.
    pub fn cycle(self) -> Self {
        match self {
            Self::None => Self::Symbol,
            Self::Symbol => Self::Qty,
            Self::Qty => Self::AvgCost,
            Self::AvgCost => Self::MarketValue,
            Self::MarketValue => Self::UnrealizedPl,
            Self::UnrealizedPl => Self::Pct,
            Self::Pct => Self::None,
        }
    }
}

/// Sortable column in the Orders table.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum OrderSortCol {
    /// No explicit sort; orders are shown in API-returned order.
    #[default]
    None,
    Symbol,
    Side,
    Type,
    Status,
    Submitted,
}

impl OrderSortCol {
    /// Advance to the next column in the cycle, wrapping back to `None`.
    pub fn cycle(self) -> Self {
        match self {
            Self::None => Self::Symbol,
            Self::Symbol => Self::Side,
            Self::Side => Self::Type,
            Self::Type => Self::Status,
            Self::Status => Self::Submitted,
            Self::Submitted => Self::None,
        }
    }
}

/// Sort state for a table: which column is active and what direction.
#[derive(Debug, Clone, Default)]
pub struct SortState<C: Default + Copy + PartialEq> {
    /// The currently active sort column.
    pub col: C,
    /// Sort direction.
    pub dir: SortDir,
}

impl<C: Default + Copy + PartialEq> SortState<C> {
    /// Toggle between ascending and descending.
    pub fn toggle_dir(&mut self) {
        self.dir = match self.dir {
            SortDir::Asc => SortDir::Desc,
            SortDir::Desc => SortDir::Asc,
        };
    }
}

/// Screen areas of interactive elements, populated by the renderer each frame.
/// Used by the mouse event handler to map click coordinates to actions.
#[derive(Default, Clone, Debug)]
pub struct HitAreas {
    /// The tab bar row. Each tab's exact rect is computed from label widths at hit-test time.
    pub tab_bar: Rect,
    /// Y coordinate of the first data row in the active list panel.
    /// Accounts for block border + header rows. `0` means no active list.
    pub list_data_start_y: u16,
    /// Orders panel sub-tab rects, one per sub-tab (Open / Filled / Cancelled), computed from
    /// the actual rendered label widths during each frame so dynamic counts are accounted for.
    pub orders_subtab_rects: Vec<Rect>,
    /// OrderEntry modal: clickable field rows keyed by [`OrderField`].
    pub modal_fields: Vec<(OrderField, Rect)>,
    /// OrderEntry modal: submit button row.
    pub modal_submit: Option<Rect>,
    /// Confirm modal: button row (left half = Yes, right half = No).
    pub modal_confirm_buttons: Option<Rect>,
    /// Full area of the equity chart block on the Account tab.
    /// Used to hit-test mouse clicks and map column → data-point index.
    pub equity_chart_area: Rect,
    /// Bounding box of the currently rendered modal popup.
    /// A left-click outside this area dismisses the modal.
    pub modal_popup_area: Option<Rect>,
}

pub struct App {
    pub config: AlpacaConfig,
    pub prefs: AppPrefs,
    /// The currently active colour theme. Changed at runtime via the `T` key.
    pub current_theme: Theme,
    pub refresh_notify: Arc<Notify>,
    pub command_tx: mpsc::Sender<Command>,
    pub symbol_tx: watch::Sender<Vec<String>>,

    pub account: Option<AccountInfo>,
    pub positions: Vec<Position>,
    pub orders: Vec<Order>,
    pub quotes: HashMap<String, Quote>,
    pub watchlist: Option<Watchlist>,
    /// Set to `true` when the paper trading endpoint signals that watchlists
    /// are unsupported. Drives a persistent informational message in the UI.
    pub watchlist_unavailable: bool,
    /// Every watchlist on the account (id and name), as last reported by the poller.
    pub watchlists: Vec<WatchlistSummary>,
    /// Id of the watchlist being shown. Updates for any other list are ignored,
    /// so a poll still in flight cannot overwrite a list the user just left.
    pub active_watchlist_id: Option<WatchlistId>,
    /// The active list, shared with the REST poller so it fetches the right one.
    pub watchlist_selection: WatchlistSelection,
    /// Where preference changes made by the app (the last watchlist) are saved.
    /// `None` keeps them in memory only; always `None` under test.
    pub prefs_path: Option<std::path::PathBuf>,
    pub snapshots: HashMap<String, Snapshot>,
    pub clock: Option<MarketClock>,
    pub equity_history: Vec<u64>,
    /// Active date range displayed in the equity chart.
    ///
    /// Determines both the x-axis labels and the API parameters used when
    /// re-fetching history after the user cycles the range with `p`.
    pub equity_range: EquityRange,
    /// Intraday 1-minute close prices in cents, keyed by ticker symbol.
    pub intraday_bars: HashMap<String, Vec<u64>>,

    /// In-memory price alerts keyed by ticker symbol.
    ///
    /// Each entry holds optional upper/lower thresholds.  When a streaming
    /// quote crosses a threshold the status bar flashes and the terminal
    /// bell (`\x07`) is emitted.  Alerts persist for the lifetime of the
    /// session; they are not written to disk.
    pub price_alerts: HashMap<String, PriceAlert>,

    pub active_tab: Tab,
    pub watchlist_state: TableState,
    pub positions_state: TableState,
    pub orders_state: TableState,
    /// Trade history panel: closed orders, derived trades and filters.
    pub history: crate::history::HistoryState,
    /// Full-size equity chart (`e` on the Account tab): range, series, load state.
    pub equity_view: crate::equity_view::EquityView,
    pub orders_subtab: OrdersSubTab,

    pub modal: Option<Modal>,
    pub search_query: String,
    pub searching: bool,

    pub status_queue: VecDeque<StatusMessage>,
    pub should_quit: bool,
    /// Set to `true` by the `Event::Resize` handler to request an immediate
    /// redraw before the next tick. Cleared by the main loop after drawing.
    pub needs_redraw: bool,

    /// Number of in-flight REST requests.
    ///
    /// Incremented by `Event::FetchStarted`, decremented by `Event::FetchComplete`.
    /// Non-zero while any fetch is in-flight; used to show the loading spinner.
    pub pending_requests: u8,
    /// Wall-clock time of the most recent complete data refresh, updated when
    /// `pending_requests` drops to zero.
    pub last_updated: Option<DateTime<Local>>,
    /// Frame index advanced on every `Event::Tick` while `pending_requests > 0`.
    /// Used to cycle through spinner frames without storing wall-clock timers.
    pub spinner_tick: u8,

    /// `true` while the market-data WebSocket is connected and authenticated.
    pub market_stream_ok: bool,
    /// `true` while the account WebSocket is connected and authenticated.
    pub account_stream_ok: bool,
    /// `true` while the market-data stream is in a reconnect back-off window.
    pub market_stream_reconnecting: bool,
    /// `true` while the account stream is in a reconnect back-off window.
    pub account_stream_reconnecting: bool,
    /// 1-based reconnect attempt counter for the market-data stream.
    ///
    /// Reset to `0` when the stream connects successfully. Non-zero when
    /// `!market_stream_ok`; used to distinguish "initial loading" from
    /// "permanently offline after exhausting max attempts".
    pub market_reconnect_attempt: u32,
    /// 1-based reconnect attempt counter for the account stream.
    ///
    /// See `market_reconnect_attempt` for semantics.
    pub account_reconnect_attempt: u32,

    /// Interactive element positions from the last rendered frame.
    pub hit_areas: HitAreas,

    /// Tracks the last left-click's (row, time) for double-click detection.
    ///
    /// A second click on the same terminal row within 400 ms is treated as a
    /// double-click and opens the detail modal (equivalent to pressing `Enter`).
    pub last_click: Option<(u16, Instant)>,

    /// Timestamp of the first `g` keypress for `gg` (jump-to-top) detection.
    ///
    /// Set on the first `g`; cleared when a second `g` arrives within 500 ms
    /// (firing jump-to-top) or when any other key clears the pending state.
    pub pending_g_at: Option<Instant>,

    /// Timestamp of the last equity-history point pushed from streaming quotes.
    ///
    /// Used to throttle how often `push_equity_from_quotes` appends a new
    /// sample so the chart isn't flooded on every incoming quote.
    pub last_equity_stream_push: Option<Instant>,

    /// Tracks when each symbol's intraday bars were last fetched.
    ///
    /// Keyed by ticker symbol; updated whenever `Event::IntradayBarsReceived`
    /// arrives. The `Tick` handler uses this to schedule periodic re-fetches
    /// while a symbol-detail modal is open.
    pub intraday_fetched_at: HashMap<String, Instant>,

    /// Index into [`App::equity_history`] that the crosshair cursor is pointing at.
    ///
    /// `None` means no crosshair is shown. Set by `←`/`→` keys while the
    /// Account tab is active; cleared by `Esc`.
    pub equity_chart_cursor: Option<usize>,

    /// Index into the intraday bars of the currently open [`Modal::SymbolDetail`]
    /// that the crosshair is pointing at.
    ///
    /// `None` means no crosshair is shown. Activated by `←`/`→` while
    /// `Modal::SymbolDetail` is open; cleared by `Esc` (first `Esc` clears
    /// the crosshair, second `Esc` closes the modal).
    pub symbol_detail_crosshair: Option<usize>,

    /// Active sort column and direction for the Positions table.
    pub positions_sort: SortState<PositionSortCol>,

    /// Active sort column and direction for the Orders table.
    pub orders_sort: SortState<OrderSortCol>,

    /// Symbol prefix filter applied to the Orders table.
    ///
    /// Empty string means no filter is active. When non-empty, only orders
    /// whose symbol contains this string (case-insensitive) are shown.
    pub orders_symbol_filter: String,

    /// Whether the Orders table is currently in filter-input mode.
    ///
    /// While `true`, printable key-presses are appended to `orders_symbol_filter`
    /// instead of being handled as navigation or action shortcuts.
    pub orders_filter_active: bool,
    /// Account switch confirmed by the user and waiting for the main loop to
    /// tear down the current session and start one for the target environment.
    pub pending_account_switch: Option<AlpacaEnv>,
    /// News headlines per symbol, fetched once when the symbol detail modal
    /// first opens and kept for the rest of the session (cleared on account switch).
    pub news_cache: HashMap<String, Vec<NewsArticle>>,
    /// Symbols whose last news fetch failed. They are not cached, so reopening
    /// the modal retries.
    pub news_failed: HashSet<String>,
    /// Index of the highlighted headline in the symbol detail news list.
    pub news_selected: usize,
}

impl App {
    pub fn new(
        config: AlpacaConfig,
        prefs: AppPrefs,
        refresh_notify: Arc<Notify>,
        command_tx: mpsc::Sender<Command>,
        symbol_tx: watch::Sender<Vec<String>>,
    ) -> Self {
        let current_theme = Theme::from_str(&prefs.ui.theme);
        let price_alerts = prefs.price_alerts.clone();
        // Start on the list shown last time; the poller falls back to the first
        // list if it no longer exists.
        // The saved id is a string in config.toml; one that is not a valid id
        // (hand-edited, say) is ignored rather than failing the whole file.
        let last_watchlist_id = prefs
            .app
            .last_watchlist_id
            .as_deref()
            .and_then(|s| s.parse::<WatchlistId>().ok());
        let watchlist_selection = WatchlistSelection::default();
        watchlist_selection.set(last_watchlist_id);
        Self {
            config,
            prefs,
            current_theme,
            refresh_notify,
            command_tx,
            symbol_tx,
            account: None,
            positions: Vec::new(),
            orders: Vec::new(),
            quotes: HashMap::new(),
            watchlist: None,
            watchlist_unavailable: false,
            watchlists: Vec::new(),
            active_watchlist_id: last_watchlist_id,
            watchlist_selection,
            prefs_path: (!cfg!(test)).then(AppPrefs::default_path).flatten(),
            snapshots: HashMap::new(),
            clock: None,
            equity_history: Vec::new(),
            equity_range: EquityRange::OneDay,
            intraday_bars: HashMap::new(),
            active_tab: Tab::Account,
            watchlist_state: TableState::default(),
            positions_state: TableState::default(),
            orders_state: TableState::default(),
            history: crate::history::HistoryState::default(),
            equity_view: crate::equity_view::EquityView::default(),
            orders_subtab: OrdersSubTab::Open,
            modal: None,
            search_query: String::new(),
            searching: false,
            status_queue: VecDeque::new(),
            should_quit: false,
            needs_redraw: false,
            pending_requests: 0,
            last_updated: None,
            spinner_tick: 0,
            market_stream_ok: false,
            account_stream_ok: false,
            market_stream_reconnecting: false,
            account_stream_reconnecting: false,
            market_reconnect_attempt: 0,
            account_reconnect_attempt: 0,
            hit_areas: HitAreas::default(),
            last_click: None,
            pending_g_at: None,
            last_equity_stream_push: None,
            intraday_fetched_at: HashMap::new(),
            equity_chart_cursor: None,
            symbol_detail_crosshair: None,
            positions_sort: SortState::default(),
            orders_sort: SortState::default(),
            orders_symbol_filter: String::new(),
            orders_filter_active: false,
            pending_account_switch: None,
            news_cache: HashMap::new(),
            news_failed: HashSet::new(),
            news_selected: 0,
            price_alerts,
        }
    }

    /// Position of the active watchlist in [`App::watchlists`].
    pub fn active_watchlist_index(&self) -> Option<usize> {
        let id = self.active_watchlist_id?;
        self.watchlists.iter().position(|w| w.id == id)
    }

    /// Name of the active watchlist, when it is known.
    pub fn active_watchlist_name(&self) -> Option<&str> {
        self.active_watchlist_index()
            .map(|i| self.watchlists[i].name.as_str())
    }

    /// Record the account's watchlists and make sure one of them is active.
    ///
    /// If the active list is gone (deleted elsewhere, or an id saved from
    /// another account) the first list becomes active, matching what the poller
    /// fetches. This does not change the saved preference: only the user's own
    /// choice is remembered.
    pub fn set_watchlists(&mut self, lists: Vec<WatchlistSummary>) {
        self.watchlists = lists;
        if self.active_watchlist_index().is_none() {
            self.active_watchlist_id = self.watchlists.first().map(|w| w.id);
            self.watchlist_selection.set(self.active_watchlist_id);
        }
    }

    /// Switch to the next (`delta = 1`) or previous (`delta = -1`) watchlist,
    /// wrapping around, and fetch it straight away.
    ///
    /// With one list or none there is nothing to switch to, which is reported in
    /// the status bar and changes nothing.
    pub fn cycle_watchlist(&mut self, delta: isize) {
        let count = self.watchlists.len();
        if count < 2 {
            self.push_transient_status(if count == 0 {
                "No watchlists"
            } else {
                "Only one watchlist"
            });
            return;
        }
        let current = self.active_watchlist_index().unwrap_or(0) as isize;
        let next = (current + delta).rem_euclid(count as isize) as usize;
        let target = self.watchlists[next].clone();

        self.active_watchlist_id = Some(target.id);
        self.watchlist_selection.set(Some(target.id));
        // Drop the old list so its symbols are not shown under the new name; the
        // panel shows "Loading…" until the refresh below delivers the new one.
        self.watchlist = None;
        self.watchlist_state.select(None);
        self.persist_last_watchlist(target.id);
        self.refresh_notify.notify_one();
        self.push_transient_status(format!(
            "Watchlist: {} ({}/{})",
            target.name,
            next + 1,
            count
        ));
    }

    /// Remember `id` as the watchlist to open next time.
    fn persist_last_watchlist(&mut self, id: WatchlistId) {
        self.prefs.app.last_watchlist_id = Some(id.to_string());
        if let Some(path) = &self.prefs_path {
            if let Err(e) = self.prefs.write_to(path) {
                tracing::warn!(error = %e, "could not persist the selected watchlist");
            }
        }
    }

    /// Prepare the news list for `symbol` when its detail modal opens.
    ///
    /// Resets the highlighted headline and requests the articles unless they are
    /// already cached for this session.
    pub fn request_news(&mut self, symbol: &str) {
        self.news_selected = 0;
        if self.news_cache.contains_key(symbol) {
            return;
        }
        self.news_failed.remove(symbol);
        let _ = self
            .command_tx
            .try_send(Command::FetchNews(symbol.to_string()));
    }

    /// The environment an account toggle would switch to (the one not active).
    pub fn toggle_target(&self) -> AlpacaEnv {
        match self.config.env {
            AlpacaEnv::Paper => AlpacaEnv::Live,
            AlpacaEnv::Live => AlpacaEnv::Paper,
        }
    }

    /// Discard all account-scoped state and rebind to a new account session.
    ///
    /// Everything fetched from the previous account (balances, positions,
    /// orders, watchlist, quotes, charts, modals, stream indicators) is dropped.
    /// The colour theme and price alerts are user preferences, not account
    /// data, so they survive the switch.
    pub fn reset_for_account_switch(
        &mut self,
        config: AlpacaConfig,
        command_tx: mpsc::Sender<Command>,
        symbol_tx: watch::Sender<Vec<String>>,
    ) {
        let theme = self.current_theme.clone();
        let price_alerts = self.price_alerts.clone();
        let prefs = self.prefs.clone();
        let refresh_notify = self.refresh_notify.clone();
        *self = App::new(config, prefs, refresh_notify, command_tx, symbol_tx);
        self.current_theme = theme;
        self.price_alerts = price_alerts;
        self.needs_redraw = true;
    }

    pub fn filtered_orders(&self) -> Vec<&Order> {
        let filter = self.orders_symbol_filter.to_uppercase();
        self.orders
            .iter()
            .filter(|o| match self.orders_subtab {
                OrdersSubTab::Open => {
                    matches!(
                        o.status.as_str(),
                        "new" | "pending_new" | "accepted" | "held" | "partially_filled"
                    )
                }
                OrdersSubTab::Filled => o.status == "filled",
                OrdersSubTab::Cancelled => {
                    matches!(
                        o.status.as_str(),
                        "canceled" | "expired" | "rejected" | "replaced"
                    )
                }
            })
            .filter(|o| filter.is_empty() || o.symbol.to_uppercase().contains(&filter))
            .collect()
    }

    pub fn selected_watchlist_symbol(&self) -> Option<String> {
        let wl = self.watchlist.as_ref()?;
        let assets = if self.searching {
            wl.assets
                .iter()
                .filter(|a| {
                    a.symbol
                        .to_lowercase()
                        .contains(&self.search_query.to_lowercase())
                        || a.name
                            .to_lowercase()
                            .contains(&self.search_query.to_lowercase())
                })
                .collect::<Vec<_>>()
        } else {
            wl.assets.iter().collect()
        };
        let i = self.watchlist_state.selected()?;
        assets.get(i).map(|a| a.symbol.clone())
    }

    pub fn selected_position_symbol(&self) -> Option<String> {
        let i = self.positions_state.selected()?;
        self.positions.get(i).map(|p| p.symbol.clone())
    }

    pub fn selected_order_id(&self) -> Option<OrderId> {
        let orders = self.filtered_orders();
        let i = self.orders_state.selected()?;
        orders.get(i).map(|o| o.id)
    }

    /// Returns the ticker symbol of the selected row in the Orders table.
    pub fn selected_order_symbol(&self) -> Option<String> {
        let orders = self.filtered_orders();
        let i = self.orders_state.selected()?;
        orders.get(i).map(|o| o.symbol.clone())
    }

    /// Returns the ticker symbol of the focused row in whichever table tab is active.
    ///
    /// Returns `None` when no row is selected or the active tab has no symbols
    /// (e.g. the Account tab).
    pub fn focused_symbol(&self) -> Option<String> {
        match self.active_tab {
            Tab::Watchlist => self.selected_watchlist_symbol(),
            Tab::Positions => self.selected_position_symbol(),
            Tab::Orders => self.selected_order_symbol(),
            Tab::History => self.history.selected_symbol(),
            Tab::Account => None,
        }
    }

    pub fn push_equity(&mut self) {
        if self.equity_range != EquityRange::OneDay {
            return;
        }
        if let Some(cents) = self.account.as_ref().and_then(|a| to_cents(a.equity)) {
            self.equity_history.push(cents);
            if self.equity_history.len() > 120 {
                self.equity_history.remove(0);
            }
        }
    }

    /// Appends an estimated equity data point computed from live streaming quotes.
    ///
    /// Called on every `MarketQuote` event so the equity chart updates
    /// between REST polls without any extra API calls.
    ///
    /// The estimate is: `account.cash + Σ(qty × mid_price)` for each open
    /// position, where `mid_price` is the ask or bid from the latest streaming
    /// quote for that symbol, falling back to the position's `current_price`
    /// when no live quote is available yet.
    ///
    /// Calls are throttled to at most once per [`EQUITY_STREAM_INTERVAL`] to
    /// avoid flooding `equity_history` when quotes arrive in rapid succession.
    /// Skips silently when there are no open positions (nothing to compute).
    pub fn push_equity_from_quotes(&mut self) {
        // Only meaningful for intraday; other ranges are static snapshots.
        if self.equity_range != EquityRange::OneDay {
            return;
        }
        // Throttle: skip if we pushed a streaming sample too recently.
        if let Some(last) = self.last_equity_stream_push {
            if last.elapsed() < EQUITY_STREAM_INTERVAL {
                return;
            }
        }

        // No positions → no meaningful estimate to push.
        if self.positions.is_empty() {
            return;
        }

        let position_value: Decimal = self
            .positions
            .iter()
            .filter_map(|p| {
                // Prefer live quote (ask then bid), fall back to last REST price.
                // If the market is closed, live quotes can return 0.0; non-positive
                // prices are skipped so they cannot zero the estimate.
                let live = self
                    .quotes
                    .get(&p.symbol)
                    .and_then(|q| q.ap.or(q.bp).filter(|&v| v > 0.0))
                    .and_then(|v| Decimal::try_from(v).ok());
                let price = live.or(Some(p.current_price).filter(|v| *v > Decimal::ZERO))?;
                Some(p.qty * price)
            })
            .sum();

        let cash = self.account.as_ref().map_or(Decimal::ZERO, |a| a.cash);

        if let Some(cents) = to_cents(cash + position_value).filter(|c| *c > 0) {
            self.equity_history.push(cents);
            if self.equity_history.len() > 120 {
                self.equity_history.remove(0);
            }
            self.last_equity_stream_push = Some(Instant::now());
        }
    }

    /// Enqueues a status message.
    ///
    /// A persistent (no-TTL) message stays until a newer one arrives, and then
    /// for the usual display time, so an error is never dropped unread. The new
    /// message is given time to be seen after it. "Loading…" is only a progress
    /// note and goes at once, and a repeated persistent message moves to the
    /// back of the queue instead of being queued twice. If the queue is at [`STATUS_QUEUE_CAP`], the oldest
    /// entry is dropped from the front to make room.
    pub fn push_status(&mut self, mut msg: StatusMessage) {
        self.clear_status(LOADING_STATUS);
        if msg.expires_at.is_none() {
            self.clear_status(&msg.text);
        }

        let now = Instant::now();
        let hold = self.prefs.status_ttl();
        let ahead = self
            .status_queue
            .len()
            .checked_sub(2)
            .and_then(|i| self.status_queue[i].expires_at);
        if let Some(last) = self.status_queue.back_mut() {
            let free_at = *last
                .expires_at
                .get_or_insert_with(|| ahead.map_or(now, |e| e.max(now)) + hold);
            msg.expires_at = msg
                .expires_at
                .map(|e| e.max(free_at + STATUS_MIN_ON_SCREEN));
        }

        if self.status_queue.len() >= STATUS_QUEUE_CAP {
            self.status_queue.pop_front();
        }
        self.status_queue.push_back(msg);
    }

    /// Returns the text of the current (front) status message, or `""` if the
    /// queue is empty or the front message has no text.
    pub fn current_status_text(&self) -> &str {
        self.status_queue
            .front()
            .map(|m| m.text.as_str())
            .unwrap_or("")
    }

    /// Removes every queued status message with exactly this text.
    pub fn clear_status(&mut self, text: &str) {
        self.status_queue.retain(|m| m.text != text);
    }

    /// Sets a transient status message using the TTL from user preferences.
    pub fn push_transient_status(&mut self, text: impl Into<String>) {
        self.push_status(StatusMessage::with_ttl(text, self.prefs.status_ttl()));
    }

    /// Sets a fill-notification status message using the fill TTL from user preferences.
    pub fn push_fill_notification(&mut self, text: impl Into<String>) {
        self.push_status(StatusMessage::with_ttl(text, self.prefs.fill_ttl()));
    }

    /// Increments the in-flight request counter (called when a fetch begins).
    pub fn request_started(&mut self) {
        self.pending_requests = self.pending_requests.saturating_add(1);
    }

    /// Decrements the in-flight request counter (called when a fetch completes).
    ///
    /// When the counter reaches zero, [`last_updated`](App::last_updated) is
    /// set to the current local time.
    pub fn request_finished(&mut self) {
        self.pending_requests = self.pending_requests.saturating_sub(1);
        if self.pending_requests == 0 {
            self.clear_status(LOADING_STATUS);
            self.last_updated = Some(Local::now());
        }
    }

    /// Returns the current spinner frame character for the active-fetch indicator.
    ///
    /// Cycles through the ten braille-dot frames on each tick.
    pub fn spinner_frame(&self) -> char {
        const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        FRAMES[(self.spinner_tick as usize) % FRAMES.len()]
    }

    /// Advances the spinner by one frame (called on each `Event::Tick` while busy).
    pub fn tick_spinner(&mut self) {
        self.spinner_tick = self.spinner_tick.wrapping_add(1);
    }

    /// Advances to the next theme in the cycle (Default → Dark → High-contrast → Default).
    ///
    /// Updates `prefs.ui.theme` and persists it to disk silently. If the config
    /// file is unavailable the change is kept in memory only.
    pub fn cycle_theme(&mut self) {
        self.current_theme = self.current_theme.cycle();
        self.prefs.ui.theme = self.current_theme.as_str().to_string();
        if let Some(path) = AppPrefs::default_path() {
            if let Err(e) = self.prefs.write_to(&path) {
                tracing::warn!(error = %e, "could not persist theme to config");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_helpers::*;
    use super::*;
    use crate::types::AccountInfo;
    use crate::types::WatchlistId;
    use rust_decimal_macros::dec;

    // ── PrefsSection ─────────────────────────────────────────────────────────

    #[test]
    fn prefs_section_field_count_all_variants() {
        assert_eq!(PrefsSection::App.field_count(), 2);
        assert_eq!(PrefsSection::Ui.field_count(), 7);
        assert_eq!(PrefsSection::Stream.field_count(), 3);
        assert_eq!(PrefsSection::Notifications.field_count(), 3);
        assert_eq!(PrefsSection::Safety.field_count(), 1);
        assert_eq!(PrefsSection::Proxy.field_count(), 3);
        assert_eq!(PrefsSection::Credentials.field_count(), 4);
    }

    #[test]
    fn prefs_section_label_all_variants() {
        assert_eq!(PrefsSection::App.label(), "App");
        assert_eq!(PrefsSection::Ui.label(), "UI");
        assert_eq!(PrefsSection::Stream.label(), "Stream");
        assert_eq!(PrefsSection::Notifications.label(), "Notifications");
        assert_eq!(PrefsSection::Safety.label(), "Safety");
        assert_eq!(PrefsSection::Proxy.label(), "Proxy");
        assert_eq!(PrefsSection::Credentials.label(), "Credentials");
    }

    #[test]
    fn prefs_section_next_wraps_at_end() {
        assert_eq!(PrefsSection::Credentials.next(), PrefsSection::App);
    }

    #[test]
    fn prefs_section_prev_wraps_at_start() {
        assert_eq!(PrefsSection::App.prev(), PrefsSection::Credentials);
    }

    // ── DropdownState ─────────────────────────────────────────────────────────

    #[test]
    fn dropdown_move_up_decrements_cursor() {
        let mut dd = DropdownState::new(vec!["a", "b", "c"], "b");
        assert_eq!(dd.cursor, 1);
        dd.move_up();
        assert_eq!(dd.cursor, 0);
    }

    #[test]
    fn dropdown_move_up_at_zero_is_noop() {
        let mut dd = DropdownState::new(vec!["a", "b", "c"], "a");
        assert_eq!(dd.cursor, 0);
        dd.move_up();
        assert_eq!(dd.cursor, 0);
    }

    #[test]
    fn dropdown_move_down_at_last_is_noop() {
        let mut dd = DropdownState::new(vec!["a", "b", "c"], "c");
        assert_eq!(dd.cursor, 2);
        dd.move_down();
        assert_eq!(dd.cursor, 2);
    }

    #[test]
    fn dropdown_selected_returns_current_option() {
        let dd = DropdownState::new(vec!["x", "y", "z"], "y");
        assert_eq!(dd.selected(), "y");
    }

    // ── Tab navigation ────────────────────────────────────────────────────────

    #[test]
    fn tab_next_wraps_full_cycle() {
        assert_eq!(Tab::Account.next(), Tab::Watchlist);
        assert_eq!(Tab::Watchlist.next(), Tab::Positions);
        assert_eq!(Tab::Positions.next(), Tab::Orders);
        assert_eq!(Tab::Orders.next(), Tab::History);
        assert_eq!(Tab::History.next(), Tab::Account);
    }

    #[test]
    fn tab_prev_wraps_full_cycle() {
        assert_eq!(Tab::Account.prev(), Tab::History);
        assert_eq!(Tab::History.prev(), Tab::Orders);
        assert_eq!(Tab::Orders.prev(), Tab::Positions);
        assert_eq!(Tab::Positions.prev(), Tab::Watchlist);
        assert_eq!(Tab::Watchlist.prev(), Tab::Account);
    }

    #[test]
    fn tab_from_index_all_variants() {
        assert_eq!(Tab::from_index(0), Tab::Account);
        assert_eq!(Tab::from_index(1), Tab::Watchlist);
        assert_eq!(Tab::from_index(2), Tab::Positions);
        assert_eq!(Tab::from_index(3), Tab::Orders);
        assert_eq!(Tab::from_index(4), Tab::History);
        assert_eq!(Tab::from_index(5), Tab::History); // out-of-range → last tab
    }

    #[test]
    fn tab_index_all_variants() {
        assert_eq!(Tab::Account.index(), 0);
        assert_eq!(Tab::Watchlist.index(), 1);
        assert_eq!(Tab::Positions.index(), 2);
        assert_eq!(Tab::Orders.index(), 3);
        assert_eq!(Tab::History.index(), 4);
    }

    // ── OrderField navigation ─────────────────────────────────────────────────

    #[test]
    fn order_field_next_full_cycle() {
        assert_eq!(OrderField::Symbol.next(), OrderField::Side);
        assert_eq!(OrderField::Side.next(), OrderField::OrderType);
        assert_eq!(OrderField::OrderType.next(), OrderField::Qty);
        assert_eq!(OrderField::Qty.next(), OrderField::Price);
        assert_eq!(OrderField::Price.next(), OrderField::StopPrice);
        assert_eq!(OrderField::StopPrice.next(), OrderField::TrailAmount);
        assert_eq!(OrderField::TrailAmount.next(), OrderField::TrailMode);
        assert_eq!(OrderField::TrailMode.next(), OrderField::ExtendedHours);
        assert_eq!(OrderField::ExtendedHours.next(), OrderField::TimeInForce);
        assert_eq!(OrderField::TimeInForce.next(), OrderField::Bracket);
        assert_eq!(OrderField::Bracket.next(), OrderField::TakeProfit);
        assert_eq!(OrderField::TakeProfit.next(), OrderField::StopLoss);
        assert_eq!(OrderField::StopLoss.next(), OrderField::StopLossLimit);
        assert_eq!(OrderField::StopLossLimit.next(), OrderField::Submit);
        assert_eq!(OrderField::Submit.next(), OrderField::Symbol);
    }

    #[test]
    fn order_field_prev_full_cycle() {
        assert_eq!(OrderField::Symbol.prev(), OrderField::Submit);
        assert_eq!(OrderField::Submit.prev(), OrderField::StopLossLimit);
        assert_eq!(OrderField::StopLossLimit.prev(), OrderField::StopLoss);
        assert_eq!(OrderField::StopLoss.prev(), OrderField::TakeProfit);
        assert_eq!(OrderField::TakeProfit.prev(), OrderField::Bracket);
        assert_eq!(OrderField::Bracket.prev(), OrderField::TimeInForce);
        assert_eq!(OrderField::TimeInForce.prev(), OrderField::ExtendedHours);
        assert_eq!(OrderField::ExtendedHours.prev(), OrderField::TrailMode);
        assert_eq!(OrderField::TrailMode.prev(), OrderField::TrailAmount);
        assert_eq!(OrderField::TrailAmount.prev(), OrderField::StopPrice);
        assert_eq!(OrderField::StopPrice.prev(), OrderField::Price);
        assert_eq!(OrderField::Price.prev(), OrderField::Qty);
        assert_eq!(OrderField::Qty.prev(), OrderField::OrderType);
        assert_eq!(OrderField::OrderType.prev(), OrderField::Side);
        assert_eq!(OrderField::Side.prev(), OrderField::Symbol);
    }

    // ── FullOrderType ─────────────────────────────────────────────────────────

    #[test]
    fn full_order_type_as_str() {
        assert_eq!(FullOrderType::Market.as_str(), "market");
        assert_eq!(FullOrderType::Limit.as_str(), "limit");
        assert_eq!(FullOrderType::Stop.as_str(), "stop");
        assert_eq!(FullOrderType::StopLimit.as_str(), "stop_limit");
        assert_eq!(FullOrderType::TrailingStop.as_str(), "trailing_stop");
    }

    #[test]
    fn full_order_type_cycle_next_full_cycle() {
        assert_eq!(FullOrderType::Market.cycle_next(), FullOrderType::Limit);
        assert_eq!(FullOrderType::Limit.cycle_next(), FullOrderType::Stop);
        assert_eq!(FullOrderType::Stop.cycle_next(), FullOrderType::StopLimit);
        assert_eq!(
            FullOrderType::StopLimit.cycle_next(),
            FullOrderType::TrailingStop
        );
        assert_eq!(
            FullOrderType::TrailingStop.cycle_next(),
            FullOrderType::Market
        );
    }

    #[test]
    fn full_order_type_cycle_prev_full_cycle() {
        assert_eq!(
            FullOrderType::Market.cycle_prev(),
            FullOrderType::TrailingStop
        );
        assert_eq!(FullOrderType::Limit.cycle_prev(), FullOrderType::Market);
        assert_eq!(FullOrderType::Stop.cycle_prev(), FullOrderType::Limit);
        assert_eq!(FullOrderType::StopLimit.cycle_prev(), FullOrderType::Stop);
        assert_eq!(
            FullOrderType::TrailingStop.cycle_prev(),
            FullOrderType::StopLimit
        );
    }

    #[test]
    fn full_order_type_default_is_limit() {
        assert_eq!(FullOrderType::default(), FullOrderType::Limit);
    }

    // ── TrailType ─────────────────────────────────────────────────────────────

    #[test]
    fn trail_type_toggle() {
        assert_eq!(TrailType::Price.toggle(), TrailType::Percent);
        assert_eq!(TrailType::Percent.toggle(), TrailType::Price);
    }

    #[test]
    fn trail_type_default_is_price() {
        assert_eq!(TrailType::default(), TrailType::Price);
    }

    // ── OrderField::is_visible_for ────────────────────────────────────────────

    #[test]
    fn order_field_visibility_market() {
        let ot = FullOrderType::Market;
        assert!(OrderField::Symbol.is_visible_for(&ot, false));
        assert!(OrderField::Side.is_visible_for(&ot, false));
        assert!(OrderField::OrderType.is_visible_for(&ot, false));
        assert!(OrderField::Qty.is_visible_for(&ot, false));
        assert!(!OrderField::Price.is_visible_for(&ot, false));
        assert!(!OrderField::StopPrice.is_visible_for(&ot, false));
        assert!(!OrderField::TrailAmount.is_visible_for(&ot, false));
        assert!(!OrderField::TrailMode.is_visible_for(&ot, false));
        assert!(!OrderField::ExtendedHours.is_visible_for(&ot, false));
        assert!(OrderField::TimeInForce.is_visible_for(&ot, false));
        assert!(OrderField::Submit.is_visible_for(&ot, false));
        assert!(OrderField::Bracket.is_visible_for(&ot, false));
    }

    #[test]
    fn order_field_visibility_limit() {
        let ot = FullOrderType::Limit;
        assert!(OrderField::Price.is_visible_for(&ot, false));
        assert!(!OrderField::StopPrice.is_visible_for(&ot, false));
        assert!(!OrderField::TrailAmount.is_visible_for(&ot, false));
        assert!(!OrderField::TrailMode.is_visible_for(&ot, false));
        assert!(OrderField::ExtendedHours.is_visible_for(&ot, false));
        assert!(OrderField::Bracket.is_visible_for(&ot, false));
    }

    #[test]
    fn order_field_visibility_stop() {
        let ot = FullOrderType::Stop;
        assert!(!OrderField::Price.is_visible_for(&ot, false));
        assert!(OrderField::StopPrice.is_visible_for(&ot, false));
        assert!(!OrderField::TrailAmount.is_visible_for(&ot, false));
        assert!(!OrderField::TrailMode.is_visible_for(&ot, false));
        assert!(!OrderField::ExtendedHours.is_visible_for(&ot, false));
        assert!(!OrderField::Bracket.is_visible_for(&ot, false));
    }

    #[test]
    fn order_field_visibility_stop_limit() {
        let ot = FullOrderType::StopLimit;
        assert!(OrderField::Price.is_visible_for(&ot, false));
        assert!(OrderField::StopPrice.is_visible_for(&ot, false));
        assert!(!OrderField::TrailAmount.is_visible_for(&ot, false));
        assert!(!OrderField::ExtendedHours.is_visible_for(&ot, false));
        assert!(!OrderField::Bracket.is_visible_for(&ot, false));
    }

    #[test]
    fn order_field_visibility_trailing_stop() {
        let ot = FullOrderType::TrailingStop;
        assert!(!OrderField::Price.is_visible_for(&ot, false));
        assert!(!OrderField::StopPrice.is_visible_for(&ot, false));
        assert!(OrderField::TrailAmount.is_visible_for(&ot, false));
        assert!(OrderField::TrailMode.is_visible_for(&ot, false));
        assert!(!OrderField::ExtendedHours.is_visible_for(&ot, false));
        assert!(!OrderField::Bracket.is_visible_for(&ot, false));
    }

    #[test]
    fn order_field_visibility_bracket_fields() {
        let market = FullOrderType::Market;
        let limit = FullOrderType::Limit;
        let stop = FullOrderType::Stop;
        assert!(OrderField::Bracket.is_visible_for(&market, false));
        assert!(OrderField::Bracket.is_visible_for(&limit, false));
        assert!(!OrderField::Bracket.is_visible_for(&stop, false));
        // Sub-fields hidden when bracket=false, visible when bracket=true
        assert!(!OrderField::TakeProfit.is_visible_for(&market, false));
        assert!(OrderField::TakeProfit.is_visible_for(&market, true));
        assert!(!OrderField::StopLoss.is_visible_for(&limit, false));
        assert!(OrderField::StopLoss.is_visible_for(&limit, true));
        assert!(!OrderField::StopLossLimit.is_visible_for(&stop, true));
    }

    // ── OrderEntryState::next_field / prev_field ──────────────────────────────

    #[test]
    fn next_field_skips_invisible_fields_for_market() {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Market;
        s.focused_field = OrderField::Qty;
        // Price, StopPrice, TrailAmount, TrailMode, ExtendedHours invisible → skip to TIF
        assert_eq!(s.next_field(), OrderField::TimeInForce);
    }

    #[test]
    fn next_field_market_tif_to_bracket() {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Market;
        s.focused_field = OrderField::TimeInForce;
        // Bracket is visible for Market
        assert_eq!(s.next_field(), OrderField::Bracket);
    }

    #[test]
    fn next_field_market_bracket_to_submit_when_disabled() {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Market;
        s.bracket = false;
        s.focused_field = OrderField::Bracket;
        // TakeProfit/StopLoss/StopLossLimit invisible when bracket=false → Submit
        assert_eq!(s.next_field(), OrderField::Submit);
    }

    #[test]
    fn next_field_market_bracket_to_take_profit_when_enabled() {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Market;
        s.bracket = true;
        s.focused_field = OrderField::Bracket;
        assert_eq!(s.next_field(), OrderField::TakeProfit);
    }

    #[test]
    fn prev_field_skips_invisible_fields_for_market() {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Market;
        s.focused_field = OrderField::TimeInForce;
        // ExtendedHours, TrailMode, TrailAmount, StopPrice, Price are invisible → skip to Qty
        assert_eq!(s.prev_field(), OrderField::Qty);
    }

    #[test]
    fn next_field_stop_limit_shows_price_then_stop_price() {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::StopLimit;
        s.focused_field = OrderField::Qty;
        assert_eq!(s.next_field(), OrderField::Price);
        s.focused_field = OrderField::Price;
        assert_eq!(s.next_field(), OrderField::StopPrice);
        s.focused_field = OrderField::StopPrice;
        // TrailAmount, TrailMode, ExtendedHours, Bracket (Stop not bracket-eligible) invisible → TIF
        assert_eq!(s.next_field(), OrderField::TimeInForce);
    }

    #[test]
    fn next_field_trailing_stop_shows_trail_fields() {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::TrailingStop;
        s.focused_field = OrderField::Qty;
        // Price and StopPrice invisible → TrailAmount
        assert_eq!(s.next_field(), OrderField::TrailAmount);
        s.focused_field = OrderField::TrailAmount;
        assert_eq!(s.next_field(), OrderField::TrailMode);
        s.focused_field = OrderField::TrailMode;
        // ExtendedHours and Bracket invisible for TrailingStop → TIF
        assert_eq!(s.next_field(), OrderField::TimeInForce);
    }

    #[test]
    fn next_field_limit_shows_extended_hours() {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Limit;
        s.focused_field = OrderField::Price;
        // StopPrice, TrailAmount, TrailMode invisible → ExtendedHours
        assert_eq!(s.next_field(), OrderField::ExtendedHours);
        s.focused_field = OrderField::ExtendedHours;
        assert_eq!(s.next_field(), OrderField::TimeInForce);
    }

    #[test]
    fn next_field_wraps_from_submit_to_symbol() {
        let mut s = OrderEntryState::new("AAPL".into());
        s.order_type = FullOrderType::Market;
        s.focused_field = OrderField::Submit;
        assert_eq!(s.next_field(), OrderField::Symbol);
    }

    // ── filtered_orders ───────────────────────────────────────────────────────

    #[test]
    fn filtered_orders_open_includes_correct_statuses() {
        let mut app = make_test_app();
        app.orders = vec![
            make_order("1", "accepted"),
            make_order("2", "pending_new"),
            make_order("3", "partially_filled"),
            make_order("4", "held"),
            make_order("5", "new"),
            make_order("6", "filled"),
            make_order("7", "canceled"),
        ];
        app.orders_subtab = OrdersSubTab::Open;
        let open = app.filtered_orders();
        assert_eq!(open.len(), 5);
        assert!(!open
            .iter()
            .any(|o| o.status == "filled" || o.status == "canceled"));
    }

    #[test]
    fn filtered_orders_filled_only() {
        let mut app = make_test_app();
        app.orders = vec![
            make_order("1", "filled"),
            make_order("2", "accepted"),
            make_order("3", "filled"),
        ];
        app.orders_subtab = OrdersSubTab::Filled;
        let filled = app.filtered_orders();
        assert_eq!(filled.len(), 2);
        assert!(filled.iter().all(|o| o.status == "filled"));
    }

    #[test]
    fn filtered_orders_cancelled_includes_all_terminal_statuses() {
        let mut app = make_test_app();
        app.orders = vec![
            make_order("1", "canceled"),
            make_order("2", "expired"),
            make_order("3", "rejected"),
            make_order("4", "replaced"),
            make_order("5", "filled"),
        ];
        app.orders_subtab = OrdersSubTab::Cancelled;
        let cancelled = app.filtered_orders();
        assert_eq!(cancelled.len(), 4);
    }

    #[test]
    fn filtered_orders_empty_returns_empty() {
        let mut app = make_test_app();
        app.orders_subtab = OrdersSubTab::Open;
        assert!(app.filtered_orders().is_empty());
    }

    #[test]
    fn filtered_orders_symbol_filter_narrows_results() {
        let mut app = make_test_app();
        app.orders = vec![
            make_order("1", "new"), // symbol = AAPL
            make_order("2", "new"), // symbol = AAPL
        ];
        // Override second order symbol via a custom Order
        app.orders[1].symbol = "TSLA".into();
        app.orders_subtab = OrdersSubTab::Open;
        app.orders_symbol_filter = "AAPL".to_string();
        let result = app.filtered_orders();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].symbol, "AAPL");
    }

    #[test]
    fn filtered_orders_symbol_filter_is_case_insensitive() {
        let mut app = make_test_app();
        app.orders = vec![make_order("1", "new")]; // symbol = AAPL
        app.orders_subtab = OrdersSubTab::Open;
        app.orders_symbol_filter = "aapl".to_string();
        assert_eq!(app.filtered_orders().len(), 1);
    }

    #[test]
    fn filtered_orders_symbol_filter_empty_shows_all() {
        let mut app = make_test_app();
        app.orders = vec![make_order("1", "new"), make_order("2", "new")];
        app.orders[1].symbol = "TSLA".into();
        app.orders_subtab = OrdersSubTab::Open;
        app.orders_symbol_filter = String::new();
        assert_eq!(app.filtered_orders().len(), 2);
    }

    #[test]
    fn filtered_orders_symbol_filter_prefix_match() {
        let mut app = make_test_app();
        app.orders = vec![make_order("1", "new"), make_order("2", "new")];
        app.orders[1].symbol = "AMZN".into();
        app.orders_subtab = OrdersSubTab::Open;
        app.orders_symbol_filter = "AA".to_string();
        // "AAPL" contains "AA", "AMZN" does not
        let result = app.filtered_orders();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].symbol, "AAPL");
    }

    // ── push_equity ───────────────────────────────────────────────────────────

    #[test]
    fn push_equity_parses_and_appends_cents() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            equity: dec!(1000.50),
            ..Default::default()
        });
        app.push_equity();
        assert_eq!(app.equity_history, vec![100050]);
    }

    #[test]
    fn push_equity_caps_at_120_entries() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            equity: dec!(1),
            ..Default::default()
        });
        for _ in 0..121 {
            app.push_equity();
        }
        assert_eq!(app.equity_history.len(), 120);
    }

    #[test]
    fn push_equity_ignores_a_negative_equity() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            equity: dec!(-5),
            ..Default::default()
        });
        app.push_equity();
        assert!(app.equity_history.is_empty());
    }

    #[test]
    fn push_equity_stores_whole_cents() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            equity: dec!(1234.565),
            ..Default::default()
        });
        app.push_equity();
        assert_eq!(app.equity_history, vec![123_457]);
    }

    #[test]
    fn push_equity_no_account_is_noop() {
        let mut app = make_test_app();
        app.push_equity();
        assert!(app.equity_history.is_empty());
    }

    // ── push_equity_from_quotes ───────────────────────────────────────────────

    fn make_position_with_price(
        symbol: &str,
        qty: &str,
        current_price: &str,
    ) -> crate::types::Position {
        crate::types::Position {
            symbol: symbol.into(),
            qty: qty.parse().unwrap(),
            avg_entry_price: current_price.parse().unwrap(),
            current_price: current_price.parse().unwrap(),
            market_value: dec!(0),
            unrealized_pl: dec!(0),
            unrealized_plpc: dec!(0),
            side: "long".into(),
            asset_class: "us_equity".into(),
        }
    }

    #[test]
    fn push_equity_from_quotes_no_positions_is_noop() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            cash: dec!(10000.00),
            ..Default::default()
        });
        app.push_equity_from_quotes();
        assert!(app.equity_history.is_empty());
    }

    #[test]
    fn push_equity_from_quotes_uses_live_quote_ask_price() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            cash: dec!(0.00),
            ..Default::default()
        });
        app.positions = vec![make_position_with_price("AAPL", "10", "150.00")];
        app.quotes.insert(
            "AAPL".into(),
            crate::types::Quote {
                symbol: "AAPL".into(),
                ap: Some(200.00),
                bp: None,
                ..Default::default()
            },
        );
        app.push_equity_from_quotes();
        // 10 shares × $200.00 = $2000.00 → 200000 cents
        assert_eq!(app.equity_history, vec![200_000]);
    }

    #[test]
    fn push_equity_from_quotes_falls_back_to_bid_when_no_ask() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            cash: dec!(0.00),
            ..Default::default()
        });
        app.positions = vec![make_position_with_price("TSLA", "5", "300.00")];
        app.quotes.insert(
            "TSLA".into(),
            crate::types::Quote {
                symbol: "TSLA".into(),
                ap: None,
                bp: Some(250.00),
                ..Default::default()
            },
        );
        app.push_equity_from_quotes();
        // 5 × $250.00 = $1250.00 → 125000 cents
        assert_eq!(app.equity_history, vec![125_000]);
    }

    #[test]
    fn push_equity_from_quotes_falls_back_to_current_price_when_no_quote() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            cash: dec!(0.00),
            ..Default::default()
        });
        app.positions = vec![make_position_with_price("NVDA", "2", "400.00")];
        // No quote for NVDA
        app.push_equity_from_quotes();
        // 2 × $400.00 = $800.00 → 80000 cents
        assert_eq!(app.equity_history, vec![80_000]);
    }

    #[test]
    fn push_equity_from_quotes_includes_cash() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            cash: dec!(500.00),
            ..Default::default()
        });
        app.positions = vec![make_position_with_price("AAPL", "1", "100.00")];
        app.push_equity_from_quotes();
        // $500 cash + 1 × $100.00 = $600.00 → 60000 cents
        assert_eq!(app.equity_history, vec![60_000]);
    }

    #[test]
    fn push_equity_from_quotes_throttles_rapid_calls() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            cash: dec!(0.00),
            ..Default::default()
        });
        app.positions = vec![make_position_with_price("AAPL", "1", "100.00")];

        app.push_equity_from_quotes();
        assert_eq!(app.equity_history.len(), 1);

        // Immediately call again — should be suppressed by throttle
        app.push_equity_from_quotes();
        assert_eq!(
            app.equity_history.len(),
            1,
            "second immediate call should be throttled"
        );
    }

    #[test]
    fn push_equity_from_quotes_caps_at_120_entries() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            cash: dec!(0.00),
            ..Default::default()
        });
        app.positions = vec![make_position_with_price("AAPL", "1", "100.00")];

        // Bypass throttle for this test by pre-filling equity_history
        app.equity_history = vec![1u64; 120];
        // Reset throttle stamp so one more push is allowed
        app.last_equity_stream_push = None;
        app.push_equity_from_quotes();
        assert_eq!(app.equity_history.len(), 120, "should stay at 120 cap");
    }

    // ── focused_symbol ────────────────────────────────────────────────────────

    #[test]
    fn selected_watchlist_symbol_returns_at_index() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL", "TSLA", "NVDA"]));
        app.watchlist_state.select(Some(1));
        assert_eq!(app.selected_watchlist_symbol(), Some("TSLA".into()));
    }

    #[test]
    fn selected_watchlist_symbol_none_when_no_selection() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        assert_eq!(app.selected_watchlist_symbol(), None);
    }

    #[test]
    fn selected_watchlist_symbol_with_search_filter() {
        let mut app = make_test_app();
        app.watchlist = Some(make_watchlist(&["AAPL", "TSLA", "AMD"]));
        app.searching = true;
        app.search_query = "ts".into();
        app.watchlist_state.select(Some(0)); // index 0 of the *filtered* list = TSLA
        assert_eq!(app.selected_watchlist_symbol(), Some("TSLA".into()));
    }

    // ── selected_order_symbol ─────────────────────────────────────────────────

    #[test]
    fn selected_order_symbol_returns_symbol_of_selected_order() {
        let mut app = make_test_app();
        app.orders = vec![make_order("id-1", "new"), make_order("id-2", "filled")];
        app.orders_state.select(Some(0));
        // Open sub-tab — id-1 is in "new" status, so it's shown
        assert_eq!(app.selected_order_symbol(), Some("AAPL".into()));
    }

    #[test]
    fn selected_order_symbol_none_when_no_selection() {
        let mut app = make_test_app();
        app.orders = vec![make_order("id-1", "new")];
        assert_eq!(app.selected_order_symbol(), None);
    }

    // ── focused_symbol ────────────────────────────────────────────────────────

    #[test]
    fn focused_symbol_watchlist_tab_returns_selected_symbol() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL", "TSLA"]));
        app.watchlist_state.select(Some(0));
        assert_eq!(app.focused_symbol(), Some("AAPL".into()));
    }

    #[test]
    fn focused_symbol_positions_tab_returns_selected_symbol() {
        let mut app = make_test_app();
        app.active_tab = Tab::Positions;
        app.positions = vec![crate::types::Position {
            symbol: "MSFT".into(),
            qty: dec!(5),
            avg_entry_price: dec!(300),
            current_price: dec!(310),
            market_value: dec!(1550),
            unrealized_pl: dec!(50),
            unrealized_plpc: dec!(0.032),
            side: "long".into(),
            asset_class: "us_equity".into(),
        }];
        app.positions_state.select(Some(0));
        assert_eq!(app.focused_symbol(), Some("MSFT".into()));
    }

    #[test]
    fn focused_symbol_orders_tab_returns_selected_symbol() {
        let mut app = make_test_app();
        app.active_tab = Tab::Orders;
        app.orders = vec![make_order("id-1", "new")];
        app.orders_state.select(Some(0));
        assert_eq!(app.focused_symbol(), Some("AAPL".into()));
    }

    #[test]
    fn focused_symbol_account_tab_returns_none() {
        let app = make_test_app();
        // active_tab defaults to Account
        assert_eq!(app.focused_symbol(), None);
    }

    #[test]
    fn focused_symbol_returns_none_when_nothing_selected() {
        let mut app = make_test_app();
        app.active_tab = Tab::Watchlist;
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        // no selection
        assert_eq!(app.focused_symbol(), None);
    }

    // ── EquityRange ───────────────────────────────────────────────────────────

    #[test]
    fn equity_range_default_is_one_day() {
        let app = make_test_app();
        assert_eq!(app.equity_range, EquityRange::OneDay);
    }

    #[test]
    fn equity_range_cycle_one_day_to_week() {
        assert_eq!(EquityRange::OneDay.cycle(), EquityRange::OneWeek);
    }

    #[test]
    fn equity_range_cycle_week_to_month() {
        assert_eq!(EquityRange::OneWeek.cycle(), EquityRange::OneMonth);
    }

    #[test]
    fn equity_range_cycle_month_to_ytd() {
        assert_eq!(EquityRange::OneMonth.cycle(), EquityRange::Ytd);
    }

    #[test]
    fn equity_range_cycle_ytd_wraps_to_one_day() {
        assert_eq!(EquityRange::Ytd.cycle(), EquityRange::OneDay);
    }

    #[test]
    fn equity_range_label_values() {
        assert_eq!(EquityRange::OneDay.label(), "1D");
        assert_eq!(EquityRange::OneWeek.label(), "1W");
        assert_eq!(EquityRange::OneMonth.label(), "1M");
        assert_eq!(EquityRange::Ytd.label(), "YTD");
    }

    #[test]
    fn equity_range_api_params_one_day() {
        assert_eq!(EquityRange::OneDay.api_params(), ("1D", "1Min"));
    }

    #[test]
    fn equity_range_api_params_one_week() {
        assert_eq!(EquityRange::OneWeek.api_params(), ("1W", "1H"));
    }

    #[test]
    fn equity_range_api_params_one_month() {
        assert_eq!(EquityRange::OneMonth.api_params(), ("1M", "1D"));
    }

    #[test]
    fn equity_range_api_params_ytd() {
        assert_eq!(EquityRange::Ytd.api_params(), ("YTD", "1D"));
    }

    #[test]
    fn equity_range_x_labels_one_day() {
        assert_eq!(EquityRange::OneDay.x_labels(), ["09:30", "16:00"]);
    }

    #[test]
    fn equity_range_x_labels_one_week() {
        assert_eq!(EquityRange::OneWeek.x_labels(), ["Mon", "Fri"]);
    }

    #[test]
    fn equity_range_x_labels_one_month() {
        assert_eq!(EquityRange::OneMonth.x_labels(), ["Day 1", "Day 30"]);
    }

    #[test]
    fn equity_range_x_labels_ytd() {
        assert_eq!(EquityRange::Ytd.x_labels(), ["Jan", "Today"]);
    }

    #[test]
    fn push_equity_is_noop_when_range_is_not_one_day() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            equity: dec!(1000.00),
            ..Default::default()
        });
        app.equity_range = EquityRange::OneWeek;
        app.push_equity();
        assert!(
            app.equity_history.is_empty(),
            "push_equity must not append when range != OneDay"
        );
    }

    #[test]
    fn push_equity_from_quotes_is_noop_when_range_is_not_one_day() {
        let mut app = make_test_app();
        app.account = Some(AccountInfo {
            cash: dec!(0.00),
            ..Default::default()
        });
        app.positions = vec![make_position_with_price("AAPL", "10", "150.00")];
        app.equity_range = EquityRange::OneMonth;
        app.push_equity_from_quotes();
        assert!(
            app.equity_history.is_empty(),
            "push_equity_from_quotes must not append when range != OneDay"
        );
    }

    // ── SortState / PositionSortCol / OrderSortCol ───────────────────────────

    #[test]
    fn position_sort_col_cycles_through_all_variants() {
        let mut col = PositionSortCol::None;
        col = col.cycle();
        assert_eq!(col, PositionSortCol::Symbol);
        col = col.cycle();
        assert_eq!(col, PositionSortCol::Qty);
        col = col.cycle();
        assert_eq!(col, PositionSortCol::AvgCost);
        col = col.cycle();
        assert_eq!(col, PositionSortCol::MarketValue);
        col = col.cycle();
        assert_eq!(col, PositionSortCol::UnrealizedPl);
        col = col.cycle();
        assert_eq!(col, PositionSortCol::Pct);
        col = col.cycle();
        assert_eq!(col, PositionSortCol::None, "should wrap back to None");
    }

    #[test]
    fn order_sort_col_cycles_through_all_variants() {
        let mut col = OrderSortCol::None;
        col = col.cycle();
        assert_eq!(col, OrderSortCol::Symbol);
        col = col.cycle();
        assert_eq!(col, OrderSortCol::Side);
        col = col.cycle();
        assert_eq!(col, OrderSortCol::Type);
        col = col.cycle();
        assert_eq!(col, OrderSortCol::Status);
        col = col.cycle();
        assert_eq!(col, OrderSortCol::Submitted);
        col = col.cycle();
        assert_eq!(col, OrderSortCol::None, "should wrap back to None");
    }

    #[test]
    fn sort_state_toggle_dir_flips_asc_to_desc() {
        let mut state: SortState<PositionSortCol> = SortState::default();
        assert_eq!(state.dir, SortDir::Asc);
        state.toggle_dir();
        assert_eq!(state.dir, SortDir::Desc);
    }

    #[test]
    fn sort_state_toggle_dir_flips_desc_to_asc() {
        let mut state: SortState<PositionSortCol> = SortState {
            col: PositionSortCol::Symbol,
            dir: SortDir::Desc,
        };
        state.toggle_dir();
        assert_eq!(state.dir, SortDir::Asc);
    }

    #[test]
    fn sort_state_default_is_no_sort_ascending() {
        let state: SortState<PositionSortCol> = SortState::default();
        assert_eq!(state.col, PositionSortCol::None);
        assert_eq!(state.dir, SortDir::Asc);
    }

    // ── StatusMessage constructors ────────────────────────────────────────────

    #[test]
    fn status_message_with_ttl_has_text_and_expiry() {
        let msg = StatusMessage::with_ttl("hello", std::time::Duration::from_secs(5));
        assert_eq!(msg.text, "hello");
        assert!(msg.expires_at.is_some(), "with_ttl must set expires_at");
    }

    #[test]
    fn status_message_persistent_has_text_and_no_expiry() {
        let msg = StatusMessage::persistent("world");
        assert_eq!(msg.text, "world");
        assert!(
            msg.expires_at.is_none(),
            "persistent must have no expires_at"
        );
    }

    #[test]
    fn status_message_default_is_persistent_empty() {
        let msg = StatusMessage::default();
        assert_eq!(msg.text, "");
        assert!(msg.expires_at.is_none());
    }

    // ── StatusMessage PartialEq impls ─────────────────────────────────────────

    #[test]
    fn status_message_eq_str() {
        let msg = StatusMessage::persistent("hello");
        assert!(
            msg == *"hello",
            "StatusMessage should equal &str with same text"
        );
        assert!(msg != *"other");
    }

    #[test]
    fn status_message_eq_str_ref() {
        let msg = StatusMessage::persistent("hello");
        let s: &str = "hello";
        assert!(msg == s);
        assert!(msg != "world");
    }

    #[test]
    fn status_message_eq_string() {
        let msg = StatusMessage::persistent("hello");
        let s = String::from("hello");
        assert!(msg == s);
        assert!(msg != *"other");
    }

    #[test]
    fn status_message_eq_status_message() {
        let a = StatusMessage::persistent("hello");
        let b = StatusMessage::with_ttl("hello", std::time::Duration::from_secs(1));
        // PartialEq for StatusMessage compares text only, not expires_at.
        assert!(
            a == b,
            "two StatusMessages with same text should be equal regardless of TTL"
        );
        let c = StatusMessage::persistent("other");
        assert!(a != c);
    }

    #[test]
    fn test_push_equity_from_quotes_filters_zero_prices() {
        use crate::types::Quote;
        let mut app = make_test_app();
        app.equity_range = EquityRange::OneDay;

        // Set up cash
        app.account = Some(crate::types::AccountInfo {
            cash: dec!(1000.00),
            ..Default::default()
        });

        // Set up positions
        app.positions = vec![
            make_position_with_price("AAPL", "10", "150.00"),
            make_position_with_price("TSLA", "5", "250.00"),
        ];

        // 1. Zero/invalid quotes injected
        app.quotes.insert(
            "AAPL".to_string(),
            Quote {
                symbol: "AAPL".to_string(),
                ap: Some(0.0),
                bp: Some(0.0),
                ..Default::default()
            },
        );
        app.quotes.insert(
            "TSLA".to_string(),
            Quote {
                symbol: "TSLA".to_string(),
                ap: Some(300.0),
                bp: None,
                ..Default::default()
            },
        );

        app.push_equity_from_quotes();

        // Cash: 1000.0
        // AAPL: filters out quote price (0.0) -> falls back to current_price (150.0) * 10 = 1500.0
        // TSLA: quote price is valid (300.0) * 5 = 1500.0
        // Total equity = 1000.0 + 1500.0 + 1500.0 = 4000.0
        // Expected value in cents: 400000
        assert_eq!(app.equity_history.last(), Some(&400000));
    }

    // ── account switch ───────────────────────────────────────────────────────

    #[test]
    fn toggle_target_is_the_inactive_environment() {
        let mut app = make_test_app();
        app.config.env = AlpacaEnv::Paper;
        assert_eq!(app.toggle_target(), AlpacaEnv::Live);
        app.config.env = AlpacaEnv::Live;
        assert_eq!(app.toggle_target(), AlpacaEnv::Paper);
    }

    #[test]
    fn reset_for_account_switch_clears_account_data_and_rebinds_config() {
        let mut app = make_test_app();
        app.orders = vec![make_order("o1", "new")];
        app.pending_requests = 3;
        app.market_stream_ok = true;
        app.active_tab = Tab::Orders;
        app.modal = Some(Modal::Help);

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (symbol_tx, _symbol_rx) = watch::channel(vec![]);
        let mut config = app.config.clone();
        config.env = AlpacaEnv::Live;
        config.key = "live-key".into();
        app.reset_for_account_switch(config, command_tx, symbol_tx);

        assert!(app.orders.is_empty());
        assert_eq!(app.pending_requests, 0);
        assert!(!app.market_stream_ok);
        assert_eq!(app.active_tab, Tab::Account);
        assert!(app.modal.is_none());
        assert_eq!(app.config.env, AlpacaEnv::Live);
        assert_eq!(app.config.key, "live-key");
        assert!(app.needs_redraw);
    }

    #[test]
    fn reset_for_account_switch_keeps_theme_and_price_alerts() {
        let mut app = make_test_app();
        app.current_theme = Theme::from_str("dark");
        app.price_alerts.insert(
            "AAPL".into(),
            PriceAlert {
                above: Some(200.0),
                below: None,
                above_triggered: false,
                below_triggered: false,
            },
        );

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (symbol_tx, _symbol_rx) = watch::channel(vec![]);
        let config = app.config.clone();
        app.reset_for_account_switch(config, command_tx, symbol_tx);

        assert_eq!(app.current_theme, Theme::from_str("dark"));
        assert!(app.price_alerts.contains_key("AAPL"));
    }

    // ── multiple watchlists ──────────────────────────────────────────────────

    fn summary(id: &str, name: &str) -> WatchlistSummary {
        WatchlistSummary {
            id: WatchlistId::from_name(id),
            name: name.into(),
        }
    }

    fn app_with_lists(ids: &[&str]) -> App {
        let mut app = make_test_app();
        app.set_watchlists(ids.iter().map(|i| summary(i, &i.to_uppercase())).collect());
        app
    }

    #[test]
    fn selection_is_shared_between_clones() {
        let a = WatchlistSelection::default();
        let b = a.clone();
        assert_eq!(a.get(), None);
        a.set(Some(WatchlistId::from_name("x")));
        assert_eq!(b.get(), Some(WatchlistId::from_name("x")));
        b.set(None);
        assert_eq!(a.get(), None);
    }

    #[test]
    fn app_starts_on_the_saved_watchlist_and_tells_the_poller() {
        let (command_tx, _rx) = mpsc::channel(1);
        let (symbol_tx, _srx) = watch::channel(vec![]);
        let mut prefs = AppPrefs::default();
        prefs.app.last_watchlist_id = Some(WatchlistId::from_name("saved").to_string());
        let app = App::new(
            make_test_app().config,
            prefs,
            Arc::new(Notify::new()),
            command_tx,
            symbol_tx,
        );
        assert_eq!(
            app.active_watchlist_id,
            Some(WatchlistId::from_name("saved"))
        );
        assert_eq!(
            app.watchlist_selection.get(),
            Some(WatchlistId::from_name("saved"))
        );
    }

    #[test]
    fn app_never_writes_preferences_to_the_real_config_under_test() {
        assert!(make_test_app().prefs_path.is_none());
    }

    #[test]
    fn set_watchlists_activates_the_first_list_when_none_is_active() {
        let app = app_with_lists(&["a", "b", "c"]);
        assert_eq!(app.active_watchlist_id, Some(WatchlistId::from_name("a")));
        assert_eq!(
            app.watchlist_selection.get(),
            Some(WatchlistId::from_name("a"))
        );
        assert_eq!(app.active_watchlist_index(), Some(0));
        assert_eq!(app.active_watchlist_name(), Some("A"));
    }

    #[test]
    fn set_watchlists_keeps_the_active_list_when_it_still_exists() {
        let mut app = app_with_lists(&["a", "b", "c"]);
        app.active_watchlist_id = Some(WatchlistId::from_name("c"));
        app.set_watchlists(vec![summary("b", "B"), summary("c", "C")]);
        assert_eq!(app.active_watchlist_id, Some(WatchlistId::from_name("c")));
        assert_eq!(app.active_watchlist_index(), Some(1));
    }

    #[test]
    fn set_watchlists_falls_back_to_the_first_list_when_the_active_one_is_gone() {
        let mut app = app_with_lists(&["a", "b"]);
        app.active_watchlist_id = Some(WatchlistId::from_name("b"));
        app.set_watchlists(vec![summary("x", "X"), summary("y", "Y")]);
        assert_eq!(app.active_watchlist_id, Some(WatchlistId::from_name("x")));
        assert_eq!(
            app.watchlist_selection.get(),
            Some(WatchlistId::from_name("x"))
        );
        assert!(
            app.prefs.app.last_watchlist_id.is_none(),
            "only the user's own choice is remembered"
        );
    }

    #[test]
    fn set_watchlists_with_no_lists_clears_the_active_one() {
        let mut app = app_with_lists(&["a"]);
        app.set_watchlists(vec![]);
        assert_eq!(app.active_watchlist_id, None);
        assert_eq!(app.watchlist_selection.get(), None);
        assert_eq!(app.active_watchlist_name(), None);
    }

    #[test]
    fn cycling_forward_and_back_wraps_around() {
        let mut app = app_with_lists(&["a", "b", "c"]);
        app.cycle_watchlist(1);
        assert_eq!(app.active_watchlist_id, Some(WatchlistId::from_name("b")));
        app.cycle_watchlist(1);
        app.cycle_watchlist(1);
        assert_eq!(
            app.active_watchlist_id,
            Some(WatchlistId::from_name("a")),
            "wraps forward"
        );
        app.cycle_watchlist(-1);
        assert_eq!(
            app.active_watchlist_id,
            Some(WatchlistId::from_name("c")),
            "wraps back"
        );
    }

    #[test]
    fn cycling_drops_the_old_list_and_points_the_poller_at_the_new_one() {
        let mut app = app_with_lists(&["a", "b"]);
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        app.watchlist_state.select(Some(0));

        app.cycle_watchlist(1);

        assert!(
            app.watchlist.is_none(),
            "old symbols must not show under the new list"
        );
        assert_eq!(app.watchlist_state.selected(), None);
        assert_eq!(
            app.watchlist_selection.get(),
            Some(WatchlistId::from_name("b"))
        );
        assert_eq!(app.current_status_text(), "Watchlist: B (2/2)");
    }

    #[tokio::test]
    async fn cycling_asks_for_an_immediate_refresh() {
        let mut app = app_with_lists(&["a", "b"]);
        app.cycle_watchlist(1);
        let woke = tokio::time::timeout(Duration::from_millis(200), app.refresh_notify.notified())
            .await
            .is_ok();
        assert!(woke, "cycling should notify the poller");
    }

    #[test]
    fn cycling_with_one_or_no_list_changes_nothing_and_says_so() {
        let mut app = app_with_lists(&["only"]);
        app.watchlist = Some(make_watchlist(&["AAPL"]));
        app.cycle_watchlist(1);
        assert_eq!(
            app.active_watchlist_id,
            Some(WatchlistId::from_name("only"))
        );
        assert!(app.watchlist.is_some(), "the displayed list is kept");
        assert_eq!(app.current_status_text(), "Only one watchlist");

        let mut empty = make_test_app();
        empty.cycle_watchlist(-1);
        assert_eq!(empty.active_watchlist_id, None);
        assert_eq!(empty.current_status_text(), "No watchlists");
    }

    #[test]
    fn cycling_remembers_the_list_in_the_preferences_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let mut app = app_with_lists(&["a", "b"]);
        app.prefs_path = Some(path.clone());

        app.cycle_watchlist(1);

        let b = WatchlistId::from_name("b").to_string();
        assert_eq!(app.prefs.app.last_watchlist_id.as_deref(), Some(b.as_str()));
        let saved = AppPrefs::load_quiet_from(&path);
        assert_eq!(saved.app.last_watchlist_id.as_deref(), Some(b.as_str()));
    }

    #[test]
    fn cycling_still_works_when_the_preferences_cannot_be_written() {
        let tmp = tempfile::tempdir().unwrap();
        let blocker = tmp.path().join("file");
        std::fs::write(&blocker, "").unwrap();
        let mut app = app_with_lists(&["a", "b"]);
        // The parent "directory" is a file, so the save fails.
        app.prefs_path = Some(blocker.join("config.toml"));

        app.cycle_watchlist(1);

        assert_eq!(app.active_watchlist_id, Some(WatchlistId::from_name("b")));
    }

    #[test]
    fn focused_symbol_history_tab_follows_the_selected_trade() {
        let mut app = make_test_app();
        app.active_tab = Tab::History;
        assert_eq!(app.focused_symbol(), None);
        let mut o = make_order("1", "filled");
        o.symbol = "NVDA".into();
        o.filled_qty = dec!(1);
        o.filled_avg_price = Some(dec!(100));
        o.filled_at = Some("2026-03-02T15:00:00Z".into());
        app.history.set_orders(&[o], false);
        assert_eq!(app.focused_symbol(), Some("NVDA".into()));
    }

    #[test]
    fn a_saved_watchlist_id_that_is_not_a_uuid_is_ignored_not_fatal() {
        let mut prefs = crate::prefs::AppPrefs::default();
        prefs.app.last_watchlist_id = Some("hand-edited-nonsense".into());
        let (command_tx, _) = tokio::sync::mpsc::channel(1);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let app = App::new(
            AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            prefs,
            Arc::new(tokio::sync::Notify::new()),
            command_tx,
            symbol_tx,
        );
        assert_eq!(app.active_watchlist_id, None);
        assert_eq!(app.watchlist_selection.get(), None);
    }

    #[test]
    fn a_saved_watchlist_id_that_is_a_uuid_is_restored() {
        let id = WatchlistId::from_name("saved");
        let mut prefs = crate::prefs::AppPrefs::default();
        prefs.app.last_watchlist_id = Some(id.to_string());
        let (command_tx, _) = tokio::sync::mpsc::channel(1);
        let (symbol_tx, _) = tokio::sync::watch::channel(vec![]);
        let app = App::new(
            AlpacaConfig {
                base_url: "http://localhost".into(),
                key: "k".into(),
                secret: "s".into(),
                env: AlpacaEnv::Paper,
                dry_run: false,
                data_feed: Default::default(),
            },
            prefs,
            Arc::new(tokio::sync::Notify::new()),
            command_tx,
            symbol_tx,
        );
        assert_eq!(app.active_watchlist_id, Some(id));
        assert_eq!(app.watchlist_selection.get(), Some(id));
    }
}
