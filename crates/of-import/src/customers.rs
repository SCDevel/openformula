//! PPG EFB `CustomerData` (export dir `customers/`): customers and their saved ("custom")
//! formulas. Custom formulas are denormalized in EFB (product/base/system names copied in),
//! so they stay readable even when the referenced dataset rows are gone.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use of_core::search;
use rusqlite::params;

use crate::export::Table;
use crate::Importer;

pub fn import(imp: &mut Importer, dir: &Path) -> Result<()> {
    let tx = imp.tx;

    let mut customer_key: HashMap<i64, String> = HashMap::new();
    let mut ins = tx.prepare(
        "INSERT INTO customers (id, name, company, phone, email, address1, address2, city, state, postal_code,
                                country, comment, created_at, search_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )?;
    let mut n = 0;
    for r in Table::load(dir, "Customer", 13)?.rows() {
        let r = r?;
        let key = search::text_key([r.os(1), r.os(2), r.os(3), r.os(4), r.os(7)]);
        customer_key.insert(r.i(0)?, key.clone());
        ins.execute(params![
            r.i(0)?, r.os(1), r.os(2), r.os(3), r.os(4), r.os(5), r.os(6), r.os(7), r.os(8), r.os(9),
            r.os(10), r.os(11), r.os(12), key
        ])?;
        n += 1;
    }
    drop(ins);
    imp.count("customers", n);

    let mut ins = tx.prepare(
        "INSERT INTO custom_formulas (id, customer_id, name, code, can_size_id, product_id, product_base_id,
             product_name, product_series, base_name, base_code, colorant_system_id, colorant_system_name,
             increments, increment_label, comments, job_info, job_location, created_at, modified_at,
             source_id, search_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)",
    )?;
    let mut n = 0;
    for r in Table::load(dir, "CustomFormula", 21)?.rows() {
        let r = r?;
        let customer = r.oi(1)?;
        let source = r.oi(20)?.and_then(|s| imp.efb_sources.get(&s).copied());
        let key = search::text_key([r.os(2), r.os(3), r.os(7), r.os(9), r.os(16), r.os(17)]);
        // Searching a customer's name also finds their formulas.
        let key = search::join_keys(
            [key, customer.and_then(|c| customer_key.get(&c).cloned()).unwrap_or_default()],
        );
        ins.execute(params![
            r.i(0)?, customer, r.os(2), r.os(3), r.oi(4)?, r.oi(5)?, r.oi(6)?, r.os(7), r.os(8), r.os(9),
            r.os(10), r.oi(11)?, r.os(12), r.oi(13)?, r.os(14), r.os(15), r.os(16), r.os(17), r.os(18),
            r.os(19), source, key
        ])?;
        n += 1;
    }
    drop(ins);
    imp.count("custom_formulas", n);

    let mut ins = tx.prepare(
        "INSERT OR REPLACE INTO custom_formula_components (custom_formula_id, sort_order, colorant_code, units, amount_uom, amount)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    let mut n = 0;
    for r in Table::load(dir, "CustomFormulaComponent", 7)?.rows() {
        let r = r?;
        ins.execute(params![r.i(0)?, r.i(1)?, r.s(3)?, r.s(4)?, r.i(5)?, r.f(6)?])?;
        n += 1;
    }
    drop(ins);
    imp.count("custom_formula_components", n);
    Ok(())
}
