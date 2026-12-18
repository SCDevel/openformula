//! The user's own, writable data: customers, their saved formulas, the custom colour library
//! and settings. Kept in a separate SQLite file (`user.sqlite`) so rebuilding the formula
//! library never touches it. Saved formulas are denormalized (product/base/system names and
//! the can size are copied in) and refer to their library dataset by [`Source::key`], since
//! library ids change between builds.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::db::{cans_for_saved, Db};
use crate::model::*;
use crate::search;

pub const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS customers (
    id          INTEGER PRIMARY KEY,
    name        TEXT,
    company     TEXT,
    phone       TEXT,
    email       TEXT,
    address1    TEXT,
    address2    TEXT,
    city        TEXT,
    state       TEXT,
    postal_code TEXT,
    country     TEXT,
    comment     TEXT,
    created_at  TEXT,
    modified_at TEXT,
    efb_id      INTEGER UNIQUE,             -- imported from FormulaPro CustomerData
    search_key  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS custom_colors (
    id          INTEGER PRIMARY KEY,
    number      TEXT NOT NULL,
    name        TEXT NOT NULL,
    rgb         INTEGER,
    notes       TEXT,
    created_at  TEXT,
    modified_at TEXT,
    search_key  TEXT NOT NULL
);

-- A saved formula belongs to a customer or to a custom colour.
CREATE TABLE IF NOT EXISTS custom_formulas (
    id                   INTEGER PRIMARY KEY,
    customer_id          INTEGER REFERENCES customers(id) ON DELETE CASCADE,
    custom_color_id      INTEGER REFERENCES custom_colors(id) ON DELETE CASCADE,
    code                 TEXT,               -- colour number
    name                 TEXT,               -- colour name
    rgb                  INTEGER,
    source_key           TEXT,               -- library dataset ("kind:name")
    product_name         TEXT,
    product_series       TEXT,
    base_name            TEXT,
    base_code            TEXT,
    colorant_system_name TEXT,
    increments           INTEGER NOT NULL DEFAULT 48,
    increment_label      TEXT    NOT NULL DEFAULT 'Y',
    rounding_factor      REAL,
    can_name             TEXT,               -- the can the amounts are for
    can_units            TEXT,
    can_amount           REAL,
    can_amount_uom       INTEGER,
    comments             TEXT,
    job_info             TEXT,
    job_location         TEXT,
    created_at           TEXT,
    modified_at          TEXT,
    efb_id               INTEGER UNIQUE,
    search_key           TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS custom_formulas_by_customer ON custom_formulas(customer_id);
CREATE INDEX IF NOT EXISTS custom_formulas_by_color ON custom_formulas(custom_color_id);

CREATE TABLE IF NOT EXISTS custom_formula_components (
    custom_formula_id INTEGER NOT NULL REFERENCES custom_formulas(id) ON DELETE CASCADE,
    sort_order        INTEGER NOT NULL,
    colorant_code     TEXT    NOT NULL,
    units             TEXT    NOT NULL,
    amount_uom        INTEGER NOT NULL,
    amount            REAL    NOT NULL,
    rgb               INTEGER,
    PRIMARY KEY (custom_formula_id, sort_order)
);
"#;

pub struct UserDb {
    conn: Connection,
    path: PathBuf,
}

fn rgb(v: Option<i64>) -> Option<u32> {
    v.map(|v| (v & 0xff_ffff) as u32)
}

fn blank(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Where the user database lives by default: `$OPENFORMULA_USER_DB`, else the platform data
/// directory (`$XDG_DATA_HOME/openformula`, `%APPDATA%\OpenFormula`, …).
pub fn default_path() -> PathBuf {
    if let Ok(p) = std::env::var("OPENFORMULA_USER_DB") {
        return PathBuf::from(p);
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("OpenFormula"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support/OpenFormula"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .map(|p| p.join("openformula"))
    };
    base.unwrap_or_else(|| PathBuf::from("data")).join("user.sqlite")
}

impl UserDb {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
        let conn = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if v > SCHEMA_VERSION {
            anyhow::bail!("{} was written by a newer OpenFormula (schema {v})", path.display());
        }
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION};"))?;
        Ok(Self { conn, path: path.to_path_buf() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    // --- settings --------------------------------------------------------------------------

    pub fn setting(&self, key: &str) -> Option<String> {
        self.conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// The local date and time, "2026-12-17 14:05".
    pub fn now_local(&self) -> Option<String> {
        self.conn.query_row("SELECT strftime('%Y-%m-%d %H:%M', 'now', 'localtime')", [], |r| r.get(0)).ok()
    }

    /// Copy the whole database to `dest` (consistent snapshot).
    pub fn backup_to(&self, dest: &Path) -> Result<()> {
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        self.conn.execute("VACUUM INTO ?1", [dest.to_string_lossy()])?;
        Ok(())
    }

    // --- FormulaPro import ----------------------------------------------------------------

    /// Copy FormulaPro customer files (imported into the formula library by the ETL) into the
    /// user database. Already-imported customers/formulas (by FormulaPro id) are skipped.
    /// Returns (customers added, formulas added).
    pub fn import_efb_customers(&mut self, lib: &Db) -> Result<(usize, usize)> {
        self.import_efb_customers_from(lib, lib)
    }

    /// The same with the customer files in their own database `from`; `lib` supplies the sources,
    /// can sizes, tint colours and swatches they refer to.
    pub fn import_efb_customers_from(&mut self, from: &Db, lib: &Db) -> Result<(usize, usize)> {
        let src = from.conn();
        let has: bool = src
            .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'customers'", [], |r| r.get::<_, i64>(0))?
            > 0;
        if !has {
            return Ok((0, 0));
        }
        let tx = self.conn.transaction()?;
        let mut customers = 0;
        {
            let mut st = src.prepare(
                "SELECT id, name, company, phone, email, address1, address2, city, state, postal_code, country, comment, created_at
                 FROM customers ORDER BY id",
            )?;
            let mut ins = tx.prepare(
                "INSERT OR IGNORE INTO customers (efb_id, name, company, phone, email, address1, address2, city, state,
                     postal_code, country, comment, created_at, modified_at, search_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14)",
            )?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                let c = Customer {
                    id: 0,
                    name: r.get(1)?,
                    company: r.get(2)?,
                    phone: r.get(3)?,
                    email: r.get(4)?,
                    address1: r.get(5)?,
                    address2: r.get(6)?,
                    city: r.get(7)?,
                    state: r.get(8)?,
                    postal_code: r.get(9)?,
                    country: r.get(10)?,
                    comment: r.get(11)?,
                    created_at: r.get(12)?,
                };
                let efb: i64 = r.get(0)?;
                customers += ins.execute(params![
                    efb, c.name, c.company, c.phone, c.email, c.address1, c.address2, c.city, c.state,
                    c.postal_code, c.country, c.comment, c.created_at, customer_key(&c)
                ])?;
            }
        }

        let mut formulas = 0;
        {
            let mut st = src.prepare(
                "SELECT f.id, f.customer_id, f.name, f.code, f.source_id, f.can_size_id, f.product_name, f.product_series,
                        f.base_name, f.base_code, f.colorant_system_name, f.increments, f.increment_label, f.comments,
                        f.job_info, f.job_location, f.created_at, f.modified_at
                 FROM custom_formulas f ORDER BY f.id",
            )?;
            let mut rows = st.query([])?;
            let mut comps = src.prepare(
                "SELECT colorant_code, units, amount_uom, amount FROM custom_formula_components
                 WHERE custom_formula_id = ?1 ORDER BY sort_order",
            )?;
            while let Some(r) = rows.next()? {
                let efb: i64 = r.get(0)?;
                let exists: bool = tx
                    .query_row("SELECT 1 FROM custom_formulas WHERE efb_id = ?1", [efb], |_| Ok(()))
                    .optional()?
                    .is_some();
                if exists {
                    continue;
                }
                let efb_customer: Option<i64> = r.get(1)?;
                let customer: Option<i64> = match efb_customer {
                    Some(c) => tx.query_row("SELECT id FROM customers WHERE efb_id = ?1", [c], |r| r.get(0)).optional()?,
                    None => None,
                };
                let source: Option<i64> = r.get(4)?;
                let source = match source {
                    Some(s) => Some(lib.source(s)?),
                    None => lib.default_source()?,
                };
                let can_id: Option<i64> = r.get(5)?;
                let can = match (&source, can_id) {
                    (Some(s), Some(id)) => lib.can(s.id, id)?,
                    _ => None,
                };
                let components: Vec<Component> = comps
                    .query_map([efb], |c| {
                        Ok(Component { code: c.get(0)?, rgb: None, units: c.get(1)?, amount_uom: c.get(2)?, amount: c.get(3)? })
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                let mut f = SavedFormula {
                    id: None,
                    customer_id: customer,
                    customer_name: None,
                    custom_color_id: None,
                    name: r.get(2)?,
                    code: r.get(3)?,
                    rgb: None,
                    source_key: source.as_ref().map(Source::key),
                    product_name: r.get(6)?,
                    product_series: r.get(7)?,
                    base_name: r.get(8)?,
                    base_code: r.get(9)?,
                    system_name: r.get(10)?,
                    increments: r.get::<_, Option<i64>>(11)?.unwrap_or(48),
                    increment_label: r.get::<_, Option<String>>(12)?.unwrap_or_else(|| "Y".into()),
                    rounding: None,
                    can,
                    components,
                    comments: r.get(13)?,
                    job_info: r.get(14)?,
                    job_location: r.get(15)?,
                    created_at: r.get(16)?,
                    modified_at: r.get(17)?,
                };
                for c in &mut f.components {
                    c.rgb = lib.colorant_rgb(source.as_ref().map(|s| s.id), &c.code)?;
                }
                // A swatch from the library colour with the same number, when there is one.
                if let Some(code) = blank(&f.code) {
                    f.rgb = lib
                        .conn()
                        .query_row(
                            "SELECT rgb FROM colors WHERE number = ?1 AND rgb IS NOT NULL ORDER BY source_id LIMIT 1",
                            [code],
                            |r| r.get(0),
                        )
                        .optional()?
                        .and_then(rgb);
                }
                let id = insert_formula(&tx, &f)?;
                tx.execute("UPDATE custom_formulas SET efb_id = ?1 WHERE id = ?2", params![efb, id])?;
                formulas += 1;
            }
        }
        tx.commit()?;
        Ok((customers, formulas))
    }

    // --- customers -------------------------------------------------------------------------

    pub fn customer_count(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT count(*) FROM customers", [], |r| r.get(0))?)
    }

    /// Customers whose details — or any of whose saved formulas — match the query.
    pub fn search_customers(&self, query: &str) -> Result<Vec<CustomerRow>> {
        let like = search::like_pattern(query);
        let mut st = self.conn.prepare_cached(
            "SELECT c.id, coalesce(nullif(trim(c.name), ''), nullif(trim(c.company), ''), '(no name)'), c.company, c.phone, c.city,
                    (SELECT count(*) FROM custom_formulas f WHERE f.customer_id = c.id)
             FROM customers c
             WHERE c.search_key LIKE ?1 ESCAPE '\\'
                OR EXISTS (SELECT 1 FROM custom_formulas f WHERE f.customer_id = c.id AND f.search_key LIKE ?1 ESCAPE '\\')
             ORDER BY lower(coalesce(nullif(trim(c.name), ''), c.company, ''))",
        )?;
        let v = st
            .query_map([like], |r| {
                Ok(CustomerRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    company: r.get(2)?,
                    phone: r.get(3)?,
                    city: r.get(4)?,
                    formula_count: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    pub fn customer(&self, id: i64) -> Result<Customer> {
        Ok(self.conn.query_row(
            "SELECT id, name, company, phone, email, address1, address2, city, state, postal_code, country, comment, created_at
             FROM customers WHERE id = ?1",
            [id],
            |r| {
                Ok(Customer {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    company: r.get(2)?,
                    phone: r.get(3)?,
                    email: r.get(4)?,
                    address1: r.get(5)?,
                    address2: r.get(6)?,
                    city: r.get(7)?,
                    state: r.get(8)?,
                    postal_code: r.get(9)?,
                    country: r.get(10)?,
                    comment: r.get(11)?,
                    created_at: r.get(12)?,
                })
            },
        )?)
    }

    /// Insert (`c.id == 0`) or update a customer; returns its id.
    pub fn save_customer(&mut self, c: &Customer) -> Result<i64> {
        let tx = self.conn.transaction()?;
        let key = customer_key(c);
        let id = if c.id == 0 {
            tx.execute(
                "INSERT INTO customers (name, company, phone, email, address1, address2, city, state, postal_code, country,
                     comment, created_at, modified_at, search_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, datetime('now', 'localtime'), datetime('now', 'localtime'), ?12)",
                params![c.name, c.company, c.phone, c.email, c.address1, c.address2, c.city, c.state, c.postal_code, c.country, c.comment, key],
            )?;
            tx.last_insert_rowid()
        } else {
            tx.execute(
                "UPDATE customers SET name = ?2, company = ?3, phone = ?4, email = ?5, address1 = ?6, address2 = ?7, city = ?8,
                     state = ?9, postal_code = ?10, country = ?11, comment = ?12, modified_at = datetime('now', 'localtime'),
                     search_key = ?13
                 WHERE id = ?1",
                params![c.id, c.name, c.company, c.phone, c.email, c.address1, c.address2, c.city, c.state, c.postal_code, c.country, c.comment, key],
            )?;
            c.id
        };
        // Formula search keys include the customer's details.
        let ids: Vec<i64> = {
            let mut st = tx.prepare("SELECT id FROM custom_formulas WHERE customer_id = ?1")?;
            let v = st.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            v
        };
        for fid in ids {
            refresh_formula_key(&tx, fid)?;
        }
        tx.commit()?;
        Ok(id)
    }

    /// Delete a customer and their saved formulas.
    pub fn delete_customer(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM customers WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Saved formulas of one customer matching `query`.
    pub fn customer_formulas(&self, customer: i64, query: &str) -> Result<Vec<CustomFormulaRow>> {
        let like = search::like_pattern(query);
        let mut st = self.conn.prepare_cached(
            "SELECT f.id, f.customer_id, coalesce(c.name, c.company), f.name, f.code, f.product_name, f.base_name,
                    coalesce(f.modified_at, f.created_at)
             FROM custom_formulas f LEFT JOIN customers c ON c.id = f.customer_id
             WHERE f.customer_id = ?1 AND f.search_key LIKE ?2 ESCAPE '\\'
             ORDER BY coalesce(f.modified_at, f.created_at) DESC, f.id DESC",
        )?;
        let v = st
            .query_map(params![customer, like], |r| {
                Ok(CustomFormulaRow {
                    id: r.get(0)?,
                    customer_id: r.get(1)?,
                    customer_name: r.get(2)?,
                    name: r.get(3)?,
                    code: r.get(4)?,
                    product_name: r.get(5)?,
                    base_name: r.get(6)?,
                    modified_at: r.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    // --- custom colour library ---------------------------------------------------------------

    pub fn custom_color_count(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT count(*) FROM custom_colors", [], |r| r.get(0))?)
    }

    /// Custom colours matching number/name `text` and (optionally) a product. An empty text
    /// with an empty product lists the whole library.
    pub fn search_custom_colors(&self, text: &str, product: &str, limit: usize) -> Result<Vec<ColorHit>> {
        let like = search::like_pattern(text);
        let plike = search::like_pattern(product);
        let norm = search::normalize(text.trim());
        let mut st = self.conn.prepare_cached(
            "SELECT c.id, c.number, c.name, c.rgb
             FROM custom_colors c
             WHERE c.search_key LIKE ?1 ESCAPE '\\'
               AND (?2 = '%%' OR EXISTS (SELECT 1 FROM custom_formulas f WHERE f.custom_color_id = c.id
                        AND lower(coalesce(f.product_name, '') || ' ' || coalesce(f.product_series, '') || ' ' || coalesce(f.base_name, ''))
                            LIKE ?2 ESCAPE '\\'))
             ORDER BY (lower(c.number) = ?3 OR lower(c.name) = ?3) DESC, c.number, c.name
             LIMIT ?4",
        )?;
        let v = st
            .query_map(params![like, plike, norm, limit as i64], |r| {
                Ok(ColorHit {
                    source_id: 0,
                    source_name: "My Colors".into(),
                    source_kind: "custom".into(),
                    id: r.get(0)?,
                    number: r.get(1)?,
                    name: r.get(2)?,
                    rgb: rgb(r.get(3)?),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    pub fn custom_color(&self, id: i64) -> Result<CustomColor> {
        Ok(self.conn.query_row("SELECT id, number, name, rgb, notes FROM custom_colors WHERE id = ?1", [id], |r| {
            Ok(CustomColor { id: r.get(0)?, number: r.get(1)?, name: r.get(2)?, rgb: rgb(r.get(3)?), notes: r.get(4)? })
        })?)
    }

    /// The product formulas of a custom colour (`product_id` = saved formula id).
    pub fn custom_color_products(&self, color: i64, product: &str) -> Result<Vec<ColorProduct>> {
        let plike = search::like_pattern(product);
        let mut st = self.conn.prepare_cached(
            "SELECT id, coalesce(product_name, '(no product)'), product_series, base_name, coalesce(base_code, ''),
                    colorant_system_name
             FROM custom_formulas
             WHERE custom_color_id = ?1
               AND lower(coalesce(product_name, '') || ' ' || coalesce(product_series, '') || ' ' || coalesce(base_name, ''))
                   LIKE ?2 ESCAPE '\\'
             ORDER BY product_name, product_series, id",
        )?;
        let v = st
            .query_map(params![color, plike], |r| {
                Ok(ColorProduct {
                    product_id: r.get(0)?,
                    product_name: r.get(1)?,
                    series: r.get(2)?,
                    base_name: r.get(3)?,
                    base_code: r.get(4)?,
                    systems: r.get::<_, Option<String>>(5)?.into_iter().collect(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// The custom colour with this number and name (case-insensitive), created if missing;
    /// its swatch is updated when given.
    pub fn ensure_custom_color(&self, number: &str, name: &str, rgb: Option<u32>) -> Result<i64> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM custom_colors WHERE lower(trim(number)) = lower(trim(?1)) AND lower(trim(name)) = lower(trim(?2))",
                params![number, name],
                |r| r.get(0),
            )
            .optional()?;
        match found {
            Some(id) => {
                if rgb.is_some() {
                    self.conn.execute("UPDATE custom_colors SET rgb = ?2 WHERE id = ?1", params![id, rgb])?;
                }
                Ok(id)
            }
            None => {
                self.conn.execute(
                    "INSERT INTO custom_colors (number, name, rgb, created_at, modified_at, search_key)
                     VALUES (?1, ?2, ?3, datetime('now', 'localtime'), datetime('now', 'localtime'), ?4)",
                    params![number.trim(), name.trim(), rgb, color_key(number, name)],
                )?;
                Ok(self.conn.last_insert_rowid())
            }
        }
    }

    /// Rename / re-swatch a custom colour.
    pub fn update_custom_color(&self, c: &CustomColor) -> Result<()> {
        self.conn.execute(
            "UPDATE custom_colors SET number = ?2, name = ?3, rgb = ?4, notes = ?5, modified_at = datetime('now', 'localtime'),
                 search_key = ?6 WHERE id = ?1",
            params![c.id, c.number.trim(), c.name.trim(), c.rgb, c.notes, color_key(&c.number, &c.name)],
        )?;
        self.conn.execute(
            "UPDATE custom_formulas SET code = ?2, name = ?3, rgb = ?4 WHERE custom_color_id = ?1",
            params![c.id, c.number.trim(), c.name.trim(), c.rgb],
        )?;
        Ok(())
    }

    /// Delete a custom colour and its formulas.
    pub fn delete_custom_color(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM custom_colors WHERE id = ?1", [id])?;
        Ok(())
    }

    // --- saved formulas ----------------------------------------------------------------------

    pub fn formula(&self, id: i64) -> Result<SavedFormula> {
        let mut f = self.conn.query_row(
            "SELECT f.id, f.customer_id, coalesce(nullif(trim(c.name), ''), c.company), f.custom_color_id, f.code, f.name, f.rgb,
                    f.source_key, f.product_name, f.product_series, f.base_name, f.base_code, f.colorant_system_name,
                    f.increments, f.increment_label, f.rounding_factor, f.can_name, f.can_units, f.can_amount,
                    f.can_amount_uom, f.comments, f.job_info, f.job_location, f.created_at, f.modified_at
             FROM custom_formulas f LEFT JOIN customers c ON c.id = f.customer_id WHERE f.id = ?1",
            [id],
            saved_formula,
        )?;
        let mut st = self.conn.prepare_cached(
            "SELECT colorant_code, rgb, units, amount_uom, amount FROM custom_formula_components
             WHERE custom_formula_id = ?1 ORDER BY sort_order",
        )?;
        f.components = st
            .query_map([id], |r| {
                Ok(Component { code: r.get(0)?, rgb: rgb(r.get(1)?), units: r.get(2)?, amount_uom: r.get(3)?, amount: r.get(4)? })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(f)
    }

    /// Insert (`f.id == None`) or replace a saved formula; returns its id.
    pub fn save_formula(&mut self, f: &SavedFormula) -> Result<i64> {
        let tx = self.conn.transaction()?;
        let id = match f.id {
            None => insert_formula(&tx, f)?,
            Some(id) => {
                let can = f.can.as_ref();
                tx.execute(
                    "UPDATE custom_formulas SET customer_id = ?2, custom_color_id = ?3, code = ?4, name = ?5, rgb = ?6,
                         source_key = ?7, product_name = ?8, product_series = ?9, base_name = ?10, base_code = ?11,
                         colorant_system_name = ?12, increments = ?13, increment_label = ?14, rounding_factor = ?15,
                         can_name = ?16, can_units = ?17, can_amount = ?18, can_amount_uom = ?19, comments = ?20,
                         job_info = ?21, job_location = ?22, modified_at = datetime('now', 'localtime')
                     WHERE id = ?1",
                    params![
                        id, f.customer_id, f.custom_color_id, f.code, f.name, f.rgb, f.source_key, f.product_name,
                        f.product_series, f.base_name, f.base_code, f.system_name, f.increments, f.increment_label,
                        f.rounding, can.map(|c| &c.name), can.map(|c| &c.units), can.map(|c| c.amount),
                        can.map(|c| c.amount_uom), f.comments, f.job_info, f.job_location
                    ],
                )?;
                tx.execute("DELETE FROM custom_formula_components WHERE custom_formula_id = ?1", [id])?;
                insert_components(&tx, id, &f.components)?;
                refresh_formula_key(&tx, id)?;
                id
            }
        };
        tx.commit()?;
        Ok(id)
    }

    /// Delete a saved formula. A custom colour left without formulas is deleted too.
    pub fn delete_formula(&self, id: i64) -> Result<()> {
        let color: Option<i64> =
            self.conn.query_row("SELECT custom_color_id FROM custom_formulas WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten();
        self.conn.execute("DELETE FROM custom_formulas WHERE id = ?1", [id])?;
        if let Some(c) = color {
            self.conn.execute(
                "DELETE FROM custom_colors WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM custom_formulas WHERE custom_color_id = ?1)",
                [c],
            )?;
        }
        Ok(())
    }

    /// The display form of a saved formula. `lib` supplies can sizes for scaling.
    pub fn doc(&self, f: &SavedFormula, lib: Option<&Db>) -> FormulaDoc {
        let (formula_can, cans) = cans_for_saved(lib, f.source_key.as_deref(), f.can.as_ref());
        let (origin_kind, origin) = match (&f.customer_name, f.custom_color_id) {
            (_, Some(_)) => ("custom".to_string(), "My Colors".to_string()),
            (Some(c), _) => ("customer".to_string(), format!("Customer · {c}")),
            (None, None) => ("customer".to_string(), "Saved formula".to_string()),
        };
        let source = f.source_key.as_deref().and_then(|k| k.split_once(':')).map(|(_, n)| n.to_string());
        FormulaDoc {
            color_number: f.code.clone().unwrap_or_default(),
            color_name: f.name.clone().unwrap_or_default(),
            rgb: f.rgb,
            origin_kind,
            origin,
            source_key: f.source_key.clone(),
            product_name: f.product_name.clone().unwrap_or_default(),
            series: f.product_series.clone().filter(|s| !s.trim().is_empty()),
            base_name: f.base_name.clone().filter(|s| !s.trim().is_empty()),
            base_code: f.base_code.clone().filter(|s| !s.trim().is_empty()),
            system_name: f.system_name.clone().unwrap_or_default(),
            increments: f.increments,
            increment_label: f.increment_label.clone(),
            rounding: f.rounding,
            formula_can,
            cans,
            components: f.components.clone(),
            comments: f.comments.clone().filter(|s| !s.trim().is_empty()).into_iter().collect(),
            job_info: f.job_info.clone().filter(|s| !s.trim().is_empty()),
            job_location: f.job_location.clone().filter(|s| !s.trim().is_empty()),
            footer: format!(
                "{}Created {} · modified {}",
                source.map(|s| format!("Based on {s} · ")).unwrap_or_default(),
                f.created_at.clone().unwrap_or_else(|| "—".into()),
                f.modified_at.clone().unwrap_or_else(|| "—".into()),
            ),
        }
    }
}

fn saved_formula(r: &Row) -> rusqlite::Result<SavedFormula> {
    let can_name: Option<String> = r.get(16)?;
    let can = match (can_name, r.get::<_, Option<String>>(17)?, r.get::<_, Option<f64>>(18)?) {
        (Some(name), Some(units), Some(amount)) => {
            Some(CanSize { id: 0, name, units, amount, amount_uom: r.get::<_, Option<i64>>(19)?.unwrap_or(1) })
        }
        _ => None,
    };
    Ok(SavedFormula {
        id: r.get(0)?,
        customer_id: r.get(1)?,
        customer_name: r.get(2)?,
        custom_color_id: r.get(3)?,
        code: r.get(4)?,
        name: r.get(5)?,
        rgb: rgb(r.get(6)?),
        source_key: r.get(7)?,
        product_name: r.get(8)?,
        product_series: r.get(9)?,
        base_name: r.get(10)?,
        base_code: r.get(11)?,
        system_name: r.get(12)?,
        increments: r.get(13)?,
        increment_label: r.get(14)?,
        rounding: r.get(15)?,
        can,
        components: Vec::new(),
        comments: r.get(20)?,
        job_info: r.get(21)?,
        job_location: r.get(22)?,
        created_at: r.get(23)?,
        modified_at: r.get(24)?,
    })
}

fn insert_formula(tx: &Connection, f: &SavedFormula) -> Result<i64> {
    let can = f.can.as_ref();
    tx.execute(
        "INSERT INTO custom_formulas (customer_id, custom_color_id, code, name, rgb, source_key, product_name, product_series,
             base_name, base_code, colorant_system_name, increments, increment_label, rounding_factor, can_name, can_units,
             can_amount, can_amount_uom, comments, job_info, job_location, created_at, modified_at, search_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21,
                 coalesce(?22, datetime('now', 'localtime')), coalesce(?23, datetime('now', 'localtime')), '')",
        params![
            f.customer_id, f.custom_color_id, f.code, f.name, f.rgb, f.source_key, f.product_name, f.product_series,
            f.base_name, f.base_code, f.system_name, f.increments, f.increment_label, f.rounding,
            can.map(|c| &c.name), can.map(|c| &c.units), can.map(|c| c.amount), can.map(|c| c.amount_uom),
            f.comments, f.job_info, f.job_location, f.created_at, f.modified_at
        ],
    )?;
    let id = tx.last_insert_rowid();
    insert_components(tx, id, &f.components)?;
    refresh_formula_key(tx, id)?;
    Ok(id)
}

fn insert_components(tx: &Connection, id: i64, comps: &[Component]) -> Result<()> {
    let mut ins = tx.prepare_cached(
        "INSERT INTO custom_formula_components (custom_formula_id, sort_order, colorant_code, units, amount_uom, amount, rgb)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for (i, c) in comps.iter().enumerate() {
        ins.execute(params![id, i as i64, c.code, c.units, c.amount_uom, c.amount, c.rgb])?;
    }
    Ok(())
}

/// Recompute a formula's search key: its own fields plus its customer's details.
fn refresh_formula_key(tx: &Connection, id: i64) -> Result<()> {
    let (fields, customer): ([Option<String>; 7], Option<i64>) = tx.query_row(
        "SELECT name, code, product_name, product_series, base_name, job_info, job_location, customer_id
         FROM custom_formulas WHERE id = ?1",
        [id],
        |r| Ok(([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?], r.get(7)?)),
    )?;
    let own = search::text_key(fields.iter().map(|s| s.as_deref()));
    let cust: String = match customer {
        Some(c) => tx.query_row("SELECT search_key FROM customers WHERE id = ?1", [c], |r| r.get(0)).optional()?.unwrap_or_default(),
        None => String::new(),
    };
    tx.execute("UPDATE custom_formulas SET search_key = ?2 WHERE id = ?1", params![id, search::join_keys([own, cust])])?;
    Ok(())
}

fn customer_key(c: &Customer) -> String {
    search::text_key([c.name.as_deref(), c.company.as_deref(), c.phone.as_deref(), c.email.as_deref(), c.city.as_deref()])
}

fn color_key(number: &str, name: &str) -> String {
    search::key_part(number.trim(), name.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> (tempdir::Dir, UserDb) {
        let d = tempdir::Dir::new();
        let db = UserDb::open(&d.0.join("user.sqlite")).unwrap();
        (d, db)
    }

    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Dir {
            pub fn new() -> Self {
                let p = std::env::temp_dir().join(format!(
                    "of-userdb-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
                ));
                std::fs::create_dir_all(&p).unwrap();
                Self(p)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    fn sample(color: Option<i64>, customer: Option<i64>) -> SavedFormula {
        SavedFormula {
            customer_id: customer,
            custom_color_id: color,
            code: Some("X-1".into()),
            name: Some("Sunset Glow".into()),
            product_name: Some("SPEEDHIDE INT".into()),
            base_name: Some("MIDTONE".into()),
            system_name: Some("FORMULAPRO TINTS".into()),
            increments: 48,
            increment_label: "Y".into(),
            can: Some(CanSize { id: 0, name: "Gallon".into(), units: "FluidOunces".into(), amount: 128.0, amount_uom: 1 }),
            components: vec![
                Component { code: "BX".into(), rgb: None, units: "FluidOunces".into(), amount_uom: 48, amount: 34.5 },
                Component { code: "WX".into(), rgb: None, units: "FluidOunces".into(), amount_uom: 48, amount: 100.0 },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn custom_library_roundtrip() {
        let (_d, mut db) = tmp();
        let color = db.ensure_custom_color("X-1", "Sunset Glow", Some(0xff8800)).unwrap();
        assert_eq!(db.ensure_custom_color("x-1 ", "sunset glow", None).unwrap(), color);
        let id = db.save_formula(&sample(Some(color), None)).unwrap();
        let hits = db.search_custom_colors("sunset", "", 50).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(db.search_custom_colors("", "speedhide", 50).unwrap().len() == 1);
        assert!(db.search_custom_colors("", "nothing", 50).unwrap().is_empty());
        let mut f = db.formula(id).unwrap();
        assert_eq!(f.components.len(), 2);
        assert_eq!(f.components[0].amount, 34.5);
        f.components.pop();
        db.save_formula(&f).unwrap();
        assert_eq!(db.formula(id).unwrap().components.len(), 1);
        let doc = db.doc(&db.formula(id).unwrap(), None);
        assert_eq!(doc.formula_can.name, "Gallon"); // matched the standard gallon
        assert_eq!(doc.cans.len(), 4);
        db.delete_formula(id).unwrap();
        assert_eq!(db.custom_color_count().unwrap(), 0);
    }

    #[test]
    fn customers_and_formulas() {
        let (_d, mut db) = tmp();
        let c = Customer { name: Some("Jane Doe".into()), phone: Some("555-0100".into()), ..Default::default() };
        let cid = db.save_customer(&c).unwrap();
        let fid = db.save_formula(&sample(None, Some(cid))).unwrap();
        assert_eq!(db.search_customers("555").unwrap().len(), 1);
        assert_eq!(db.search_customers("speedhide").unwrap().len(), 1); // via formula
        assert_eq!(db.customer_formulas(cid, "jane").unwrap().len(), 1); // customer key on formula
        let mut c = db.customer(cid).unwrap();
        c.name = Some("Jane Smith".into());
        db.save_customer(&c).unwrap();
        assert_eq!(db.customer_formulas(cid, "smith").unwrap().len(), 1);
        db.delete_customer(cid).unwrap();
        assert!(db.formula(fid).is_err());
    }
}
