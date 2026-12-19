//! Build a complete formula library (`openformula.sqlite`) from the files a shop has
//! ([`crate::shop`]) or from a text export, as the `of-etl` tool does, or add one system's
//! libraries to the file there is ([`add_library`]), as the app's Settings → Import does.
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
use rusqlite::{params, Connection, Transaction};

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
    dir.join("efb/Color.txt").is_file()
        || dir.join("customers/Customer.txt").is_file()
        || dataset_has(dir, "xcd", "Database.txt")
        || dataset_has(dir, "fm", "Brand.txt")
}

/// Whether some folder in `dir/part` has the file `table`.
fn dataset_has(dir: &Path, part: &str, table: &str) -> bool {
    subdirs(&dir.join(part)).unwrap_or_default().iter().any(|d| d.join(table).is_file())
}

pub const MSG_CHOOSE: &str = "Choose the folder that contains the FormulaPro backup, an X-Rite zip, or the update program.";
pub const MSG_NOT_FOUND: &str = "That folder was not found.";
pub const MSG_NOTHING: &str = "Nothing to import was found in that folder.";
pub const MSG_DISPENSER: &str = "Those backups are dispenser settings, not the formula library.";
pub const MSG_CUSTOMERS_ONLY: &str = "That folder has FormulaPro customers but no formulas. Use Import customer files.";
pub const MSG_FORMULAPRO: &str = "FormulaPro backup found.";
pub const MSG_XRITE: &str = "X-Rite formula data found.";
pub const MSG_EXPORT: &str = "Formula folder found.";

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

/// What one import in Settings brings in. Each reads only its own files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum System {
    FormulaPro,
    ColorDesigner,
    FmColorPro,
    /// The update X-Rite sends out: ColorDesigner update programs and FM ColorPro databases.
    XriteUpdate,
}

impl System {
    pub const ALL: [System; 4] = [System::FormulaPro, System::ColorDesigner, System::FmColorPro, System::XriteUpdate];

    pub fn key(self) -> &'static str {
        match self {
            System::FormulaPro => "formulapro",
            System::ColorDesigner => "colordesigner",
            System::FmColorPro => "fm-colorpro",
            System::XriteUpdate => "xrite-update",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            System::FormulaPro => "PPG FormulaPro",
            System::ColorDesigner => "X-Rite ColorDesigner",
            System::FmColorPro => "X-Rite FM ColorPro",
            System::XriteUpdate => "X-Rite update",
        }
    }

    /// This system's files in `dir` and the folders in it; with `!children`, in `dir` only.
    fn files(self, dir: &Path, children: bool) -> ShopFiles {
        if self == System::XriteUpdate && children {
            return ShopFiles::scan_update(dir);
        }
        let all = ShopFiles::scan(dir, children);
        let none = ShopFiles::default();
        match self {
            System::FormulaPro => ShopFiles { formula_baks: all.formula_baks, ..none },
            System::ColorDesigner => ShopFiles { books: all.books, ..none },
            System::FmColorPro => ShopFiles { brands: shop::english_only(&all.brands).unwrap_or(all.brands), ..none },
            System::XriteUpdate => ShopFiles { updaters: all.updaters, brands: all.brands, ..none },
        }
    }

    /// Whether the text export `dir` has this system's tables. An update is never exported.
    fn in_export(self, dir: &Path) -> bool {
        match self {
            System::FormulaPro => dir.join("efb/Color.txt").is_file(),
            System::ColorDesigner => dataset_has(dir, "xcd", "Database.txt"),
            System::FmColorPro => dataset_has(dir, "fm", "Brand.txt"),
            System::XriteUpdate => false,
        }
    }

    /// Whether the folder `typed` has something for this import: `Ok` with what was found, or
    /// `Err` with why it cannot be used.
    pub fn recognize(self, typed: &str) -> Result<&'static str, &'static str> {
        let typed = typed.trim();
        if typed.is_empty() {
            return Err(match self {
                System::FormulaPro => "Choose the folder that contains the FormulaPro backup.",
                System::ColorDesigner => "Choose the folder that contains the ColorDesigner formula books (FB*.ZIP).",
                System::FmColorPro => "Choose the folder that contains the FM ColorPro Database.zip.",
                System::XriteUpdate => "Choose the X-Rite update folder.",
            });
        }
        let dir = Path::new(typed);
        if !dir.is_dir() {
            return Err(MSG_NOT_FOUND);
        }
        if self.in_export(dir) || self.files(dir, true).has_formulas() {
            return Ok(match self {
                System::FormulaPro => MSG_FORMULAPRO,
                System::ColorDesigner => "ColorDesigner formula books found.",
                System::FmColorPro => "FM ColorPro databases found.",
                System::XriteUpdate => "X-Rite update found.",
            });
        }
        // Say which import the folder is for, when it is another one.
        let all = ShopFiles::scan(dir, true);
        Err(match self {
            System::FormulaPro if !all.customer_baks.is_empty() => MSG_CUSTOMERS_ONLY,
            System::FormulaPro if all.dispenser_baks => MSG_DISPENSER,
            System::ColorDesigner | System::FmColorPro if !all.updaters.is_empty() => {
                "That folder has an X-Rite update. Use the X-Rite update import."
            }
            _ => match System::ALL.into_iter().find(|s| *s != self && (s.in_export(dir) || s.files(dir, true).has_formulas())) {
                Some(System::FormulaPro) => "That folder has FormulaPro data. Use the PPG FormulaPro import.",
                Some(System::ColorDesigner) => "That folder has ColorDesigner data. Use the X-Rite ColorDesigner import.",
                Some(System::FmColorPro) => "That folder has FM ColorPro data. Use the X-Rite FM ColorPro import.",
                Some(System::XriteUpdate) => "That folder has an X-Rite update. Use the X-Rite update import.",
                None => MSG_NOTHING,
            },
        })
    }
}

/// The first folder `system` can import from; see [`find_dir`]. FormulaPro's also counts when it
/// has only customer backups.
pub fn find_import_dir(system: System, typed: &str, exe_dir: Option<&Path>, roots: &[PathBuf]) -> Option<PathBuf> {
    let has_shop_files = |dir: &Path, children: bool| {
        system.files(dir, children).has_formulas()
            || system == System::FormulaPro && !ShopFiles::scan(dir, children).customer_baks.is_empty()
    };
    find_dir(typed, exe_dir, roots, &|d| system.in_export(d), &has_shop_files)
}

/// The first folder to import from among: `typed` (when not empty), its parent, its immediate
/// child directories by name, `exe_dir`, then `roots` in order. `typed` also counts when the shop
/// files are in its child folders, children only as text exports. Nothing deeper or wider is
/// searched.
fn find_dir(
    typed: &str,
    exe_dir: Option<&Path>,
    roots: &[PathBuf],
    is_export: &dyn Fn(&Path) -> bool,
    has_shop_files: &dyn Fn(&Path, bool) -> bool,
) -> Option<PathBuf> {
    let usable = |dir: &Path| is_export(dir) || has_shop_files(dir, false);
    let typed = typed.trim();
    if !typed.is_empty() {
        let p = PathBuf::from(typed);
        if is_export(&p) || has_shop_files(&p, true) {
            return Some(p);
        }
        if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty() && usable(d)) {
            return Some(parent.to_path_buf());
        }
        if let Some(child) = subdirs(&p).unwrap_or_default().into_iter().find(|c| is_export(c)) {
            return Some(child);
        }
    }
    exe_dir.into_iter().chain(roots.iter().map(PathBuf::as_path)).find(|d| usable(d)).map(Path::to_path_buf)
}

/// Write to `out` the library `library` with what `system` has in the folder `source` added to
/// it, or a new library when there is no file `library`. `library` itself is only read, and `out`
/// is only written when the import succeeds. Data that is already in the library is added again.
pub fn add_library(system: System, source: &Path, library: &Path, out: &Path, progress: &dyn Fn(&str)) -> Result<BuildReport> {
    if let Err(problem) = system.recognize(&source.to_string_lossy()) {
        bail!("{problem}");
    }
    write_library(source, library.exists().then_some(library), out, progress, |imp| {
        let before = imp.next_source;
        if system.in_export(source) {
            import_export(imp, source, system, progress)?;
        } else {
            import_files(imp, &system.files(source, true), false, progress)?;
        }
        if imp.next_source == before {
            bail!("{}", imp.notes.first().map_or(MSG_NOTHING, String::as_str));
        }
        imp.fill_swatches()
    })
}

/// Write to `out` the library `library` without the source `id` and its formulas. `library`
/// itself is only read.
pub fn remove_library(library: &Path, id: i64, out: &Path) -> Result<()> {
    write_copy(Some(library), out, false, &|_| {}, |tx| {
        // Parents go first, so references are not checked here.
        if tx.execute("DELETE FROM sources WHERE id = ?1", [id])? == 0 {
            bail!("That library is not in the file any more.");
        }
        // The customer files a library can carry stay; they only lose the reference.
        tx.execute("UPDATE custom_formulas SET source_id = NULL WHERE source_id = ?1", [id])?;
        let tables: Vec<String> = tx
            .prepare(
                "SELECT m.name FROM sqlite_master m JOIN pragma_table_info(m.name) c
                 WHERE m.type = 'table' AND c.name = 'source_id' AND m.name <> 'custom_formulas'",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for table in tables {
            tx.execute(&format!("DELETE FROM {table} WHERE source_id = ?1"), [id])?;
        }
        Ok(())
    })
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
    write_library(source, None, out, progress, |imp| {
        import_files(imp, &files, with_customers, progress)?;
        if imp.next_source == 1 {
            bail!("{}", imp.notes.first().map_or(MSG_NOTHING, String::as_str));
        }
        Ok(())
    })
}

/// Import everything in `files`. One database is open at a time; they can be large.
fn import_files(imp: &mut Importer, files: &ShopFiles, with_customers: bool, progress: &dyn Fn(&str)) -> Result<()> {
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
    let (books, notes) = shop::books(files);
    imp.notes.extend(notes);
    for b in books {
        let label = format!("X-Rite ColorDesigner {}", b.label);
        progress(&label);
        imp.attempt(&label, |imp| colordesigner::import(imp, &b.open()?))?;
    }
    imp.learn_swatches()?;
    let (brands, notes) = shop::brands(files);
    imp.notes.extend(notes);
    for b in brands {
        let label = format!("X-Rite FM ColorPro {}", b.label);
        progress(&label);
        imp.attempt(&label, |imp| fm_colorpro::import(imp, &b.open()?))?;
    }
    Ok(())
}

/// The FormulaPro customer files in the folder `typed`: the `customers` part of a text export, or
/// else the newest customer backup.
pub fn customer_files(typed: &str) -> Option<PathBuf> {
    let dir = Path::new(typed.trim());
    if typed.trim().is_empty() {
        return None;
    }
    if is_export_dir(dir) {
        return Some(dir.join("customers")).filter(|d| d.join("Customer.txt").is_file());
    }
    shop::newest(&ShopFiles::scan(dir, true).customer_baks).cloned()
}

/// Copy new customers and custom formulas from `files` ([`customer_files`]) into the user's data.
/// `lib` supplies what they only refer to (can sizes, tint colours). Returns (customers
/// added, formulas added).
pub fn import_customer_files(files: &Path, lib: &Db, user: &mut UserDb) -> Result<(usize, usize)> {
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
        if files.is_dir() {
            customers::import(&mut imp, &files.to_path_buf())?;
        } else {
            customers::import(&mut imp, &ShopTables::open_bak(files)?)?;
        }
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
    write_library(export, None, out, progress, |imp| {
        // Customers refer to the FormulaPro sources by the numbers they were just given.
        import_export(imp, export, System::FormulaPro, progress)?;
        if export.join("customers").is_dir() {
            progress("PPG FormulaPro customer files");
            customers::import(imp, &export.join("customers")).context("customers")?;
        }
        import_export(imp, export, System::ColorDesigner, progress)?;
        import_export(imp, export, System::FmColorPro, progress)
    })
}

/// Import one system's part of the text export `export`, if it is there.
fn import_export(imp: &mut Importer, export: &Path, system: System, progress: &dyn Fn(&str)) -> Result<()> {
    let name = |dir: &Path| dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    imp.learn_swatches()?;
    match system {
        System::FormulaPro if export.join("efb").is_dir() => {
            progress("PPG FormulaPro formulas");
            efb::import(imp, &export.join("efb")).context("efb")?;
        }
        System::ColorDesigner => {
            for dir in subdirs(&export.join("xcd"))? {
                progress(&format!("X-Rite ColorDesigner {}", name(&dir)));
                colordesigner::import(imp, &dir).with_context(|| dir.display().to_string())?;
            }
        }
        System::FmColorPro => {
            for dir in subdirs(&export.join("fm"))? {
                progress(&format!("X-Rite FM ColorPro {}", name(&dir)));
                fm_colorpro::import(imp, &dir).with_context(|| dir.display().to_string())?;
            }
        }
        System::FormulaPro | System::XriteUpdate => {}
    }
    Ok(())
}

/// Run `import` on a copy of the library `base`, or on an empty one, and write the result to `out`.
fn write_library(
    source: &Path,
    base: Option<&Path>,
    out: &Path,
    progress: &dyn Fn(&str),
    import: impl FnOnce(&mut Importer) -> Result<()>,
) -> Result<BuildReport> {
    let started = Instant::now();
    let (counts, issues, notes) = write_copy(base, out, true, progress, |tx| {
        let mut imp = Importer::adding(tx)?;
        import(&mut imp)?;
        for (k, v) in [
            ("schema_version", schema::VERSION.to_string()),
            ("etl_version", env!("CARGO_PKG_VERSION").to_string()),
            ("export_dir", source.display().to_string()),
        ] {
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![k, v])?;
        }
        Ok((imp.counts, imp.issues, imp.notes))
    })?;
    Ok(BuildReport { counts, issues, notes, bytes: std::fs::metadata(out)?.len(), seconds: started.elapsed().as_secs_f64() })
}

/// Change a copy of the library `base`, or an empty one. It is written to `out` + ".tmp" and
/// renamed over `out` only when complete. `foreign_keys` says whether SQLite checks references.
fn write_copy<T>(
    base: Option<&Path>,
    out: &Path,
    foreign_keys: bool,
    progress: &dyn Fn(&str),
    change: impl FnOnce(&Transaction) -> Result<T>,
) -> Result<T> {
    let tmp = out.with_extension("sqlite.tmp");
    let _ = std::fs::remove_file(&tmp);
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let result = (|| {
        if let Some(base) = base {
            let version = Db::open(base).and_then(|db| db.meta("schema_version"));
            let version = version.with_context(|| format!("{} is not a formula library", base.display()))?;
            if version != Some(schema::VERSION.to_string()) {
                bail!("{} was made by another version of OpenFormula. Move that file away to start a new library.", base.display());
            }
            std::fs::copy(base, &tmp).with_context(|| format!("copy {}", base.display()))?;
        }
        let mut conn = Connection::open(&tmp).with_context(|| format!("create {}", tmp.display()))?;
        // A failed dataset is rolled back on its own, which needs a journal.
        conn.execute_batch("PRAGMA journal_mode = MEMORY; PRAGMA synchronous = OFF;")?;
        if base.is_none() {
            conn.execute_batch(schema::SQL).context("apply schema")?;
        }
        conn.pragma_update(None, "foreign_keys", foreign_keys)?;
        let tx = conn.transaction()?;
        let value = change(&tx)?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs().to_string();
        tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('built_at_unix', ?1)", [now])?;
        tx.commit()?;
        progress("Optimizing");
        conn.execute_batch("ANALYZE; VACUUM;")?;
        drop(conn);
        std::fs::rename(&tmp, out).with_context(|| format!("replace {}", out.display()))?;
        Ok(value)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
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

    /// The search order, with every kind of folder counting.
    fn find_any(typed: &str, exe_dir: Option<&Path>, roots: &[PathBuf]) -> Option<PathBuf> {
        find_dir(typed, exe_dir, roots, &is_export_dir, &|dir, children| {
            let files = ShopFiles::scan(dir, children);
            files.has_formulas() || !files.customer_baks.is_empty()
        })
    }

    #[test]
    fn typed_path_wins() {
        let t = tmp("typed");
        part(&t.join("x/efb"));
        part(&t.join("fm")); // the parent is an export too
        assert_eq!(find_any(&s(&t.join("x")), None, &[]), Some(t.join("x")));
    }

    #[test]
    fn parent_then_first_child_by_name() {
        let t = tmp("parent");
        part(&t.join("xcd"));
        part(&t.join("x/a/efb"));
        assert_eq!(find_any(&s(&t.join("x")), None, &[]), Some(t.clone()));

        let t = tmp("child");
        part(&t.join("x/b/efb"));
        part(&t.join("x/a/fm"));
        part(&t.join("x/c/customers"));
        assert_eq!(find_any(&s(&t.join("x")), None, &[]), Some(t.join("x/a")));
    }

    #[test]
    fn grandchildren_and_siblings_are_ignored() {
        let t = tmp("deep");
        part(&t.join("x/a/deeper/efb"));
        part(&t.join("sibling/efb"));
        assert_eq!(find_any(&s(&t.join("x")), None, &[]), None);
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
        assert_eq!(find_any(&s(&t.join("x")), Some(&t.join("exe")), &roots), Some(t.join("x/a")));
        // Empty field: exe folder first, then the roots in order (a missing one is skipped).
        assert_eq!(find_any("", Some(&t.join("exe")), &roots), Some(t.join("exe")));
        assert_eq!(find_any("  ", Some(&t.join("nope")), &roots), Some(t.join("root1")));
        assert_eq!(find_any("", None, &roots[..1]), None);
    }

    #[test]
    fn no_match_is_none() {
        let t = tmp("none");
        mk(&t.join("x/other"));
        assert_eq!(find_any(&s(&t.join("x")), Some(&t), &[]), None);
        assert_eq!(find_any(&s(&t.join("does-not-exist")), None, &[]), None);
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
        assert_eq!(find_any(&s(&t.join("x")), None, &[]), Some(t.join("x")));
        // A grandchild is not found, and neither is the parent's other child.
        assert_eq!(find_any(&s(&t.join("y")), None, &[]), None);
        // The parent, the app folder and the Windows folders count with their own files only.
        assert_eq!(find_any(&s(&t.join("x/backups/none")), None, &[]), Some(t.join("x/backups")));
        assert_eq!(find_any("", Some(&t.join("x")), &[t.join("x/backups")]), Some(t.join("x/backups")));
    }

    #[test]
    fn text_export_wins_over_shop_files() {
        let t = tmp("both");
        part(&t.join("x/fm"));
        put(&t.join("x/FormulaData.bak"), TAPE);
        put(&t.join("x/CustomerData.bak"), TAPE);
        assert_eq!(recognize(&s(&t.join("x"))), Ok(MSG_EXPORT));
        // Customers come from the export too, not from a backup beside it.
        assert_eq!(customer_files(&s(&t.join("x"))), None);
        // The export is what gets read; neither is complete enough to build from.
        let e = build_shop(&t.join("x"), &t.join("out.sqlite"), true, &|_| {}).unwrap_err();
        assert!(format!("{e:#}").contains("FM_DATA_X"), "{e:#}");
        part(&t.join("x/customers"));
        assert_eq!(customer_files(&s(&t.join("x"))), Some(t.join("x/customers")));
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
        write_library(&t, None, &t.join("out.sqlite"), &|_| {}, |imp| {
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

    /// A library in `dir` with these (kind, name) sources added one import at a time.
    fn library_with(dir: &Path, names: &[(&str, &str)]) -> PathBuf {
        let lib = dir.join("openformula.sqlite");
        for (kind, name) in names {
            let base = lib.exists().then(|| lib.clone());
            write_library(dir, base.as_deref(), &lib, &|_| {}, |imp| add_rows(imp, kind, name)).unwrap();
        }
        lib
    }

    /// One dataset with a row in every table a formula needs.
    fn add_rows(imp: &mut Importer, kind: &str, name: &str) -> Result<()> {
        let id = imp.add_source(kind, name, None, None, "test")?;
        imp.tx.execute_batch(&format!(
            "INSERT INTO colorant_systems (source_id, id, name, increments, increment_label) VALUES ({id}, 1, 'S', 384, '');
             INSERT INTO colorants (source_id, id, colorant_system_id, code, sort_order) VALUES ({id}, 1, 1, 'BX', 1);
             INSERT INTO can_sizes (source_id, id, name, units, amount, amount_uom) VALUES ({id}, 1, 'Gallon', 'FluidOunces', 128, 1);
             INSERT INTO products (source_id, id, name) VALUES ({id}, 1, 'Paint');
             INSERT INTO colors (source_id, id, number, name, search_key) VALUES ({id}, 1, '6000-11', 'Natural White', '6000-11');
             INSERT INTO formulas (source_id, id, version, colorant_system_id, can_size_id) VALUES ({id}, 1, 1, 1, 1);
             INSERT INTO formula_components (source_id, formula_id, formula_version, colorant_id, units, amount_uom, amount)
                 VALUES ({id}, 1, 1, 1, 'FluidOunces', 48, 2);"
        ))?;
        Ok(())
    }

    /// Rows per source in the tables [`add_rows`] fills.
    fn rows_by_source(lib: &Path) -> Vec<(String, i64, i64)> {
        let c = Connection::open(lib).unwrap();
        let mut v = Vec::new();
        for table in ["colorant_systems", "colorants", "can_sizes", "products", "colors", "formulas", "formula_components"] {
            let mut st = c.prepare(&format!("SELECT source_id, count(*) FROM {table} GROUP BY source_id")).unwrap();
            v.extend(st.query_map([], |r| Ok((table.to_string(), r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap));
        }
        v
    }

    fn source_names(lib: &Path) -> Vec<(i64, String)> {
        Db::open(lib).unwrap().sources().unwrap().into_iter().map(|s| (s.id, s.name)).collect()
    }

    #[test]
    fn a_second_import_keeps_the_first() {
        let t = tmp("second");
        let lib = library_with(&t, &[("ppg-efb", "PPG")]);
        let first = rows_by_source(&lib);
        let lib = library_with(&t, &[("xrite-fm-colorpro", "RONA"), ("xrite-fm-colorpro", "RONA")]);
        // The same data again is another copy.
        assert_eq!(source_names(&lib), [(1, "PPG".into()), (2, "RONA".into()), (3, "RONA".into())]);
        let all = rows_by_source(&lib);
        assert!(first.iter().all(|r| all.contains(r)));
        assert_eq!(all.len(), 3 * first.len());
    }

    #[test]
    fn removing_a_source_leaves_the_others() {
        let t = tmp("remove");
        let lib = library_with(&t, &[("ppg-efb", "PPG"), ("xrite-fm-colorpro", "RONA"), ("xrite-fm-colorpro", "SICO")]);
        let before = rows_by_source(&lib);
        Connection::open(&lib).unwrap().execute("UPDATE meta SET value = '0' WHERE key = 'built_at_unix'", []).unwrap();
        remove_library(&lib, 2, &lib).unwrap();
        assert_ne!(Db::open(&lib).unwrap().meta("built_at_unix").unwrap().unwrap(), "0");
        assert_eq!(source_names(&lib), [(1, "PPG".into()), (3, "SICO".into())]);
        assert_eq!(rows_by_source(&lib), before.into_iter().filter(|r| r.1 != 2).collect::<Vec<_>>());
        let broken: i64 = Connection::open(&lib).unwrap().query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(broken, 0);
        // A source that is gone is an error, and the file stays.
        assert!(remove_library(&lib, 2, &lib).is_err());
        assert_eq!(source_names(&lib).len(), 2);
        // The last one can go too, and the file can be added to again.
        remove_library(&lib, 1, &lib).unwrap();
        remove_library(&lib, 3, &lib).unwrap();
        assert!(source_names(&lib).is_empty());
        assert_eq!(source_names(&library_with(&t, &[("k", "new")])), [(1, "new".into())]);
    }

    #[test]
    fn a_failed_import_keeps_the_library() {
        let t = tmp("add-failed");
        let lib = library_with(&t, &[("ppg-efb", "PPG")]);
        let before = std::fs::read(&lib).unwrap();
        put(&t.join("efb/FormulaData.bak"), TAPE);
        put(&t.join("cd/FB1.ZIP"), b"broken");
        for (system, dir) in [(System::FormulaPro, "efb"), (System::ColorDesigner, "cd"), (System::FmColorPro, "efb"), (System::XriteUpdate, "cd")] {
            assert!(add_library(system, &t.join(dir), &lib, &lib, &|_| {}).is_err(), "{system:?}");
        }
        assert_eq!(std::fs::read(&lib).unwrap(), before);
        assert!(!t.join("openformula.sqlite.tmp").exists());
        // A file that is not a library is not replaced either.
        std::fs::write(&lib, b"something else").unwrap();
        assert!(write_library(&t, Some(&lib), &lib, &|_| {}, |imp| add_rows(imp, "k", "x")).is_err());
        assert_eq!(std::fs::read(&lib).unwrap(), b"something else");
    }

    #[test]
    fn xrite_imported_first_gets_its_swatches_later() {
        let t = tmp("swatches");
        let lib = library_with(&t, &[("xrite-fm-colorpro", "RONA")]);
        write_library(&t, Some(&lib), &lib, &|_| {}, |imp| {
            add_rows(imp, "ppg-efb", "PPG")?;
            imp.tx.execute_batch("UPDATE colors SET rgb = 255 WHERE source_id = 2; UPDATE colorants SET rgb = 7 WHERE source_id = 2;")?;
            imp.fill_swatches()
        })
        .unwrap();
        let c = Connection::open(&lib).unwrap();
        let get = |sql: &str| c.query_row(sql, [], |r| r.get::<_, Option<i64>>(0)).unwrap();
        assert_eq!(get("SELECT rgb FROM colors WHERE source_id = 1"), Some(255));
        assert_eq!(get("SELECT rgb FROM colorants WHERE source_id = 1"), Some(7));
    }

    #[test]
    fn each_system_takes_only_its_own_files() {
        use System::*;
        let t = tmp("systems");
        part(&t.join("export/efb"));
        part(&t.join("export/fm"));
        put(&t.join("ppg/FormulaData.bak"), TAPE);
        put(&t.join("people/CustomerData.bak"), TAPE);
        put(&t.join("cd/Data/FB1.ZIP"), b"");
        let program = program(b";!@Install@!UTF-8!\n;!@InstallEnd@!7z\xbc\xaf\x27\x1c");
        put(&t.join("update/XRITE COLORDESIGNER/A ENGLISH.exe"), &program);
        for language in ["FRENCH", "ENGLISH"] {
            mk(&t.join("update/FM COLORPRO").join(language));
            zip_with(&t.join("update/FM COLORPRO").join(language).join("Database.zip"), &[("FM_DATA_SICO.mdf", b"")]);
        }
        for (dir, takes) in [
            ("export", &[FormulaPro, FmColorPro][..]),
            ("ppg", &[FormulaPro]),
            ("people", &[]),
            ("cd", &[ColorDesigner]),
            ("update", &[XriteUpdate]),
            ("update/XRITE COLORDESIGNER", &[XriteUpdate]),
            ("update/FM COLORPRO/ENGLISH", &[FmColorPro, XriteUpdate]),
            ("missing", &[]),
        ] {
            let got: Vec<_> = System::ALL.into_iter().filter(|y| y.recognize(&s(&t.join(dir))).is_ok()).collect();
            assert_eq!(got, takes, "{dir}");
        }
        // One language of an update, with the update programs.
        let files = XriteUpdate.files(&t.join("update"), true);
        assert_eq!(files.brands, [t.join("update/FM COLORPRO/ENGLISH/Database.zip")]);
        assert_eq!(files.updaters.len(), 1);
        assert_eq!(FmColorPro.files(&t.join("update/FM COLORPRO"), true).brands, files.brands);
        // A folder for another import says which one.
        assert!(FormulaPro.recognize(&s(&t.join("cd"))).unwrap_err().contains("X-Rite ColorDesigner import"));
        assert!(ColorDesigner.recognize(&s(&t.join("update"))).unwrap_err().contains("X-Rite update import"));
        assert_eq!(FormulaPro.recognize(&s(&t.join("people"))), Err(MSG_CUSTOMERS_ONLY));
        assert_eq!(FormulaPro.recognize(" ").unwrap_err(), "Choose the folder that contains the FormulaPro backup.");
        assert!(System::ALL.iter().all(|y| !y.label().contains("2026")));
        // Find looks for the files of the import it belongs to.
        assert_eq!(find_import_dir(FormulaPro, &s(&t.join("people")), None, &[]), Some(t.join("people")));
        assert_eq!(find_import_dir(FmColorPro, &s(&t.join("ppg")), None, &[t.join("update/FM COLORPRO/ENGLISH")]), Some(t.join("update/FM COLORPRO/ENGLISH")));
    }
}
