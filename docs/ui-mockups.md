# UI Mockups & Interaction Design

ASCII mockups and full keyboard/mouse interaction specification for `alpaca-trader-rs`.

---

## Global Shell

Every screen shares this outer chrome:

```
┌──────────────────────────────────────────────────────────────────────────────┐
│ [PAPER] alpaca-trader-rs           Market: OPEN   09:45:23 ET   2026-05-09  │
├──────────────────────────────────────────────────────────────────────────────┤
│  1:Account  2:Watchlist  3:Positions  4:Orders  5:History                    │
├──────────────────────────────────────────────────────────────────────────────┤
│                                                                              │
│  (active panel — see sections below)                                        │
│                                                                              │
├──────────────────────────────────────────────────────────────────────────────┤
│ ?:Help  A:About  q:Quit  Tab:Switch Panel  r:Refresh  o:Order               │
└──────────────────────────────────────────────────────────────────────────────┘
```

**Header (row 1)**
- Left: `[PAPER]` cyan / `[LIVE]` red badge — set from `ALPACA_ENV`
- Center: app name
- Right: market state (`OPEN` / `CLOSED` / `PRE-MARKET` / `AFTER-HOURS`) + clock + date, updated every second via `Event::Tick`

**Tab bar (row 2)**
- Active tab: bold + underlined; inactive: dimmed
- Mouse-clickable

**Status bar (last row)**
- Context-sensitive: shows shortcuts relevant to the currently active panel

---

## Panel 1 — Account

```
┌─ Account ────────────────────────────────────────────────────────────────────┐
│                                                                              │
│   Portfolio Value    $125,432.18       Day P&L    +$843.22  (+0.68%)        │
│   Buying Power        $48,210.00       Open P&L   +$1,204.50                │
│   Cash                $48,210.00       Account #  PA1234567                 │
│   Long Market Value   $77,222.18       Status     ACTIVE                    │
│                                                                              │
│  ── Today's Equity Curve ───────────────────────────────────────────────── │
│                                                                              │
│   ⠀⠀⢀⡠⠤⠒⠒⠤⢄⡀⠀⠀⠀⠀⠀⠀⠀⠀⣀⡠⠤⢄⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⡰⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀  │
│   ⡠⠃⠀⠀⠀⠀⠀⠀⠀⠈⠑⠢⣀⣀⡠⠔⠉⠁⠀⠀⠀⠀⠈⠙⠒⠤⠤⣀⣀⡠⠔⠊⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀  │
│   09:30                12:00                              16:00             │
│                                                                              │
└──────────────────────────────────────────────────────────────────────────────┘
```

- Fields sourced from `GET /v2/account`
- Day P&L / Open P&L: green if positive, red if negative
- Equity Curve: rendered as a **no-fill line chart** using `ratatui::widgets::Chart` with `GraphType::Line` and `Marker::Braille`; updated on each `Event::AccountUpdated`
- No cursor/selection — display only

---

## Panel 2 — Watchlist

```
┌─ Watchlist: Primary Watchlist ──────────────────────────────────────────────┐
│  Symbol   Name                          Price      Change      Volume       │
│ ──────────────────────────────────────────────────────────────────────────  │
│  INTC    Intel Corporation              $24.18    -0.42%      45.2M         │
│▶ AMD     Advanced Micro Devices        $142.85    +1.24%      28.7M         │
│  CAT     Caterpillar Inc.              $318.42    +0.87%       1.2M         │
│  HOOD    Robinhood Markets              $28.63    +3.41%       8.9M         │
│  TLRY    Tilray Brands                   $1.84    -1.60%      12.1M         │
│  GLD     SPDR Gold Trust               $305.22    +0.32%       4.5M         │
│  GLW     Corning Incorporated           $47.18    -0.18%       3.2M         │
│  QCOM    QUALCOMM                      $168.40    +0.72%       6.8M         │
│  TSM     Taiwan Semiconductor          $182.15    +1.15%       7.3M         │
│▶ HOOD 🔔 Robinhood Markets              $28.63    +3.41%       8.9M         │
│                                                                              │
│ a:Add  d:Remove  Enter:Detail  /:Search  A:Alert  Shift-C:Clear Alerts      │
└──────────────────────────────────────────────────────────────────────────────┘
```

- `▶` cursor row highlighted; follows `j`/`k` and mouse click
- Price and Change: green if positive, red if negative
- Prices update live from WebSocket `Event::MarketQuote`
- `/` opens an inline search bar above the table header that filters rows by symbol as you type
- `🔔` marker shown next to a symbol with an active price alert (above and/or below threshold configured)
- `A` opens the **Set Alert** modal for the selected symbol (above / below price threshold); when an alert threshold is crossed, the status bar flashes and the terminal bell rings
- `Shift-C` bulk-clears all configured alerts; gated behind a confirmation modal when `confirm_watchlist_remove` is enabled
- Alerts (including whether they've already fired) persist to `config.toml` across restarts

---

## Panel 3 — Positions

```
┌─ Positions ──────────────────────────────────────────────────────────────────┐
│  Symbol   Qty    Avg Cost    Cur Price   Mkt Value    Unrealized P&L    %   │
│ ──────────────────────────────────────────────────────────────────────────  │
│▶ AMD       50    $138.20     $142.85     $7,142.50    +$232.50       +3.36% │
│  NVDA      10    $875.00     $922.40     $9,224.00    +$474.00       +5.42% │
│  INTC     200     $26.10      $24.18     $4,836.00    -$384.00       -7.36% │
│                                                                              │
│  ─────────────────────────────────────────────────────────────────────────  │
│  Total Long: $21,202.50    Total Unrealized: +$322.50  (+1.54%)            │
│                                                                              │
│ o:Order  s/S:Sort  Enter:Detail                                             │
└──────────────────────────────────────────────────────────────────────────────┘
```

- Cur Price column updates from `Event::MarketQuote` on each tick
- Unrealized P&L and % columns: green / red
- Footer totals recalculate on every price update
- `o` opens Order Entry pre-filled with current symbol + SELL
- `s` cycles the sort column; `S` toggles sort direction (Asc/Desc)

---

## Panel 4 — Orders

```
┌─ Orders ─────────────────────────────────────────────────────────────────────┐
│  [ Open (3) ]  Filled (12)  Cancelled (2)                                   │
│ ──────────────────────────────────────────────────────────────────────────  │
│  ID        Symbol  Side   Qty   Type     Limit     Status     Submitted     │
│ ──────────────────────────────────────────────────────────────────────────  │
│▶ a3f2…     AMD     BUY     10   LIMIT   $141.00    PENDING    09:32:15      │
│  b7c1…     NVDA    BUY      5   MARKET  —          PENDING    09:28:44      │
│  f2d9…     INTC    SELL   100   LIMIT    $25.50    PENDING    09:15:02      │
│                                                                              │
│ o:New Order  c:Cancel  f:Filter  F:Clear  s/S:Sort  1/2/3:Sub-tabs          │
└──────────────────────────────────────────────────────────────────────────────┘
```

- Sub-tabs (Open / Filled / Cancelled): active tab in brackets `[ ]`, clickable with mouse
- BUY: green; SELL: red
- Limit column shows `—` for MARKET orders
- `c` cancels the highlighted order with a confirmation prompt
- `f` opens an inline filter bar; type a ticker to filter the visible rows; `Enter` or `Esc` closes it; `F` clears the filter from normal mode
- `s` / `S` cycle the sort column / toggle direction (same as Positions)
- Order state updates arrive from `Event::TradeUpdate` via the account WebSocket stream

---

## Panel 5 — History

```
  Symbol: all   Dates: 2026-03-01..
┌─ Trade History (3)  Realised P&L +$90.00 ────────────────────────────────────┐
│  Date        Symbol    Side   Qty         Avg Fill    P&L                   │
│▶ 2026-03-20  TSLA      SELL   1           $290.00     -$10.00               │
│  2026-03-10  AAPL      SELL   10          $110.00     +$100.00              │
│  2026-03-02  AAPL      BUY    10          $100.00     —                     │
└──────────────────────────────────────────────────────────────────────────────┘
```

- Closed orders load on first visit, paged 500 at a time (`GET /v2/orders?status=closed`), newest first; `r` reloads
- P&L is derived first in, first out per symbol (see `docs/cli.md`); `—` marks a trade that only opened a position
- `/` filters by symbol (substring), `d` by date range (`YYYY-MM-DD..YYYY-MM-DD`, either end optional); both prompts show on the line above the table
- The title counts the rows shown (`3 of 45` when filtered) and totals their realised P&L
- `X` exports the rows shown to CSV

---

## Modal — Order Entry

Triggered by `o` from any panel. Pre-fills Symbol if a row is selected.

```
╔═ New Order ══════════════════════════════╗
║                                          ║
║  Symbol  [ AMD            ]              ║
║  Side    ( ● BUY )  ( ○ SELL )          ║
║  Type    [ LIMIT  ▾       ]              ║
║          (Market/Limit/Stop/StopLimit/   ║
║           TrailingStop)                  ║
║  Qty     [ 10             ]              ║
║  Price   [ 141.00         ]  (limit only)║
║  Extended Hours  [ ]                     ║
║  Bracket         [x]  (Market/Limit only)║
║  Take Profit $   [ 150.00       ]        ║
║  Stop Loss $     [ 135.00       ]        ║
║  Stop Loss Limit $ [            ] (opt.) ║
║                                          ║
║  ─────────────────────────────────────   ║
║  Est. Total    $1,410.00                 ║
║  Buying Power  $48,210.00  ✓ sufficient  ║
║                                          ║
║       [ Submit Order ]  [ Cancel ]       ║
║                                          ║
║  Tab:Next Field  Enter:Submit  Esc:Close ║
╚══════════════════════════════════════════╝
```

**Behavior:**
- Price field is hidden / greyed when Type = MARKET
- Stop Price / Trail Amount + Trail Mode (Price/Percent) rows appear for Stop, Stop-Limit, and Trailing Stop types respectively
- Extended Hours toggle is only valid for Limit + Day TIF combinations; validation blocks submission otherwise
- Bracket checkbox appears only for Market/Limit order types and BUY/SELL (not SellShort) side; toggling it reveals Take Profit $ and Stop Loss $ fields, plus an optional Stop Loss Limit $ (blank = market SL leg, filled = stop-limit SL leg)
- Bracket validation enforces price direction (e.g. for a buy: TP above SL and above the limit entry price; SL below the limit entry price); a validation error keeps the modal open
- Est. Total recalculates as Qty and Price change
- Buying Power indicator: green `✓ sufficient` / red `✗ insufficient`
- Submit button is disabled (dimmed) when buying power is insufficient or required fields are empty
- `Tab` / `Shift-Tab` moves focus between fields (skipping hidden ones); focused field has a highlighted border

---

## Modal — Symbol Detail / Position Detail

Both modals share a single unified layout (`render_detail_modal`, 60 × 92% of the terminal). **Symbol Detail** is triggered by `Enter` on a **Watchlist** row; **Position Detail** by `Enter` on a **Positions** row. Position Detail additionally shows a position-summary + open-orders section when the symbol is held; Symbol Detail shows it only if the searched symbol happens to be held too.

```
╔═ AMD — Advanced Micro Devices ═══════════╗
║                                          ║
║  Price   $142.85    Change  +1.24%       ║
║  Open    $141.10    High    $143.20      ║
║  Low     $140.85    Volume  28.7M        ║
║                                          ║
║  ── Intraday ──────────────────────────  ║
║  $143.20 ┐                               ║
║  ⠀⠀⠀⢀⣀⠤⠤⢄⡀⠀⠀⠀⣀⡠⠔⠒⠉⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀  ║
║  ⡠⠒⠉⠀⠀⠀⠀⠀⠈⠑⠒⠊⠀⠀⠀⠀⠀⠀⠀⠙⠒⠤⣀⣀⡠⠔⠉⠁⠀  ║
║  $140.85 ┘                               ║
║  09:30                             11:47 ║
║                                          ║
║  Exchange    NASDAQ   Class    us_equity ║
║  Tradable    ✓        Shortable ✓        ║
║  Fractionable ✓       ETB      ✓        ║
║                                          ║
║  ── Position (if held) ──────────────    ║
║  Qty 50  Avg Cost $138.20  P&L +$232.50  ║
║  ── Open Orders ──────────────────────   ║
║  a3f2… BUY 10 LIMIT $141.00 PENDING      ║
║                                          ║
║  o:Buy  s:Sell  w:Toggle Watchlist  Esc  ║
╚══════════════════════════════════════════╝
```

- Price and Change update live from WebSocket while modal is open
- `w` adds/removes symbol from the watchlist (toggles); `s` opens Order Entry pre-filled SELL (Position Detail and, since the layout unification, Symbol Detail too)
- Asset flags (`Tradable`, `Shortable`, `ETB`, `Fractionable`) sourced from watchlist asset data
- Intraday chart: rendered as a **no-fill line chart** using `ratatui::widgets::Chart` with `GraphType::Line` and a configurable marker (`chart_marker` preference; braille by default)
- **X-axis end label is dynamic** — reflects the timestamp of the last received bar (e.g. `11:47` mid-session) rather than always showing `16:00`; a full day's bars still show `16:00`
- **Y-axis min/max price labels** — the chart's low/high price for the visible range is printed directly on the axis, so the price scale is readable without needing the crosshair
- `←`/`→` moves a crosshair over the chart with a tooltip showing the date/time and price at that point (both modals, since the unification in #171)
- **News** — the bottom of both modals lists up to 10 recent headlines (`headline  (source, age)`) from Alpaca's `GET /v1beta1/news`. Headlines are fetched when the modal opens and cached per symbol for the session (reset on an account switch); a failed fetch is not cached, so reopening retries. `j`/`k` moves the `▸` highlight and `Enter` copies the article link to the clipboard

---

## Modal — Help Overlay

Triggered by `?` from any context.

```
╔═ Keyboard Shortcuts ═════════════════════╗
║                                          ║
║  NAVIGATION                              ║
║  1/2/3 (non-Orders)  Switch panels       ║
║  1/2/3 (Orders tab)  Switch sub-tabs     ║
║  4 or Tab            Switch panels       ║
║  j / k  or ↑/↓    Move cursor           ║
║  gg / G            Top / Bottom          ║
║  Enter             Open detail (Watchlist/Positions)║
║  Esc               Close / Cancel        ║
║                                          ║
║  ACTIONS                                 ║
║  o    New order (pre-fills symbol)       ║
║  c    Cancel selected order              ║
║  a    Add symbol to watchlist            ║
║  I/E  Import / export watchlist symbols  ║
║  [ ]  Previous / next watchlist          ║
║  d    Remove symbol from watchlist       ║
║  A    Set price alert (Watchlist)        ║
║  Shift-C  Clear all price alerts         ║
║  r    Force refresh                      ║
║  s/S  Cycle / toggle sort column/dir     ║
║  X    Export positions to CSV            ║
║  f    Filter orders by symbol            ║
║  p    Toggle equity range (1D/1W/1M/YTD) ║
║  Ctrl-F / /  Global symbol search        ║
║                                          ║
║  ACCOUNT / DETAIL CHART                  ║
║  ←/h / →/l  Move crosshair              ║
║  Esc         Clear crosshair             ║
║                                          ║
║  GLOBAL                                  ║
║  q / Ctrl-C   Quit                       ║
║  T            Cycle theme                ║
║  W            Switch paper ↔ live        ║
║  P            Open Preferences           ║
║  ?            This help screen           ║
║  A            About this app (non-Watchlist)║
║                                          ║
║             Press any key to close       ║
╚══════════════════════════════════════════╝
```

---

## Modal — About

Triggered by `A` (uppercase) from any context. Displays app metadata, author info, and build details embedded at compile time via `env!` macros.

```
╔═ About alpaca-trader-rs ══════════════════╗
║                                           ║
║   alpaca-trader-rs  v1.0.0                ║
║                                           ║
║   Alpaca Markets TUI trading terminal     ║
║   and async REST client library.          ║
║                                           ║
║  ── Author ─────────────────────────────  ║
║   Arunkumar Mourougappane                 ║
║   amouroug.dev@gmail.com                  ║
║   github.com/arunkumar-mourougappane      ║
║   anengineersrant.com                     ║
║                                           ║
║  ── Project ────────────────────────────  ║
║   github.com/arunkumar-mourougappane/     ║
║     alpaca-trader-rs                      ║
║   docs.rs/alpaca-trader-rs                ║
║                                           ║
║  ── License ────────────────────────────  ║
║   MIT                                     ║
║                                           ║
║              Press any key to close       ║
╚═══════════════════════════════════════════╝
```

**Data sources (compile-time via `env!` macros):**

| Field | Source |
|-------|--------|
| App name | `env!("CARGO_PKG_NAME")` |
| Version | `env!("CARGO_PKG_VERSION")` |
| Description | `env!("CARGO_PKG_DESCRIPTION")` |
| Authors | `env!("CARGO_PKG_AUTHORS")` |
| Repository | `env!("CARGO_PKG_REPOSITORY")` |
| License | `env!("CARGO_PKG_LICENSE")` |
| Homepage | `env!("CARGO_PKG_HOMEPAGE")` |

All values are baked in at `cargo build` time — no runtime file I/O needed.

**Behaviour:**
- `A` (uppercase) is globally active and does not conflict with `a` (Add symbol, watchlist-only)
- Any key press closes the modal (same pattern as Help)
- `A` hint added to the Help overlay GLOBAL section
- Status bar shows `A:About` in the global footer hint alongside `?:Help`

---

## Keyboard Interaction Model

### Global (always active)

| Key | Action |
|-----|--------|
| `1` | Switch to Account (except when Orders tab is active — see Orders panel) |
| `2` | Switch to Watchlist (except when Orders tab is active) |
| `3` | Switch to Positions (except when Orders tab is active) |
| `4` | Switch to Orders (always) |
| `5` | Switch to History (always) |
| `Tab` / `Shift-Tab` | Cycle tabs forward / backward |
| `q` / `Ctrl-C` | Quit |
| `r` | Force REST re-poll |
| `T` | Cycle theme (default → dark → high-contrast) |
| `W` | Switch between paper and live account (asks for confirmation; both credential sets must be stored) |
| `P` | Open Preferences modal |
| `?` | Toggle help overlay |
| `A` (non-Watchlist) | Open About modal |
| `Ctrl-F` / `/` (non-Watchlist, non-History) | Open global symbol search modal |
| `Esc` | Close any open modal |

### List Navigation (Watchlist, Positions, Orders, History)

| Key | Action |
|-----|--------|
| `j` / `↓` | Move cursor down one row |
| `k` / `↑` | Move cursor up one row |
| `g` | Jump to first row |
| `G` | Jump to last row |
| `Enter` | Open detail modal for selected row (Symbol Detail on Watchlist; Position Detail on Positions) |

### Watchlist Panel

| Key | Action |
|-----|--------|
| `[` / `]` | Show the previous / next watchlist, wrapping around. The title shows which one (`Watchlist: Tech [2/3] (12)`; with a single list it is unchanged). Add, remove, import, export and price alerts act on the list shown. The last list you chose is remembered in `config.toml` (`last_watchlist_id`) and used next time; if it no longer exists the first list is shown |
| `a` | Open Add Symbol text input |
| `I` | Open the bulk-import dialog. Paste or type symbols separated by commas, spaces or newlines; a live tally shows new / duplicate / invalid counts. `Enter` adds every valid new symbol in a single `PUT /watchlists/{id}` request (existing symbols are kept); `Esc` cancels. Bracketed paste is enabled so pasted newlines separate symbols instead of submitting |
| `E` | Export the watchlist as a comma-separated list on the clipboard (the list is shown in the status bar if the clipboard is unavailable) |
| `d` | Remove selected symbol (confirmation prompt) |
| `/` | Focus inline search bar; filters rows as you type |
| `A` | Open Set Alert modal for the selected symbol (above/below price threshold) |
| `Shift-C` | Clear all configured price alerts (confirmation prompt if `confirm_watchlist_remove` is enabled) |

### Positions Panel

| Key | Action |
|-----|--------|
| `o` | Open Order Entry pre-filled: selected symbol + SELL |
| `s` | Cycle sort column (Symbol → Qty → Avg Cost → Cur Price → Mkt Value → P&L → None) |
| `S` | Toggle sort direction (Asc ↔ Desc) |
| `X` | Export the positions to a timestamped CSV file (see [CSV snapshots](cli.md#csv-snapshots)) |
| `Enter` | Open Position Detail modal for selected row (intraday chart + P&L) |

### Account Panel

| Key | Action |
|-----|--------|
| `p` | Cycle equity-chart range (1D → 1W → 1M → YTD) |
| `←` / `h` | Move equity-chart crosshair left one data point |
| `→` / `l` | Move equity-chart crosshair right one data point |
| `Esc` | Clear equity-chart crosshair |
| `e` | Open the full-size equity chart |

#### Full-size equity chart

`e` opens a large Braille line chart of `GET /account/portfolio/history` over a range of your choice.

```
╔ Equity Curve ═══════════════════════════════════════════════════════════════╗
║ Range   1D   1W   1M  [3M]  1Y                                              ║
║ Return +$342.97 (+3.43%)   High $10,963.72   Low $9,788.99   Latest $10,342 ║
║                                                                             ║
║$10,974│                                           ⡠•⠒⠢⢄                     ║
║       │                    ⡠⠒⠉⠉⠒⢄              ⢠⠃     ⠘⡄                    ║
║$9,779 │            ⠈⠒•⠤⠔⠊                                                   ║
║       └─────────────────────────────────────────────────────────────────────║
║  Jul 10                                                              Sep 07 ║
║  ←/→ h/l </>: range   r: reload   Esc: close                                ║
╚═════════════════════════════════════════════════════════════════════════════╝
```

| Key | Action |
|-----|--------|
| `←` / `h` / `<` | Shorter range (order: 1D, 1W, 1M, 3M, 1Y); stops at 1D |
| `→` / `l` / `>` | Longer range; stops at 1Y |
| `r` | Reload the current range |
| `Esc` | Close |

- Each range change refetches with that range's `period` / `timeframe`: 1D `1D`/`5Min`, 1W `1W`/`1H`, 1M `1M`/`1D`, 3M `3M`/`1D`, 1Y `1A`/`1D` (Alpaca writes a year as `1A` and only accepts daily resolution beyond 30 days).
- Return is the first to the last value in the range, in dollars and percent. `•` marks the high (green) and low (red) points.
- Buckets where the market was closed come back as `null`; they are skipped and the line bridges the gap.
- The line honours the `chart_marker` preference. The small chart on the Account tab (`p`) is unchanged.

### Orders Panel

| Key | Action |
|-----|--------|
| `o` | Open Order Entry (blank) |
| `c` | Cancel selected order (confirmation prompt) |
| `1` / `2` / `3` | Switch sub-tabs: Open / Filled / Cancelled |
| `f` | Enter symbol-filter mode; type to filter orders by ticker |
| `F` | Clear active symbol filter |
| `s` | Cycle sort column (Symbol → Side → Type → Status → Submitted → None) |
| `S` | Toggle sort direction (Asc ↔ Desc) |

### History Panel

| Key | Action |
|-----|--------|
| `/` | Filter by symbol (substring, case-insensitive); `Enter` applies, `Esc` cancels |
| `d` | Filter by date range, `YYYY-MM-DD..YYYY-MM-DD`; either end optional, a lone date means "from that day" |
| `F` / `Esc` | Clear both filters |
| `X` | Export the rows shown to `trades_<timestamp>.csv` |
| `c` | Copy the selected symbol |
| `r` | Reload the closed orders |

### Order Entry Modal

| Key | Action |
|-----|--------|
| `Tab` / `Shift-Tab` | Move focus forward / backward between fields |
| `↑` / `↓` | Cycle values in dropdown fields (Side, Type) |
| `Enter` | Advance to next field; submit when Submit button is focused |
| `Esc` | Close modal without submitting |

#### Pre-flight checks

On Submit, hard failures are reported in the status bar and block the order: an empty or malformed symbol (letters and digits, a class share such as `BRK.B`, or a crypto pair such as `BTC/USD`), a zero or unreadable quantity or price, and a limit order whose total exceeds buying power.

Then the advisory checks run:

- **Warnings** stop the order behind a "Check before submitting" box. `Enter` submits anyway; `Esc` or any other key returns to the form.
  - Pattern day trader: the order would probably close a position traded the other way today, and either the account has 3 or more day trades in the last 5 business days, or it is flagged PDT with equity under $25,000. Accounts with $25,000 or more are not warned. Missing PDT fields in the API response mean no warning.
  - Market buy or short: the estimated total (quantity × last price) exceeds buying power.
- **Notices** never block; they are appended to the "Submitting order…" status. They say a check was skipped: the market clock has not loaded, buying power is missing or unreadable, or there is no recent price to estimate a market order.

The same-day check reads today's fills from the orders list and uses US Eastern time for the trading day. Fills carry no lot data, so it can flag a closing fill as a possible day trade.

### Symbol Detail Modal (Watchlist) & Position Detail Modal (Positions)

Since the layout unification (#171), both modals accept the same key set:

| Key | Action |
|-----|--------|
| `o` | Open Order Entry pre-filled with symbol (BUY) |
| `s` | Open Order Entry pre-filled with symbol (SELL) |
| `w` | Toggle symbol in/out of the active watchlist |
| `←`/`→` | Move intraday chart crosshair |
| `j`/`k` or `↓`/`↑` | Scroll the news headlines |
| `Enter` | Copy the highlighted headline's link to the clipboard |
| `Esc` | Close modal (also clears any active crosshair) |

---

## Mouse Interaction Model

| Element | Left Click | Double Click | Scroll |
|---------|-----------|--------------|--------|
| Tab bar | Switch to that panel | — | — |
| List row | Select (move cursor) | Open Symbol/Position Detail modal | Scroll list up/down |
| Sub-tabs (Orders) | Switch sub-tab | — | — |
| Modal: text input | Focus field | — | — |
| Modal: radio button | Select option | — | — |
| Modal: dropdown | Open dropdown | — | — |
| Modal: dropdown option | Select and close | — | — |
| Modal: Submit / Cancel | Activate button | — | — |
| Outside modal | Dismiss modal | — | — |

Mouse support requires `crossterm` with the `event-stream` feature and `crossterm::execute!(stdout, EnableMouseCapture)` at startup. Hit positions for all interactive elements are calculated from the rendered `Rect` areas and stored in `App` state each frame.

---

## Modal — Preferences

Triggered by `P` (uppercase) from any context. Two-pane layout: left sidebar
lists sections, right pane shows editable fields for the selected section.
Changes are buffered in modal state and written to `config.toml` only on
explicit save (`Ctrl-S` or `Enter` on the Save button).

### Default view (App section focused)

```
╔═ Preferences ════════════════════════════════════════════════════════╗
║                                                                      ║
║  ┌─ Sections ──────┐  ┌─ App ──────────────────────────────────┐   ║
║  │▶ App            │  │                                          │   ║
║  │  UI             │  │  default_env          [ live     ▾ ]    │   ║
║  │  Stream         │  │  refresh_interval_ms  [ 5000      ]     │   ║
║  │  Notifications  │  │                                          │   ║
║  │  Safety         │  │                                          │   ║
║  │  Proxy          │  │                                          │   ║
║  │  Credentials    │  │                                          │   ║
║  └─────────────────┘  └──────────────────────────────────────── ┘   ║
║                                                                      ║
║  Tab:Next Section  ↑/↓:Move Field  Enter:Edit  Ctrl-S:Save  Esc:Cancel ║
╚══════════════════════════════════════════════════════════════════════╝
```

### UI section

```
╔═ Preferences ════════════════════════════════════════════════════════╗
║                                                                      ║
║  ┌─ Sections ──────┐  ┌─ UI ───────────────────────────────────┐   ║
║  │  App            │  │                                          │   ║
║  │▶ UI             │  │  theme               [ default   ▾ ]    │   ║
║  │  Stream         │  │  show_account_panel  [✓]               │   ║
║  │  Notifications  │  │  show_watchlist      [✓]               │   ║
║  │  Safety         │  │  show_positions      [✓]               │   ║
║  │  Proxy          │  │  show_orders         [✓]               │   ║
║  └─────────────────┘  │  default_equity_range [ 1D       ▾ ]    │   ║
║                        │  chart_marker         [ braille  ▾ ]    │   ║
║                        └──────────────────────────────────────── ┘   ║
║                                                                      ║
║  Tab:Next Section  ↑/↓:Move Field  Enter:Edit  Ctrl-S:Save  Esc:Cancel ║
╚══════════════════════════════════════════════════════════════════════╝
```

### Dropdown open (chart_marker field)

```
╔═ Preferences ════════════════════════════════════════════════════════╗
║                                                                      ║
║  ┌─ Sections ──────┐  ┌─ UI ───────────────────────────────────┐   ║
║  │  App            │  │  theme               [ default   ▾ ]    │   ║
║  │▶ UI             │  │  show_account_panel  [✓]               │   ║
║  │  Stream         │  │  show_watchlist      [✓]               │   ║
║  │  Notifications  │  │  show_positions      [✓]               │   ║
║  │  Safety         │  │  show_orders         [✓]               │   ║
║  │  Proxy          │  │  default_equity_range [ 1D       ▾ ]    │   ║
║  └─────────────────┘  │  chart_marker         [ braille  ▾ ]    │   ║
║                        │                      ┌──────────────┐   │   ║
║                        │                      │▶ braille     │   │   ║
║                        │                      │  dot         │   │   ║
║                        │                      │  block       │   │   ║
║                        │                      │  bar         │   │   ║
║                        │                      │  half_block  │   │   ║
║                        │                      └──────────────┘   │   ║
║                        └──────────────────────────────────────── ┘   ║
║  ↑/↓:Select  Enter:Confirm  Esc:Cancel                               ║
╚══════════════════════════════════════════════════════════════════════╝
```

### Notifications section

```
╔═ Preferences ════════════════════════════════════════════════════════╗
║                                                                      ║
║  ┌─ Sections ──────┐  ┌─ Notifications ────────────────────────┐   ║
║  │  App            │  │                                          │   ║
║  │  UI             │  │  fill_notifications_enabled  [✓]        │   ║
║  │  Stream         │  │  fill_notification_ttl_ms    [ 4000  ]  │   ║
║  │▶ Notifications  │  │  status_message_ttl_ms       [ 2000  ]  │   ║
║  │  Safety         │  │                                          │   ║
║  │  Proxy          │  │                                          │   ║
║  └─────────────────┘  └──────────────────────────────────────── ┘   ║
║                                                                      ║
║  Tab:Next Section  ↑/↓:Move Field  Enter:Edit  Ctrl-S:Save  Esc:Cancel ║
╚══════════════════════════════════════════════════════════════════════╝
```

### Credentials section

```
╔═ Preferences ════════════════════════════════════════════════════════╗
║                                                                      ║
║  ┌─ Sections ──────┐  ┌─ Credentials ──────────────────────────┐   ║
║  │  App            │  │                                          │   ║
║  │  UI             │  │  [LIVE]  APCA-API-KEY-ID    [ ●●●●●●●● ] │   ║
║  │  Stream         │  │  [LIVE]  APCA-API-SECRET    [ ●●●●●●●● ] │   ║
║  │  Notifications  │  │  [PAPER] APCA-API-KEY-ID    [ not set  ] │   ║
║  │  Safety         │  │  [PAPER] APCA-API-SECRET    [ **‸       ] │   ║
║  │  Proxy          │  │                                          │   ║
║  │▶ Credentials    │  │                                          │   ║
║  └─────────────────┘  └──────────────────────────────────────── ┘   ║
║                                                                      ║
║  Tab:Next Section  ↑/↓:Move Field  Enter:Edit  Ctrl-S:Save  Esc:Cancel ║
╚══════════════════════════════════════════════════════════════════════╝
```

- Saved keychain values render as `●` (masked); a value being typed in the current edit session renders as `*`; an unset field shows `[ not set ]`
- `[LIVE]` and `[PAPER]` key/secret pairs are validated independently on `Ctrl-S` — submitting a key without its matching secret (or vice versa) shows a red per-env error banner and keeps the modal open
- Both env pairs can be updated in the same save; only the currently-active env's in-memory `AlpacaConfig` key/secret is synced immediately, the other is written to the keychain for use on next switch
- Values are written via `credentials::save_to_keychain()` to the OS-native store (macOS Keychain / Windows Credential Store / Linux keyutils) — never persisted to `config.toml`

---

### Unsaved changes indicator

```
╔═ Preferences ● ══════════════════════════════════════════════════════╗
```

A `●` dot appears in the title bar when there are unsaved changes.
`Ctrl-S` or Tab to the implicit `[ Save ]` row clears the indicator and
writes to disk. `Esc` prompts "Unsaved changes — discard? (y/N)" before
closing.

---

**Keyboard map**

| Key | Action |
|---|---|
| `Tab` / `Shift-Tab` | Next / previous section in sidebar |
| `↑` / `k` | Move field cursor up |
| `↓` / `j` | Move field cursor down |
| `Enter` / `Space` | Toggle bool field; open dropdown for enum/string fields; begin editing numeric field |
| `↑` / `↓` (dropdown open) | Move dropdown cursor |
| `Enter` (dropdown open) | Confirm selection, close dropdown |
| `Esc` (dropdown open) | Cancel dropdown, keep original value |
| Char / `Backspace` (numeric edit) | Edit digit in place |
| `Enter` (numeric edit) | Confirm numeric value |
| `Esc` (numeric edit) | Abandon numeric edit |
| `Ctrl-S` | Save all changes to `config.toml` and close |
| `Esc` (no changes) | Close modal |
| `Esc` (unsaved changes) | Show "Discard changes? y/N" confirmation |

---

**State struct (proposed)**

```rust
pub struct PrefsState {
    pub draft: AppPrefs,           // working copy; saved on Ctrl-S
    pub section: PrefsSection,     // focused sidebar item
    pub field_index: usize,        // focused field within section
    pub dropdown: Option<DropdownState>,  // Some when a dropdown is open
    pub editing: bool,             // true while a numeric field is being typed
    pub dirty: bool,               // true when draft ≠ original prefs
}

pub enum PrefsSection {
    App,
    Ui,
    Stream,
    Notifications,
    Safety,
    Proxy,
}
```

---

## ratatui Widget Mapping

| UI Element | ratatui Widget |
|---|---|
| Header / status bar | `Paragraph` with `Line` and styled `Span`s |
| Tab bar | `Tabs` widget |
| Data tables | `Table` + `TableState` (carries selected row index) |
| Sparklines (equity, intraday) | `Chart` with `GraphType::Line` + `Marker::Braille` (no-fill line chart) |
| Modal background overlay | `Clear` rendered over a centered `Rect` |
| Modal container | `Block` with double border `BorderType::Double` |
| Text input fields | `Paragraph` in edit mode; cursor rendered as `▌` |
| Radio buttons (BUY/SELL) | `Paragraph` with `●`/`○` styled spans |
| Dropdown (Type) | `List` inside a small popup `Block` |
| Confirmation prompt | `Paragraph` in a small `Clear` + `Block` popup |
| Help overlay | `Table` (two-column: key / description) inside `Clear` + `Block` |
| Inline search bar | `Paragraph` in a 1-row `Block` above the table |
