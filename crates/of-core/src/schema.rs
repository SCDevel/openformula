//! The canonical SQLite schema, shared by the ETL (writer) and the app (reader).

/// Full DDL for a fresh `openformula.sqlite`. Source of truth: `docs/schema.sql`.
pub const SQL: &str = include_str!("../../../docs/schema.sql");

/// Bump when `docs/schema.sql` changes incompatibly; stored in `meta.schema_version`.
pub const VERSION: u32 = 2;
