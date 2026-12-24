//! Immutable, self-contained design revisions. Digests detect changes, not authorship.
pub mod markers;
pub mod objects;
mod store;
#[cfg(test)]
mod tests;
pub use store::{Database, Revision, read, read_json, safe_path, valid_name, write, write_json};
pub type Result<T> = std::result::Result<T, String>;
