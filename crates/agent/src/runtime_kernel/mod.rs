//! Compatibility paths for the shared runtime kernel.
//!
//! Implementations and types are owned by `blockcell_kernel`.

pub mod event;
pub mod event_bus;
pub mod scope;
pub mod waterfall;

pub use blockcell_kernel::*;

#[cfg(test)]
mod compatibility_tests;
