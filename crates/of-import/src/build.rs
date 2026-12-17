//! Build a complete formula library (`openformula.sqlite`) from an export directory written
//! by `tools/sql/export.sh`. Used by the `of-etl` tool and the app's Settings → Import.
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

/// Build `out` from `export`. The library is written to `out` + ".tmp" and renamed over
/// `out` only when complete. `progress` receives short status messages.
pub fn build(export: &Path, out: &Path, progress: &dyn Fn(&str)) -> Result<BuildReport> {
    if !is_export_dir(export) {
        bail!("{} has none of efb/, customers/, xcd/, fm/ — not an export folder", export.display());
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
