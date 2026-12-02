# Library Usage

Full API reference and usage examples for the `alpaca-trader-rs` crate.

Add to your `Cargo.toml`:

```toml
[dependencies]
alpaca-trader-rs = "0.6"
tokio = { version = "1", features = ["full"] }
```

---

## Public API

| Module | Exposed items |
|---|---|
| `config` | `AlpacaConfig`, `AlpacaEnv` |
| `client` | `AlpacaClient` — `get_account()`, `get_positions()`, `get_orders()`, `submit_order()`, `cancel_order()`, `get_clock()`, `list_watchlists()`, `get_watchlist()`, `add_to_watchlist()`, `remove_from_watchlist()` |
| `types` | `AccountInfo`, `Position`, `Order`, `OrderRequest`, `OrderSide`, `OrderType`, `TimeInForce`, `Quote`, `MarketClock`, `Watchlist`, `WatchlistSummary`, `Asset` |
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
    println!("Day trades:    {} / 3", account.daytrade_count);
    println!("PDT:           {}", account.pattern_day_trader);
    Ok(())
}
```

### Place an order

```rust
use alpaca_trader_rs::types::{OrderRequest, OrderSide, OrderType, TimeInForce};

let order = client.submit_order(&OrderRequest {
    symbol: "AAPL".into(),
    qty: Some("10".into()),
    notional: None,
    side: OrderSide::Buy.as_str().into(),
    order_type: OrderType::Limit.as_str().into(),
    time_in_force: TimeInForce::Day.as_str().into(),
    limit_price: Some("185.00".into()),
}).await?;
println!("Order submitted: {}", order.id);
```

### Cancel an order

```rust
client.cancel_order(&order.id).await?;
```

### Fetch positions

```rust
let positions = client.get_positions().await?;
for p in &positions {
    println!("{}: {} shares @ ${} — P&L: ${}", p.symbol, p.qty, p.avg_entry_price, p.unrealized_pl);
}
```

### Fetch open orders

```rust
let orders = client.get_orders("open").await?;
for o in &orders {
    println!("{} {} {} @ {} — status: {}", o.side, o.qty, o.symbol, o.limit_price.as_deref().unwrap_or("mkt"), o.status);
}
```

### Manage watchlists

```rust
let summaries = client.list_watchlists().await?;
let wl = client.get_watchlist(&summaries[0].id).await?;

for asset in &wl.assets {
    println!("{} — {} ({})", asset.symbol, asset.name, asset.exchange);
}

client.add_to_watchlist(&wl.id, "NVDA").await?;
client.remove_from_watchlist(&wl.id, "TLRY").await?;
```

### Check market clock

```rust
let clock = client.get_clock().await?;
println!("Market is open: {} | Next open: {}", clock.is_open, clock.next_open);
```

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
| `Auth { status, message }` | HTTP 401 or 403 |
| `RateLimited { retry_after }` | HTTP 429 after the retry budget is spent; `retry_after` is the `Retry-After` header in seconds, if sent |
| `Api { status, message }` | any other non-success status; `message` is Alpaca's own |
| `Network(reqwest::Error)` | the request never completed (DNS, connection, TLS, timeout) |
| `Decode { endpoint, source }` | a success response that was not the expected JSON |
| `Config(String)` | credentials that are not valid HTTP header values, or an invalid proxy URL |

The status is checked before the body is read on every endpoint. `Error::status()` returns
the HTTP status when there was a response and `Error::is_transient()` is true for rate
limiting, server errors and network failures. The enum is `#[non_exhaustive]`, so keep a
wildcard arm. `Error` implements `std::error::Error`, so `?` converts it into
`anyhow::Error` or `Box<dyn Error>`.

### Retries

Requests answered with HTTP 429 or 5xx are retried, three attempts in total by default. A
429 waits for `Retry-After`; a 5xx waits an exponentially growing, jittered delay (250 ms,
500 ms, ... up to 10 s). When the attempts run out the last error is returned. A `POST`
(order submission, watchlist add) is retried on 429 only: a 5xx may have been processed, and
repeating it could place an order twice. 401, 403, 404 and 422 are never retried.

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
alpaca-trader-rs = { version = "0.9", default-features = false }
```

This leaves out `ratatui`, `crossterm`, `clap` and the clipboard and keychain crates, along
with the key and mouse variants of `Event`, `ChartMarker::to_ratatui` and the `clipboard`
and `completions` modules.
