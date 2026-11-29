//! Untack reads saved spreadsheet values, formulas, and their source locations.

pub mod address;
mod annotations;
pub mod chunks;
pub mod content;
mod date_display;
pub mod encryption;
pub mod export;
pub mod extract;
mod formula_metadata;
pub mod images;
pub mod legacy;
pub mod limits;
pub mod model;
pub mod package;
pub mod password;
pub mod query;
pub mod spreadsheet;
pub mod tables;
pub mod xml;
mod xstring;

/// Version recorded in extraction provenance.
pub const EXTRACTOR_VERSION: &str = env!("CARGO_PKG_VERSION");
