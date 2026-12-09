//! FluxGate data plane library surface.
//!
//! The binary (`main.rs`) is a thin shell around these modules; exposing them as
//! a library lets integration tests exercise the pipeline without binding ports.

pub mod config_sync;
pub mod metrics;
pub mod proxy;
pub mod redis_store;
pub mod security;
pub mod state;
pub mod upstream;
