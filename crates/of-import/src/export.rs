//! Reader for `tools/sql/export.sh` output: bcp character mode, UTF-8, fields separated by
//! U+001F and rows terminated by U+001E. An empty field is NULL. Tables read straight from shop
//! files ([`crate::shop`]) are held in the same form.

use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};

const FIELD_SEP: char = '\u{1f}';
const ROW_SEP: char = '\u{1e}';

/// A dataset's tables by name: an export directory, or a shop database.
pub trait Tables {
    /// Database name, e.g. `FM_DATA_RONA`.
    fn name(&self) -> String;
    /// Load table `name`, expecting `columns` fields per row.
    fn load(&self, name: &str, columns: usize) -> Result<Table>;
}

/// An export directory, named after its database.
impl Tables for PathBuf {
    fn name(&self) -> String {
        self.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string()
    }
    fn load(&self, name: &str, columns: usize) -> Result<Table> {
        Table::load(self, name, columns)
    }
}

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

    /// An empty table to [`push`](Self::push) rows into.
    pub fn new(name: &str, columns: usize) -> Self {
        Self { name: name.to_string(), text: String::new(), columns }
    }

    pub fn from_rows<R: AsRef<[Option<String>]>>(name: &str, columns: usize, rows: impl IntoIterator<Item = R>) -> Result<Self> {
        let mut t = Self::new(name, columns);
        for r in rows {
            t.push(r.as_ref())?;
        }
        Ok(t)
    }

    /// Append a row; `None` and empty text are both NULL.
    pub fn push(&mut self, row: &[Option<String>]) -> Result<()> {
        ensure!(row.len() == self.columns, "{}: expected {} columns, got {}", self.name, self.columns, row.len());
        for (i, value) in row.iter().enumerate() {
            if i > 0 {
                self.text.push(FIELD_SEP);
            }
            // A separator inside a value would shift every later column.
            self.text.extend(value.iter().flat_map(|v| v.chars()).map(|c| if matches!(c, FIELD_SEP | ROW_SEP) { ' ' } else { c }));
        }
        self.text.push(ROW_SEP);
        Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_made_in_memory_read_back() {
        let v = |s: &str| Some(s.to_string());
        let t = Table::from_rows("T", 3, [[v("1"), None, v("a\u{1f}b")], [v("2"), v(""), v(" É ")]]).unwrap();
        let rows: Vec<_> = t.rows().map(|r| r.unwrap()).map(|r| (r.i(0).unwrap(), r.os(1), r.os(2))).collect();
        assert_eq!(rows, [(1, None, Some("a b")), (2, None, Some("É"))]);
        assert!(Table::from_rows("T", 2, [[v("1")]]).is_err());
    }
}
