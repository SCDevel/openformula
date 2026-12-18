//! Build a complete formula library (`openformula.sqlite`) from the files a shop has
//! ([`crate::shop`]) or from a text export. Used by the app's Settings → Import and the `of-etl`
//! tool.
//!
//! Layout of the export directory (every part optional):
//!   efb/        PPG FormulaPro FormulaData
//!   customers/  PPG FormulaPro CustomerData
//!   xcd/<book>/ X-Rite ColorDesigner formula books
//!   fm/<brand>/ X-Rite FM ColorPro brand databases
//!
//! Import order matters: EFB first (its colour standards and tint colours provide swatches
//! for the X-Rite sources), then customers, ColorDesigner books, FM ColorPro databases.

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use of_core::db::Db;
use of_core::schema;
use of_core::userdb::UserDb;
use rusqlite::{params, Connection};

use crate::shop::{self, ShopFiles, ShopTables};
use crate::{colordesigner, customers, efb, fm_colorpro, Importer};

/// What a build produced.
#[derive(Debug, Clone)]
pub struct BuildReport {
    pub counts: Vec<(String, usize)>,
    pub issues: usize,
    /// What was left out, in words for the person.
    pub notes: Vec<String>,
    pub bytes: u64,
    pub seconds: f64,
}

impl BuildReport {
    pub fn rows(&self, label: &str) -> usize {
        self.counts.iter().filter(|(l, _)| l == label || l.ends_with(&format!(" {label}"))).map(|c| c.1).sum()
    }
}

/// Whether `dir` is a text export: one of its parts has the table that part cannot do without.
/// The folder names alone are not enough, since a shop may keep its own files in a folder `fm`.
pub fn is_export_dir(dir: &Path) -> bool {
    let dataset_has = |part: &str, table: &str| subdirs(&dir.join(part)).unwrap_or_default().iter().any(|d| d.join(table).is_file());
    dir.join("efb/Color.txt").is_file()
        || dir.join("customers/Customer.txt").is_file()
        || dataset_has("xcd", "Database.txt")
        || dataset_has("fm", "Brand.txt")
}

pub const MSG_CHOOSE: &str = "Choose the folder that contains the FormulaPro backup, an X-Rite zip, or the update program.";
pub const MSG_NOT_FOUND: &str = "That folder was not found.";
pub const MSG_NOTHING: &str = "Nothing to import was found in that folder.";
pub const MSG_DISPENSER: &str = "Those backups are dispenser settings, not the formula library.";
pub const MSG_CUSTOMERS_ONLY: &str = "That folder has FormulaPro customers but no formulas. Use Import customer files now.";
pub const MSG_FORMULAPRO: &str = "FormulaPro backup found. Import builds the library from it.";
pub const MSG_XRITE: &str = "X-Rite formula data found. Import builds the library from it.";
pub const MSG_EXPORT: &str = "Formula folder found. Import builds the library from it.";

/// What the folder `typed` offers Import: `Ok` with what was found, or `Err` with why it cannot
/// be imported. Only the files in it and in its immediate child folders are looked at.
pub fn recognize(typed: &str) -> Result<&'static str, &'static str> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Err(MSG_CHOOSE);
    }
    let dir = Path::new(typed);
    if is_export_dir(dir) {
        return Ok(MSG_EXPORT);
    }
    if !dir.is_dir() {
        return Err(MSG_NOT_FOUND);
    }
    let files = ShopFiles::scan(dir, true);
    if !files.formula_baks.is_empty() {
        Ok(MSG_FORMULAPRO)
    } else if files.has_xrite() {
        Ok(MSG_XRITE)
    } else if !files.customer_baks.is_empty() {
        Err(MSG_CUSTOMERS_ONLY)
    } else if files.dispenser_baks {
        Err(MSG_DISPENSER)
    } else {
        Err(MSG_NOTHING)
    }
}

/// Where FormulaPro keeps its data on Windows; empty elsewhere.
pub fn default_roots() -> Vec<PathBuf> {
    if cfg!(windows) {
        vec![PathBuf::from(r"C:\efb_data"), PathBuf::from(r"C:\efb_data\backups")]
    } else {
        Vec::new()
    }
}

/// The first folder to import from among: `typed` (when not empty), its parent, its immediate
/// child directories by name, `exe_dir`, then `roots` in order. `typed` also counts when the shop
/// files are in its child folders, children only as text exports. Nothing deeper or wider is
/// searched.
pub fn find_import_dir(typed: &str, exe_dir: Option<&Path>, roots: &[PathBuf]) -> Option<PathBuf> {
    let has_shop_files = |dir: &Path, children: bool| {
        let files = ShopFiles::scan(dir, children);
        files.has_formulas() || !files.customer_baks.is_empty()
    };
    let usable = |dir: &Path| is_export_dir(dir) || has_shop_files(dir, false);
    let typed = typed.trim();
    if !typed.is_empty() {
        let p = PathBuf::from(typed);
        if is_export_dir(&p) || has_shop_files(&p, true) {
            return Some(p);
        }
        if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty() && usable(d)) {
            return Some(parent.to_path_buf());
        }
        if let Some(child) = subdirs(&p).unwrap_or_default().into_iter().find(|c| is_export_dir(c)) {
            return Some(child);
        }
    }
    exe_dir.into_iter().chain(roots.iter().map(PathBuf::as_path)).find(|d| usable(d)).map(Path::to_path_buf)
}

/// Build `out` from the folder `source`: a text export, or else the shop's own files.
/// `progress` receives short status messages.
pub fn build_shop(source: &Path, out: &Path, with_customers: bool, progress: &dyn Fn(&str)) -> Result<BuildReport> {
    if is_export_dir(source) {
        return build(source, out, progress);
    }
    let files = ShopFiles::scan(source, true);
    if !files.has_formulas() {
        bail!("{}", recognize(&source.to_string_lossy()).err().unwrap_or(MSG_NOTHING));
    }
    write_library(source, out, progress, |imp| {
        // One database is open at a time; they can be large.
        if let Some(bak) = shop::newest(&files.formula_baks) {
            progress("PPG FormulaPro formulas");
            efb::import(imp, &ShopTables::open_bak(bak)?)?;
        }
        if let Some(bak) = shop::newest(&files.customer_baks).filter(|_| with_customers) {
            progress("PPG FormulaPro customer files");
            imp.attempt("FormulaPro customers", |imp| customers::import(imp, &ShopTables::open_bak(bak)?))?;
        }
        imp.learn_swatches()?;
        if !files.books.is_empty() || !files.updaters.is_empty() {
            progress("X-Rite ColorDesigner");
        }
        let (books, notes) = shop::books(&files);
        imp.notes.extend(notes);
        for b in books {
            let label = format!("X-Rite ColorDesigner {}", b.label);
            progress(&label);
            imp.attempt(&label, |imp| colordesigner::import(imp, &b.open()?))?;
        }
        imp.learn_swatches()?;
        let (brands, notes) = shop::brands(&files);
        imp.notes.extend(notes);
        for b in brands {
            let label = format!("X-Rite FM ColorPro {}", b.label);
            progress(&label);
            imp.attempt(&label, |imp| fm_colorpro::import(imp, &b.open()?))?;
        }
        let sources: i64 = imp.tx.query_row("SELECT count(*) FROM sources", [], |r| r.get(0))?;
        if sources == 0 {
            bail!("{}", imp.notes.first().map_or(MSG_NOTHING, String::as_str));
        }
        Ok(())
    })
}

/// The newest FormulaPro customer backup in the folder `typed`, unless it is a text export.
pub fn customer_backup(typed: &str) -> Option<PathBuf> {
    let dir = Path::new(typed.trim());
    if typed.trim().is_empty() || is_export_dir(dir) {
        return None;
    }
    shop::newest(&ShopFiles::scan(dir, true).customer_baks).cloned()
}

/// Copy new customers and custom formulas from the FormulaPro backup `bak` into the user's data.
/// `lib` supplies what the backup only refers to (can sizes, tint colours). Returns (customers
/// added, formulas added).
pub fn import_customer_backup(bak: &Path, lib: &Db, user: &mut UserDb) -> Result<(usize, usize)> {
    // The importer fills a library; give it an empty one beside the user's data for the moment.
    let tmp = user.path().with_file_name("customers.sqlite.tmp");
    let _ = std::fs::remove_file(&tmp);
    let result = (|| {
        let mut conn = Connection::open(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        conn.execute_batch("PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF; PRAGMA foreign_keys = OFF;")?;
        conn.execute_batch(schema::SQL).context("apply schema")?;
        let tx = conn.transaction()?;
        let mut imp = Importer::new(&tx);
        imp.efb_sources = lib.efb_source_ids()?;
        customers::import(&mut imp, &ShopTables::open_bak(bak)?)?;
        drop(imp);
        tx.commit()?;
        drop(conn);
        user.import_efb_customers_from(&Db::open(&tmp)?, lib)
    })();
    let _ = std::fs::remove_file(&tmp);
    result
}

/// Build `out` from the text export `export`. `progress` receives short status messages.
pub fn build(export: &Path, out: &Path, progress: &dyn Fn(&str)) -> Result<BuildReport> {
    if !is_export_dir(export) {
        bail!("{} has none of efb, customers, xcd, or fm — not an export folder", export.display());
    }
    write_library(export, out, progress, |imp| {
        if export.join("efb").is_dir() {
            progress("PPG FormulaPro formulas");
            efb::import(imp, &export.join("efb")).context("efb")?;
        }
        if export.join("customers").is_dir() {
            progress("PPG FormulaPro customer files");
            customers::import(imp, &export.join("customers")).context("customers")?;
        }
        imp.learn_swatches()?;
        for dir in subdirs(&export.join("xcd"))? {
            progress(&format!("X-Rite ColorDesigner {}", dir.file_name().unwrap_or_default().to_string_lossy()));
            colordesigner::import(imp, &dir).with_context(|| dir.display().to_string())?;
        }
        imp.learn_swatches()?;
        for dir in subdirs(&export.join("fm"))? {
            progress(&format!("X-Rite FM ColorPro {}", dir.file_name().unwrap_or_default().to_string_lossy()));
            fm_colorpro::import(imp, &dir).with_context(|| dir.display().to_string())?;
        }
        Ok(())
    })
}

/// Run `import` on an empty library. It is written to `out` + ".tmp" and renamed over `out` only
/// when complete.
fn write_library(
    source: &Path,
    out: &Path,
    progress: &dyn Fn(&str),
    import: impl FnOnce(&mut Importer) -> Result<()>,
) -> Result<BuildReport> {
    let started = Instant::now();
    let tmp = out.with_extension("sqlite.tmp");
    let _ = std::fs::remove_file(&tmp);
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut conn = Connection::open(&tmp).with_context(|| format!("create {}", tmp.display()))?;
    // A failed dataset is rolled back on its own, which needs a journal.
    conn.execute_batch("PRAGMA journal_mode = MEMORY; PRAGMA synchronous = OFF; PRAGMA foreign_keys = OFF;")?;
    conn.execute_batch(schema::SQL).context("apply schema")?;

    let tx = conn.transaction()?;
    let (counts, issues, notes) = {
        let mut imp = Importer::new(&tx);
        if let Err(e) = import(&mut imp) {
            drop(imp);
            drop(tx);
            drop(conn);
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        for (k, v) in [
            ("schema_version", schema::VERSION.to_string()),
            ("etl_version", env!("CARGO_PKG_VERSION").to_string()),
            ("built_at_unix", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs().to_string()),
            ("export_dir", source.display().to_string()),
        ] {
            tx.execute("INSERT INTO meta (key, value) VALUES (?1, ?2)", params![k, v])?;
        }
        (imp.counts, imp.issues, imp.notes)
    };
    tx.commit()?;

    progress("Optimizing");
    conn.execute_batch("ANALYZE; VACUUM;")?;
    drop(conn);
    std::fs::rename(&tmp, out).with_context(|| format!("replace {}", out.display()))?;
    Ok(BuildReport { counts, issues, notes, bytes: std::fs::metadata(out)?.len(), seconds: started.elapsed().as_secs_f64() })
}

fn subdirs(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect();
    v.sort();
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shop::tests::{program, zip_with};

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("of-find-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn mk(p: &Path) {
        std::fs::create_dir_all(p).unwrap();
    }

    fn s(p: &Path) -> String {
        p.display().to_string()
    }

    #[test]
    fn typed_path_wins() {
        let t = tmp("typed");
        part(&t.join("x/efb"));
        part(&t.join("fm")); // the parent is an export too
        assert_eq!(find_import_dir(&s(&t.join("x")), None, &[]), Some(t.join("x")));
    }

    #[test]
    fn parent_then_first_child_by_name() {
        let t = tmp("parent");
        part(&t.join("xcd"));
        part(&t.join("x/a/efb"));
        assert_eq!(find_import_dir(&s(&t.join("x")), None, &[]), Some(t.clone()));

        let t = tmp("child");
        part(&t.join("x/b/efb"));
        part(&t.join("x/a/fm"));
        part(&t.join("x/c/customers"));
        assert_eq!(find_import_dir(&s(&t.join("x")), None, &[]), Some(t.join("x/a")));
    }

    #[test]
    fn grandchildren_and_siblings_are_ignored() {
        let t = tmp("deep");
        part(&t.join("x/a/deeper/efb"));
        part(&t.join("sibling/efb"));
        assert_eq!(find_import_dir(&s(&t.join("x")), None, &[]), None);
    }

    #[test]
    fn exe_dir_then_roots_only_after_a_miss() {
        let t = tmp("exe");
        part(&t.join("exe/efb"));
        part(&t.join("root1/fm"));
        part(&t.join("root2/fm"));
        part(&t.join("x/a/efb"));
        let roots = [t.join("missing"), t.join("root1"), t.join("root2")];
        // The typed path's child is found before the exe folder.
        assert_eq!(find_import_dir(&s(&t.join("x")), Some(&t.join("exe")), &roots), Some(t.join("x/a")));
        // Empty field: exe folder first, then the roots in order (a missing one is skipped).
        assert_eq!(find_import_dir("", Some(&t.join("exe")), &roots), Some(t.join("exe")));
        assert_eq!(find_import_dir("  ", Some(&t.join("nope")), &roots), Some(t.join("root1")));
        assert_eq!(find_import_dir("", None, &roots[..1]), None);
    }

    #[test]
    fn no_match_is_none() {
        let t = tmp("none");
        mk(&t.join("x/other"));
        assert_eq!(find_import_dir(&s(&t.join("x")), Some(&t), &[]), None);
        assert_eq!(find_import_dir(&s(&t.join("does-not-exist")), None, &[]), None);
    }

    /// Make `dir` a part of a text export, as its name says.
    fn part(dir: &Path) {
        put(&match dir.file_name().unwrap().to_str().unwrap() {
            "efb" => dir.join("Color.txt"),
            "customers" => dir.join("Customer.txt"),
            "xcd" => dir.join("XCD_FB1/Database.txt"),
            "fm" => dir.join("FM_DATA_X/Brand.txt"),
            other => panic!("{other} is not an export part"),
        }, b"");
    }

    fn put(p: &Path, data: &[u8]) {
        mk(p.parent().unwrap());
        std::fs::write(p, data).unwrap();
    }

    const TAPE: &[u8] = b"TAPE\0\0\x03\0";

    #[test]
    fn what_a_folder_offers() {
        let t = tmp("recognize");
        part(&t.join("export/customers"));
        mk(&t.join("plain"));
        put(&t.join("formulapro/FormulaData_item_10.BAK"), TAPE);
        put(&t.join("random/FormulaData.bak"), b"not a tape");
        put(&t.join("customers/CustomerData_item_10.bak"), TAPE);
        put(&t.join("dispenser/XSmart.bak"), TAPE);
        put(&t.join("book/FB2198.ZIP"), b"");
        put(&t.join("other-zip/photos.zip"), b"");
        put(&t.join("loose/FM_DATA_RONA.mdf"), b"");
        put(&t.join("updater/RONA.exe"), &program(b";!@Install@!UTF-8!\n;!@InstallEnd@!7z\xbc\xaf\x27\x1c"));
        put(&t.join("other-exe/Setup.exe"), &program(b""));
        zip_with(&t.join("plain/renamed.zip"), &[("x/FormulaBook.mdf", b"")]);
        mk(&t.join("fm"));
        zip_with(&t.join("fm/Database.zip"), &[("FM_DATA_SICO.mdf", b"")]);
        mk(&t.join("wrong"));
        zip_with(&t.join("wrong/Database.zip"), &[("readme.txt", b"")]);
        for (dir, expected) in [
            ("export", Ok(MSG_EXPORT)),
            ("missing", Err(MSG_NOT_FOUND)),
            ("formulapro", Ok(MSG_FORMULAPRO)),
            ("random", Err(MSG_NOTHING)),
            ("customers", Err(MSG_CUSTOMERS_ONLY)),
            ("dispenser", Err(MSG_DISPENSER)),
            ("book", Ok(MSG_XRITE)),
            ("other-zip", Err(MSG_NOTHING)),
            ("loose", Ok(MSG_XRITE)),
            ("updater", Ok(MSG_XRITE)),
            ("other-exe", Err(MSG_NOTHING)),
            ("plain", Ok(MSG_XRITE)),
            ("fm", Ok(MSG_XRITE)),
            ("wrong", Err(MSG_NOTHING)),
        ] {
            assert_eq!(recognize(&s(&t.join(dir))), expected, "{dir}");
        }
        assert_eq!(recognize(" "), Err(MSG_CHOOSE));
        // Nothing is built from a folder that offers nothing.
        for dir in ["random", "customers", "dispenser"] {
            assert!(build_shop(&t.join(dir), &t.join("out.sqlite"), true, &|_| {}).is_err());
        }
        assert!(!t.join("out.sqlite").exists());
    }

    #[test]
    fn shop_files_one_folder_down() {
        let t = tmp("shop-depth");
        put(&t.join("x/backups/FormulaData.bak"), TAPE);
        put(&t.join("y/a/deeper/FormulaData.bak"), TAPE);
        assert_eq!(recognize(&s(&t.join("x"))), Ok(MSG_FORMULAPRO));
        assert_eq!(recognize(&s(&t.join("y"))), Err(MSG_NOTHING));
        assert_eq!(find_import_dir(&s(&t.join("x")), None, &[]), Some(t.join("x")));
        // A grandchild is not found, and neither is the parent's other child.
        assert_eq!(find_import_dir(&s(&t.join("y")), None, &[]), None);
        // The parent, the app folder and the Windows folders count with their own files only.
        assert_eq!(find_import_dir(&s(&t.join("x/backups/none")), None, &[]), Some(t.join("x/backups")));
        assert_eq!(find_import_dir("", Some(&t.join("x")), &[t.join("x/backups")]), Some(t.join("x/backups")));
    }

    #[test]
    fn text_export_wins_over_shop_files() {
        let t = tmp("both");
        part(&t.join("x/fm"));
        put(&t.join("x/FormulaData.bak"), TAPE);
        put(&t.join("x/CustomerData.bak"), TAPE);
        assert_eq!(recognize(&s(&t.join("x"))), Ok(MSG_EXPORT));
        assert_eq!(customer_backup(&s(&t.join("x"))), None);
        // The export is what gets read; neither is complete enough to build from.
        let e = build_shop(&t.join("x"), &t.join("out.sqlite"), true, &|_| {}).unwrap_err();
        assert!(format!("{e:#}").contains("FM_DATA_X"), "{e:#}");
    }

    #[test]
    fn a_failed_build_keeps_the_old_library() {
        let t = tmp("failed");
        put(&t.join("x/FormulaData.bak"), TAPE);
        put(&t.join("y/FB1.ZIP"), b"broken");
        put(&t.join("out.sqlite"), b"old library");
        for dir in ["x", "y"] {
            let e = build_shop(&t.join(dir), &t.join("out.sqlite"), true, &|_| {}).unwrap_err();
            assert!(format!("{e:#}").contains(if dir == "x" { "FormulaData.bak" } else { "FB1.ZIP" }), "{e:#}");
        }
        assert_eq!(std::fs::read(t.join("out.sqlite")).unwrap(), b"old library");
        assert!(!t.join("out.sqlite.tmp").exists());
    }

    #[test]
    fn a_failed_dataset_is_taken_back() {
        let t = tmp("attempt");
        write_library(&t, &t.join("out.sqlite"), &|_| {}, |imp| {
            assert!(imp.attempt("good", |imp| imp.add_source("k", "good", None, None, "").map(drop))?);
            let failed = imp.attempt("bad", |imp| {
                imp.add_source("k", "bad", None, None, "")?;
                imp.count("bad rows", 1);
                bail!("broken")
            })?;
            assert!(!failed && imp.counts.is_empty());
            assert_eq!(imp.notes, ["bad was not imported: broken"]);
            assert_eq!(imp.add_source("k", "next", None, None, "")?, 2);
            Ok(())
        })
        .unwrap();
        let lib = Connection::open(t.join("out.sqlite")).unwrap();
        let get = |sql: &str| lib.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(get("SELECT group_concat(name) FROM sources"), "good,next");
        assert_eq!(get("SELECT entity_id || ': ' || issue FROM import_issues"), "bad: broken");
    }

    #[test]
    fn default_roots_are_windows_only() {
        let roots: Vec<String> = default_roots().iter().map(|p| s(p)).collect();
        if cfg!(windows) {
            assert_eq!(roots, [r"C:\efb_data", r"C:\efb_data\backups"]);
        } else {
            assert!(roots.is_empty());
        }
    }

    #[test]
    fn export_dir_needs_one_part() {
        let t = tmp("parts");
        assert!(!is_export_dir(&t));
        for name in ["efb", "customers", "xcd", "fm"] {
            let d = t.join(name).with_extension("case");
            mk(&d.join(name));
            assert!(!is_export_dir(&d), "an empty {name}");
            part(&d.join(name));
            assert!(is_export_dir(&d), "{name}");
        }
    }
}
