//! of-etl — builds `openformula.sqlite` from a folder of shop files or the text export written
//! by `tools/sql/export.sh` (see `of_import::build`). Nothing is executed from `software/`.
//!
//! Usage:
//!   of-etl --export scratch/export --out data/openformula.sqlite

use std::path::PathBuf;

use anyhow::{bail, Context, Result};

fn main() -> Result<()> {
    tracing_subscriber::fmt().with_target(false).init();
    let args = Args::parse()?;
    let r = of_import::build::build_shop(&args.export, &args.out, true, &|m| tracing::info!("{m}"))?;
    for (label, n) in &r.counts {
        println!("{n:>9}  {label}");
    }
    println!("{:>9}  import_issues", r.issues);
    for note in &r.notes {
        println!("note: {note}");
    }
    println!("wrote {} ({:.1} MB) in {:.1}s", args.out.display(), r.bytes as f64 / 1e6, r.seconds);
    Ok(())
}

struct Args {
    export: PathBuf,
    out: PathBuf,
}

impl Args {
    fn parse() -> Result<Self> {
        let (mut export, mut out) = (None, None);
        let mut it = std::env::args().skip(1);
        while let Some(a) = it.next() {
            match a.as_str() {
                "--export" => export = it.next().map(PathBuf::from),
                "--out" => out = it.next().map(PathBuf::from),
                "-h" | "--help" => {
                    println!("usage: of-etl --export <shop files or dir from tools/sql/export.sh> --out <openformula.sqlite>");
                    std::process::exit(0);
                }
                other => bail!("unknown argument {other:?} (see --help)"),
            }
        }
        Ok(Self {
            export: export.context("--export <dir> is required")?,
            out: out.context("--out <file> is required")?,
        })
    }
}
