//! Awitize music-api — YouTube Music metadata (InnerTube) plus an ad-free audio
//! stream resolver, byte-compatible with the FastAPI sidecar it replaces.

pub mod app;
pub mod errors;
pub mod innertube;
pub mod jsonx;
pub mod lyrics;
pub mod model;
pub mod offline;
pub mod resolver;

pub use app::{router, App, Config, Shared};
