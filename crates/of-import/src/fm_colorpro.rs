//! X-Rite FM ColorPro brand databases (`FM_DATA_*.mdf`, export dir `fm/<DB>/`).
//!
//! Each database is one brand. A formula is a row of up to ten free-text keys whose meaning
//! is given by `tblKeyInfo` ("Color Number", "Product", "Finish", "Color Name", "Base", …),
//! plus an ingredient list with amounts as text in the format from `tblParsingInfo`:
//! `"2Y34"` = 2 oz + 34 shots (48 shots/oz), `"4Y"` = 4 oz, `"14"` = 14 shots, `".5"` = half a
//! shot. (Verified against the same formulas in ColorDesigner book FB2198.)
//!
//! The keys are normalized into products (Product + Finish), bases (per product), and
//! colours (Number + Name); amounts are stored as shots (`amount_uom` = shots per unit).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use of_core::search;
use rusqlite::params;

use crate::cansize::parse_volume;
use crate::export::Table;
use crate::Importer;

const FRENCH: i64 = 12;

#[derive(Default)]
struct Roles {
    number: Option<usize>,
    name: Option<usize>,
    name_fr: Option<usize>,
    product: Option<usize>,
    finish: Option<usize>,
    bases: Vec<usize>,
}

pub fn import(imp: &mut Importer, dir: &Path) -> Result<()> {
    let tx = imp.tx;
    let db = dir.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
    let load = |name: &str, cols: usize| Table::load(dir, name, cols);

    let formulas = load("Formula", 14)?;
    if formulas.rows().next().is_none() {
        tracing::info!("fm {db}: no formulas, skipped");
        return Ok(());
    }

    let brand_t = load("Brand", 4)?;
    let brand = brand_t.rows().next().context("tblBrand is empty")??;
    let brand_name = brand.s(0)?.to_string();
    let source = imp.add_source("xrite-fm-colorpro", &brand_name, brand.os(1), brand.os(2), &db)?;

    let parsing = load("Parsing", 3)?;
    let p = parsing.rows().next().context("tblParsingInfo is empty")??;
    let delim = p.os(0).unwrap_or("Y").to_string();
    let per_unit = p.i(1)?;

    // Key roles.
    let mut roles = Roles::default();
    let mut keys: Vec<(i64, usize, String)> = Vec::new();
    for r in load("KeyInfo", 3)?.rows() {
        let r = r?;
        let col: usize = r.s(1)?.trim_start_matches("Key").parse().context("tblKeyInfo key name")?;
        keys.push((r.i(0)?, col, r.os(2).unwrap_or("").to_lowercase()));
    }
    keys.sort();
    for (_, col, label) in keys {
        let slot = match label.as_str() {
            "color number" | "formula number" => &mut roles.number,
            "color name" | "formula name" | "formula" => &mut roles.name,
            "formula name-french" | "color name-french" => &mut roles.name_fr,
            "product" => &mut roles.product,
            "finish" | "finish / description" => &mut roles.finish,
            "base" => {
                roles.bases.push(col);
                continue;
            }
            _ => continue,
        };
        if slot.is_none() {
            *slot = Some(col);
        }
    }

    // Colorants (no colour in FM; borrow swatches by tint code).
    tx.execute(
        "INSERT INTO colorant_systems (source_id, id, name, increments, increment_label, rounding_factor)
         VALUES (?1, 1, 'X-Rite FM ColorPro', ?2, ?3, NULL)",
        params![source, per_unit, delim],
    )?;
    for r in load("Ingredient", 3)?.rows() {
        let r = r?;
        let code = r.s(1)?;
        tx.execute(
            "INSERT INTO colorants (source_id, id, colorant_system_id, code, sort_order, rgb) VALUES (?1, ?2, 1, ?3, ?2, ?4)",
            params![source, r.i(0)?, code, imp.colorant_rgb.get(&code.to_uppercase())],
        )?;
    }

    // Can sizes: names only → parse the volume.
    let mut bad_sizes = Vec::new();
    for r in load("ContainerSize", 2)?.rows() {
        let r = r?;
        let (id, name) = (r.i(0)?, r.s(1)?);
        let (units, amount) = parse_volume(name).unwrap_or_else(|| {
            bad_sizes.push((id, name.to_string()));
            ("FluidOunces", 0.0)
        });
        tx.execute(
            "INSERT INTO can_sizes (source_id, id, name, units, amount, amount_uom) VALUES (?1, ?2, ?3, ?4, ?5, 1)",
            params![source, bit(id)?, name, units, amount],
        )?;
    }
    for (id, name) in bad_sizes {
        imp.issue(source, "can_size", id, format!("{db}: can't parse volume from {name:?}; scaling disabled"))?;
    }

    let mut size_groups: HashMap<i64, i64> = HashMap::new();
    for r in load("AvailableSizes", 2)?.rows() {
        let r = r?;
        *size_groups.entry(r.i(0)?).or_default() |= bit(r.i(1)?)?;
    }

    // Ingredient lists.
    let mut lists: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    for r in load("FormulaIngredient", 4)?.rows() {
        let r = r?;
        let ingredient: i64 = r.s(1)?.parse().context("ingredient id")?;
        lists.entry(r.i(0)?).or_default().push((ingredient, r.os(2).unwrap_or("").to_string()));
    }

    let mut products: HashMap<(String, String), i64> = HashMap::new();
    let mut bases: HashMap<(i64, String, String), i64> = HashMap::new();
    let mut base_mask: HashMap<i64, i64> = HashMap::new();
    let mut colors: HashMap<(String, String), i64> = HashMap::new();

    let mut ins_product = tx.prepare("INSERT INTO products (source_id, id, name, series) VALUES (?1, ?2, ?3, ?4)")?;
    let mut ins_color = tx.prepare(
        "INSERT INTO colors (source_id, id, number, name, rgb, search_key) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    let mut ins_f = tx.prepare(
        "INSERT INTO formulas (source_id, id, version, colorant_system_id, can_size_id) VALUES (?1, ?2, 1, 1, ?3)",
    )?;
    let mut ins_c = tx.prepare(
        "INSERT INTO formula_components (source_id, formula_id, formula_version, colorant_id, units, amount_uom, amount)
         VALUES (?1, ?2, 1, ?3, 'FluidOunces', ?4, ?5)
         ON CONFLICT DO UPDATE SET amount = amount + excluded.amount",
    )?;
    let mut ins_pf = tx.prepare(
        "INSERT OR IGNORE INTO product_formulas (source_id, product_id, color_id, product_base_id, formula_id, formula_version)
         VALUES (?1, ?2, ?3, ?4, ?5, 1)",
    )?;
    let mut base_rows: Vec<(i64, i64, String, String)> = Vec::new();
    let mut issues: Vec<(i64, String)> = Vec::new();
    let (mut n_f, mut n_c) = (0, 0);

    for r in formulas.rows() {
        let r = r?;
        let key = |c: Option<usize>| c.and_then(|c| r.os(c)).unwrap_or("").to_string();
        let fid = r.i(0)?;
        let number = key(roles.number);
        let mut name = key(roles.name);
        if name.is_empty() {
            name = number.clone();
        }
        let product_name = Some(key(roles.product)).filter(|s| !s.is_empty()).unwrap_or_else(|| brand_name.clone());
        let finish = key(roles.finish);
        let base_vals: Vec<&str> = roles.bases.iter().filter_map(|&c| r.os(c)).collect();
        let base_code = base_vals.first().copied().unwrap_or("").to_string();
        let base_name = base_vals.last().copied().unwrap_or("").to_string();

        let product = match products.get(&(product_name.clone(), finish.clone())) {
            Some(&p) => p,
            None => {
                let p = products.len() as i64 + 1;
                ins_product.execute(params![source, p, product_name, Some(&finish).filter(|f| !f.is_empty())])?;
                products.insert((product_name.clone(), finish.clone()), p);
                p
            }
        };
        let base = match bases.get(&(product, base_code.clone(), base_name.clone())) {
            Some(&b) => b,
            None => {
                let b = bases.len() as i64 + 1;
                bases.insert((product, base_code.clone(), base_name.clone()), b);
                base_rows.push((b, product, base_code.clone(), base_name.clone()));
                b
            }
        };
        if let Some(mask) = r.oi(13)?.and_then(|g| size_groups.get(&g)) {
            *base_mask.entry(base).or_default() |= mask;
        }
        let color = match colors.get(&(number.clone(), name.clone())) {
            Some(&c) => c,
            None => {
                let c = colors.len() as i64 + 1;
                let fr = key(roles.name_fr);
                let mut skey = vec![search::key_part(&number, &name)];
                if !fr.is_empty() {
                    imp.label(source, "color", c, FRENCH, Some(&fr), Some(&number))?;
                    skey.push(search::key_part(&number, &fr));
                }
                ins_color.execute(params![
                    source, c, number, name, imp.rgb_for_number(&number), search::join_keys(skey)
                ])?;
                colors.insert((number.clone(), name.clone()), c);
                c
            }
        };

        let size = r.oi(12)?.map(bit).transpose()?.unwrap_or(0);
        ins_f.execute(params![source, fid, size])?;
        ins_pf.execute(params![source, product, color, base, fid])?;
        n_f += 1;

        let list = r.oi(11)?.and_then(|l| lists.get(&l));
        for (ingredient, text) in list.into_iter().flatten() {
            match parse_amount(text, &delim, per_unit) {
                Some(a) if a > 0.0 => {
                    ins_c.execute(params![source, fid, ingredient, per_unit, a])?;
                    n_c += 1;
                }
                Some(_) => {}
                None => issues.push((fid, format!("{db}: formula {fid}: unparsable amount {text:?} for ingredient {ingredient}; skipped"))),
            }
        }
    }
    drop((ins_product, ins_color, ins_f, ins_c, ins_pf));

    for (b, product, code, name) in &base_rows {
        tx.execute(
            "INSERT INTO product_bases (source_id, id, product_id, name, code, available_can_sizes, nominal_fill)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 1.0)",
            params![
                source, b, product, Some(name).filter(|n| !n.is_empty()), code,
                base_mask.get(b).copied().unwrap_or(0)
            ],
        )?;
    }
    tx.execute(
        "INSERT INTO color_groups (source_id, id, name, type) VALUES (?1, 1, ?2, 1)",
        params![source, brand_name],
    )?;
    tx.execute(
        "INSERT INTO color_group_colors (source_id, color_group_id, color_id) SELECT ?1, 1, id FROM colors WHERE source_id = ?1",
        params![source],
    )?;
    for (fid, msg) in issues {
        imp.issue(source, "formula_component", fid, msg)?;
    }
    imp.count(
        format!(
            "fm {brand_name}: {} products, {} bases, {} colors, {n_f} formulas, {n_c} components",
            products.len(),
            base_rows.len(),
            colors.len()
        ),
        n_f,
    );
    Ok(())
}

/// FM container ids are small ordinals; map to bitmask bits.
fn bit(id: i64) -> Result<i64> {
    anyhow::ensure!((1..=62).contains(&id), "container size id {id} out of range");
    Ok(1 << (id - 1))
}

/// Parse an FM amount string into shots (1/`per_unit` of the implied unit).
pub fn parse_amount(text: &str, delim: &str, per_unit: i64) -> Option<f64> {
    let t = text.trim();
    if t.is_empty() {
        return Some(0.0);
    }
    let num = |s: &str| -> Option<f64> {
        let s = s.trim();
        if s.is_empty() { Some(0.0) } else { s.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0) }
    };
    match t.split_once(delim) {
        Some((units, shots)) => Some(num(units)? * per_unit as f64 + num(shots)?),
        None => num(t),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_amount;

    #[test]
    fn fm_amounts() {
        assert_eq!(parse_amount("2Y34", "Y", 48), Some(130.0));
        assert_eq!(parse_amount("4Y", "Y", 48), Some(192.0));
        assert_eq!(parse_amount("14", "Y", 48), Some(14.0));
        assert_eq!(parse_amount(".5", "Y", 48), Some(0.5));
        assert_eq!(parse_amount("7Y0", "Y", 48), Some(336.0));
        assert_eq!(parse_amount("x", "Y", 48), None);
    }
}
