//! WebSocket stream modules for real-time data.
//!
//! - [`account`] — account/order update stream
//! - [`market`] — real-time market quotes stream

pub mod account;
pub mod market;

/// How long one stream attempt may take to connect and log in.
pub(crate) const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
