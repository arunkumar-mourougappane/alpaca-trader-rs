# Library Usage

Full API reference and usage examples for the `alpaca-trader-rs` crate.

Add to your `Cargo.toml`:

```toml
[dependencies]
alpaca-trader-rs = "1.6"
tokio = { version = "1", features = ["full"] }
```

---

## Public API

| Module | Exposed items |
|---|---|
| `config` | `AlpacaConfig`, `AlpacaEnv` |
| `client` | `Timeouts`, `AlpacaClient` — `get_account()`, `get_positions()`, `get_orders()`, `get_orders_for_symbols()`, `get_orders_for_symbols_after()`, `get_order_by_client_order_id()`, `get_historical_bars()`, `get_historical_bars_adjusted()`, `submit_order()`, `cancel_order()`, `get_clock()`, `get_calendar()`, `list_assets()`, `list_watchlists()`, `get_watchlist()`, `add_to_watchlist()`, `remove_from_watchlist()` |
| `types` | `AccountInfo`, `Position`, `Order`, `OrderRequest`, `OrderSide`, `OrderType`, `TimeInForce`, `Adjustment`, `Quote`, `MarketClock`, `CalendarDay`, `Watchlist`, `WatchlistSummary`, `Asset`, `Decimal`, `OrderId`, `WatchlistId`, `AssetId` |
| `error` | `Error`, `Result` |
| `retry` | `RetryPolicy` |
| `events` | `Event` — unified event enum consumed by the TUI app |
| `stream` | `MarketStream`, `AccountStream` — WebSocket live data |

---

## Examples

### Fetch account info

```rust
use alpaca_trader_rs::{client::AlpacaClient, config::AlpacaConfig};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let client = AlpacaClient::new(AlpacaConfig::from_env()?);

    let account = client.get_account().await?;
    println!("Equity:        ${}", account.equity);
    println!("Buying power:  ${}", account.buying_power);
    println!("Day trades:    {:?} / 3", account.daytrade_count);
    println!("PDT:           {:?}", account.pattern_day_trader);

    // Amounts are exact decimals, so arithmetic has no float drift.
    if let Some(last) = account.last_equity {
        println!("Day P&L:       ${}", account.equity - last);
    }
    Ok(())
}
```

### Place an order

```rust
use alpaca_trader_rs::types::{OrderRequest, OrderSide, OrderType, TimeInForce};
use rust_decimal_macros::dec;

let order = client.submit_order(&OrderRequest {
    symbol: "AAPL".into(),
    qty: Some(dec!(10)),
    side: OrderSide::Buy.as_str().into(),
    order_type: OrderType::Limit.as_str().into(),
    time_in_force: TimeInForce::Day.as_str().into(),
    limit_price: Some(dec!(185.00)),
    ..Default::default()
}).await?;
println!("Order submitted: {}", order.id);
```

Amounts are sent as JSON strings, as Alpaca expects (`"limit_price": "185.00"`).

### Find an order after a failed submission

Give the order your own ID. If the submission fails without an answer, look it up
before sending it again, or it could be placed twice:

```rust
use alpaca_trader_rs::error::Error;

let request = OrderRequest {
    client_order_id: Some("rebalance-2026-12-05-aapl".into()),
    ..request
};
match client.submit_order(&request).await {
    Err(Error::Timeout(_) | Error::Network(_)) => {
        let found = client
            .get_order_by_client_order_id("rebalance-2026-12-05-aapl")
            .await;
        println!("lookup: {found:?}");
    }
    other => println!("{other:?}"),
}
```

A 404 from the lookup soon after the failure does not prove the order will never appear: the
request may still be in progress.

### Cancel an order

```rust
client.cancel_order(order.id).await?;
```

### Fetch positions

```rust
let positions = client.get_positions().await?;
for p in &positions {
    println!("{}: {} shares @ ${} — P&L: ${}", p.symbol, p.qty, p.avg_entry_price, p.unrealized_pl);
}
let total: rust_decimal::Decimal = positions.iter().map(|p| p.market_value).sum();
```

### Fetch open orders

```rust
let orders = client.get_orders("open").await?;
for o in &orders {
    let price = o.limit_price.map_or("mkt".to_string(), |p| p.to_string());
    println!("{} {:?} {} @ {} — status: {}", o.side, o.qty, o.symbol, price, o.status);
}
```

`get_orders` reads every page. For `"closed"` or `"all"` that is the whole order history;
`get_closed_orders(page_size, max_pages)` reads a bounded part of it.

Once a bracket order's entry has filled, its stop-loss leg is `held`, which `"open"`
leaves out. Ask for `"all"` by symbol. The result also has the take-profit leg and
cancelled, filled and expired orders, so filter for a sell stop that is still resting.
A bracket's legs exist before its entry fills, so check that there is a position too:

```rust
let symbols = ["AAPL".to_string()];
let orders = client.get_orders_for_symbols("all", &symbols).await?;
let stops = orders.iter().filter(|o| {
    o.side == "sell" && o.stop_price.is_some() && matches!(o.status.as_str(), "held" | "new")
});
```

That reads the whole order history of the symbols. `get_orders_for_symbols_after` reads
only orders submitted after an RFC 3339 time:

```rust
let orders = client
    .get_orders_for_symbols_after("all", &symbols, "2026-03-01T00:00:00Z")
    .await?;
```

The bound is on `submitted_at`, not on when an order filled or last changed. A stop-loss
may belong to a bracket submitted long ago, so reach back further than the oldest order
that can still execute. Alpaca cancels a GTC order 90 days after it is created.

Do not take the bound from a bracket's entry. The stop-loss leg is submitted slightly
before the entry and keeps that time, so `after` set to the entry's `submitted_at` leaves
the stop-loss out. Use a time before the bracket was placed.

Alpaca also compares finer times than it reports, so passing back an order's
`submitted_at` can return that order again.

### Fetch historical bars

```rust
use alpaca_trader_rs::types::Adjustment;

// Unadjusted prices jump at a stock split; ask for the adjustments you need.
let bars = client
    .get_historical_bars_adjusted(
        "AAPL",
        "1Day",
        "2024-01-02",
        "2024-12-31",
        &[Adjustment::Split, Adjustment::Dividend],
    )
    .await?;
```

### Manage watchlists

```rust
let summaries = client.list_watchlists().await?;
let wl = client.get_watchlist(summaries[0].id).await?;

for asset in &wl.assets {
    println!("{} — {} ({})", asset.symbol, asset.name, asset.exchange);
}

client.add_to_watchlist(wl.id, "NVDA").await?;
client.remove_from_watchlist(wl.id, "TLRY").await?;
```

### Check market clock

```rust
let clock = client.get_clock().await?;
println!("Market is open: {} | Next open: {}", clock.is_open, clock.next_open);
```

### Read the market calendar

```rust
// One entry per trading day: weekends and holidays are absent.
let days = client.get_calendar("2024-11-27", "2024-12-02").await?;
for day in &days {
    println!("{} {}–{}", day.date, day.open, day.close); // 2024-11-29 closes at 13:00
}
```

Times are New York local time without an offset. `open` and `close` are written `HH:MM`,
`session_open` and `session_close` `HHMM`. Dates outside the calendar Alpaca publishes
give an empty list, and a blank date leaves that side of the range unbounded.

### List assets

```rust
// Not paginated: one call returns every match. Fetch once and cache it.
let assets = client.list_assets(Some("active"), Some("us_equity")).await?;
let apple = assets.iter().filter(|a| a.name.starts_with("Apple"));
```

`None` sends no filter. Without an asset class the list holds crypto as well as US
equities, although Alpaca documents `us_equity` as the default. An unrecognised filter
value gives an empty list rather than an error. Searching and ranking are the caller's.

---

## Money and IDs

**Money is `Decimal`.** Every amount Alpaca sends as a string (`equity`, `buying_power`, `cash`,
`avg_entry_price`, `unrealized_pl`, `limit_price`, `filled_avg_price`, quantities and the order
request's prices) is a [`rust_decimal::Decimal`](https://docs.rs/rust_decimal), re-exported as
`alpaca_trader_rs::types::Decimal`. It is read exactly, with no float in between, and keeps the
scale it arrived with, so `"107.00"` is written back as `"107.00"` and the CSV export still
matches Alpaca's text. Fields Alpaca may omit are `Option<Decimal>`. An amount that does not parse
is an `Error::Decode`, not a silent zero.

Market-data prices (`Quote`, bars, snapshots) are JSON numbers and stay `f64`.

Two things to know when formatting:

- `format!("{:.2}", d)` on a `Decimal` **truncates** (`0.999` prints `0.99`). Use
  `types::format_cents(d)`, which rounds half away from zero, or `types::round_cents(d)`.
- Build amounts with `dec!(150.10)` from `rust_decimal_macros`, or `"150.10".parse()`.

**IDs are typed.** Order, watchlist and asset IDs are `OrderId`, `WatchlistId` and `AssetId`, each a
newtype over `uuid::Uuid`, so one cannot be passed where another belongs:
`client.cancel_order(watchlist_id)` does not compile. They serialise as the plain hyphenated UUID
string, parse with `str::parse()` and print with `Display`. `OrderId::from_name("x")` makes a
stable ID for tests and fixtures. A string that is not a UUID is a decode error.

---

## Error Handling

Every client method returns `alpaca_trader_rs::error::Result<T>`, whose error is the
`Error` enum. Match on it to react to the kind of failure:

```rust
use alpaca_trader_rs::error::Error;

match client.get_account().await {
    Ok(account) => println!("equity {}", account.equity),
    Err(Error::Auth { status, message }) => eprintln!("check your keys (HTTP {status}): {message}"),
    Err(Error::RateLimited { retry_after }) => eprintln!("slow down, wait {retry_after:?}"),
    Err(Error::Api { status: 422, message }) => eprintln!("rejected: {message}"),
    Err(e) if e.is_transient() => eprintln!("try again later: {e}"),
    Err(e) => eprintln!("failed: {e}"),
}
```

| Variant | When |
|---|---|
| `Auth { status, message }` | HTTP 401: the key or secret was rejected |
| `RateLimited { retry_after }` | HTTP 429 after the retry budget is spent; `retry_after` is the `Retry-After` header in seconds, if sent |
| `Api { status, message }` | any other non-success status; `message` is Alpaca's own. A 403 is a refusal such as insufficient buying power |
| `Network(reqwest::Error)` | the request never completed (DNS, connection, TLS) |
| `Timeout(reqwest::Error)` | a time limit expired; the server may still have acted on the request |
| `Incomplete { fetched }` | `get_orders`, `get_orders_for_symbols` or `get_orders_for_symbols_after` could not reach the end of the list |
| `Decode { endpoint, source }` | a success response that was not the expected JSON |
| `Config(String)` | credentials that are not valid HTTP header values, or an invalid proxy URL |

The status is checked before the body is read on every endpoint. `Error::status()` returns
the HTTP status when there was a response and `Error::is_transient()` is true for rate
limiting, server errors, network failures and timeouts. The enum is `#[non_exhaustive]`, so keep a
wildcard arm. `Error` implements `std::error::Error`, so `?` converts it into
`anyhow::Error` or `Box<dyn Error>`.

### Retries

Requests answered with HTTP 429 or 5xx, and `GET` requests that time out, are retried, three
attempts in total by default. A 429 waits for `Retry-After`; a 5xx or a timeout waits an exponentially growing, jittered delay (250 ms,
500 ms, ... up to 10 s). When the attempts run out the last error is returned. A `POST`
(order submission, watchlist add) is retried on 429 only: after a 5xx or a timeout it may have
been processed, and repeating it could place an order twice. 401, 403, 404 and 422 are never
retried.

```rust
use alpaca_trader_rs::{client::AlpacaClient, retry::RetryPolicy};
use std::time::Duration;

let client = AlpacaClient::new(config).with_retry_policy(RetryPolicy {
    max_attempts: 5,
    base_delay: Duration::from_millis(500),
    max_delay: Duration::from_secs(30),
});
let once = AlpacaClient::new(config2).with_retry_policy(RetryPolicy::none());
```

### Timeouts

Each attempt has 10 seconds to connect and 30 seconds in all. Change either with
`with_timeouts`:

```rust
use alpaca_trader_rs::client::{AlpacaClient, Timeouts};
use std::time::Duration;

let client = AlpacaClient::new(config).with_timeouts(Timeouts {
    request: Duration::from_secs(10),
    ..Timeouts::default()
})?;
```

---

## Configuration

`AlpacaConfig::from_credentials` and `AlpacaConfig::from_env` read credentials as described in
[credentials-setup.md](credentials-setup.md). To construct a config manually:

```rust
use alpaca_trader_rs::config::{AlpacaConfig, AlpacaEnv, DataFeed};

let config = AlpacaConfig {
    base_url: "https://paper-api.alpaca.markets/v2".into(),
    key: "your-key".into(),
    secret: "your-secret".into(),
    env: AlpacaEnv::Paper,
    dry_run: false,
    data_feed: DataFeed::Iex,
};
let client = AlpacaClient::new(config);
```

### Market-data feed

`DataFeed` picks the market-data WebSocket endpoint and the `feed` parameter of the stock
data REST calls (snapshots and bars):

| Feed | Stream | REST `feed=` |
|---|---|---|
| `Iex` (default) | `wss://stream.data.alpaca.markets/v2/iex` | `iex` |
| `Sip` (paid subscription) | `wss://stream.data.alpaca.markets/v2/sip` | `sip` |
| `Crypto` | `wss://stream.data.alpaca.markets/v1beta3/crypto/us` | none (the stock endpoints take no feed) |

Set it with `config.with_data_feed(DataFeed::Sip)`. In the app it is `data_feed` under
`[stream]` in `config.toml`, or the Stream section of the Preferences editor (`P`), and
applies on the next start or account switch.

### Cargo features

The terminal app's crates are behind the default `tui` feature. For the client, streams and
types only:

```toml
[dependencies]
alpaca-trader-rs = { version = "1.6", default-features = false }
```

This leaves out `ratatui`, `crossterm`, `clap` and the clipboard and keychain crates, along
with the key and mouse variants of `Event`, `ChartMarker::to_ratatui` and the `clipboard`
and `completions` modules.
