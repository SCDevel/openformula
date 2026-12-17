//! PPG EFB / FormulaPro `FormulaData` (export dir `efb/`). See `docs/efb-data-model.md`.
//!
//! EFB is already close to OpenFormula's schema; the importer mostly renames. Colorant
//! systems, colorants and can sizes are global in EFB and are copied into every source.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use of_core::search;
use rusqlite::params;

use crate::export::Table;
use crate::Importer;

pub fn import(imp: &mut Importer, dir: &Path) -> Result<()> {
    let tx = imp.tx;
    let load = |name: &str, cols: usize| Table::load(dir, name, cols);

    // --- sources & global reference data ---------------------------------------------
    for r in load("Source", 3)?.rows() {
        let r = r?;
        let efb_id = r.i(0)?;
        let name = format!("PPG {}", r.s(1)?);
        let id = imp.add_source("ppg-efb", &name, r.os(2), None, &format!("EFB Source {efb_id}"))?;
        imp.efb_sources.insert(efb_id, id);
    }
    let sources = imp.efb_sources.clone();
    let src = |efb: i64| sources.get(&efb).copied().with_context(|| format!("unknown EFB SourceId {efb}"));
    let all: Vec<i64> = sources.values().copied().collect();
    imp.count("efb sources", all.len());

    let mut n = 0;
    for r in load("Configuration", 3)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT INTO source_config (source_id, key, value) VALUES (?1, ?2, ?3)",
            params![src(r.i(0)?)?, r.s(1)?, r.os(2).unwrap_or("")],
        )?;
        n += 1;
    }
    imp.count("efb source_config", n);

    for r in load("Language", 3)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT OR IGNORE INTO languages (id, name, culture) VALUES (?1, ?2, ?3)",
            params![r.i(0)?, r.s(1)?, r.s(2)?],
        )?;
    }

    let mut increments: HashMap<i64, i64> = HashMap::new();
    let mut n = 0;
    for r in load("ColorantSystem", 6)?.rows() {
        let r = r?;
        increments.insert(r.i(0)?, r.i(2)?);
        for &s in &all {
            tx.execute(
                "INSERT INTO colorant_systems (source_id, id, name, increments, increment_label, rounding_factor)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![s, r.i(0)?, r.s(1)?, r.i(2)?, r.os(3).unwrap_or(""), r.of(5)?],
            )?;
        }
        n += 1;
    }
    imp.count("efb colorant_systems", n);

    let mut n = 0;
    for r in load("Colorant", 9)?.rows() {
        let r = r?;
        for &s in &all {
            tx.execute(
                "INSERT INTO colorants (source_id, id, colorant_system_id, code, sort_order, rgb)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![s, r.i(0)?, r.i(1)?, r.s(2)?, r.i(3)?, r.rgb(6)?],
            )?;
        }
        n += 1;
    }
    imp.count("efb colorants", n);

    let mut n = 0;
    for r in load("CanSize", 5)?.rows() {
        let r = r?;
        for &s in &all {
            tx.execute(
                "INSERT INTO can_sizes (source_id, id, name, units, amount, amount_uom) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![s, r.i(0)?, r.s(1)?, r.s(2)?, r.f(4)?, r.i(3)?],
            )?;
        }
        n += 1;
    }
    imp.count("efb can_sizes", n);

    for r in load("CanSizeLabel", 3)?.rows() {
        let r = r?;
        for &s in &all {
            imp.label(s, "can_size", r.i(0)?, r.i(1)?, r.os(2), None)?;
        }
    }

    // --- products --------------------------------------------------------------------
    let mut n = 0;
    for r in load("Product", 4)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT INTO products (source_id, id, name, series) VALUES (?1, ?2, ?3, ?4)",
            params![src(r.i(0)?)?, r.i(1)?, r.s(2)?, r.os(3)],
        )?;
        n += 1;
    }
    imp.count("efb products", n);

    for r in load("ProductLabel", 5)?.rows() {
        let r = r?;
        imp.label(src(r.i(0)?)?, "product", r.i(1)?, r.i(2)?, r.os(3), r.os(4))?;
    }

    for r in load("ProductGroup", 4)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT INTO product_groups (source_id, id, name, type) VALUES (?1, ?2, ?3, ?4)",
            params![src(r.i(0)?)?, r.i(1)?, r.s(2)?, r.i(3)?],
        )?;
    }
    for r in load("ProductGroupProduct", 3)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT INTO product_group_products (source_id, product_group_id, product_id) VALUES (?1, ?2, ?3)",
            params![src(r.i(0)?)?, r.i(1)?, r.i(2)?],
        )?;
    }

    let mut n = 0;
    for r in load("ProductBase", 10)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT INTO product_bases (source_id, id, product_id, name, code, code_b, available_can_sizes,
                                        nominal_fill, min_fill, max_fill)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                src(r.i(0)?)?, r.i(1)?, r.i(2)?, r.os(3), r.s(4)?, r.os(5), r.i(6)?,
                r.f(7)?, r.of(8)?, r.of(9)?
            ],
        )?;
        n += 1;
    }
    imp.count("efb product_bases", n);

    for r in load("ProductBaseLabel", 4)?.rows() {
        let r = r?;
        imp.label(src(r.i(0)?)?, "product_base", r.i(1)?, r.i(2)?, r.os(3), None)?;
    }

    // --- colours ---------------------------------------------------------------------
    for r in load("ColorGroup", 4)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT INTO color_groups (source_id, id, name, type) VALUES (?1, ?2, ?3, ?4)",
            params![src(r.i(0)?)?, r.i(1)?, r.s(2)?, r.i(3)?],
        )?;
    }
    for r in load("ColorGroupLabel", 4)?.rows() {
        let r = r?;
        imp.label(src(r.i(0)?)?, "color_group", r.i(1)?, r.i(2)?, r.os(3), None)?;
    }

    let mut rgb: HashMap<(i64, i64), i64> = HashMap::new();
    for r in load("ColorStandard", 5)?.rows() {
        let r = r?;
        if let Some(v) = r.rgb(2)? {
            rgb.insert((r.i(0)?, r.i(1)?), v);
        }
    }
    let mut lab: HashMap<(i64, i64), (f64, f64, f64)> = HashMap::new();
    for r in load("ColorStandardLab", 5)?.rows() {
        let r = r?;
        if let (Some(l), Some(a), Some(b)) = (r.of(2)?, r.of(3)?, r.of(4)?) {
            lab.insert((r.i(0)?, r.i(1)?), (l, a, b));
        }
    }

    // Localized colour names → labels, and extra search-key lines.
    let mut label_keys: HashMap<(i64, i64), Vec<String>> = HashMap::new();
    for r in load("ColorLabel", 5)?.rows() {
        let r = r?;
        let (s, id) = (r.i(0)?, r.i(1)?);
        imp.label(src(s)?, "color", id, r.i(2)?, r.os(4), r.os(3))?;
        label_keys
            .entry((s, id))
            .or_default()
            .push(search::key_part(r.os(3).unwrap_or(""), r.os(4).unwrap_or("")));
    }

    let mut ins = tx.prepare(
        "INSERT INTO colors (source_id, id, number, name, is_competitor, rgb, lab_l, lab_a, lab_b, search_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
    )?;
    let mut n = 0;
    for r in load("Color", 6)?.rows() {
        let r = r?;
        let (s, id) = (r.i(0)?, r.i(1)?);
        let (number, name) = (r.os(2).unwrap_or(""), r.os(3).unwrap_or(""));
        let std_key = (s, r.i(5)?);
        let l = lab.get(&std_key);
        let key = search::join_keys(
            std::iter::once(search::key_part(number, name)).chain(label_keys.remove(&(s, id)).into_iter().flatten()),
        );
        ins.execute(params![
            src(s)?, id, number, name, r.i(4)?, rgb.get(&std_key),
            l.map(|v| v.0), l.map(|v| v.1), l.map(|v| v.2), key
        ])?;
        n += 1;
    }
    drop(ins);
    imp.count("efb colors", n);

    let mut ins = tx.prepare("INSERT INTO color_group_colors (source_id, color_group_id, color_id) VALUES (?1, ?2, ?3)")?;
    for r in load("ColorGroupColor", 3)?.rows() {
        let r = r?;
        ins.execute(params![src(r.i(0)?)?, r.i(1)?, r.i(2)?])?;
    }
    drop(ins);

    // --- formulas --------------------------------------------------------------------
    let mut formula_cs: HashMap<(i64, i64, i64), i64> = HashMap::new();
    let mut ins = tx.prepare(
        "INSERT INTO formulas (source_id, id, version, colorant_system_id, can_size_id, notes) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    let mut n = 0;
    for r in load("Formula", 7)?.rows() {
        let r = r?;
        let (s, id, ver, cs) = (r.i(0)?, r.i(1)?, r.i(2)?, r.i(3)?);
        formula_cs.insert((s, id, ver), cs);
        ins.execute(params![src(s)?, id, ver, cs, r.i(4)?, r.os(6)])?;
        n += 1;
    }
    drop(ins);
    imp.count("efb formulas", n);

    let mut ins = tx.prepare(
        "INSERT INTO formula_components (source_id, formula_id, formula_version, colorant_id, units, amount_uom, amount)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    let mut n = 0;
    let mut issues = Vec::new();
    for r in load("FormulaComponent", 8)?.rows() {
        let r = r?;
        let (s, comp, fid, ver, colorant) = (r.i(0)?, r.i(1)?, r.i(2)?, r.i(3)?, r.i(4)?);
        let uom = r.i(6)?;
        let Some(amount) = r.of(7)? else {
            issues.push((src(s)?, comp, format!("formula {fid}@{ver}: NULL amount, skipped")));
            continue;
        };
        if let Some(&inc) = formula_cs.get(&(s, fid, ver)).and_then(|cs| increments.get(cs)) {
            if inc != uom {
                issues.push((
                    src(s)?,
                    comp,
                    format!("formula {fid}@{ver} colorant {colorant}: AmountUOM {uom} ≠ increments {inc} (amount {amount}); kept as stored"),
                ));
            }
        }
        ins.execute(params![src(s)?, fid, ver, colorant, r.s(5)?, uom, amount])?;
        n += 1;
    }
    drop(ins);
    imp.count("efb formula_components", n);
    for (s, id, msg) in issues {
        imp.issue(s, "formula_component", id, msg)?;
    }

    let mut ins = tx.prepare(
        "INSERT OR IGNORE INTO product_formulas (source_id, product_id, color_id, product_base_id, formula_id, formula_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    let mut n = 0;
    for r in load("ProductFormula", 7)?.rows() {
        let r = r?;
        n += ins.execute(params![src(r.i(0)?)?, r.i(1)?, r.i(2)?, r.i(3)?, r.i(5)?, r.i(6)?])?;
    }
    drop(ins);
    imp.count("efb product_formulas", n);

    for r in load("Comment", 3)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT INTO comments (source_id, id, text) VALUES (?1, ?2, ?3)",
            params![src(r.i(0)?)?, r.i(1)?, r.os(2).unwrap_or("")],
        )?;
    }
    for r in load("CommentLabel", 4)?.rows() {
        let r = r?;
        imp.label(src(r.i(0)?)?, "comment", r.i(1)?, r.i(2)?, r.os(3), None)?;
    }
    for r in load("FormulaComment", 4)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT OR IGNORE INTO formula_comments (source_id, formula_id, formula_version, comment_id) VALUES (?1, ?2, ?3, ?4)",
            params![src(r.i(0)?)?, r.i(1)?, r.i(2)?, r.i(3)?],
        )?;
    }
    Ok(())
}
