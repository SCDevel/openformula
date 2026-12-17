//! of-core — OpenFormula's domain model, read API over the bundled SQLite store, colour
//! search normalization and FormulaPro-compatible amount display.

pub mod db;
pub mod model;
pub mod print;
pub mod schema;
pub mod search;
pub mod units;
pub mod userdb;

pub type Result<T> = anyhow::Result<T>;
