//! Alpaca Markets trading library.
//!
//! Provides an async REST client, real-time WebSocket stream abstractions, and
//! all supporting domain types for building Alpaca trading applications in Rust.
//!
//! # Features
//!
//! - `tui` (default): the terminal app's helpers - clipboard, shell
//!   completions, key and mouse events and the chart-marker conversion. Turn
//!   it off with `default-features = false` to build only the client, streams
//!   and types, without `ratatui`, `crossterm` or `clap`.

#![deny(missing_docs)]

pub mod client;
#[cfg(feature = "tui")]
pub mod clipboard;
pub mod commands;
#[cfg(feature = "tui")]
pub mod completions;
pub mod config;
pub mod error;
pub mod events;
pub mod export;
pub mod logging;
#[doc(hidden)]
pub mod market_hours;
pub mod prefs;
pub mod proxy;
pub mod retry;
pub mod stream;
pub mod trades;
pub mod types;
