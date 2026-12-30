//! Domain types used throughout the library and the binary crate.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::market_hours::{after_hours, eastern, overnight_start, pre_market_start};

pub use rust_decimal::Decimal;

/// `d` rounded to cents, halves away from zero (`1.005` is `1.01`).
pub fn round_cents(d: Decimal) -> Decimal {
    d.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
}

/// `d` as a string with exactly two decimal places, rounded to the nearest
/// cent: `12.3456` is `"12.35"`.
///
/// Use this instead of `format!("{:.2}", d)`: a [`Decimal`] formats with a
/// precision by **truncating**, so `0.999` would print as `0.99`.
pub fn format_cents(d: Decimal) -> String {
    let r = round_cents(d);
    // Never `-0.00`.
    if r.is_zero() {
        format!("{:.2}", Decimal::ZERO)
    } else {
        format!("{r:.2}")
    }
}

/// Define an ID type wrapping a [`uuid::Uuid`].
///
/// Order, watchlist and asset IDs are all UUIDs on the wire, but they are
/// different things: each gets its own type so one cannot be passed where
/// another belongs. They serialise as the plain hyphenated UUID string.
macro_rules! typed_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default,
            Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(uuid::Uuid);

        impl $name {
            /// Wrap an existing UUID.
            pub fn new(id: uuid::Uuid) -> Self {
                Self(id)
            }

            /// The underlying UUID.
            pub fn as_uuid(&self) -> uuid::Uuid {
                self.0
            }

            /// A stable ID derived from `name` (a version-5 UUID), the same
            /// every time. For fixtures and tests that need readable,
            /// repeatable IDs; Alpaca assigns real ones.
            pub fn from_name(name: &str) -> Self {
                Self(uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, name.as_bytes()))
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.hyphenated().fmt(f)
            }
        }

        impl std::str::FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                uuid::Uuid::parse_str(s.trim()).map(Self)
            }
        }

        impl From<uuid::Uuid> for $name {
            fn from(id: uuid::Uuid) -> Self {
                Self(id)
            }
        }
    };
}

typed_id! {
    /// The ID Alpaca assigns to an order.
    OrderId
}
typed_id! {
    /// The ID Alpaca assigns to a watchlist.
    WatchlistId
}
typed_id! {
    /// The ID Alpaca assigns to an asset.
    AssetId
}

/// A stable UUID string derived from `name`, the same every time. For
/// fixtures and tests that need readable, repeatable IDs in JSON; it is what
/// each ID type's `from_name` uses, so `OrderId::from_name("x")` serialises as
/// `fixture_uuid("x")`.
pub fn fixture_uuid(name: &str) -> String {
    uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, name.as_bytes())
        .hyphenated()
        .to_string()
}

/// serde for money amounts as [`Decimal`].
///
/// Alpaca sends amounts as JSON strings (`"150.00"`), so they are read
/// exactly, with no float in between, and written back as the same string.
/// The scale is kept: `"150.00"` round-trips as `"150.00"`, not `"150"`, which
/// is what lets the CSV export write amounts exactly as Alpaca returned them.
/// A JSON number is accepted too. An amount that does not parse is a decode
/// error at the boundary instead of a silent zero later.
pub(crate) mod money {
    use super::Decimal;
    use serde::de::{self, Deserializer};
    use serde::{Deserialize, Serializer};
    use std::str::FromStr;

    #[derive(Deserialize)]
    #[serde(untagged)]
    pub(super) enum Raw {
        Text(String),
        Int(i64),
        Float(f64),
    }

    pub(super) fn parse<E: de::Error>(raw: Raw) -> Result<Option<Decimal>, E> {
        match raw {
            Raw::Int(i) => Ok(Some(Decimal::from(i))),
            Raw::Float(f) => Decimal::try_from(f)
                .map(Some)
                .map_err(|_| E::custom(format!("{f} is not a valid amount"))),
            Raw::Text(t) => {
                let t = t.trim();
                if t.is_empty() {
                    return Ok(None);
                }
                Decimal::from_str(t)
                    .or_else(|_| Decimal::from_scientific(t))
                    .map(Some)
                    .map_err(|_| E::custom(format!("'{t}' is not a valid amount")))
            }
        }
    }

    /// A required amount: a string or number; `null` or an empty string is an error.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        let raw = Raw::deserialize(d)?;
        parse::<D::Error>(raw)?.ok_or_else(|| de::Error::custom("an amount is required"))
    }

    /// An amount as its exact decimal string.
    pub fn serialize<S: Serializer>(v: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(v)
    }
}

/// serde for optional money amounts: `null`, a missing field and an empty
/// string are all `None`. See [`money`].
pub(crate) mod money_opt {
    use super::money::{parse, Raw};
    use super::Decimal;
    use serde::{Deserialize, Deserializer, Serializer};

    /// An optional amount: `null` or an empty string is `None`.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
        match Option::<Raw>::deserialize(d)? {
            None => Ok(None),
            Some(raw) => parse::<D::Error>(raw),
        }
    }

    /// An optional amount as its exact decimal string, or `null`.
    pub fn serialize<S: Serializer>(v: &Option<Decimal>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(v) => s.collect_str(v),
            None => s.serialize_none(),
        }
    }
}

/// Snapshot of account balances and status from `GET /account`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AccountInfo {
    /// Account status (e.g., `"ACTIVE"`).
    pub status: String,
    /// Total account equity.
    #[serde(with = "money")]
    pub equity: Decimal,
    /// Account equity at the close of the previous trading day, used to
    /// compute Day P&L. `None` when the API omits it.
    #[serde(default, with = "money_opt")]
    pub last_equity: Option<Decimal>,
    /// Buying power available for new orders.
    #[serde(with = "money")]
    pub buying_power: Decimal,
    /// Cash balance; negative when the account is on margin.
    #[serde(with = "money")]
    pub cash: Decimal,
    /// Total long market value of all positions.
    #[serde(with = "money")]
    pub long_market_value: Decimal,
    /// Total short market value of all positions. `None` when the API omits it.
    #[serde(default, with = "money_opt")]
    pub short_market_value: Option<Decimal>,
    /// Number of day trades made in the rolling 5-business-day window.
    /// Absent from some API responses, in which case the count is unknown.
    #[serde(default)]
    pub daytrade_count: Option<u32>,
    /// Whether the account has been flagged as a pattern day trader.
    /// Absent from some API responses, in which case the flag is unknown.
    #[serde(default)]
    pub pattern_day_trader: Option<bool>,
    /// Account currency (typically `"USD"`).
    pub currency: String,
    /// Total portfolio value; may be absent on some account types.
    #[serde(default, with = "money_opt")]
    pub portfolio_value: Option<Decimal>,
    /// Unique account identifier (e.g. `"PA1234567"` for paper accounts).
    #[serde(default)]
    pub account_number: String,
}

/// A single open or closed position held in the account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Position {
    /// Ticker symbol (e.g., `"AAPL"`).
    pub symbol: String,
    /// Number of shares held (positive = long, may be fractional).
    #[serde(with = "money")]
    pub qty: Decimal,
    /// Average cost basis per share.
    #[serde(with = "money")]
    pub avg_entry_price: Decimal,
    /// Current price per share.
    #[serde(with = "money")]
    pub current_price: Decimal,
    /// Current market value of the entire position.
    #[serde(with = "money")]
    pub market_value: Decimal,
    /// Total unrealised profit/loss.
    #[serde(with = "money")]
    pub unrealized_pl: Decimal,
    /// Total unrealised profit/loss as a ratio (`0.20` is 20%).
    #[serde(with = "money")]
    pub unrealized_plpc: Decimal,
    /// Position side: `"long"` or `"short"`.
    pub side: String,
    /// Asset class (e.g., `"us_equity"`, `"crypto"`).
    #[serde(default)]
    pub asset_class: String,
}

/// An order placed with the broker (open, filled, cancelled, etc.).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Order {
    /// Unique order ID assigned by Alpaca.
    pub id: OrderId,
    /// The ID given in [`OrderRequest::client_order_id`], or one Alpaca
    /// generated when none was given.
    #[serde(default)]
    pub client_order_id: Option<String>,
    /// Ticker symbol the order is for.
    pub symbol: String,
    /// Order direction: `"buy"` or `"sell"`.
    pub side: String,
    /// Share quantity, possibly fractional. Mutually exclusive with `notional`.
    #[serde(default, with = "money_opt")]
    pub qty: Option<Decimal>,
    /// Dollar notional amount. Mutually exclusive with `qty`.
    #[serde(default, with = "money_opt")]
    pub notional: Option<Decimal>,
    /// Order type: `"market"`, `"limit"`, etc.
    pub order_type: String,
    /// Limit price for limit orders; absent for market orders.
    #[serde(default, with = "money_opt")]
    pub limit_price: Option<Decimal>,
    /// The price a `stop` or `stop_limit` order triggers at; `None` for other
    /// order types, or when the API sends `null`, an empty string or nothing.
    #[serde(default, with = "money_opt")]
    pub stop_price: Option<Decimal>,
    /// Current order status (e.g., `"new"`, `"filled"`, `"canceled"`).
    pub status: String,
    /// ISO 8601 timestamp of when the order was submitted.
    #[serde(default)]
    pub submitted_at: Option<String>,
    /// ISO 8601 timestamp of when the order was fully filled.
    #[serde(default)]
    pub filled_at: Option<String>,
    /// Number of shares filled so far.
    #[serde(with = "money")]
    pub filled_qty: Decimal,
    /// Average price at which the order was filled; `None` if not yet filled.
    #[serde(default, with = "money_opt")]
    pub filled_avg_price: Option<Decimal>,
    /// Time-in-force: `"day"`, `"gtc"`, etc.
    pub time_in_force: String,
}

/// Direction of an order.
#[derive(Debug, Clone, PartialEq, Copy, Eq)]
pub enum OrderSide {
    /// Buy (long) order.
    Buy,
    /// Sell (short or close-long) order.
    Sell,
}

impl OrderSide {
    /// Returns the lowercase API string for this side: `"buy"` or `"sell"`.
    pub fn as_str(&self) -> &'static str {
        match self {
            OrderSide::Buy => "buy",
            OrderSide::Sell => "sell",
        }
    }
}

/// Execution type of an order.
#[derive(Debug, Clone, PartialEq, Copy, Eq)]
pub enum OrderType {
    /// Execute immediately at the best available price.
    Market,
    /// Execute only at the specified limit price or better.
    Limit,
}

impl OrderType {
    /// Returns the lowercase API string: `"market"` or `"limit"`.
    pub fn as_str(&self) -> &'static str {
        match self {
            OrderType::Market => "market",
            OrderType::Limit => "limit",
        }
    }
}

/// How long an order remains active before it is automatically cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeInForce {
    /// Active only for the current trading day.
    Day,
    /// Active until explicitly cancelled (Good Till Cancelled).
    Gtc,
}

impl TimeInForce {
    /// Returns the lowercase API string: `"day"` or `"gtc"`.
    pub fn as_str(&self) -> &'static str {
        match self {
            TimeInForce::Day => "day",
            TimeInForce::Gtc => "gtc",
        }
    }
}

/// Take-profit leg for a bracket order.
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct TakeProfitLeg {
    /// Limit price at which the take-profit leg executes.
    #[serde(serialize_with = "money::serialize")]
    pub limit_price: Decimal,
}

/// Stop-loss leg for a bracket order.
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct StopLossLeg {
    /// Stop trigger price for the stop-loss leg.
    #[serde(serialize_with = "money::serialize")]
    pub stop_price: Decimal,
    /// Optional limit price; when set the SL leg becomes a stop-limit order.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "money_opt::serialize"
    )]
    pub limit_price: Option<Decimal>,
}

/// Request body sent to `POST /orders`.
///
/// Either `qty` or `notional` must be set; not both.
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct OrderRequest {
    /// Ticker symbol to trade.
    pub symbol: String,
    /// Share quantity, possibly fractional; omitted when using notional.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "money_opt::serialize"
    )]
    pub qty: Option<Decimal>,
    /// Dollar notional; omitted when using share quantity.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "money_opt::serialize"
    )]
    pub notional: Option<Decimal>,
    /// Order direction — `"buy"` or `"sell"`.
    pub side: String,
    /// Order type — `"market"`, `"limit"`, `"stop"`, `"stop_limit"`, `"trailing_stop"`.
    #[serde(rename = "type")]
    pub order_type: String,
    /// Time-in-force — `"day"`, `"gtc"`, etc.
    pub time_in_force: String,
    /// Required for limit and stop-limit orders; omitted otherwise.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "money_opt::serialize"
    )]
    pub limit_price: Option<Decimal>,
    /// Required for stop and stop-limit orders; omitted otherwise.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "money_opt::serialize"
    )]
    pub stop_price: Option<Decimal>,
    /// Dollar trail amount for trailing-stop orders; mutually exclusive with `trail_percent`.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "money_opt::serialize"
    )]
    pub trail_price: Option<Decimal>,
    /// Percentage trail for trailing-stop orders; mutually exclusive with `trail_price`.
    #[serde(
        skip_serializing_if = "Option::is_none",
        serialize_with = "money_opt::serialize"
    )]
    pub trail_percent: Option<Decimal>,
    /// Allow execution during extended hours (pre/after-market); only valid for limit orders.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub extended_hours: Option<bool>,
    /// Order class — `"bracket"` for bracket orders; omitted for simple orders.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order_class: Option<String>,
    /// Take-profit leg; required when `order_class` is `"bracket"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub take_profit: Option<TakeProfitLeg>,
    /// Stop-loss leg; required when `order_class` is `"bracket"`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_loss: Option<StopLossLeg>,
    /// Your own unique ID for the order; Alpaca generates one when omitted.
    ///
    /// Set it to be able to find the order again with
    /// [`AlpacaClient::get_order_by_client_order_id`] when the submission fails
    /// without an answer.
    ///
    /// [`AlpacaClient::get_order_by_client_order_id`]: crate::client::AlpacaClient::get_order_by_client_order_id
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_order_id: Option<String>,
}

/// Current market clock from `GET /clock`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MarketClock {
    /// `true` if the primary US equity market is currently open.
    pub is_open: bool,
    /// ISO 8601 timestamp of the next market open.
    pub next_open: String,
    /// ISO 8601 timestamp of the next market close.
    pub next_close: String,
    /// Current server timestamp in ISO 8601 format.
    pub timestamp: String,
}

/// One trading day from `GET /calendar`.
///
/// Times are New York local time and carry no offset. The regular session
/// times are written `HH:MM`, the extended session times `HHMM`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CalendarDay {
    /// The trading day, `YYYY-MM-DD`.
    pub date: String,
    /// Regular session open, such as `09:30`.
    pub open: String,
    /// Regular session close: `16:00`, or earlier such as `13:00` on a half day.
    pub close: String,
    /// Start of extended hours, such as `0400`.
    pub session_open: String,
    /// End of extended hours, such as `2000`.
    pub session_close: String,
    /// Date trades made on this day settle, `YYYY-MM-DD`.
    pub settlement_date: String,
}

/// The current trading session state derived from [`MarketClock`] fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarketState {
    /// Primary session — 9:30 AM – 4:00 PM ET, to 1:00 PM on early-close days.
    Open,
    /// Pre-market session — 4:00 – 9:30 AM ET.
    PreMarket,
    /// After-hours session — 4:00 – 8:00 PM ET, 1:00 – 5:00 PM on early-close days.
    AfterHours,
    /// Market is closed (overnight / weekend / holiday).
    Closed,
}

impl MarketState {
    /// Display string shown in the header.
    pub fn as_str(&self) -> &'static str {
        match self {
            MarketState::Open => "OPEN",
            MarketState::PreMarket => "PRE-MARKET",
            MarketState::AfterHours => "AFTER-HOURS",
            MarketState::Closed => "CLOSED",
        }
    }
}

impl MarketClock {
    /// Derive the current [`MarketState`] from the clock's fields.
    ///
    /// Session boundaries are US Eastern wall-clock times, whatever offset the
    /// timestamps carry:
    /// 1. `is_open == true` → [`MarketState::Open`]
    /// 2. `next_open` is later today → [`MarketState::PreMarket`] from 4:00 AM.
    /// 3. `next_open` is a later day and today traded →
    ///    [`MarketState::AfterHours`] from the close to 8:00 PM (1:00 to 5:00 PM
    ///    on early-close days).
    /// 4. Otherwise → [`MarketState::Closed`]
    ///
    /// Holidays and early closes follow the scheduled NYSE calendar, so an
    /// unscheduled closure still reads as after-hours that evening.
    ///
    /// Falls back to [`MarketState::Closed`] when the timestamp strings cannot be parsed.
    pub fn market_state(&self) -> MarketState {
        if self.is_open {
            return MarketState::Open;
        }
        let parse = |s: &str| DateTime::parse_from_rfc3339(s).ok().map(eastern);
        let (Some(now), Some(open)) = (parse(&self.timestamp), parse(&self.next_open)) else {
            return MarketState::Closed;
        };
        let (today, time) = (now.date_naive(), now.time());
        if now >= open {
            // next_open is in the past — shouldn't happen normally
            MarketState::Closed
        } else if open.date_naive() == today {
            if time >= pre_market_start() {
                MarketState::PreMarket
            } else {
                MarketState::Closed
            }
        } else if after_hours(today).is_some_and(|(close, end)| (close..end).contains(&time)) {
            MarketState::AfterHours
        } else {
            MarketState::Closed
        }
    }

    /// Whether an extended-hours limit order can be placed while the primary
    /// market is shut: in pre-market, after-hours, or the overnight session.
    ///
    /// Overnight runs from 8:00 PM to 4:00 AM ET on nights that lead into a
    /// trading day (Sunday night through Friday morning). Not every symbol
    /// trades overnight; Alpaca rejects the ones that do not.
    ///
    /// [`MarketState`] has no overnight session and reads
    /// [`MarketState::Closed`] during it.
    pub fn accepts_extended_hours(&self) -> bool {
        match self.market_state() {
            MarketState::PreMarket | MarketState::AfterHours => true,
            MarketState::Open => false,
            MarketState::Closed => self.is_overnight(),
        }
    }

    fn is_overnight(&self) -> bool {
        let Ok(now) = DateTime::parse_from_rfc3339(&self.timestamp) else {
            return false;
        };
        let now = eastern(now);
        // The session belongs to the trading day it leads into.
        let trade_date = if now.time() >= overnight_start() {
            now.date_naive().succ_opt()
        } else if now.time() < pre_market_start() {
            Some(now.date_naive())
        } else {
            None
        };
        trade_date.is_some_and(|d| after_hours(d).is_some())
    }

    /// Human-readable time until the next session boundary relative to `now`:
    /// `"closes in 2h 14m"` while open, `"opens in 17h 5m"` otherwise.
    ///
    /// Returns `None` when the target timestamp cannot be parsed or is not in
    /// the future (e.g. a stale clock between polls).
    pub fn countdown(&self, now: DateTime<Utc>) -> Option<String> {
        let (verb, target) = if self.is_open {
            ("closes", &self.next_close)
        } else {
            ("opens", &self.next_open)
        };
        let target = DateTime::parse_from_rfc3339(target)
            .ok()?
            .with_timezone(&Utc);
        let secs = (target - now).num_seconds();
        if secs <= 0 {
            return None;
        }
        let (mins, hours, days) = (secs / 60 % 60, secs / 3600 % 24, secs / 86400);
        let span = if days > 0 {
            format!("{days}d {hours}h")
        } else if hours > 0 {
            format!("{hours}h {mins}m")
        } else if mins > 0 {
            format!("{mins}m")
        } else {
            "<1m".to_string()
        };
        Some(format!("{verb} in {span}"))
    }
}

/// Latest NBBO quote for a symbol from the market data stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Quote {
    /// Ticker symbol this quote is for.
    pub symbol: String,
    /// Ask price (best offer), absent before the first quote arrives.
    #[serde(default)]
    pub ap: Option<f64>,
    /// Bid price (best bid), absent before the first quote arrives.
    #[serde(default)]
    pub bp: Option<f64>,
    /// Ask size in round lots.
    #[serde(default)]
    pub as_: Option<u64>,
    /// Bid size in round lots.
    #[serde(default)]
    pub bs: Option<u64>,
}

/// Brief watchlist descriptor returned by `GET /watchlists`.
///
/// For the full asset list use [`Watchlist`] via [`AlpacaClient::get_watchlist`].
///
/// [`AlpacaClient::get_watchlist`]: crate::client::AlpacaClient::get_watchlist
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchlistSummary {
    /// Unique watchlist identifier.
    pub id: WatchlistId,
    /// Human-readable watchlist name.
    pub name: String,
}

/// Full watchlist including its constituent assets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Watchlist {
    /// Unique watchlist identifier.
    pub id: WatchlistId,
    /// Human-readable watchlist name.
    pub name: String,
    /// Ordered list of assets in this watchlist; empty when the API sends
    /// `null` or omits it.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub assets: Vec<Asset>,
}

/// An individual asset returned inside a [`Watchlist`] or from `GET /assets`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    /// Unique asset identifier.
    pub id: AssetId,
    /// Ticker symbol (e.g., `"AAPL"`).
    pub symbol: String,
    /// Full company or asset name.
    pub name: String,
    /// Exchange on which the asset trades (e.g., `"NASDAQ"`).
    pub exchange: String,
    /// Asset class (e.g., `"us_equity"`, `"crypto"`).
    #[serde(rename = "class")]
    pub asset_class: String,
    /// Whether the asset is currently tradable via the API.
    pub tradable: bool,
    /// Whether the asset can be sold short.
    pub shortable: bool,
    /// Whether fractional-share quantities are supported.
    pub fractionable: bool,
    /// Whether the asset is easy to borrow for shorting.
    #[serde(default)]
    pub easy_to_borrow: bool,
}

/// A single OHLCV bar returned inside a [`Snapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SnapshotBar {
    /// Opening price for this bar.
    #[serde(default)]
    pub o: f64,
    /// High price for this bar.
    #[serde(default)]
    pub h: f64,
    /// Low price for this bar.
    #[serde(default)]
    pub l: f64,
    /// Closing price for this bar.
    pub c: f64,
    /// Volume traded during this bar.
    pub v: f64,
}

/// A single 1-minute OHLCV bar from `GET /v2/stocks/{symbol}/bars`.
///
/// Only the close price is stored for use in the intraday sparkline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MinuteBar {
    /// Closing price for this 1-minute bar.
    pub c: f64,
}

/// Deserialize a JSON `null` as an empty list.
///
/// The data API answers `"bars": null`, not `[]`, when nothing matches the
/// request (for example today's UTC date before the first IEX print).
fn null_as_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// Response wrapper for `GET /v2/stocks/{symbol}/bars`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BarsResponse {
    /// Ordered list of 1-minute bars for the requested symbol and date range.
    ///
    /// Empty when the API returns `null` or omits the field.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub bars: Vec<MinuteBar>,
    /// Opaque token to fetch the next page; `None` when all bars have been returned.
    #[serde(default)]
    pub next_page_token: Option<String>,
}

/// One news article from `GET /v1beta1/news`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewsArticle {
    /// Article headline.
    pub headline: String,
    /// Publisher name (e.g. `"Benzinga"`); empty when the API omits it.
    #[serde(default)]
    pub source: String,
    /// Publication time as an RFC 3339 timestamp.
    pub created_at: String,
    /// Link to the full article, when the API provides one.
    #[serde(default)]
    pub url: Option<String>,
}

/// Response wrapper for `GET /v1beta1/news`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewsResponse {
    /// Articles, newest first; empty when the API sends `null` or omits it.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub news: Vec<NewsArticle>,
}

/// A corporate action to adjust historical bars for, so that a series does not
/// jump where one happened. See
/// [`AlpacaClient::get_historical_bars_adjusted`].
///
/// [`AlpacaClient::get_historical_bars_adjusted`]: crate::client::AlpacaClient::get_historical_bars_adjusted
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Adjustment {
    /// No adjustment: prices as they traded. Alpaca's default.
    Raw,
    /// Forward and reverse stock splits, in price and volume.
    Split,
    /// Cash dividends.
    Dividend,
    /// Spin-offs.
    SpinOff,
    /// Splits, dividends and spin-offs.
    All,
}

impl Adjustment {
    /// The value Alpaca expects in the `adjustment` query parameter.
    pub fn as_str(&self) -> &'static str {
        match self {
            Adjustment::Raw => "raw",
            Adjustment::Split => "split",
            Adjustment::Dividend => "dividend",
            Adjustment::SpinOff => "spin-off",
            Adjustment::All => "all",
        }
    }
}

/// One full OHLCV bar returned by the historical bars endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoricalBar {
    /// RFC-3339 timestamp for the start of the bar.
    #[serde(rename = "t")]
    pub timestamp: String,
    /// Opening price.
    #[serde(rename = "o")]
    pub open: f64,
    /// High price.
    #[serde(rename = "h")]
    pub high: f64,
    /// Low price.
    #[serde(rename = "l")]
    pub low: f64,
    /// Closing price.
    #[serde(rename = "c")]
    pub close: f64,
    /// Volume (number of shares traded).
    #[serde(rename = "v")]
    pub volume: f64,
    /// Volume-weighted average price for the bar.
    #[serde(rename = "vw")]
    pub vwap: f64,
    /// Number of trades in the bar.
    #[serde(rename = "n")]
    pub trade_count: u64,
}

/// Paginated response wrapper for `GET /v2/stocks/{symbol}/bars`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HistoricalBarsResponse {
    /// Bars for this page, in chronological order.
    ///
    /// Empty when the API returns `null` or omits the field.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub bars: Vec<HistoricalBar>,
    /// Opaque token to fetch the next page; `None` when all bars have been returned.
    #[serde(default)]
    pub next_page_token: Option<String>,
}

/// Latest trade returned inside a [`Snapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotTrade {
    /// Price of the most recent trade.
    pub p: f64,
}

/// Latest quote returned inside a [`Snapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SnapshotQuote {
    /// Best ask price, if available.
    #[serde(default)]
    pub ap: Option<f64>,
    /// Best bid price, if available.
    #[serde(default)]
    pub bp: Option<f64>,
}

/// Latest market snapshot for a symbol from `GET /v2/stocks/snapshots`.
///
/// Contains the latest trade/quote (for current price), today's daily bar
/// (for volume), and the previous day's bar (for computing Change%).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Snapshot {
    /// Most recent trade.  Present in all snapshot responses; used as the
    /// price source when no real-time WebSocket quote is available.
    #[serde(rename = "latestTrade", default)]
    pub latest_trade: Option<SnapshotTrade>,
    /// Most recent quote (ask/bid).  Preferred over `latest_trade` when
    /// both are present because it reflects the current spread.
    #[serde(rename = "latestQuote", default)]
    pub latest_quote: Option<SnapshotQuote>,
    /// Today's daily bar (aggregated from market open to the latest bar).
    #[serde(rename = "dailyBar", default)]
    pub daily_bar: Option<SnapshotBar>,
    /// Previous trading day's closing bar.
    #[serde(rename = "prevDailyBar", default)]
    pub prev_daily_bar: Option<SnapshotBar>,
}

/// Response from `GET /v2/account/portfolio/history`.
///
/// The `equity` array contains one value per time bucket; entries are `null`
/// when the market was closed during that interval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortfolioHistory {
    /// Dollar equity values per time bucket; `None` means market was closed.
    /// Empty when the API sends `null` or omits it.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub equity: Vec<Option<f64>>,
    /// Unix timestamps (seconds), one per `equity` value. Empty when the API
    /// omits them.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub timestamp: Vec<i64>,
}

/// An in-memory price alert for a single watchlist symbol.
///
/// Both bounds are optional; a symbol can have an upper bound, a lower bound,
/// or both simultaneously.  Alerts and their triggered state are persisted
/// to disk so a restart doesn't re-fire a bell for a breach that was already
/// acknowledged.
///
/// The alert fires when a real-time quote crosses the threshold: the status bar
/// flashes a message and the terminal bell (`\x07`) is written to stdout.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PriceAlert {
    /// Trigger when the ask or mid price rises **above** this threshold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub above: Option<f64>,
    /// Trigger when the ask or mid price falls **below** this threshold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub below: Option<f64>,
    /// Tracks whether the "above" alert has already fired, so it doesn't
    /// re-trigger on every subsequent tick above the threshold (including
    /// across restarts). Resets when the price retreats below the threshold.
    #[serde(default)]
    pub above_triggered: bool,
    /// Tracks whether the "below" alert has already fired. Resets when the
    /// price retreats above the threshold.
    #[serde(default)]
    pub below_triggered: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    // ── Enum as_str ──────────────────────────────────────────────────────────

    #[test]
    fn order_side_buy_str() {
        assert_eq!(OrderSide::Buy.as_str(), "buy");
    }

    #[test]
    fn order_side_sell_str() {
        assert_eq!(OrderSide::Sell.as_str(), "sell");
    }

    #[test]
    fn order_type_market_str() {
        assert_eq!(OrderType::Market.as_str(), "market");
    }

    #[test]
    fn order_type_limit_str() {
        assert_eq!(OrderType::Limit.as_str(), "limit");
    }

    #[test]
    fn time_in_force_day_str() {
        assert_eq!(TimeInForce::Day.as_str(), "day");
    }

    #[test]
    fn time_in_force_gtc_str() {
        assert_eq!(TimeInForce::Gtc.as_str(), "gtc");
    }

    // ── Serde deserialization ─────────────────────────────────────────────────

    #[test]
    fn account_info_deserializes() {
        let json = r#"{
            "status": "ACTIVE",
            "equity": "100000",
            "buying_power": "200000",
            "cash": "100000",
            "long_market_value": "0",
            "daytrade_count": 0,
            "pattern_day_trader": false,
            "currency": "USD"
        }"#;
        let acc: AccountInfo = serde_json::from_str(json).unwrap();
        assert_eq!(acc.status, "ACTIVE");
        assert_eq!(acc.equity, dec!(100000));
        assert_eq!(acc.buying_power, dec!(200000));
        assert_eq!(acc.cash, dec!(100000));
        assert_eq!(acc.daytrade_count, Some(0));
        assert_eq!(acc.pattern_day_trader, Some(false));
        assert_eq!(acc.currency, "USD");
        assert!(acc.portfolio_value.is_none());
        // Optional fields are None when absent
        assert_eq!(acc.last_equity, None);
        assert_eq!(acc.account_number, "");
    }

    #[test]
    fn account_info_deserializes_pl_and_account_number() {
        let json = r#"{
            "status": "ACTIVE",
            "equity": "125432.18",
            "last_equity": "124588.96",
            "buying_power": "48210.00",
            "cash": "48210.00",
            "long_market_value": "77222.18",
            "daytrade_count": 1,
            "pattern_day_trader": false,
            "currency": "USD",
            "account_number": "PA1234567"
        }"#;
        let acc: AccountInfo = serde_json::from_str(json).unwrap();
        assert_eq!(acc.last_equity, Some(dec!(124588.96)));
        assert_eq!(acc.account_number, "PA1234567");
        let day_pl = acc.equity - acc.last_equity.unwrap();
        assert_eq!(day_pl, dec!(843.22), "exact, with no float drift");
    }

    #[test]
    fn account_info_deserializes_without_daytrade_count() {
        let json = r#"{
            "status": "ACTIVE",
            "equity": "100000",
            "buying_power": "200000",
            "cash": "100000",
            "long_market_value": "0",
            "pattern_day_trader": false,
            "currency": "USD"
        }"#;
        let acc: AccountInfo = serde_json::from_str(json).unwrap();
        assert_eq!(acc.daytrade_count, None);
        assert_eq!(acc.pattern_day_trader, Some(false));
    }

    #[test]
    fn account_info_deserializes_without_pattern_day_trader() {
        let json = r#"{
            "status": "ACTIVE",
            "equity": "100000",
            "buying_power": "200000",
            "cash": "100000",
            "long_market_value": "0",
            "currency": "USD"
        }"#;
        let acc: AccountInfo = serde_json::from_str(json).unwrap();
        assert_eq!(acc.pattern_day_trader, None);
    }

    #[test]
    fn order_notional_qty_null() {
        let json = r#"{
            "id": "7697a46f-b283-5da3-8e7c-62c11c03dd9e",
            "symbol": "AAPL",
            "side": "buy",
            "qty": null,
            "notional": "500",
            "order_type": "market",
            "status": "accepted",
            "filled_qty": "0",
            "time_in_force": "day"
        }"#;
        let order: Order = serde_json::from_str(json).unwrap();
        assert!(order.qty.is_none());
        assert_eq!(order.notional, Some(dec!(500)));
        assert!(order.limit_price.is_none());
        assert!(order.filled_avg_price.is_none());
    }

    #[test]
    fn order_filled_avg_price_deserializes() {
        let json = r#"{
            "id": "e3d9bc35-d4ba-5ca4-bc0b-71c4b86de45f",
            "symbol": "TSLA",
            "side": "buy",
            "qty": "5",
            "order_type": "market",
            "status": "filled",
            "filled_qty": "5",
            "filled_avg_price": "312.45",
            "time_in_force": "day"
        }"#;
        let order: Order = serde_json::from_str(json).unwrap();
        assert_eq!(order.filled_avg_price, Some(dec!(312.45)));
        assert_eq!(order.filled_qty, dec!(5));
    }

    #[test]
    fn watchlist_empty_assets_default() {
        let json = r#"{"id": "6c25a62a-4cc7-560f-8a63-611993eaad9a", "name": "Test"}"#;
        let wl: Watchlist = serde_json::from_str(json).unwrap();
        assert!(wl.assets.is_empty());
    }

    // ── OrderRequest serde rename ─────────────────────────────────────────────

    #[test]
    fn order_request_serializes_type_field() {
        let req = OrderRequest {
            symbol: "AAPL".into(),
            qty: Some(dec!(10)),
            notional: None,
            side: "buy".into(),
            order_type: "limit".into(),
            time_in_force: "day".into(),
            limit_price: Some(dec!(185.00)),
            ..Default::default()
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(
            json.contains("\"type\""),
            "body should use 'type' key: {json}"
        );
        assert!(
            !json.contains("\"order_type\""),
            "body must not use 'order_type': {json}"
        );
    }

    #[test]
    fn order_request_omits_none_fields() {
        let req = OrderRequest {
            symbol: "TSLA".into(),
            qty: None,
            notional: Some(dec!(1000)),
            side: "buy".into(),
            order_type: "market".into(),
            time_in_force: "day".into(),
            limit_price: None,
            ..Default::default()
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(!json.contains("\"qty\""), "qty should be omitted: {json}");
        assert!(
            !json.contains("\"limit_price\""),
            "limit_price should be omitted: {json}"
        );
        assert!(
            json.contains("\"notional\""),
            "notional should be present: {json}"
        );
    }

    // ── MarketClock::market_state ─────────────────────────────────────────────

    fn make_clock(
        is_open: bool,
        timestamp: &str,
        next_open: &str,
        next_close: &str,
    ) -> MarketClock {
        MarketClock {
            is_open,
            timestamp: timestamp.into(),
            next_open: next_open.into(),
            next_close: next_close.into(),
        }
    }

    #[test]
    fn market_state_open() {
        // is_open=true always returns Open regardless of timestamps
        let clock = make_clock(
            true,
            "2026-05-12T15:00:00Z",
            "2026-05-13T13:30:00Z",
            "2026-05-12T20:00:00Z",
        );
        assert_eq!(clock.market_state(), MarketState::Open);
    }

    #[test]
    fn market_state_pre_market() {
        // 2 hours before next open → PRE-MARKET
        let next_open = "2026-05-13T13:30:00Z"; // 9:30 AM ET
        let now = "2026-05-13T11:30:00Z"; // 7:30 AM ET, 2h before open
        let clock = make_clock(false, now, next_open, "2026-05-13T20:00:00Z");
        assert_eq!(clock.market_state(), MarketState::PreMarket);
    }

    #[test]
    fn market_state_pre_market_boundary() {
        // Exactly 4 hours before next open → still PRE-MARKET
        let next_open = "2026-05-13T13:30:00Z";
        let now = "2026-05-13T09:30:00Z"; // exactly 4h before
        let clock = make_clock(false, now, next_open, "2026-05-13T20:00:00Z");
        assert_eq!(clock.market_state(), MarketState::PreMarket);
    }

    #[test]
    fn market_state_after_hours() {
        // 5 hours after close (4 PM → 9 PM), ~16.5h before next open
        let next_open = "2026-05-13T13:30:00Z"; // next morning 9:30 AM ET
        let now = "2026-05-12T21:00:00Z"; // 5 PM ET (17:00 UTC−4 = 21:00 UTC)
        let clock = make_clock(false, now, next_open, "2026-05-13T20:00:00Z");
        assert_eq!(clock.market_state(), MarketState::AfterHours);
    }

    #[test]
    fn market_state_closed_weekend() {
        // Friday close to Monday open: ~65.5 hours → CLOSED
        let next_open = "2026-05-18T13:30:00Z"; // Monday 9:30 AM ET
        let now = "2026-05-16T00:00:00Z"; // Saturday midnight UTC
        let clock = make_clock(false, now, next_open, "2026-05-18T20:00:00Z");
        assert_eq!(clock.market_state(), MarketState::Closed);
    }

    #[test]
    fn market_state_closed_overnight() {
        // ~22h before open (e.g. 11 PM ET before next 9:30 AM) → CLOSED
        let next_open = "2026-05-13T13:30:00Z";
        let now = "2026-05-12T15:30:00Z"; // ~22h before
        let clock = make_clock(false, now, next_open, "2026-05-13T20:00:00Z");
        assert_eq!(clock.market_state(), MarketState::Closed);
    }

    #[test]
    fn market_state_invalid_timestamp_falls_back_to_closed() {
        let clock = make_clock(false, "not-a-date", "also-bad", "2026-05-13T20:00:00Z");
        assert_eq!(clock.market_state(), MarketState::Closed);
    }

    /// The state of a shut market at Eastern wall-clock `now`, with the next
    /// open at 9:30 on `open_day`; `offset` is that of both days.
    fn state_at(now: &str, open_day: &str, offset: &str) -> MarketState {
        make_clock(
            false,
            &format!("{now}{offset}"),
            &format!("{open_day}T09:30:00{offset}"),
            "2030-01-01T16:00:00-05:00",
        )
        .market_state()
    }

    #[test]
    fn market_state_follows_eastern_boundaries_in_both_offsets() {
        use MarketState::{AfterHours, Closed, PreMarket};
        // A Tuesday in daylight saving time and one in standard time.
        for (day, next, offset) in [
            ("2026-07-14", "2026-07-15", "-04:00"),
            ("2026-12-29", "2026-12-30", "-05:00"),
        ] {
            for (time, open_day, expected) in [
                ("00:00:00", day, Closed),
                ("03:59:59", day, Closed),
                ("04:00:00", day, PreMarket),
                ("04:27:00", day, PreMarket),
                ("09:29:59", day, PreMarket),
                ("16:00:00", next, AfterHours),
                ("19:59:59", next, AfterHours),
                ("20:00:00", next, Closed),
                ("23:59:59", next, Closed),
            ] {
                let now = format!("{day}T{time}");
                assert_eq!(state_at(&now, open_day, offset), expected, "{now}");
            }
        }
    }

    #[test]
    fn market_state_early_close_shifts_after_hours() {
        use MarketState::{AfterHours, Closed};
        // Thursday 2026-12-24 closes at 1 PM; the next open is Monday.
        for (time, expected) in [
            ("12:59:59", Closed),
            ("13:00:00", AfterHours),
            ("16:59:59", AfterHours),
            ("17:00:00", Closed),
        ] {
            let now = format!("2026-12-24T{time}");
            assert_eq!(state_at(&now, "2026-12-28", "-05:00"), expected, "{now}");
        }
    }

    #[test]
    fn market_state_holiday_and_weekend_are_closed_all_day() {
        for (day, open_day) in [("2026-11-26", "2026-11-27"), ("2026-12-26", "2026-12-28")] {
            for time in ["05:00:00", "17:00:00"] {
                let now = format!("{day}T{time}");
                assert_eq!(
                    state_at(&now, open_day, "-05:00"),
                    MarketState::Closed,
                    "{now}"
                );
            }
        }
    }

    #[test]
    fn extended_hours_orders_are_accepted_overnight_before_a_trading_day() {
        let accepts = |now: &str| {
            let t = format!("{now}-05:00");
            make_clock(false, &t, "2027-01-04T09:30:00-05:00", &t).accepts_extended_hours()
        };
        for (now, expected) in [
            ("2026-12-29T20:00:00", true),  // Tuesday night
            ("2026-12-29T03:59:59", true),  // early Tuesday
            ("2026-12-24T20:00:00", false), // the night before Christmas Day
            ("2026-12-25T03:00:00", false), // Christmas morning
            ("2026-12-24T17:00:00", false), // after an early-close late session
            ("2026-11-26T20:00:00", true),  // Thanksgiving night
            ("2026-12-18T20:00:00", false), // Friday night
            ("2026-12-19T03:00:00", false), // Saturday morning
            ("2026-12-20T19:59:59", false), // Sunday before 8 PM
            ("2026-12-20T20:00:00", true),  // Sunday night
        ] {
            assert_eq!(accepts(now), expected, "{now}");
        }
    }

    #[test]
    fn market_state_reads_utc_timestamps_as_eastern() {
        // 09:00 UTC is 4 AM in winter and 5 AM in summer; 08:59 UTC in winter
        // is still overnight.
        let state = |now, open| make_clock(false, now, open, open).market_state();
        let winter = "2026-12-29T14:30:00Z";
        assert_eq!(
            state("2026-12-29T09:00:00Z", winter),
            MarketState::PreMarket
        );
        assert_eq!(state("2026-12-29T08:59:59Z", winter), MarketState::Closed);
        assert_eq!(
            state("2026-07-14T08:00:00Z", "2026-07-14T13:30:00Z"),
            MarketState::PreMarket
        );
    }

    fn utc(s: &str) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339(s)
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    #[test]
    fn countdown_open_reports_time_to_close() {
        let clock = make_clock(
            true,
            "2026-05-12T17:46:00Z",
            "2026-05-13T13:30:00Z",
            "2026-05-12T20:00:00Z",
        );
        assert_eq!(
            clock.countdown(utc("2026-05-12T17:46:00Z")).as_deref(),
            Some("closes in 2h 14m")
        );
    }

    #[test]
    fn countdown_closed_reports_time_to_open() {
        let clock = make_clock(
            false,
            "2026-05-12T21:00:00Z",
            "2026-05-13T13:30:00Z",
            "2026-05-13T20:00:00Z",
        );
        assert_eq!(
            clock.countdown(utc("2026-05-12T21:00:00Z")).as_deref(),
            Some("opens in 16h 30m")
        );
    }

    #[test]
    fn countdown_weekend_uses_days_and_hours() {
        let clock = make_clock(
            false,
            "2026-05-16T00:00:00Z",
            "2026-05-18T13:30:00Z",
            "2026-05-18T20:00:00Z",
        );
        assert_eq!(
            clock.countdown(utc("2026-05-16T00:00:00Z")).as_deref(),
            Some("opens in 2d 13h")
        );
    }

    #[test]
    fn countdown_under_an_hour_shows_minutes_only() {
        let clock = make_clock(
            true,
            "2026-05-12T19:15:00Z",
            "2026-05-13T13:30:00Z",
            "2026-05-12T20:00:00Z",
        );
        assert_eq!(
            clock.countdown(utc("2026-05-12T19:15:00Z")).as_deref(),
            Some("closes in 45m")
        );
    }

    #[test]
    fn countdown_under_a_minute() {
        let clock = make_clock(
            true,
            "2026-05-12T19:59:30Z",
            "2026-05-13T13:30:00Z",
            "2026-05-12T20:00:00Z",
        );
        assert_eq!(
            clock.countdown(utc("2026-05-12T19:59:30Z")).as_deref(),
            Some("closes in <1m")
        );
    }

    #[test]
    fn countdown_none_when_target_in_past() {
        let clock = make_clock(
            true,
            "2026-05-12T15:00:00Z",
            "2026-05-13T13:30:00Z",
            "2026-05-12T20:00:00Z",
        );
        assert!(clock.countdown(utc("2026-05-12T20:00:00Z")).is_none());
        assert!(clock.countdown(utc("2026-05-12T20:05:00Z")).is_none());
    }

    #[test]
    fn countdown_none_on_unparseable_timestamp() {
        let clock = make_clock(false, "bad", "not-a-date", "also-bad");
        assert!(clock.countdown(utc("2026-05-12T15:00:00Z")).is_none());
    }

    #[test]
    fn market_state_as_str_values() {
        assert_eq!(MarketState::Open.as_str(), "OPEN");
        assert_eq!(MarketState::PreMarket.as_str(), "PRE-MARKET");
        assert_eq!(MarketState::AfterHours.as_str(), "AFTER-HOURS");
        assert_eq!(MarketState::Closed.as_str(), "CLOSED");
    }

    // ── Snapshot serde ────────────────────────────────────────────────────────

    #[test]
    fn snapshot_deserializes_full() {
        let json = r#"{
            "latestTrade": { "p": 176.0 },
            "latestQuote": { "ap": 176.1, "bp": 175.9 },
            "dailyBar":     { "c": 175.5, "v": 1234567.0 },
            "prevDailyBar": { "c": 170.0, "v":  987654.0 }
        }"#;
        let snap: Snapshot = serde_json::from_str(json).unwrap();
        let lt = snap.latest_trade.expect("latestTrade expected");
        assert!((lt.p - 176.0).abs() < 0.01);
        let lq = snap.latest_quote.expect("latestQuote expected");
        assert_eq!(lq.ap, Some(176.1));
        assert_eq!(lq.bp, Some(175.9));
        let daily = snap.daily_bar.expect("dailyBar expected");
        assert!((daily.c - 175.5).abs() < 0.01);
        assert!((daily.v - 1_234_567.0).abs() < 1.0);
        let prev = snap.prev_daily_bar.expect("prevDailyBar expected");
        assert!((prev.c - 170.0).abs() < 0.01);
    }

    #[test]
    fn snapshot_deserializes_missing_bars() {
        let json = r#"{}"#;
        let snap: Snapshot = serde_json::from_str(json).unwrap();
        assert!(snap.latest_trade.is_none());
        assert!(snap.latest_quote.is_none());
        assert!(snap.daily_bar.is_none());
        assert!(snap.prev_daily_bar.is_none());
    }

    #[test]
    fn snapshot_deserializes_trade_only_no_quote() {
        // Regression: snapshot with latestTrade but no latestQuote
        let json = r#"{ "latestTrade": { "p": 150.25 } }"#;
        let snap: Snapshot = serde_json::from_str(json).unwrap();
        let lt = snap.latest_trade.expect("latestTrade expected");
        assert!((lt.p - 150.25).abs() < 0.001);
        assert!(snap.latest_quote.is_none());
    }

    #[test]
    fn snapshot_map_deserializes() {
        use std::collections::HashMap;
        let json = r#"{
            "AAPL": {
                "latestTrade":  { "p": 201.0 },
                "latestQuote":  { "ap": 201.1, "bp": 200.9 },
                "dailyBar":     { "c": 200.0, "v": 5000000.0 },
                "prevDailyBar": { "c": 195.0, "v": 4500000.0 }
            },
            "TSLA": {}
        }"#;
        let map: HashMap<String, Snapshot> = serde_json::from_str(json).unwrap();
        assert_eq!(map.len(), 2);
        assert!(map["AAPL"].latest_trade.is_some());
        assert!(map["AAPL"].daily_bar.is_some());
        assert!(map["TSLA"].latest_trade.is_none());
        assert!(map["TSLA"].daily_bar.is_none());
    }

    // ── bars: null ───────────────────────────────────────────────────────────

    #[test]
    fn bars_response_accepts_null_missing_empty_and_filled() {
        let null: BarsResponse = serde_json::from_str(r#"{"bars":null,"symbol":"AAPL"}"#).unwrap();
        assert!(null.bars.is_empty());
        let missing: BarsResponse = serde_json::from_str(r#"{"symbol":"AAPL"}"#).unwrap();
        assert!(missing.bars.is_empty());
        let empty: BarsResponse = serde_json::from_str(r#"{"bars":[]}"#).unwrap();
        assert!(empty.bars.is_empty());
        let filled: BarsResponse =
            serde_json::from_str(r#"{"bars":[{"c":1.5},{"c":2.5}]}"#).unwrap();
        assert_eq!(filled.bars.len(), 2);
        assert_eq!(filled.bars[1].c, 2.5);
    }

    #[test]
    fn watchlist_news_and_portfolio_history_accept_null_missing_and_empty() {
        for body in [
            r#"{"id":"83c90a1b-b3c9-51d1-b278-7ccf7b97387e","name":"n","assets":null}"#,
            r#"{"id":"83c90a1b-b3c9-51d1-b278-7ccf7b97387e","name":"n"}"#,
            r#"{"id":"83c90a1b-b3c9-51d1-b278-7ccf7b97387e","name":"n","assets":[]}"#,
        ] {
            let w: Watchlist = serde_json::from_str(body).unwrap();
            assert!(w.assets.is_empty(), "{body}");
        }
        for body in [r#"{"news":null}"#, r#"{}"#, r#"{"news":[]}"#] {
            let n: NewsResponse = serde_json::from_str(body).unwrap();
            assert!(n.news.is_empty(), "{body}");
        }
        for body in [r#"{"equity":null}"#, r#"{}"#, r#"{"equity":[]}"#] {
            let h: PortfolioHistory = serde_json::from_str(body).unwrap();
            assert!(h.equity.is_empty(), "{body}");
        }
    }

    #[test]
    fn portfolio_history_keeps_null_buckets_inside_a_populated_array() {
        let h: PortfolioHistory = serde_json::from_str(r#"{"equity":[1.5,null,2.5]}"#).unwrap();
        assert_eq!(h.equity, vec![Some(1.5), None, Some(2.5)]);
    }

    #[test]
    fn bars_response_reads_the_next_page_token() {
        let with: BarsResponse =
            serde_json::from_str(r#"{"bars":[{"c":1.0}],"next_page_token":"abc"}"#).unwrap();
        assert_eq!(with.next_page_token.as_deref(), Some("abc"));
        let null: BarsResponse =
            serde_json::from_str(r#"{"bars":[],"next_page_token":null}"#).unwrap();
        assert_eq!(null.next_page_token, None);
        let missing: BarsResponse = serde_json::from_str(r#"{"bars":[]}"#).unwrap();
        assert_eq!(missing.next_page_token, None);
    }

    #[test]
    fn bars_response_still_rejects_a_wrong_type() {
        assert!(serde_json::from_str::<BarsResponse>(r#"{"bars":"none"}"#).is_err());
        assert!(serde_json::from_str::<BarsResponse>(r#"{"bars":[{"c":"x"}]}"#).is_err());
    }

    #[test]
    fn historical_bars_response_accepts_null_missing_and_filled() {
        let null: HistoricalBarsResponse =
            serde_json::from_str(r#"{"bars":null,"next_page_token":null}"#).unwrap();
        assert!(null.bars.is_empty());
        assert_eq!(null.next_page_token, None);
        let missing: HistoricalBarsResponse = serde_json::from_str(r#"{}"#).unwrap();
        assert!(missing.bars.is_empty());
        let filled: HistoricalBarsResponse = serde_json::from_str(
            r#"{"bars":[{"t":"2024-01-02T09:30:00Z","o":1,"h":2,"l":0.5,"c":1.5,"v":10,"vw":1.2,"n":3}],"next_page_token":"abc"}"#,
        )
        .unwrap();
        assert_eq!(filled.bars.len(), 1);
        assert_eq!(filled.next_page_token.as_deref(), Some("abc"));
    }

    // ── money as Decimal ─────────────────────────────────────────────────────

    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct Amounts {
        #[serde(with = "money")]
        required: Decimal,
        #[serde(default, with = "money_opt")]
        optional: Option<Decimal>,
    }

    fn amounts(json: &str) -> Result<Amounts, serde_json::Error> {
        serde_json::from_str(json)
    }

    #[test]
    fn an_amount_keeps_the_scale_alpaca_sent() {
        let a = amounts(r#"{"required":"150.00","optional":"0.0366666667"}"#).unwrap();
        assert_eq!(a.required.to_string(), "150.00", "trailing zeros are data");
        assert_eq!(a.optional.unwrap().to_string(), "0.0366666667");
    }

    #[test]
    fn an_amount_serialises_back_to_the_same_string() {
        let a = amounts(r#"{"required":"-23140.2","optional":"262113.632"}"#).unwrap();
        let out = serde_json::to_string(&a).unwrap();
        assert_eq!(out, r#"{"required":"-23140.2","optional":"262113.632"}"#);
    }

    #[test]
    fn amounts_are_exact_where_floats_are_not() {
        let a = amounts(r#"{"required":"0.1","optional":"0.2"}"#).unwrap();
        assert_eq!(a.required + a.optional.unwrap(), dec!(0.3));
    }

    #[test]
    fn an_amount_may_arrive_as_a_json_number() {
        let a = amounts(r#"{"required":150,"optional":12.5}"#).unwrap();
        assert_eq!(a.required, dec!(150));
        assert_eq!(a.optional, Some(dec!(12.5)));
    }

    #[test]
    fn surrounding_whitespace_and_scientific_notation_are_accepted() {
        let a = amounts(r#"{"required":" 42.5 ","optional":"1e-2"}"#).unwrap();
        assert_eq!(a.required, dec!(42.5));
        assert_eq!(a.optional, Some(dec!(0.01)));
    }

    #[test]
    fn an_optional_amount_is_none_for_null_missing_or_empty() {
        for json in [
            r#"{"required":"1","optional":null}"#,
            r#"{"required":"1"}"#,
            r#"{"required":"1","optional":""}"#,
            r#"{"required":"1","optional":"  "}"#,
        ] {
            assert_eq!(amounts(json).unwrap().optional, None, "{json}");
        }
    }

    #[test]
    fn an_optional_none_serialises_as_null() {
        let a = Amounts {
            required: dec!(1),
            optional: None,
        };
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            r#"{"required":"1","optional":null}"#
        );
    }

    #[test]
    fn a_required_amount_that_is_empty_null_or_not_a_number_is_a_decode_error() {
        for json in [
            r#"{"required":""}"#,
            r#"{"required":null}"#,
            r#"{"required":"N/A"}"#,
            r#"{"required":"12abc"}"#,
            r#"{"required":true}"#,
            r#"{}"#,
        ] {
            assert!(amounts(json).is_err(), "{json} must not decode");
        }
    }

    #[test]
    fn a_bad_optional_amount_is_an_error_not_a_silent_none() {
        let err = amounts(r#"{"required":"1","optional":"abc"}"#).unwrap_err();
        assert!(
            err.to_string().contains("'abc' is not a valid amount"),
            "{err}"
        );
    }

    #[test]
    fn a_float_that_is_not_finite_is_rejected() {
        // serde_json cannot represent NaN, but an out-of-range float fails too.
        assert!(amounts(r#"{"required":1e400}"#).is_err());
    }

    #[test]
    fn account_info_fails_to_decode_when_an_amount_is_garbage() {
        let json = r#"{"status":"ACTIVE","equity":"N/A","buying_power":"1","cash":"1",
            "long_market_value":"0","currency":"USD"}"#;
        assert!(serde_json::from_str::<AccountInfo>(json).is_err());
    }

    #[test]
    fn account_info_keeps_a_negative_cash_balance_exactly() {
        let json = r#"{"status":"ACTIVE","equity":"103820.56","buying_power":"262113.632",
            "cash":"-23140.2","long_market_value":"126960.76","currency":"USD"}"#;
        let a: AccountInfo = serde_json::from_str(json).unwrap();
        assert_eq!(a.cash, dec!(-23140.2));
        assert_eq!(a.buying_power.to_string(), "262113.632");
    }

    #[test]
    fn an_order_request_sends_every_amount_as_a_json_string() {
        let req = OrderRequest {
            symbol: "AAPL".into(),
            qty: Some(dec!(0.5)),
            side: "buy".into(),
            order_type: "limit".into(),
            time_in_force: "day".into(),
            limit_price: Some(dec!(150.10)),
            order_class: Some("bracket".into()),
            take_profit: Some(TakeProfitLeg {
                limit_price: dec!(160.00),
            }),
            stop_loss: Some(StopLossLeg {
                stop_price: dec!(140),
                limit_price: Some(dec!(139.50)),
            }),
            ..Default::default()
        };
        let v = serde_json::to_value(&req).unwrap();
        assert_eq!(v["qty"], "0.5");
        assert_eq!(v["limit_price"], "150.10");
        assert_eq!(v["take_profit"]["limit_price"], "160.00");
        assert_eq!(v["stop_loss"]["stop_price"], "140");
        assert_eq!(v["stop_loss"]["limit_price"], "139.50");
        assert!(v.get("notional").is_none(), "unset amounts are omitted");
        assert!(v.get("stop_price").is_none());
    }

    #[test]
    fn round_cents_rounds_half_away_from_zero() {
        assert_eq!(round_cents(dec!(1.005)), dec!(1.01));
        assert_eq!(round_cents(dec!(-1.005)), dec!(-1.01));
        assert_eq!(round_cents(dec!(2.674)), dec!(2.67));
    }

    #[test]
    fn format_cents_rounds_where_decimals_own_precision_format_truncates() {
        // The reason format_cents exists.
        assert_eq!(format!("{:.2}", dec!(0.999)), "0.99");
        assert_eq!(format_cents(dec!(0.999)), "1.00");
        assert_eq!(format_cents(dec!(12.3456)), "12.35");
        assert_eq!(format_cents(dec!(5)), "5.00");
        assert_eq!(format_cents(dec!(-23140.2)), "-23140.20");
    }

    #[test]
    fn format_cents_never_prints_a_negative_zero() {
        assert_eq!(format_cents(dec!(-0.004)), "0.00");
        assert_eq!(format_cents(dec!(0)), "0.00");
    }

    // ── typed IDs ────────────────────────────────────────────────────────────

    const UUID: &str = "904837e3-3b76-47ec-b432-046db621571b";

    #[test]
    fn an_id_parses_displays_and_serialises_as_the_plain_uuid() {
        let id: OrderId = UUID.parse().unwrap();
        assert_eq!(id.to_string(), UUID);
        assert_eq!(serde_json::to_string(&id).unwrap(), format!("\"{UUID}\""));
        assert_eq!(
            serde_json::from_str::<OrderId>(&format!("\"{UUID}\"")).unwrap(),
            id
        );
    }

    #[test]
    fn an_id_always_prints_lowercase_and_hyphenated() {
        let id: WatchlistId = "904837E3-3B76-47EC-B432-046DB621571B".parse().unwrap();
        assert_eq!(id.to_string(), UUID);
    }

    #[test]
    fn surrounding_whitespace_is_ignored_when_parsing_an_id() {
        let id: AssetId = format!("  {UUID}\n").parse().unwrap();
        assert_eq!(id.to_string(), UUID);
    }

    #[test]
    fn a_string_that_is_not_a_uuid_is_not_an_id() {
        for bad in [
            "",
            "ord-1",
            "904837e3",
            "904837e3-3b76-47ec-b432-046db621571",
            "not a uuid",
        ] {
            assert!(bad.parse::<OrderId>().is_err(), "{bad:?}");
            assert!(serde_json::from_str::<OrderId>(&format!("\"{bad}\"")).is_err());
        }
        assert!(serde_json::from_str::<OrderId>("123").is_err());
        assert!(serde_json::from_str::<OrderId>("null").is_err());
    }

    #[test]
    fn from_name_is_stable_and_distinguishes_names() {
        assert_eq!(OrderId::from_name("a"), OrderId::from_name("a"));
        assert_ne!(OrderId::from_name("a"), OrderId::from_name("b"));
        assert_eq!(OrderId::from_name("a").to_string(), fixture_uuid("a"));
        assert_eq!(WatchlistId::from_name("a").to_string(), fixture_uuid("a"));
    }

    #[test]
    fn an_id_converts_to_and_from_a_uuid() {
        let u = uuid::Uuid::parse_str(UUID).unwrap();
        let id = OrderId::from(u);
        assert_eq!(id, OrderId::new(u));
        assert_eq!(id.as_uuid(), u);
    }

    #[test]
    fn ids_are_copy_hashable_and_ordered_for_use_as_map_keys() {
        let a = OrderId::from_name("a");
        let b = a;
        let mut set = std::collections::HashSet::new();
        set.insert(a);
        assert!(set.contains(&b));
        let mut v = [OrderId::from_name("y"), OrderId::from_name("x")];
        v.sort();
        assert!(v[0] <= v[1]);
    }

    #[test]
    fn an_order_with_a_garbage_id_fails_to_decode() {
        let json = r#"{"id":"ord-1","symbol":"AAPL","side":"buy","order_type":"market",
            "status":"new","filled_qty":"0","time_in_force":"day"}"#;
        let err = serde_json::from_str::<Order>(json).unwrap_err();
        assert!(err.to_string().contains("invalid"), "{err}");
    }

    #[test]
    fn ids_in_each_type_decode_into_their_own_type() {
        let w: Watchlist =
            serde_json::from_str(&format!(r#"{{"id":"{UUID}","name":"n"}}"#)).unwrap();
        assert_eq!(w.id.to_string(), UUID);
        let s: WatchlistSummary =
            serde_json::from_str(&format!(r#"{{"id":"{UUID}","name":"n"}}"#)).unwrap();
        assert_eq!(s.id, w.id);
    }

    // ── Order::stop_price ────────────────────────────────────────────────────

    fn order_json(stop: &str) -> String {
        format!(
            r#"{{"id":"{}","symbol":"AAPL","side":"sell","order_type":"stop",
                "status":"new","filled_qty":"0","time_in_force":"gtc"{stop}}}"#,
            fixture_uuid("o")
        )
    }

    #[test]
    fn a_stop_price_is_read_exactly_as_sent() {
        let o: Order = serde_json::from_str(&order_json(r#","stop_price":"96.00""#)).unwrap();
        assert_eq!(o.stop_price, Some(dec!(96.00)));
        assert_eq!(o.stop_price.unwrap().to_string(), "96.00");
    }

    #[test]
    fn a_stop_price_that_is_null_empty_or_absent_is_none() {
        for stop in [
            r#","stop_price":null"#,
            r#","stop_price":"""#,
            r#","stop_price":"  ""#,
            "",
        ] {
            let o: Order = serde_json::from_str(&order_json(stop)).unwrap();
            assert_eq!(o.stop_price, None, "{stop:?}");
        }
    }

    #[test]
    fn a_stop_price_that_is_not_a_number_is_a_decode_error_not_a_silent_none() {
        let err = serde_json::from_str::<Order>(&order_json(r#","stop_price":"abc""#)).unwrap_err();
        assert!(
            err.to_string().contains("'abc' is not a valid amount"),
            "{err}"
        );
    }

    #[test]
    fn a_stop_price_may_arrive_as_a_json_number() {
        let o: Order = serde_json::from_str(&order_json(r#","stop_price":96.5"#)).unwrap();
        assert_eq!(o.stop_price, Some(dec!(96.5)));
    }

    #[test]
    fn a_stop_limit_order_has_both_prices() {
        let json = order_json(r#","stop_price":"96.00","limit_price":"95.50""#);
        let o: Order = serde_json::from_str(&json).unwrap();
        assert_eq!(o.stop_price, Some(dec!(96.00)));
        assert_eq!(o.limit_price, Some(dec!(95.50)));
    }

    #[test]
    fn the_stop_price_survives_an_encode_and_decode() {
        let o: Order = serde_json::from_str(&order_json(r#","stop_price":"96.00""#)).unwrap();
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["stop_price"], "96.00");
        assert_eq!(serde_json::from_value::<Order>(v).unwrap(), o);
    }
}
