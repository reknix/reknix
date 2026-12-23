//! SW Analytics (Rust) — library root.
//!
//! The crate is split into a library (this file) plus the binary in
//! `main.rs`. Exposing the modules from a library target lets integration
//! tests under `tests/` link against the crate without a database.

pub mod archive;
pub mod config;
pub mod error;
pub mod handler;
pub mod insight;
pub mod limit;
pub mod metrics;
pub mod model;
pub mod store;
pub mod web;
pub mod worker;
