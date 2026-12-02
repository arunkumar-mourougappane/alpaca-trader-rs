//! Alpaca Markets trading library.
//!
//! Provides an async REST client, real-time WebSocket stream abstractions, and
//! all supporting domain types for building Alpaca trading applications in Rust.

#![deny(missing_docs)]

pub mod client;
pub mod clipboard;
pub mod commands;
pub mod completions;
pub mod config;
pub mod error;
pub mod events;
pub mod export;
pub mod logging;
pub mod prefs;
pub mod proxy;
pub mod retry;
pub mod stream;
pub mod trades;
pub mod types;
