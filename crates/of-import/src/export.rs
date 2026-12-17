//! Reader for `tools/sql/export.sh` output: bcp character mode, UTF-8, fields separated by
//! U+001F and rows terminated by U+001E. An empty field is NULL.

use std::path::Path;

use anyhow::{bail, Context, Result};

const FIELD_SEP: char = '\u{1f}';
const ROW_SEP: char = '\u{1e}';

/// One exported table, held in memory.
pub struct Table {
    name: String,
    text: String,
    columns: usize,
}

impl Table {
    /// Load `<dir>/<name>.txt`, expecting `columns` fields per row.
    pub fn load(dir: &Path, name: &str, columns: usize) -> Result<Self> {
        let path = dir.join(format!("{name}.txt"));
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("read {} (run tools/sql/export.sh first)", path.display()))?;
        Ok(Self { name: name.to_string(), text, columns })
    }

    pub fn rows(&self) -> impl Iterator<Item = Result<Row<'_>>> {
        self.text.split(ROW_SEP).filter(|r| !r.is_empty()).map(move |r| {
            let fields: Vec<&str> = r.split(FIELD_SEP).collect();
            if fields.len() != self.columns {
                bail!("{}: expected {} columns, got {} in {r:?}", self.name, self.columns, fields.len());
            }
            Ok(Row { table: &self.name, fields })
        })
    }
}

/// One exported row with typed, NULL-aware accessors.
pub struct Row<'a> {
    table: &'a str,
    fields: Vec<&'a str>,
}

impl<'a> Row<'a> {
    /// Text, or `None` for NULL/blank.
    pub fn os(&self, i: usize) -> Option<&'a str> {
        // bcp writes an empty (non-NULL) string as a single NUL byte.
        self.fields.get(i).map(|s| s.trim_matches(|c: char| c == '\0' || c.is_whitespace())).filter(|s| !s.is_empty())
    }
    pub fn s(&self, i: usize) -> Result<&'a str> {
        self.os(i).with_context(|| format!("{}: column {i} is NULL", self.table))
    }
    pub fn oi(&self, i: usize) -> Result<Option<i64>> {
        self.os(i)
            .map(|v| v.parse::<i64>().with_context(|| format!("{}: column {i} = {v:?}", self.table)))
            .transpose()
    }
    pub fn i(&self, i: usize) -> Result<i64> {
        self.oi(i)?.with_context(|| format!("{}: column {i} is NULL", self.table))
    }
    pub fn of(&self, i: usize) -> Result<Option<f64>> {
        self.os(i)
            .map(|v| v.parse::<f64>().with_context(|| format!("{}: column {i} = {v:?}", self.table)))
            .transpose()
    }
    pub fn f(&self, i: usize) -> Result<f64> {
        self.of(i)?.with_context(|| format!("{}: column {i} is NULL", self.table))
    }
    /// Three consecutive R, G, B columns packed as 0xRRGGBB (None if any is NULL).
    pub fn rgb(&self, r: usize) -> Result<Option<i64>> {
        Ok(match (self.oi(r)?, self.oi(r + 1)?, self.oi(r + 2)?) {
            (Some(r), Some(g), Some(b)) => Some(((r & 0xff) << 16) | ((g & 0xff) << 8) | (b & 0xff)),
            _ => None,
        })
    }
}
