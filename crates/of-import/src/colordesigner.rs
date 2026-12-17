//! X-Rite ColorDesigner formula books (`FB*.ZIP` → `formulabook.mdf`, export dir `xcd/<DB>/`).
//!
//! Model: PRODUCTLINES (Option1–4 + ProductName + BaseId) × COLORS → FORMULAS, each with
//! COLORANTQUANTITIES in a mixed unit given by DELIMITERS: Major (oz) / Minor (1/48 oz) /
//! SubMinor (1/8 of a minor) / SubSubMinor. Amounts are stored as Minor units:
//! `amount = Major·MinorUnit + Minor + SubMinor/SubMinorUnit`, `amount_uom = MinorUnit`.
//!
//! Mapping: product = distinct ProductName; product base = product line (one base each);
//! can-size ids become power-of-two bits so `available_can_sizes` works like EFB.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use of_core::search;
use rusqlite::params;

use crate::export::Table;
use crate::Importer;

pub fn import(imp: &mut Importer, dir: &Path) -> Result<()> {
    let tx = imp.tx;
    let db = dir.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
    let load = |name: &str, cols: usize| Table::load(dir, name, cols);

    let info = load("Database", 3)?;
    let info = info.rows().next().context("MATCHRITEDATABASE is empty")??;
    let book = info.s(0)?.to_string();
    let source = imp.add_source("xrite-colordesigner", &book, info.os(1), info.os(2), &db)?;

    let delim = load("Delimiters", 4)?;
    let d = delim.rows().next().context("DELIMITERS is empty")??;
    let minor = d.i(1)?;
    let sub = d.oi(2)?.unwrap_or(0);
    let subsub = d.oi(3)?.unwrap_or(0);

    tx.execute(
        "INSERT INTO colorant_systems (source_id, id, name, increments, increment_label, rounding_factor)
         VALUES (?1, 1, 'X-Rite ColorDesigner', ?2, 'Y', NULL)",
        params![source, minor],
    )?;
    let mut n = 0;
    for r in load("Colorants", 5)?.rows() {
        let r = r?;
        let id = r.i(0)?;
        tx.execute(
            "INSERT INTO colorants (source_id, id, colorant_system_id, code, sort_order, rgb) VALUES (?1, ?2, 1, ?3, ?2, ?4)",
            params![source, id, r.s(1)?, r.rgb(2)?],
        )?;
        n += 1;
    }
    let colorant_count = n;

    for r in load("CanSizes", 4)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT INTO can_sizes (source_id, id, name, units, amount, amount_uom) VALUES (?1, ?2, ?3, 'FluidOunces', ?4, 1)",
            params![source, bit(r.i(0)?)?, r.s(1)?, r.f(2)?],
        )?;
    }

    let mut base_names: HashMap<i64, String> = HashMap::new();
    for r in load("Bases", 3)?.rows() {
        let r = r?;
        base_names.insert(r.i(0)?, r.os(2).or(r.os(1)).unwrap_or("").to_string());
    }

    let mut line_mask: HashMap<i64, i64> = HashMap::new();
    for r in load("LineCanSizes", 2)?.rows() {
        let r = r?;
        *line_mask.entry(r.i(0)?).or_default() |= bit(r.i(1)?)?;
    }

    // Products: one per distinct ProductName. Option1 is a brand ("SICO FORMULAPRO") or the
    // product family; keep it as the series so the UI can show it.
    let mut products: HashMap<String, i64> = HashMap::new();
    let mut n_lines = 0;
    for r in load("ProductLines", 7)?.rows() {
        let r = r?;
        let line = r.i(0)?;
        let name = r
            .os(5)
            .map(str::to_string)
            .unwrap_or_else(|| [r.os(1), r.os(2), r.os(3), r.os(4)].into_iter().flatten().collect::<Vec<_>>().join(" "));
        let product = match products.get(&name) {
            Some(&p) => p,
            None => {
                let p = products.len() as i64 + 1;
                tx.execute(
                    "INSERT INTO products (source_id, id, name, series) VALUES (?1, ?2, ?3, ?4)",
                    params![source, p, name, r.os(1)],
                )?;
                products.insert(name, p);
                p
            }
        };
        let base = r.oi(6)?.and_then(|b| base_names.get(&b)).cloned().unwrap_or_default();
        tx.execute(
            "INSERT INTO product_bases (source_id, id, product_id, name, code, available_can_sizes, nominal_fill)
             VALUES (?1, ?2, ?3, ?4, ?4, ?5, 1.0)",
            params![source, line, product, base, line_mask.get(&line).copied().unwrap_or(0)],
        )?;
        n_lines += 1;
    }

    // Collections → colour groups.
    for r in load("Collections", 2)?.rows() {
        let r = r?;
        tx.execute(
            "INSERT INTO color_groups (source_id, id, name, type) VALUES (?1, ?2, ?3, 2)",
            params![source, r.i(0)?, r.s(1)?],
        )?;
    }

    let mut ins = tx.prepare(
        "INSERT INTO colors (source_id, id, number, name, rgb, search_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    let mut grp = tx.prepare(
        "INSERT OR IGNORE INTO color_group_colors (source_id, color_group_id, color_id) VALUES (?1, ?2, ?3)",
    )?;
    let mut n_colors = 0;
    for r in load("Colors", 4)?.rows() {
        let r = r?;
        let (number, name) = (r.os(1).unwrap_or(""), r.os(2).unwrap_or(""));
        ins.execute(params![
            source, r.i(0)?, number, name, imp.rgb_for_number(number), search::key_part(number, name)
        ])?;
        if let Some(g) = r.oi(3)? {
            grp.execute(params![source, g, r.i(0)?])?;
        }
        n_colors += 1;
    }
    drop((ins, grp));

    // Formulas.
    let mut line_product: HashMap<i64, i64> = HashMap::new();
    {
        let mut st = tx.prepare("SELECT id, product_id FROM product_bases WHERE source_id = ?1")?;
        for row in st.query_map([source], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            let (l, p) = row?;
            line_product.insert(l, p);
        }
    }
    let mut ins_f = tx.prepare(
        "INSERT INTO formulas (source_id, id, version, colorant_system_id, can_size_id) VALUES (?1, ?2, 1, 1, ?3)",
    )?;
    let mut ins_pf = tx.prepare(
        "INSERT OR IGNORE INTO product_formulas (source_id, product_id, color_id, product_base_id, formula_id, formula_version)
         VALUES (?1, ?2, ?3, ?4, ?5, 1)",
    )?;
    let mut n_formulas = 0;
    for r in load("Formulas", 4)?.rows() {
        let r = r?;
        let (id, color, can, line) = (r.i(0)?, r.i(1)?, r.i(2)?, r.i(3)?);
        let product = *line_product.get(&line).with_context(|| format!("{db}: formula {id} → unknown product line {line}"))?;
        ins_f.execute(params![source, id, bit(can)?])?;
        ins_pf.execute(params![source, product, color, line, id])?;
        n_formulas += 1;
    }
    drop((ins_f, ins_pf));

    let mut ins = tx.prepare(
        "INSERT INTO formula_components (source_id, formula_id, formula_version, colorant_id, units, amount_uom, amount)
         VALUES (?1, ?2, 1, ?3, 'FluidOunces', ?4, ?5)",
    )?;
    let mut n_q = 0;
    for r in load("Quantities", 6)?.rows() {
        let r = r?;
        let (major, mi, s, ss) = (r.f(2)?, r.f(3)?, r.f(4)?, r.f(5)?);
        let mut amount = major * minor as f64 + mi;
        if sub > 0 {
            amount += s / sub as f64;
            if subsub > 0 {
                amount += ss / (sub * subsub) as f64;
            }
        }
        if amount <= 0.0 {
            continue;
        }
        ins.execute(params![source, r.i(0)?, r.i(1)?, minor, amount])?;
        n_q += 1;
    }
    drop(ins);

    imp.count(
        format!("xcd {book}: {colorant_count} colorants, {} products / {n_lines} lines, {n_colors} colors, {n_formulas} formulas, {n_q} components", products.len()),
        n_formulas,
    );
    Ok(())
}

/// ColorDesigner can-size ids are 1-based ordinals; map to bitmask bits.
fn bit(id: i64) -> Result<i64> {
    anyhow::ensure!((1..=62).contains(&id), "can size id {id} out of range");
    Ok(1 << (id - 1))
}
