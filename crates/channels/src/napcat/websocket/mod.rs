//! WebSocket modules for NapCatQQ.
//!
//! This module provides both client and server mode WebSocket implementations
//! for communicating with NapCatQQ using the OneBot 11 protocol.

pub mod client;
pub mod sender;
pub mod server;

pub use client::NapCatWsClient;
pub use server::NapCatWsServer;
