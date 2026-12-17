//! Build a complete formula library (`openformula.sqlite`) from an export directory.
//! Used by the `of-etl` tool and the app's Settings → Import.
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
use of_core::schema;
use rusqlite::{params, Connection};

use crate::{colordesigner, customers, efb, fm_colorpro, Importer};

/// What a build produced.
#[derive(Debug, Clone)]
pub struct BuildReport {
    pub counts: Vec<(String, usize)>,
    pub issues: usize,
    pub bytes: u64,
    pub seconds: f64,
}

impl BuildReport {
    pub fn rows(&self, label: &str) -> usize {
        self.counts.iter().filter(|(l, _)| l == label || l.ends_with(&format!(" {label}"))).map(|c| c.1).sum()
    }
}

/// Whether `dir` looks like an export directory.
pub fn is_export_dir(dir: &Path) -> bool {
    ["efb", "customers", "xcd", "fm"].iter().any(|d| dir.join(d).is_dir())
}

/// Status line for a folder that has none of the export parts.
pub const MSG_CHOOSE: &str = "Choose a folder that contains efb, customers, xcd, or fm.";
pub const MSG_NOT_FOUND: &str = "That folder was not found.";
pub const MSG_NOT_EXPORT: &str = "That folder has none of efb, customers, xcd, or fm.";
pub const MSG_BACKUPS: &str =
    "This looks like FormulaPro backups, which OpenFormula cannot read. Choose a folder that contains efb, customers, xcd, or fm.";

/// Why `typed` cannot be imported, or `None` when it is an export folder. Only the files directly
/// inside the folder are looked at (for FormulaPro `.bak` backups); none of them is read.
pub fn import_problem(typed: &str) -> Option<&'static str> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Some(MSG_CHOOSE);
    }
    let dir = Path::new(typed);
    if is_export_dir(dir) {
        return None;
    }
    if !dir.is_dir() {
        return Some(MSG_NOT_FOUND);
    }
    let has_bak = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok()).any(|e| {
                e.file_type().map(|t| t.is_file()).unwrap_or(false)
                    && e.file_name().to_string_lossy().to_lowercase().ends_with(".bak")
            })
        })
        .unwrap_or(false);
    Some(if has_bak { MSG_BACKUPS } else { MSG_NOT_EXPORT })
}

/// Where FormulaPro keeps its data on Windows; empty elsewhere.
pub fn default_roots() -> Vec<PathBuf> {
    if cfg!(windows) {
        vec![PathBuf::from(r"C:\efb_data"), PathBuf::from(r"C:\efb_data\backups")]
    } else {
        Vec::new()
    }
}

/// The first export folder among: `typed` (when not empty), its parent, its immediate child
/// directories by name, `exe_dir`, then `roots` in order. Nothing deeper or wider is searched.
pub fn find_export_dir(typed: &str, exe_dir: Option<&Path>, roots: &[PathBuf]) -> Option<PathBuf> {
    let typed = typed.trim();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if !typed.is_empty() {
        let p = PathBuf::from(typed);
        candidates.push(p.clone());
        if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            candidates.push(parent.to_path_buf());
        }
        candidates.extend(subdirs(&p).unwrap_or_default());
    }
    candidates.extend(exe_dir.map(Path::to_path_buf));
    candidates.extend(roots.iter().cloned());
    candidates.into_iter().find(|c| c.is_dir() && is_export_dir(c))
}

/// Build `out` from `export`. The library is written to `out` + ".tmp" and renamed over
/// `out` only when complete. `progress` receives short status messages.
pub fn build(export: &Path, out: &Path, progress: &dyn Fn(&str)) -> Result<BuildReport> {
    if !is_export_dir(export) {
        bail!("{} has none of efb, customers, xcd, or fm — not an export folder", export.display());
    }
    let started = Instant::now();
    let tmp = out.with_extension("sqlite.tmp");
    let _ = std::fs::remove_file(&tmp);
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut conn = Connection::open(&tmp).with_context(|| format!("create {}", tmp.display()))?;
    conn.execute_batch("PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF; PRAGMA foreign_keys = OFF;")?;
    conn.execute_batch(schema::SQL).context("apply schema")?;

    let tx = conn.transaction()?;
    let (counts, issues) = {
        let mut imp = Importer::new(&tx);
        if export.join("efb").is_dir() {
            progress("PPG FormulaPro formulas");
            efb::import(&mut imp, &export.join("efb")).context("efb")?;
        }
        if export.join("customers").is_dir() {
            progress("PPG FormulaPro customer files");
            customers::import(&mut imp, &export.join("customers")).context("customers")?;
        }
        imp.learn_swatches()?;
        for dir in subdirs(&export.join("xcd"))? {
            progress(&format!("X-Rite ColorDesigner {}", dir.file_name().unwrap_or_default().to_string_lossy()));
            colordesigner::import(&mut imp, &dir).with_context(|| dir.display().to_string())?;
        }
        imp.learn_swatches()?;
        for dir in subdirs(&export.join("fm"))? {
            progress(&format!("X-Rite FM ColorPro {}", dir.file_name().unwrap_or_default().to_string_lossy()));
            fm_colorpro::import(&mut imp, &dir).with_context(|| dir.display().to_string())?;
        }
        for (k, v) in [
            ("schema_version", schema::VERSION.to_string()),
            ("etl_version", env!("CARGO_PKG_VERSION").to_string()),
            ("built_at_unix", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs().to_string()),
            ("export_dir", export.display().to_string()),
        ] {
            tx.execute("INSERT INTO meta (key, value) VALUES (?1, ?2)", params![k, v])?;
        }
        (imp.counts, imp.issues)
    };
    tx.commit()?;

    progress("Optimizing");
    conn.execute_batch("ANALYZE; VACUUM;")?;
    drop(conn);
    std::fs::rename(&tmp, out).with_context(|| format!("replace {}", out.display()))?;
    Ok(BuildReport { counts, issues, bytes: std::fs::metadata(out)?.len(), seconds: started.elapsed().as_secs_f64() })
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
        mk(&t.join("x/efb"));
        mk(&t.join("fm")); // the parent is an export too
        assert_eq!(find_export_dir(&s(&t.join("x")), None, &[]), Some(t.join("x")));
    }

    #[test]
    fn parent_then_first_child_by_name() {
        let t = tmp("parent");
        mk(&t.join("xcd"));
        mk(&t.join("x/a/efb"));
        assert_eq!(find_export_dir(&s(&t.join("x")), None, &[]), Some(t.clone()));

        let t = tmp("child");
        mk(&t.join("x/b/efb"));
        mk(&t.join("x/a/fm"));
        mk(&t.join("x/c/customers"));
        assert_eq!(find_export_dir(&s(&t.join("x")), None, &[]), Some(t.join("x/a")));
    }

    #[test]
    fn grandchildren_and_siblings_are_ignored() {
        let t = tmp("deep");
        mk(&t.join("x/a/deeper/efb"));
        mk(&t.join("sibling/efb"));
        assert_eq!(find_export_dir(&s(&t.join("x")), None, &[]), None);
    }

    #[test]
    fn exe_dir_then_roots_only_after_a_miss() {
        let t = tmp("exe");
        mk(&t.join("exe/efb"));
        mk(&t.join("root1/fm"));
        mk(&t.join("root2/fm"));
        mk(&t.join("x/a/efb"));
        let roots = [t.join("missing"), t.join("root1"), t.join("root2")];
        // The typed path's child is found before the exe folder.
        assert_eq!(find_export_dir(&s(&t.join("x")), Some(&t.join("exe")), &roots), Some(t.join("x/a")));
        // Empty field: exe folder first, then the roots in order (a missing one is skipped).
        assert_eq!(find_export_dir("", Some(&t.join("exe")), &roots), Some(t.join("exe")));
        assert_eq!(find_export_dir("  ", Some(&t.join("nope")), &roots), Some(t.join("root1")));
        assert_eq!(find_export_dir("", None, &roots[..1]), None);
    }

    #[test]
    fn no_match_is_none() {
        let t = tmp("none");
        mk(&t.join("x/other"));
        assert_eq!(find_export_dir(&s(&t.join("x")), Some(&t), &[]), None);
        assert_eq!(find_export_dir(&s(&t.join("does-not-exist")), None, &[]), None);
    }

    #[test]
    fn import_problems() {
        let t = tmp("problems");
        mk(&t.join("export/customers"));
        mk(&t.join("plain"));
        mk(&t.join("backups"));
        std::fs::write(t.join("backups/FormulaData.BAK"), b"not read").unwrap();
        assert_eq!(import_problem(&s(&t.join("export"))), None);
        assert_eq!(import_problem(""), Some(MSG_CHOOSE));
        assert_eq!(import_problem(&s(&t.join("missing"))), Some(MSG_NOT_FOUND));
        assert_eq!(import_problem(&s(&t.join("plain"))), Some(MSG_NOT_EXPORT));
        assert_eq!(import_problem(&s(&t.join("backups"))), Some(MSG_BACKUPS));
        // And it is not imported.
        assert!(build(&t.join("backups"), &t.join("out.sqlite"), &|_| {}).is_err());
        assert!(!t.join("out.sqlite").exists());
    }

    #[test]
    fn export_dir_needs_one_part() {
        let t = tmp("parts");
        assert!(!is_export_dir(&t));
        for part in ["efb", "customers", "xcd", "fm"] {
            let d = t.join(part).with_extension("case");
            mk(&d.join(part));
            assert!(is_export_dir(&d), "{part}");
        }
    }
}
