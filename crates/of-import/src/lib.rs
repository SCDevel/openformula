//! of-import — importers that load external formula datasets into OpenFormula's canonical
//! SQLite store (`docs/schema.sql`).
//!
//! Each importer reads one dataset's tables ([`export::Tables`]) and writes into a shared
//! [`Importer`] (one SQLite transaction). The tables come from the shop's own files ([`shop`],
//! read by [`mssql_file`]) or from a text export made by `tools/sql/export.sh`:
//!
//! | module            | dataset                                           | source kind            |
//! |-------------------|---------------------------------------------------|------------------------|
//! | [`efb`]           | PPG EFB / FormulaPro `FormulaData`                | `ppg-efb`              |
//! | [`customers`]     | PPG EFB `CustomerData` (customers, custom formulas)| —                     |
//! | [`fm_colorpro`]   | X-Rite FM ColorPro brand DBs (`FM_DATA_*`)        | `xrite-fm-colorpro`    |
//! | [`colordesigner`] | X-Rite ColorDesigner formula books (`FB*.ZIP`)    | `xrite-colordesigner`  |
//!
//! Format notes for every dataset: `docs/efb-data-model.md`, `docs/xrite-formats.md`.

pub mod build;
pub mod cansize;
pub mod colordesigner;
pub mod customers;
pub mod efb;
pub mod export;
pub mod fm_colorpro;
pub mod mssql_file;
pub mod shop;

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{params, Transaction};

/// Shared state for one import run: the open transaction plus lookups that later
/// importers reuse (EFB source ids, swatch colours to borrow).
pub struct Importer<'t, 'c> {
    pub tx: &'t Transaction<'c>,
    /// (label, rows) in import order, for the end-of-run report.
    pub counts: Vec<(String, usize)>,
    pub issues: usize,
    /// What was left out, in words for the person.
    pub notes: Vec<String>,
    next_source: i64,
    /// EFB `Source.Id` → OpenFormula `sources.id` (needed by the customer importer).
    pub efb_sources: HashMap<i64, i64>,
    /// Colorant code → 0xRRGGBB, learned from datasets that have colorant colours.
    /// X-Rite FM ColorPro has none, but uses the same PPG tint codes (BX…WX).
    pub colorant_rgb: HashMap<String, i64>,
    /// Normalized colour number → 0xRRGGBB from PPG colour standards, so X-Rite colours
    /// (which carry no RGB) still get a swatch when the same colour number exists.
    pub color_rgb_by_number: HashMap<String, i64>,
}

impl<'t, 'c> Importer<'t, 'c> {
    /// An importer for an empty library.
    pub fn new(tx: &'t Transaction<'c>) -> Self {
        Self {
            tx,
            counts: Vec::new(),
            issues: 0,
            notes: Vec::new(),
            next_source: 1,
            efb_sources: HashMap::new(),
            colorant_rgb: HashMap::new(),
            color_rgb_by_number: HashMap::new(),
        }
    }

    /// An importer that adds to the library already in `tx`.
    pub fn adding(tx: &'t Transaction<'c>) -> Result<Self> {
        let last: i64 = tx.query_row("SELECT coalesce(max(id), 0) FROM sources", [], |r| r.get(0))?;
        let mut imp = Self { next_source: last + 1, ..Self::new(tx) };
        imp.learn_swatches()?;
        Ok(imp)
    }

    /// Register a dataset and return its new `sources.id`.
    pub fn add_source(
        &mut self,
        kind: &str,
        name: &str,
        external_key: Option<&str>,
        version: Option<&str>,
        origin: &str,
    ) -> Result<i64> {
        let id = self.next_source;
        self.next_source += 1;
        self.tx.execute(
            "INSERT INTO sources (id, kind, name, external_key, version, origin) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![id, kind, name, external_key, version, origin],
        )?;
        Ok(id)
    }

    pub fn count(&mut self, label: impl Into<String>, n: usize) {
        let label = label.into();
        tracing::info!("{label}: {n}");
        self.counts.push((label, n));
    }

    pub fn issue(&mut self, source: i64, entity: &str, id: impl ToString, msg: impl Into<String>) -> Result<()> {
        self.tx
            .prepare_cached("INSERT INTO import_issues (source_id, entity, entity_id, issue) VALUES (?1, ?2, ?3, ?4)")?
            .execute(params![source, entity, id.to_string(), msg.into()])?;
        self.issues += 1;
        Ok(())
    }

    /// Import one dataset; on failure take back what it wrote, note it, and go on.
    pub fn attempt(&mut self, label: &str, import: impl FnOnce(&mut Self) -> Result<()>) -> Result<bool> {
        let (next_source, counts, issues) = (self.next_source, self.counts.len(), self.issues);
        self.tx.execute_batch("SAVEPOINT dataset")?;
        let failed = import(self).err();
        if let Some(e) = &failed {
            self.tx.execute_batch("ROLLBACK TO dataset")?;
            self.next_source = next_source;
            self.counts.truncate(counts);
            self.issues = issues;
            self.issue(0, "dataset", label, format!("{e:#}"))?;
            self.notes.push(format!("{label} was not imported: {e:#}"));
        }
        self.tx.execute_batch("RELEASE dataset")?;
        Ok(failed.is_none())
    }

    /// Insert/replace a localized label (`labels` table).
    pub fn label(
        &self,
        source: i64,
        entity: &str,
        id: i64,
        language: i64,
        name: Option<&str>,
        number: Option<&str>,
    ) -> Result<()> {
        self.tx
            .prepare_cached(
                "INSERT OR REPLACE INTO labels (source_id, entity, id, language_id, name, number) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![source, entity, id, language, name, number])?;
        Ok(())
    }

    /// Swatch for an X-Rite colour number, borrowed from PPG colour standards.
    pub fn rgb_for_number(&self, number: &str) -> Option<i64> {
        self.color_rgb_by_number.get(&number_key(number)).copied()
    }

    /// Fill [`Self::colorant_rgb`] and [`Self::color_rgb_by_number`] from what is imported so far.
    pub fn learn_swatches(&mut self) -> Result<()> {
        let mut st = self.tx.prepare("SELECT code, rgb FROM colorants WHERE rgb IS NOT NULL")?;
        for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (code, rgb) = row?;
            self.colorant_rgb.entry(code.trim().to_uppercase()).or_insert(rgb);
        }
        let mut st = self.tx.prepare("SELECT number, rgb FROM colors WHERE rgb IS NOT NULL")?;
        for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))? {
            let (number, rgb) = row?;
            self.color_rgb_by_number.entry(number_key(&number)).or_insert(rgb);
        }
        Ok(())
    }

    /// Give X-Rite colours and tints that were imported before FormulaPro the swatches they would
    /// have had if FormulaPro had come first.
    pub fn fill_swatches(&mut self) -> Result<()> {
        self.learn_swatches()?;
        let missing = |sql: &str| -> Result<Vec<(i64, i64, String)>> {
            let mut st = self.tx.prepare(sql)?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        };
        let colors = missing(
            "SELECT c.source_id, c.id, c.number FROM colors c JOIN sources s ON s.id = c.source_id
             WHERE c.rgb IS NULL AND c.number IS NOT NULL AND s.kind LIKE 'xrite-%'",
        )?;
        let mut set = self.tx.prepare("UPDATE colors SET rgb = ?3 WHERE source_id = ?1 AND id = ?2")?;
        for (source, id, number) in colors {
            if let Some(rgb) = self.rgb_for_number(&number) {
                set.execute(params![source, id, rgb])?;
            }
        }
        let colorants = missing(
            "SELECT c.source_id, c.id, c.code FROM colorants c JOIN sources s ON s.id = c.source_id
             WHERE c.rgb IS NULL AND s.kind = 'xrite-fm-colorpro'",
        )?;
        let mut set = self.tx.prepare("UPDATE colorants SET rgb = ?3 WHERE source_id = ?1 AND id = ?2")?;
        for (source, id, code) in colorants {
            if let Some(rgb) = self.colorant_rgb.get(&code.to_uppercase()) {
                set.execute(params![source, id, rgb])?;
            }
        }
        Ok(())
    }
}

/// Colour numbers are compared case-insensitively with whitespace removed.
pub fn number_key(number: &str) -> String {
    number.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_uppercase).collect()
}
