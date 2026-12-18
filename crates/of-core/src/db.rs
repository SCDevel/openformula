//! Read-only query API over the bundled `openformula.sqlite`.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Row};

use crate::model::*;
use crate::search;

pub struct Db {
    conn: Connection,
}

/// A colour search.
#[derive(Debug, Clone, Default)]
pub struct ColorQuery {
    /// Colour number / name text.
    pub text: String,
    /// Product name / series text.
    pub product: String,
    pub filter: SourceFilter,
    /// Datasets hidden in settings.
    pub exclude: Vec<i64>,
}

/// Which datasets a colour search covers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SourceFilter {
    #[default]
    All,
    Kind(String),
    Source(i64),
}

fn rgb(v: Option<i64>) -> Option<u32> {
    v.map(|v| (v & 0xff_ffff) as u32)
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
            .with_context(|| format!("open {}", path.display()))?;
        conn.execute_batch("PRAGMA query_only = ON; PRAGMA cache_size = -65536; PRAGMA mmap_size = 268435456;")?;
        Ok(Self { conn })
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    /// When the library was built, local time.
    pub fn built_at(&self) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT datetime(CAST(value AS INTEGER), 'unixepoch', 'localtime') FROM meta WHERE key = 'built_at_unix'",
                [],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn sources(&self) -> Result<Vec<Source>> {
        let mut st = self.conn.prepare_cached("SELECT id, kind, name, external_key, version FROM sources ORDER BY id")?;
        let v = st
            .query_map([], |r| {
                Ok(Source { id: r.get(0)?, kind: r.get(1)?, name: r.get(2)?, external_key: r.get(3)?, version: r.get(4)? })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    pub fn source(&self, id: i64) -> Result<Source> {
        Ok(self.conn.query_row(
            "SELECT id, kind, name, external_key, version FROM sources WHERE id = ?1",
            [id],
            |r| Ok(Source { id: r.get(0)?, kind: r.get(1)?, name: r.get(2)?, external_key: r.get(3)?, version: r.get(4)? }),
        )?)
    }

    /// FormulaPro's own source ids → library source ids.
    pub fn efb_source_ids(&self) -> Result<HashMap<i64, i64>> {
        let mut st = self.conn.prepare_cached("SELECT id, origin FROM sources WHERE kind = 'ppg-efb'")?;
        let mut ids = HashMap::new();
        for row in st.query_map([], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?)))? {
            let (id, origin) = row?;
            if let Some(efb) = origin.as_deref().and_then(|o| o.strip_prefix("EFB Source ")).and_then(|n| n.parse().ok()) {
                ids.insert(efb, id);
            }
        }
        Ok(ids)
    }

    /// (formula count, colour count) per source — for the home screen.
    pub fn source_stats(&self) -> Result<Vec<(Source, i64, i64)>> {
        let mut out = Vec::new();
        for s in self.sources()? {
            let f: i64 = self.conn.query_row("SELECT count(*) FROM formulas WHERE source_id = ?1", [s.id], |r| r.get(0))?;
            let c: i64 = self.conn.query_row("SELECT count(*) FROM colors WHERE source_id = ?1", [s.id], |r| r.get(0))?;
            out.push((s, f, c));
        }
        Ok(out)
    }

    /// EFB colour search: case/accent-insensitive substring on number~name (any language),
    /// exact number/name matches first. `product` (optional) keeps colours that have a
    /// formula in a product whose name/series contains it; `exclude` hides datasets.
    pub fn search_colors(&self, q: &ColorQuery, limit: usize) -> Result<Vec<ColorHit>> {
        let norm = search::normalize(q.text.trim());
        let product = q.product.trim();
        if norm.is_empty() && product.is_empty() {
            return Ok(Vec::new());
        }
        let like = search::like_pattern(&q.text);
        let plike = search::like_pattern(product);
        let (clause, arg): (&str, rusqlite::types::Value) = match &q.filter {
            SourceFilter::All => ("?4 IS NULL", rusqlite::types::Value::Null),
            SourceFilter::Kind(k) => ("s.kind = ?4", k.clone().into()),
            SourceFilter::Source(id) => ("s.id = ?4", (*id).into()),
        };
        let exclude = format!(",{},", q.exclude.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(","));
        let product_clause = if product.is_empty() {
            "EXISTS (SELECT 1 FROM product_formulas pf WHERE pf.source_id = c.source_id AND pf.color_id = c.id)".to_string()
        } else {
            // Resolve the (small) product table first; correlating it per colour is slow.
            let mut st = self.conn.prepare_cached(
                "SELECT (source_id << 32) | id FROM products WHERE (name || ' ' || coalesce(series, '')) LIKE ?1 ESCAPE '\\'",
            )?;
            let keys: Vec<i64> = st.query_map([&plike], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            if keys.is_empty() {
                return Ok(Vec::new());
            }
            let list = keys.iter().map(|k| k.to_string()).collect::<Vec<_>>().join(",");
            format!(
                "EXISTS (SELECT 1 FROM product_formulas pf WHERE pf.source_id = c.source_id AND pf.color_id = c.id
                          AND ((pf.source_id << 32) | pf.product_id) IN ({list}))"
            )
        };
        let sql = format!(
            "SELECT c.source_id, s.name, s.kind, c.id, c.number, c.name, c.rgb,
                    CASE WHEN lower(c.number) = ?2 OR lower(c.name) = ?2 THEN 0
                         WHEN c.search_key LIKE ?5 ESCAPE '\\' THEN 1 ELSE 2 END AS rank
             FROM colors c JOIN sources s ON s.id = c.source_id
             WHERE c.search_key LIKE ?1 ESCAPE '\\' AND ({clause})
               AND instr(?6, ',' || s.id || ',') = 0
               AND {product_clause}
             ORDER BY rank, c.number, c.name, s.id
             LIMIT ?3"
        );
        // rank 1: key starts with the query (number prefix)
        let prefix = format!("{}%", &like[1..]);
        let mut st = self.conn.prepare(&sql)?;
        let v = st
            .query_map(params![like, norm, limit as i64, arg, prefix, exclude], |r| {
                Ok(ColorHit {
                    source_id: r.get(0)?,
                    source_name: r.get(1)?,
                    source_kind: r.get(2)?,
                    id: r.get(3)?,
                    number: r.get(4)?,
                    name: r.get(5)?,
                    rgb: rgb(r.get(6)?),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    pub fn color(&self, source: i64, id: i64) -> Result<ColorHit> {
        Ok(self.conn.query_row(
            "SELECT c.source_id, s.name, s.kind, c.id, c.number, c.name, c.rgb
             FROM colors c JOIN sources s ON s.id = c.source_id WHERE c.source_id = ?1 AND c.id = ?2",
            [source, id],
            |r| {
                Ok(ColorHit {
                    source_id: r.get(0)?,
                    source_name: r.get(1)?,
                    source_kind: r.get(2)?,
                    id: r.get(3)?,
                    number: r.get(4)?,
                    name: r.get(5)?,
                    rgb: rgb(r.get(6)?),
                })
            },
        )?)
    }

    /// Products (with base) that have a formula for this colour, optionally only those whose
    /// name/series contains `product`.
    pub fn products_for_color(&self, source: i64, color: i64, product: &str) -> Result<Vec<ColorProduct>> {
        let mut st = self.conn.prepare_cached(
            "SELECT p.id, p.name, p.series, b.name, b.code, group_concat(DISTINCT cs.name)
             FROM product_formulas pf
             JOIN products p ON p.source_id = pf.source_id AND p.id = pf.product_id
             JOIN product_bases b ON b.source_id = pf.source_id AND b.id = pf.product_base_id
             JOIN formulas f ON f.source_id = pf.source_id AND f.id = pf.formula_id AND f.version = pf.formula_version
             LEFT JOIN colorant_systems cs ON cs.source_id = f.source_id AND cs.id = f.colorant_system_id
             WHERE pf.source_id = ?1 AND pf.color_id = ?2
               AND (p.name || ' ' || coalesce(p.series, '')) LIKE ?3 ESCAPE '\\'
             GROUP BY p.id
             ORDER BY p.name, p.series",
        )?;
        let v = st
            .query_map(params![source, color, search::like_pattern(product.trim())], |r| {
                let systems: Option<String> = r.get(5)?;
                Ok(ColorProduct {
                    product_id: r.get(0)?,
                    product_name: r.get(1)?,
                    series: r.get(2)?,
                    base_name: r.get(3)?,
                    base_code: r.get(4)?,
                    systems: systems.map(|s| s.split(',').map(str::to_string).collect()).unwrap_or_default(),
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    fn colorant_system(&self, source: i64, id: i64) -> Result<ColorantSystem> {
        Ok(self.conn.query_row(
            "SELECT id, name, increments, increment_label, rounding_factor FROM colorant_systems WHERE source_id = ?1 AND id = ?2",
            [source, id],
            |r| {
                Ok(ColorantSystem {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    increments: r.get(2)?,
                    increment_label: r.get(3)?,
                    rounding_factor: r.get(4)?,
                })
            },
        )?)
    }

    fn can_sizes(&self, source: i64) -> Result<Vec<CanSize>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, name, units, amount, amount_uom FROM can_sizes WHERE source_id = ?1",
        )?;
        let mut v: Vec<CanSize> = st
            .query_map([source], can_size)?
            .collect::<rusqlite::Result<_>>()?;
        v.sort_by(|a, b| a.ml().total_cmp(&b.ml()));
        Ok(v)
    }

    fn config_i64(&self, source: i64, key: &str) -> Result<Option<i64>> {
        let v: Option<String> = self
            .conn
            .query_row("SELECT value FROM source_config WHERE source_id = ?1 AND key = ?2", params![source, key], |r| r.get(0))
            .optional()?;
        Ok(v.and_then(|s| s.trim().parse().ok()))
    }

    /// The default can size id for a source (EFB `DefaultCanSize`), if configured.
    pub fn default_can(&self, source: i64) -> Result<Option<i64>> {
        self.config_i64(source, "DefaultCanSize")
    }

    /// The formula for colour × product, in the requested colorant system (or the default:
    /// lowest system id present), newest version.
    pub fn formula(&self, source: i64, color: i64, product: i64, system: Option<i64>) -> Result<Option<FormulaView>> {
        let mut st = self.conn.prepare_cached(
            "SELECT pf.product_base_id, f.id, f.version, f.colorant_system_id, f.can_size_id, f.notes
             FROM product_formulas pf
             JOIN formulas f ON f.source_id = pf.source_id AND f.id = pf.formula_id AND f.version = pf.formula_version
             WHERE pf.source_id = ?1 AND pf.color_id = ?2 AND pf.product_id = ?3
             ORDER BY f.colorant_system_id, f.version DESC",
        )?;
        let rows: Vec<(i64, i64, i64, i64, i64, Option<String>)> = st
            .query_map([source, color, product], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
            .collect::<rusqlite::Result<_>>()?;
        if rows.is_empty() {
            return Ok(None);
        }
        let mut system_ids: Vec<i64> = rows.iter().map(|r| r.3).collect();
        system_ids.dedup();
        let chosen = system.filter(|s| system_ids.contains(s)).unwrap_or(system_ids[0]);
        let (base_id, fid, ver, cs, can_id, notes) = rows.into_iter().find(|r| r.3 == chosen).expect("chosen system present");

        let (product_name, series): (String, Option<String>) = self.conn.query_row(
            "SELECT name, series FROM products WHERE source_id = ?1 AND id = ?2",
            [source, product],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (base_name, base_code, mask): (Option<String>, String, i64) = self.conn.query_row(
            "SELECT name, code, available_can_sizes FROM product_bases WHERE source_id = ?1 AND id = ?2",
            [source, base_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;

        let all_cans = self.can_sizes(source)?;
        let formula_can = all_cans
            .iter()
            .find(|c| c.id == can_id)
            .cloned()
            .with_context(|| format!("formula {fid}: unknown can size {can_id}"))?;
        let enabled = self.config_i64(source, "AvailableCanSizesFlag")?.unwrap_or(-1);
        let mut cans: Vec<CanSize> = all_cans
            .into_iter()
            .filter(|c| c.id == can_id || (mask & c.id != 0 && enabled & c.id != 0 && c.amount > 0.0))
            .collect();
        if formula_can.amount <= 0.0 {
            cans.retain(|c| c.id == can_id); // unknown volume: can't scale
        }

        let mut st = self.conn.prepare_cached(
            "SELECT co.code, co.rgb, fc.units, fc.amount_uom, fc.amount
             FROM formula_components fc
             JOIN colorants co ON co.source_id = fc.source_id AND co.id = fc.colorant_id
             WHERE fc.source_id = ?1 AND fc.formula_id = ?2 AND fc.formula_version = ?3
             ORDER BY co.sort_order, co.code",
        )?;
        let components = st
            .query_map([source, fid, ver], |r| {
                Ok(Component { code: r.get(0)?, rgb: rgb(r.get(1)?), units: r.get(2)?, amount_uom: r.get(3)?, amount: r.get(4)? })
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut st = self.conn.prepare_cached(
            "SELECT c.text FROM formula_comments fc JOIN comments c ON c.source_id = fc.source_id AND c.id = fc.comment_id
             WHERE fc.source_id = ?1 AND fc.formula_id = ?2 AND fc.formula_version = ?3",
        )?;
        let comments = st.query_map([source, fid, ver], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;

        let systems = system_ids.iter().map(|&id| self.colorant_system(source, id)).collect::<Result<_>>()?;
        Ok(Some(FormulaView {
            source: self.source(source)?,
            color: self.color(source, color)?,
            product_name,
            series,
            base_name,
            base_code,
            formula_id: fid,
            formula_version: ver,
            system: self.colorant_system(source, cs)?,
            systems,
            formula_can,
            cans,
            components,
            comments,
            notes,
        }))
    }

    // --- editing / saved-formula support ------------------------------------------------

    /// The source with this [`Source::key`].
    pub fn source_by_key(&self, key: &str) -> Result<Option<Source>> {
        Ok(self.sources()?.into_iter().find(|s| s.key() == key))
    }

    /// Colorant systems of a source, by id.
    pub fn colorant_systems(&self, source: i64) -> Result<Vec<ColorantSystem>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, name, increments, increment_label, rounding_factor FROM colorant_systems
             WHERE source_id = ?1 ORDER BY id",
        )?;
        let v = st
            .query_map([source], |r| {
                Ok(ColorantSystem {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    increments: r.get(2)?,
                    increment_label: r.get(3)?,
                    rounding_factor: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// Colorants of a system in display order: (code, swatch).
    pub fn colorants(&self, source: i64, system: i64) -> Result<Vec<(String, Option<u32>)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT code, rgb FROM colorants WHERE source_id = ?1 AND colorant_system_id = ?2 ORDER BY sort_order, code",
        )?;
        let v = st.query_map([source, system], |r| Ok((r.get(0)?, rgb(r.get(1)?))))?.collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// A swatch for a colorant code: from `source` if given, else from any dataset.
    pub fn colorant_rgb(&self, source: Option<i64>, code: &str) -> Result<Option<u32>> {
        let v: Option<Option<i64>> = self
            .conn
            .query_row(
                "SELECT rgb FROM colorants WHERE upper(code) = upper(?2) AND rgb IS NOT NULL
                 ORDER BY (source_id = ?1) DESC LIMIT 1",
                params![source, code],
                |r| r.get(0),
            )
            .optional()?;
        Ok(rgb(v.flatten()))
    }

    /// Cans a source sells (EFB: enabled by `AvailableCanSizesFlag`), smallest first, with
    /// a known volume.
    pub fn library_cans(&self, source: i64) -> Result<Vec<CanSize>> {
        let enabled = self.config_i64(source, "AvailableCanSizesFlag")?.unwrap_or(-1);
        Ok(self.can_sizes(source)?.into_iter().filter(|c| enabled & c.id != 0 && c.amount > 0.0).collect())
    }

    /// A can of `source` by its EFB id.
    pub fn can(&self, source: i64, id: i64) -> Result<Option<CanSize>> {
        Ok(self.can_sizes(source)?.into_iter().find(|c| c.id == id))
    }

    /// The first PPG dataset (the default for new formulas).
    pub fn default_source(&self) -> Result<Option<Source>> {
        let all = self.sources()?;
        Ok(all.iter().find(|s| s.kind == "ppg-efb").or(all.first()).cloned())
    }

    /// Whether this library still carries FormulaPro customer files (seed for the user DB).
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }
}

impl FormulaView {
    /// The display/print/edit form of this library formula.
    pub fn to_doc(&self) -> FormulaDoc {
        FormulaDoc {
            color_number: self.color.number.clone(),
            color_name: self.color.name.clone(),
            rgb: self.color.rgb,
            origin_kind: self.source.kind.clone(),
            origin: format!("{} · {}", self.source.kind_label(), self.source.name),
            source_key: Some(self.source.key()),
            product_name: self.product_name.clone(),
            series: self.series.clone(),
            base_name: self.base_name.clone(),
            base_code: (!self.base_code.is_empty()).then(|| self.base_code.clone()),
            system_name: self.system.name.clone(),
            increments: self.system.increments,
            increment_label: self.system.increment_label.clone(),
            rounding: self.system.rounding_factor,
            formula_can: self.formula_can.clone(),
            cans: self.cans.clone(),
            components: self.components.clone(),
            comments: self.comments.iter().cloned().chain(self.notes.clone()).collect(),
            job_info: None,
            job_location: None,
            footer: format!("Formula #{} v{} · {}", self.formula_id, self.formula_version, self.system.name),
        }
    }
}

/// Cans to offer for a saved formula: the library cans of its dataset when it still exists,
/// else common US sizes. The saved can is matched by volume, or added.
pub fn cans_for_saved(lib: Option<&Db>, source_key: Option<&str>, can: Option<&CanSize>) -> (CanSize, Vec<CanSize>) {
    let mut cans: Vec<CanSize> = lib
        .zip(source_key)
        .and_then(|(db, key)| db.source_by_key(key).ok().flatten().map(|s| (db, s)))
        .and_then(|(db, s)| db.library_cans(s.id).ok())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(standard_cans);
    let Some(can) = can.filter(|c| c.amount > 0.0) else {
        let unknown = CanSize { id: 0, name: "As entered".into(), units: "FluidOunces".into(), amount: 0.0, amount_uom: 1 };
        return (unknown.clone(), vec![unknown]);
    };
    let ml = can.ml();
    if let Some(c) = cans.iter().find(|c| (c.ml() - ml).abs() <= ml * 0.005) {
        return (c.clone(), cans);
    }
    let mut own = can.clone();
    own.id = 0;
    cans.push(own.clone());
    cans.sort_by(|a, b| a.ml().total_cmp(&b.ml()));
    (own, cans)
}

/// Common US can sizes (ids < 0), used when a saved formula's dataset is unknown.
pub fn standard_cans() -> Vec<CanSize> {
    [("Pint", 16.0), ("Quart", 32.0), ("Gallon", 128.0), ("5 Gallons", 640.0)]
        .into_iter()
        .enumerate()
        .map(|(i, (n, oz))| CanSize { id: -(i as i64) - 1, name: n.into(), units: "FluidOunces".into(), amount: oz, amount_uom: 1 })
        .collect()
}

fn can_size(r: &Row) -> rusqlite::Result<CanSize> {
    Ok(CanSize { id: r.get(0)?, name: r.get(1)?, units: r.get(2)?, amount: r.get(3)?, amount_uom: r.get(4)? })
}
