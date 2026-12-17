//! Checks against the built `data/openformula.sqlite` (skipped if it hasn't been built).

use std::path::PathBuf;

use of_core::db::{ColorQuery, Db, SourceFilter};
use of_core::userdb::UserDb;
use of_core::units::for_display;

fn q(text: &str, product: &str, kind: &str) -> ColorQuery {
    ColorQuery { text: text.into(), product: product.into(), filter: SourceFilter::Kind(kind.into()), exclude: vec![] }
}

fn db() -> Option<Db> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/openformula.sqlite");
    p.exists().then(|| Db::open(&p).unwrap())
}

#[test]
fn ppg_hot_ember_pitt_tech() {
    let Some(db) = db() else { return };
    let hits = db.search_colors(&q("hot ember", "", "ppg-efb"), 50).unwrap();
    let c = hits.iter().find(|h| h.name.eq_ignore_ascii_case("HOT EMBER")).expect("HOT EMBER");
    let products = db.products_for_color(c.source_id, c.id, "").unwrap();
    let p = products.iter().find(|p| p.product_name.contains("PITT-TECH") && p.series.as_deref().unwrap_or("").contains("DRY FOG")
        || p.product_name.contains("DRY FOG")).expect("PITT-TECH DRY FOG");
    let f = db.formula(c.source_id, c.id, p.product_id, None).unwrap().unwrap();
    assert_eq!(f.system.name, "FORMULAPRO TINTS");
    let ox = f.components.iter().find(|x| x.code == "OX").unwrap();
    let d = for_display(&ox.units, ox.amount, ox.amount_uom, 1.0, f.system.increments, f.system.rounding_factor);
    assert_eq!((d.whole, d.parts), (2, 4.0));
    assert!(f.systems.len() >= 2, "896-LINE alternative system");
}

#[test]
fn xrite_rona_medium_grey_fm_matches_colordesigner() {
    let Some(db) = db() else { return };
    let fm = db.search_colors(&q("261-616", "", "xrite-fm-colorpro"), 50).unwrap();
    let c = fm.iter().find(|h| h.source_name == "RONA").expect("RONA 261-616");
    let p = db.products_for_color(c.source_id, c.id, "").unwrap().into_iter().find(|p| p.product_name.starts_with("L40-22X")).unwrap();
    let f = db.formula(c.source_id, c.id, p.product_id, None).unwrap().unwrap();
    let got: Vec<(String, i64, f64)> = f
        .components
        .iter()
        .map(|x| {
            let d = for_display(&x.units, x.amount, x.amount_uom, 1.0, 48, None);
            (x.code.clone(), d.whole, d.parts)
        })
        .collect();
    for want in [("BX", 2, 34.0), ("CX", 0, 14.0), ("DX", 0, 3.0), ("WX", 2, 44.0)] {
        assert!(got.iter().any(|g| g.0 == want.0 && g.1 == want.1 && g.2 == want.2), "{want:?} in {got:?}");
    }
}

#[test]
fn product_filter() {
    let Some(db) = db() else { return };
    // Colours that have a PITT-TECH formula, without any colour text.
    let hits = db.search_colors(&q("", "pitt-tech", "ppg-efb"), 20).unwrap();
    assert_eq!(hits.len(), 20);
    let h = &hits[0];
    let p = db.products_for_color(h.source_id, h.id, "pitt-tech").unwrap();
    assert!(!p.is_empty() && p.iter().all(|p| format!("{} {:?}", p.product_name, p.series).to_uppercase().contains("PITT-TECH")));
    // Colour text and product together narrow the search.
    let all = db.search_colors(&q("hot ember", "", "ppg-efb"), 50).unwrap().len();
    let some = db.search_colors(&q("hot ember", "pitt-tech", "ppg-efb"), 50).unwrap().len();
    assert!(some >= 1 && some <= all);
}

#[test]
fn customers_import_into_user_db() {
    let Some(lib) = db() else { return };
    let dir = std::env::temp_dir().join(format!("of-data-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut user = UserDb::open(&dir.join("user.sqlite")).unwrap();
    let (c, f) = user.import_efb_customers(&lib).unwrap();
    assert!(c > 0 && f > 0);
    assert_eq!(user.import_efb_customers(&lib).unwrap(), (0, 0), "re-import skips existing");
    let all = user.search_customers("").unwrap();
    assert_eq!(all.len(), c);
    let with = all.iter().find(|c| c.formula_count > 0).unwrap();
    let rows = user.customer_formulas(with.id, "").unwrap();
    let saved = user.formula(rows[0].id).unwrap();
    assert!(!saved.components.is_empty());
    let doc = user.doc(&saved, Some(&lib));
    assert!(!doc.cans.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
