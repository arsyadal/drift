pub mod adapter;
pub mod config;
pub mod diff;
pub mod model;
pub mod normalizer;
pub mod planner;
pub mod snapshot;

pub const DRIFT_VERSION: &str = env!("CARGO_PKG_VERSION");
