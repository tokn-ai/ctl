//! Legacy `OpenConnect` env files use the same worker as saved settings.
mod config;
pub(super) use config::{Metadata, read_file};
