pub mod adapter;
pub mod apply;
pub mod config;
pub mod diff;
pub mod model;
pub mod normalizer;
pub mod planner;
pub mod snapshot;
pub mod sqlgen;

pub const DRIFT_VERSION: &str = env!("CARGO_PKG_VERSION");
