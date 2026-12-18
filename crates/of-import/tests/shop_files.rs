//! Reads the real shop files under `software/`, which is not in the repository: each test skips
//! when its files are absent. The slow ones are ignored; run them with
//! `cargo test --release -p of-import --test shop_files -- --ignored`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use of_core::db::{ColorQuery, Db, SourceFilter};
use of_core::userdb::UserDb;
use of_import::build::{build_shop, customer_backup, import_customer_backup};
use of_import::export::{Table, Tables};
use of_import::shop::{books, brands, ShopFiles, ShopTables};
use of_import::{customers, Importer};

const BACKUPS: &str = "software/FORMULAPRO/efb_data/backups";
const BOOK_ZIPS: &str = "software/Xrite CD/Data";
const UPDATERS: &str = "software/Xrite update 2026/XRITE COLORDESIGNER";
const BRAND_ZIP: &str = "software/Xrite update 2026/FM COLORPRO/ENGLISH";

/// `rel` in the repository, or `None` (after saying so) when it is not there.
fn local(rel: &str) -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel);
    if !p.exists() {
        eprintln!("skipped: {rel} is not here");
        return None;
    }
    Some(p)
}

fn brand(dir: &Path, name: &str) -> ShopTables {
    let (found, notes) = brands(&ShopFiles::scan(dir, false));
    assert!(notes.is_empty(), "{notes:?}");
    found.iter().find(|b| b.label == name).unwrap().open().unwrap()
}

fn rows(t: &dyn Tables, name: &str, columns: usize) -> Vec<Vec<String>> {
    let table = t.load(name, columns).unwrap();
    let v = table.rows().map(|r| r.unwrap()).map(|r| (0..columns).map(|i| r.os(i).unwrap_or("").to_string()).collect()).collect();
    v
}

fn by_id(t: &dyn Tables, name: &str, columns: usize) -> HashMap<String, Vec<String>> {
    rows(t, name, columns).into_iter().map(|r| (r[0].clone(), r)).collect()
}

#[test]
fn colordesigner_book() {
    let Some(dir) = local(BOOK_ZIPS) else { return };
    let (found, _) = books(&ShopFiles::scan(&dir, false));
    let b = found.iter().find(|b| b.name == "XCD_FB2198").expect("FB2198.ZIP");
    assert_eq!(b.label, "CF705-2198");
    let t = b.open().unwrap();
    assert_eq!(rows(&t, "Database", 3)[0][1], "CF705-2198");
    assert_eq!(rows(&t, "Delimiters", 4)[0][..3], ["1", "48", "8"]);
}

#[test]
fn updater_book_amounts() {
    let Some(dir) = local(UPDATERS) else { return };
    let (found, notes) = books(&ShopFiles::scan(&dir, false));
    assert_eq!(found.len(), 7);
    // The folder has four update programs; only the first is used, and the person is told.
    assert!(notes.len() == 1 && notes[0].starts_with("Only RONA SICO 045 ENGLISH"), "{notes:?}");
    let t = found.iter().find(|b| b.label == "CF705-2198").unwrap().open().unwrap();

    // RONA 261-616 MEDIUM GREY, L40-22X FLAT, gallon: BX 2Y34, CX 14, DX 3, WX 2Y44.
    let colors = by_id(&t, "Colors", 4);
    let lines = by_id(&t, "ProductLines", 7);
    let colorants = by_id(&t, "Colorants", 5);
    let line = |id: &str| lines[id][1..6].join(" ");
    let formula = rows(&t, "Formulas", 4)
        .into_iter()
        .find(|f| colors[&f[1]][1] == "261-616" && line(&f[3]).contains("L40-22X"))
        .expect("RONA 261-616 in L40-22X");
    let mut shots: Vec<(String, f64)> = rows(&t, "Quantities", 6)
        .into_iter()
        .filter(|q| q[0] == formula[0])
        .map(|q| {
            let n = |i: usize| q[i].parse().unwrap_or(0.0);
            (colorants[&q[1]][1].clone(), n(2) * 48.0 + n(3) + n(4) / 8.0)
        })
        .collect();
    shots.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(shots, [("BX".into(), 130.0), ("CX".into(), 14.0), ("DX".into(), 3.0), ("WX".into(), 140.0)]);
}

#[test]
fn fm_colorpro_brand() {
    let Some(dir) = local(BRAND_ZIP) else { return };
    let t = brand(&dir, "RONA");
    let ingredients = by_id(&t, "Ingredient", 3);
    let formula = rows(&t, "Formula", 14)
        .into_iter()
        .find(|f| f[1] == "261-616" && f[2].contains("L40-22X") && f[3] == "FLAT")
        .expect("RONA 261-616 in L40-22X FLAT");
    assert!(formula[4].contains("MEDIUM GREY"), "{formula:?}");
    assert_eq!(by_id(&t, "ContainerSize", 2)[&formula[12]][1], "One Gallon");
    let mut amounts: Vec<_> = rows(&t, "FormulaIngredient", 4)
        .into_iter()
        .filter(|i| i[0] == formula[11])
        .map(|i| (ingredients[&i[1]][1].clone(), i[2].clone()))
        .collect();
    amounts.sort();
    let expected = [("BX", "2Y34"), ("CX", "14"), ("DX", "3"), ("WX", "2Y44")];
    assert_eq!(amounts, expected.map(|(c, a)| (c.to_string(), a.to_string())));
}

#[test]
fn customer_backup_rows() {
    let Some(dir) = local(BACKUPS) else { return };
    let files = ShopFiles::scan(&dir, false);
    let t = ShopTables::open_bak(&files.customer_baks[0]).unwrap();
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(of_core::schema::SQL).unwrap();
    let tx = conn.transaction().unwrap();
    let mut imp = Importer::new(&tx);
    customers::import(&mut imp, &t).unwrap();
    assert_eq!(imp.counts, [("customers".into(), 11), ("custom_formulas".into(), 12), ("custom_formula_components".into(), 40)]);
    let bad: i64 = tx
        .query_row("SELECT count(*) FROM customers WHERE created_at NOT GLOB '????-??-?? ??:??:??'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(bad, 0);
}

#[test]
#[ignore = "builds a library from the 459 MB backup and another from every FM ColorPro brand"]
fn library_from_shop_files() {
    let (Some(backups), Some(fm)) = (local(BACKUPS), local(BRAND_ZIP)) else { return };
    let dir = std::env::temp_dir().join(format!("of-shop-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let out = dir.join("openformula.sqlite");

    // RONA 261-616 MEDIUM GREY, L40-22X FLAT, gallon, as the formula screen looks it up.
    let report = build_shop(&fm, &out, true, &|_| {}).unwrap();
    assert!(report.notes.is_empty(), "{:?}", report.notes);
    let lib = Db::open(&out).unwrap();
    let query = ColorQuery { text: "261-616".into(), product: String::new(), filter: SourceFilter::All, exclude: vec![] };
    let color = lib.search_colors(&query, 50).unwrap().into_iter().find(|c| c.source_name == "RONA").expect("RONA 261-616");
    let products = lib.products_for_color(color.source_id, color.id, "").unwrap();
    let product = products.iter().find(|p| p.product_name.starts_with("L40-22X")).unwrap();
    let f = lib.formula(color.source_id, color.id, product.product_id, None).unwrap().unwrap();
    assert!((f.formula_can.ml() - 3785.41).abs() < 1.0, "{:?}", f.formula_can);
    let mut shots: Vec<_> = f.components.iter().map(|c| (c.code.as_str(), c.units.as_str(), c.amount_uom, c.amount)).collect();
    shots.sort_by_key(|c| c.0);
    assert_eq!(shots, [("BX", "FluidOunces", 48, 130.0), ("CX", "FluidOunces", 48, 14.0), ("DX", "FluidOunces", 48, 3.0), ("WX", "FluidOunces", 48, 140.0)]);
    drop(lib);

    // Customers come out the same through the library and straight from the backup.
    build_shop(&backups, &out, true, &|_| {}).unwrap();
    let lib = Db::open(&out).unwrap();
    let mut through = UserDb::open(&dir.join("a/user.sqlite")).unwrap();
    assert_eq!(through.import_efb_customers(&lib).unwrap(), (11, 12));
    let mut straight = UserDb::open(&dir.join("b/user.sqlite")).unwrap();
    let bak = customer_backup(&backups.to_string_lossy()).unwrap();
    assert_eq!(import_customer_backup(&bak, &lib, &mut straight).unwrap(), (11, 12));
    assert_eq!(import_customer_backup(&bak, &lib, &mut straight).unwrap(), (0, 0), "already imported");
    let saved = |u: &UserDb| {
        let mut all = Vec::new();
        for c in u.search_customers("").unwrap() {
            all.push(format!("{c:?}"));
            all.extend(u.customer_formulas(c.id, "").unwrap().iter().map(|f| format!("{:?}", u.formula(f.id).unwrap())));
        }
        all
    };
    assert_eq!(saved(&through), saved(&straight));
    assert_eq!(std::fs::read_dir(dir.join("b")).unwrap().filter(|e| e.as_ref().unwrap().path().extension().is_some_and(|e| e == "tmp")).count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "reads the whole 459 MB backup"]
fn formula_backup_row_counts() {
    let Some(dir) = local(BACKUPS) else { return };
    let files = ShopFiles::scan(&dir, false);
    let t = ShopTables::open_bak(&files.formula_baks[0]).unwrap();
    for (table, column, expected) in [
        ("ProductFormula", "FormulaId", 1_735_897),
        ("FormulaComponent", "Id", 420_593),
        ("ColorFormula", "SourceId", 239_788),
        ("ColorGroupColor", "ColorId", 176_436),
        ("Formula", "Id", 137_791),
        ("Color", "Id", 84_028),
        ("ColorStandard", "Id", 71_114),
        ("ColorStandardMeasurement", "LAB_L", 69_116),
        ("ColorLabel", "Id", 22_491),
        ("ProductBaseRule", "SourceId", 2_184),
        ("ProductBase", "Id", 984),
        ("Product", "Id", 423),
        ("ColorGroup", "Id", 144),
        ("Colorant", "Id", 61),
        ("CanSize", "Id", 19),
        ("ColorantSystem", "Id", 5),
        ("Language", "Id", 3),
    ] {
        let mut n = 0;
        t.database()
            .scan(table, &[column], |r| {
                n += 1;
                assert!(r[0].is_some() || column == "LAB_L", "{table}.{column} is NULL");
                Ok(())
            })
            .unwrap();
        assert_eq!(n, expected, "{table}");
    }
}

/// Every table, field by field, against `tools/sql/export.sh` run on the same files.
#[test]
#[ignore = "reads every shop file and the whole text export"]
fn same_rows_as_the_sql_server_export() {
    let (Some(baks), Some(updaters), Some(fm), Some(export)) = (local(BACKUPS), local(UPDATERS), local(BRAND_ZIP), local("scratch/export"))
    else {
        return;
    };
    let mut compared = 0;
    let mut compare = |t: &dyn Tables, dir: &Path| {
        let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
        names.sort();
        for path in names.iter().filter(|p| p.extension().is_some_and(|e| e == "txt")) {
            let name = path.file_stem().unwrap().to_str().unwrap();
            let text = std::fs::read_to_string(path).unwrap();
            let Some(first) = text.split('\u{1e}').next().filter(|r| !r.is_empty()) else {
                let empty = t.load(name, 1).is_ok_and(|t| t.rows().next().is_none());
                assert!(empty || text.is_empty(), "{name}");
                continue;
            };
            let columns = first.split('\u{1f}').count();
            let ours = sorted(&t.load(name, columns).unwrap(), columns);
            let theirs = sorted(&Table::load(dir, name, columns).unwrap(), columns);
            assert_eq!(ours.len(), theirs.len(), "{}: {name} row count", dir.display());
            for (a, b) in ours.iter().zip(&theirs) {
                assert_eq!(a, b, "{}: {name}", dir.display());
            }
            compared += ours.len();
        }
    };
    let files = ShopFiles::scan(&baks, false);
    compare(&ShopTables::open_bak(&files.formula_baks[0]).unwrap(), &export.join("efb"));
    compare(&ShopTables::open_bak(&files.customer_baks[0]).unwrap(), &export.join("customers"));
    for b in books(&ShopFiles::scan(&updaters, false)).0 {
        compare(&b.open().unwrap(), &export.join("xcd").join(&b.name));
    }
    for b in brands(&ShopFiles::scan(&fm, false)).0 {
        compare(&b.open().unwrap(), &export.join("fm").join(&b.name));
    }
    eprintln!("{compared} rows are the same");
}

/// Rows in a comparable form: numbers by value (`bcp` writes `.5` where we write `0.5`), sorted.
fn sorted(t: &Table, columns: usize) -> Vec<Vec<String>> {
    let mut v: Vec<Vec<String>> = t
        .rows()
        .map(|r| r.unwrap())
        .map(|r| {
            (0..columns)
                .map(|i| {
                    let s = r.os(i).unwrap_or("");
                    match s.parse::<f64>() {
                        Ok(n) if s.contains('.') || s.contains('e') => n.to_string(),
                        _ => s.to_string(),
                    }
                })
                .collect()
        })
        .collect();
    v.sort();
    v
}
