//! Reads tables straight out of SQL Server files: a data file (`.mdf`) or a full backup (`.bak`).
//! No SQL Server is involved and the files are only read.
//!
//! Both hold the same 8 KB pages. An `.mdf` stores page N at N·8192; a `.bak` is a Microsoft Tape
//! Format container whose `MQDA` streams hold the allocated pages, each naming itself in its header.
//!
//! From the boot page (1:9) the reader walks the system tables to a user table's rows:
//! `sysallocunits` → `sysschobjs` / `syscolpars` (names, types) → `sysrowsets` → `sysrscols`
//! (physical column layout; `sysrowsetcolumns` + `syshobtcolumns` in SQL Server 2005 files).
//! Clustered tables are read along their leaf chain (key order), heaps through their IAM pages.
//!
//! Row/page compression, torn-page protection and transparent encryption are refused, not guessed.
//! A backup's log is not replayed: changes made while the backup was running are not seen.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use anyhow::{bail, ensure, Context, Result};

const PAGE: usize = 8192;
const HEADER: usize = 96;
const PAGE_DATA: u8 = 1;
const PAGE_INDEX: u8 = 2;
const PAGE_IAM: u8 = 10;
const PAGE_BOOT: u8 = 13;
const PAGE_FILE_HEADER: u8 = 15;
/// Pages covered by one IAM page (one allocation interval).
const GAM_INTERVAL: u32 = 511_232;

const SYS_RSCOLS: u32 = 3;
const SYS_ROWSETCOLUMNS: u32 = 4;
const SYS_ROWSETS: u32 = 5;
const SYS_HOBTCOLUMNS: u32 = 13;
const SYS_SCHOBJS: u32 = 34;
const SYS_COLPARS: u32 = 41;

pub trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

/// A value as text; `None` is NULL.
pub type Value = Option<String>;

// --- little-endian access that fails instead of panicking ----------------------------------------

fn bytes(b: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    at.checked_add(len).and_then(|end| b.get(at..end)).context("a record runs past the end of its page")
}
fn u16_at(b: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(bytes(b, at, 2)?.try_into()?))
}
fn u32_at(b: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(bytes(b, at, 4)?.try_into()?))
}
fn i32_at(b: &[u8], at: usize) -> Result<i32> {
    Ok(u32_at(b, at)? as i32)
}
fn u64_at(b: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(bytes(b, at, 8)?.try_into()?))
}
/// Unsigned little-endian integer of 1–8 bytes.
fn uint(b: &[u8]) -> u64 {
    b.iter().rev().fold(0, |n, &x| (n << 8) | u64::from(x))
}

/// Page and file number, as stored in page links.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PageId {
    page: u32,
    file: u16,
}

fn page_id(b: &[u8], at: usize) -> Result<PageId> {
    Ok(PageId { page: u32_at(b, at)?, file: u16_at(b, at + 4)? })
}

impl PageId {
    fn is_null(self) -> bool {
        self.page == 0
    }
}

// --- pages ---------------------------------------------------------------------------------------

struct Pages {
    data: RefCell<Box<dyn ReadSeek>>,
    /// Byte offset of each page; `None` for an `.mdf`, where it is the page number × 8192.
    index: Option<HashMap<u32, u64>>,
    count: u32,
}

impl Pages {
    /// A validated page of `file` 1.
    fn get(&self, id: PageId) -> Result<Vec<u8>> {
        ensure!(id.file <= 1, "the database is split over several files");
        let at = match &self.index {
            Some(index) => *index.get(&id.page).with_context(|| format!("page {} is not in the backup", id.page))?,
            None => u64::from(id.page) * PAGE as u64,
        };
        let mut p = vec![0; PAGE];
        let mut data = self.data.borrow_mut();
        data.seek(SeekFrom::Start(at))?;
        data.read_exact(&mut p).with_context(|| format!("read page {}", id.page))?;
        check_page(&p, id.page)?;
        Ok(p)
    }
}

fn check_page(p: &[u8], expected: u32) -> Result<()> {
    ensure!(p[0] == 1 && u32_at(p, 32)? == expected, "page {expected} is damaged or encrypted");
    let flags = u16_at(p, 4)?;
    ensure!(flags & 0x100 == 0, "page {expected} uses torn-page protection, which is not supported");
    if flags & 0x200 != 0 {
        ensure!(u32_at(p, 60)? == checksum(p), "page {expected} is damaged (checksum mismatch)");
    }
    Ok(())
}

/// SQL Server's page checksum: XOR of each 512-byte sector, rotated by its distance from the end.
fn checksum(p: &[u8]) -> u32 {
    p.chunks_exact(512).enumerate().fold(0, |sum, (sector, s)| {
        let x = s.chunks_exact(4).enumerate().fold(0u32, |x, (i, w)| {
            let stored = sector == 0 && i == 15; // the checksum field itself counts as zero
            if stored { x } else { x ^ u32::from_le_bytes([w[0], w[1], w[2], w[3]]) }
        });
        sum ^ x.rotate_left(15 - sector as u32)
    })
}

/// The records of a page, in slot order.
fn records(p: &[u8]) -> Result<Vec<&[u8]>> {
    let slots = u16_at(p, 22)? as usize;
    ensure!(slots * 2 <= PAGE - HEADER, "a page has an impossible row count (damaged or encrypted file)");
    let mut out = Vec::with_capacity(slots);
    for i in 0..slots {
        let at = u16_at(p, PAGE - 2 * (i + 1))? as usize;
        if at == 0 {
            continue;
        }
        ensure!((HEADER..PAGE).contains(&at), "a row starts outside its page (damaged or encrypted file)");
        out.push(&p[at..]);
    }
    Ok(out)
}

/// One data record split into its fixed part, null bitmap and variable columns.
struct Record<'a> {
    raw: &'a [u8],
    fixed_end: usize,
    columns: usize,
    nulls: &'a [u8],
    /// (start, end, is a pointer/complex value) per variable column.
    vars: Vec<(usize, usize, bool)>,
}

impl<'a> Record<'a> {
    /// `None` for rows that are not live data: forwarding stubs and ghosts.
    fn parse(raw: &'a [u8]) -> Result<Option<Self>> {
        let status = raw[0];
        match (status >> 1) & 7 {
            0 | 1 => {} // primary, or forwarded from another page
            2 | 5 | 6 | 7 => return Ok(None),
            t => bail!("unexpected record type {t} in a table"),
        }
        let fixed_end = u16_at(raw, 2)? as usize;
        let columns = u16_at(raw, fixed_end)? as usize;
        let mut at = fixed_end + 2;
        let nulls = if status & 0x10 != 0 { bytes(raw, at, columns.div_ceil(8))? } else { &[][..] };
        at += nulls.len();
        let mut vars = Vec::new();
        if status & 0x20 != 0 {
            let n = u16_at(raw, at)? as usize;
            let mut start = at + 2 + 2 * n;
            for i in 0..n {
                let end = u16_at(raw, at + 2 + 2 * i)?;
                let (end, complex) = ((end & 0x7fff) as usize, end & 0x8000 != 0);
                ensure!(start <= end && end <= raw.len(), "a variable-length column is out of bounds");
                vars.push((start, end, complex));
                start = end;
            }
        }
        Ok(Some(Self { raw, fixed_end, columns, nulls, vars }))
    }

    fn fixed(&self) -> &'a [u8] {
        &self.raw[4..self.fixed_end]
    }

    /// Raw bytes of a column and whether they are a pointer; `None` for NULL.
    fn column(&self, c: &Column) -> Result<Option<(&'a [u8], bool)>> {
        // Columns added after the row was written are missing from it.
        let bit = c.null_bit - 1;
        if bit >= self.columns || self.nulls.get(bit / 8).is_some_and(|b| b >> (bit % 8) & 1 == 1) {
            return Ok(None);
        }
        Ok(Some(match c.place {
            Place::Fixed { offset, size } => {
                ensure!(offset + size <= self.fixed_end, "column {} is outside the row", c.name);
                (bytes(self.raw, offset, size)?, false)
            }
            // Trailing empty values are not stored.
            Place::Var(i) => self.vars.get(i).map_or((&[][..], false), |&(s, e, complex)| (&self.raw[s..e], complex)),
        }))
    }
}

// --- schema --------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum Place {
    Fixed { offset: usize, size: usize },
    Var(usize),
}

#[derive(Debug, Clone)]
struct Column {
    name: String,
    kind: u8,
    scale: u8,
    bit: u8,
    null_bit: usize,
    place: Place,
}

struct AllocUnit {
    id: u64,
    /// 1 in-row data, 2 LOB, 3 row overflow.
    kind: u8,
    owner: u64,
    root: PageId,
    first_iam: PageId,
}

struct Table {
    object: i32,
    clustered: bool,
    /// Rowset id per partition.
    rowsets: Vec<u64>,
    compressed: bool,
}

/// A database opened from an `.mdf` or a `.bak`.
pub struct Database {
    label: String,
    pages: Pages,
    units: Vec<AllocUnit>,
    /// By lower-case name.
    tables: HashMap<String, Table>,
    /// `syscolpars` per object: column id → (name, type, length, scale).
    columns: HashMap<i32, HashMap<i32, ColPar>>,
    /// Physical columns per rowset: (column id, leaf offset, null bit, bit position).
    layout: HashMap<u64, Vec<PhysCol>>,
}

struct ColPar {
    name: String,
    kind: u8,
    length: usize,
    precision: u8,
    scale: u8,
}

struct PhysCol {
    id: i32,
    offset: i16,
    null_bit: usize,
    bit: u8,
}

impl Database {
    /// Open the data file `data`; `label` names it in messages.
    pub fn open_mdf(label: &str, mut data: impl ReadSeek + 'static) -> Result<Self> {
        let len = data.seek(SeekFrom::End(0))?;
        let pages = Pages { data: RefCell::new(Box::new(data)), index: None, count: (len / PAGE as u64).try_into()? };
        Self::open(label, pages)
    }

    /// Open the newest full backup inside the `.bak` at `path`.
    pub fn open_bak(path: &Path) -> Result<Self> {
        let label = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        (|| {
            let mut f = File::open(path)?;
            let sets = tape::backup_sets(&mut f)?;
            let mut index = HashMap::new();
            for set in sets.iter().rev() {
                index = index_pages(&mut f, &set.page_streams)?;
                if index.contains_key(&0) {
                    break;
                }
            }
            ensure!(index.contains_key(&0), "it holds no database pages");
            let count = index.keys().max().copied().unwrap_or(0) + 1;
            Self::open(&label, Pages { data: RefCell::new(Box::new(f)), index: Some(index), count })
        })()
        .with_context(|| format!("{label} could not be read"))
    }

    fn open(label: &str, pages: Pages) -> Result<Self> {
        let mut db = Self {
            label: label.to_string(),
            pages,
            units: Vec::new(),
            tables: HashMap::new(),
            columns: HashMap::new(),
            layout: HashMap::new(),
        };
        db.read_schema().with_context(|| format!("{label} could not be read as a SQL Server database"))?;
        Ok(db)
    }

    fn read_schema(&mut self) -> Result<()> {
        let head = self.pages.get(PageId { page: 0, file: 1 })?;
        ensure!(head[1] == PAGE_FILE_HEADER, "it does not start with a file header page");
        let boot = self.pages.get(PageId { page: 9, file: 1 })?;
        ensure!(boot[1] == PAGE_BOOT, "it has no boot page");
        // The boot record names the first page of sysallocunits, the root of everything else.
        let root = page_id(&boot, HEADER + 516)?;
        ensure!(!root.is_null() && root.file == 1, "its system tables could not be found");

        let mut units = Vec::new();
        self.walk_chain(root, None, &mut |r| {
            let f = r.fixed();
            units.push(AllocUnit {
                id: u64_at(f, 0)?,
                kind: *f.get(8).context("short sysallocunits row")?,
                owner: u64_at(f, 9)?,
                root: page_id(f, 29)?,
                first_iam: page_id(f, 35)?,
            });
            Ok(())
        })?;
        self.units = units;

        let mut names = HashMap::new();
        self.walk_system(SYS_SCHOBJS, &mut |r| {
            let f = r.fixed();
            if bytes(f, 13, 2)? == b"U " {
                names.insert(i32_at(f, 0)?, var_text(r, 0)?.to_lowercase());
            }
            Ok(())
        })?;

        let mut columns: HashMap<i32, HashMap<i32, ColPar>> = HashMap::new();
        self.walk_system(SYS_COLPARS, &mut |r| {
            let f = r.fixed();
            let object = i32_at(f, 0)?;
            // `number` is 0 for table columns (procedure parameters use it).
            if names.contains_key(&object) && u16_at(f, 4)? == 0 {
                let c = ColPar {
                    name: var_text(r, 0)?,
                    kind: bytes(f, 10, 1)?[0],
                    length: u16_at(f, 15)? as usize,
                    precision: bytes(f, 17, 1)?[0],
                    scale: bytes(f, 18, 1)?[0],
                };
                columns.entry(object).or_default().insert(i32_at(f, 6)?, c);
            }
            Ok(())
        })?;
        self.columns = columns;

        let mut tables: HashMap<String, Table> = HashMap::new();
        self.walk_system(SYS_ROWSETS, &mut |r| {
            let f = r.fixed();
            let (object, index) = (i32_at(f, 9)?, i32_at(f, 13)?);
            // Index 0 is a heap, 1 the clustered index; the others only repeat columns.
            if let Some(name) = names.get(&object).filter(|_| index <= 1) {
                let t = tables.entry(name.clone()).or_insert(Table {
                    object,
                    clustered: index == 1,
                    rowsets: Vec::new(),
                    compressed: false,
                });
                t.rowsets.push(u64_at(f, 0)?);
                // `cmprlevel` exists since SQL Server 2008.
                t.compressed |= f.get(35).is_some_and(|&level| level != 0);
            }
            Ok(())
        })?;
        let wanted: HashSet<u64> = tables.values().flat_map(|t| t.rowsets.iter().copied()).collect();
        self.tables = tables;

        let mut layout: HashMap<u64, Vec<PhysCol>> = HashMap::new();
        if self.system_unit(SYS_RSCOLS).is_some() {
            self.walk_system(SYS_RSCOLS, &mut |r| {
                let f = r.fixed();
                let rowset = u64_at(f, 0)?;
                if wanted.contains(&rowset) {
                    layout.entry(rowset).or_default().push(PhysCol {
                        id: i32_at(f, 8)?,
                        offset: u16_at(f, 40)? as i16,
                        null_bit: u16_at(f, 44)? as usize,
                        bit: bytes(f, 48, 1)?[0],
                    });
                }
                Ok(())
            })?;
        } else {
            // SQL Server 2005: rowset column → hobt column → offsets.
            let mut ids: HashMap<(u64, i32), i32> = HashMap::new();
            self.walk_system(SYS_ROWSETCOLUMNS, &mut |r| {
                let f = r.fixed();
                ids.insert((u64_at(f, 0)?, i32_at(f, 12)?), i32_at(f, 8)?);
                Ok(())
            })?;
            self.walk_system(SYS_HOBTCOLUMNS, &mut |r| {
                let f = r.fixed();
                let hobt = u64_at(f, 0)?;
                if let Some(&id) = ids.get(&(hobt, i32_at(f, 8)?)).filter(|_| wanted.contains(&hobt)) {
                    layout.entry(hobt).or_default().push(PhysCol {
                        id,
                        offset: u16_at(f, 27)? as i16,
                        bit: bytes(f, 31, 1)?[0],
                        null_bit: u16_at(f, 33)? as usize,
                    });
                }
                Ok(())
            })?;
        }
        self.layout = layout;
        Ok(())
    }

    pub fn has_table(&self, name: &str) -> bool {
        self.tables.contains_key(&name.to_lowercase())
    }

    /// Call `row` with the values of `columns` (in that order) for every row of `table`.
    pub fn scan(&self, table: &str, columns: &[&str], mut row: impl FnMut(&[Value]) -> Result<()>) -> Result<()> {
        self.scan_table(table, columns, &mut row).with_context(|| format!("{}: table {table}", self.label))
    }

    fn scan_table(&self, table: &str, columns: &[&str], row: &mut dyn FnMut(&[Value]) -> Result<()>) -> Result<()> {
        let t = self.tables.get(&table.to_lowercase()).context("not in this database")?;
        ensure!(!t.compressed, "it uses row or page compression, which is not supported");
        let mut values = vec![None; columns.len()];
        for &rowset in &t.rowsets {
            let wanted = columns.iter().map(|c| self.column(t, rowset, c)).collect::<Result<Vec<_>>>()?;
            for unit in self.units.iter().filter(|u| u.owner == rowset && u.kind == 1) {
                let visit = &mut |r: &Record| {
                    for (value, c) in values.iter_mut().zip(&wanted) {
                        *value = self.value(r, c)?;
                    }
                    row(&values)
                };
                if t.clustered {
                    self.walk_chain(self.first_leaf(unit)?, Some(unit.id), visit)?;
                } else {
                    self.walk_heap(unit, visit)?;
                }
            }
        }
        Ok(())
    }

    fn column(&self, t: &Table, rowset: u64, name: &str) -> Result<Column> {
        let cols = self.columns.get(&t.object).context("it has no columns")?;
        let (&id, c) = cols.iter().find(|(_, c)| c.name.eq_ignore_ascii_case(name)).with_context(|| format!("no column {name}"))?;
        let p = self
            .layout
            .get(&rowset)
            .and_then(|l| l.iter().find(|p| p.id == id))
            .filter(|p| p.offset != 0 && p.null_bit > 0)
            .with_context(|| format!("column {name} has no stored position"))?;
        let place = if p.offset < 0 {
            Place::Var(-(i32::from(p.offset) + 1) as usize)
        } else {
            Place::Fixed { offset: p.offset as usize, size: fixed_size(c)? }
        };
        Ok(Column { name: c.name.clone(), kind: c.kind, scale: c.scale, bit: p.bit, null_bit: p.null_bit, place })
    }

    fn value(&self, r: &Record, c: &Column) -> Result<Value> {
        let Some((raw, complex)) = r.column(c)? else { return Ok(None) };
        let large;
        let raw = if complex || matches!(c.kind, types::TEXT | types::NTEXT) {
            large = self.large_value(raw).with_context(|| format!("column {}", c.name))?;
            &large[..]
        } else {
            raw
        };
        types::to_text(c.kind, c.scale, c.bit, raw).with_context(|| format!("column {}", c.name)).map(Some)
    }

    // --- out-of-row text ---------------------------------------------------------------------------

    /// Follow a text pointer (16 bytes) or an inline root (12-byte header, then size + row id links).
    fn large_value(&self, pointer: &[u8]) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        if pointer.is_empty() {
            return Ok(out);
        }
        if pointer.len() == 16 {
            self.large_node(page_id(pointer, 8)?, u16_at(pointer, 14)?, 0, &mut out)?;
        } else {
            ensure!(pointer.len() >= 24 && pointer.len() % 12 == 0, "unknown large-value pointer");
            for link in pointer[12..].chunks_exact(12) {
                self.large_node(page_id(link, 4)?, u16_at(link, 10)?, 0, &mut out)?;
            }
        }
        Ok(out)
    }

    fn large_node(&self, id: PageId, slot: u16, depth: usize, out: &mut Vec<u8>) -> Result<()> {
        ensure!(depth < 16, "a large value's links loop");
        let p = self.pages.get(id)?;
        let at = u16_at(&p, PAGE - 2 * (slot as usize + 1))? as usize;
        let r = bytes(&p, at, u16_at(&p, at + 2)? as usize)?;
        ensure!((r[0] >> 1) & 7 == 4, "a large value's link is broken");
        match u16_at(r, 12)? {
            0 => out.extend_from_slice(bytes(r, 20, u16_at(r, 14)? as usize)?), // small root
            3 => out.extend_from_slice(&r[14..]),                                 // data
            8 => {}                                                               // NULL
            kind @ (2 | 5) => {
                let links = u16_at(r, 16)? as usize;
                for i in 0..links {
                    let at = if kind == 5 { 24 + 12 * i + 4 } else { 20 + 16 * i + 8 };
                    self.large_node(page_id(r, at)?, u16_at(r, at + 6)?, depth + 1, out)?;
                }
            }
            kind => bail!("unsupported large-value record type {kind}"),
        }
        Ok(())
    }

    // --- walking pages -------------------------------------------------------------------------------

    /// In-row data of a system table (heap or clustered index).
    fn system_unit(&self, object: u32) -> Option<&AllocUnit> {
        let heap = u64::from(object) << 16;
        self.units.iter().find(|u| u.kind == 1 && (u.owner == heap || u.owner == heap | 1 << 48))
    }

    fn walk_system(&self, object: u32, visit: &mut dyn FnMut(&Record) -> Result<()>) -> Result<()> {
        let unit = self.system_unit(object).with_context(|| format!("system table {object} is missing"))?;
        self.walk_chain(self.first_leaf(unit)?, Some(unit.id), visit)
    }

    /// The leftmost leaf of a clustered index, from its root. (The first page recorded next to
    /// the root is only a hint: after a shrink it can lie past the end of the file.)
    fn first_leaf(&self, unit: &AllocUnit) -> Result<PageId> {
        let mut at = unit.root;
        for _ in 0..32 {
            if at.is_null() {
                return Ok(at); // an empty table
            }
            let p = self.pages.get(at)?;
            ensure!(owns(unit.id, &p), "page {} belongs to another table", at.page);
            if p[1] == PAGE_DATA {
                return Ok(at);
            }
            ensure!(p[1] == PAGE_INDEX, "page {} is not an index page", at.page);
            // An index row ends its fixed part with the child page it points to.
            let fixed = u16_at(&p, 14)? as usize;
            let row = *records(&p)?.first().context("an index page is empty")?;
            at = page_id(row, fixed.checked_sub(6).context("an index row is too short")?)?;
        }
        bail!("its index is too deep")
    }

    /// Visit every row along a leaf page chain. `unit` is checked against each page's owner.
    fn walk_chain(&self, first: PageId, unit: Option<u64>, visit: &mut dyn FnMut(&Record) -> Result<()>) -> Result<()> {
        let mut at = first;
        let mut seen = 0;
        while !at.is_null() {
            ensure!(seen <= self.pages.count, "its page links loop");
            seen += 1;
            let p = self.pages.get(at)?;
            ensure!(p[1] == PAGE_DATA, "page {} is not a data page", at.page);
            ensure!(unit.is_none_or(|u| owns(u, &p)), "page {} belongs to another table", at.page);
            visit_rows(&p, visit)?;
            at = page_id(&p, 16)?;
        }
        Ok(())
    }

    /// Visit every row of a heap through its allocation map.
    fn walk_heap(&self, unit: &AllocUnit, visit: &mut dyn FnMut(&Record) -> Result<()>) -> Result<()> {
        let mut at = unit.first_iam;
        let mut seen = 0;
        while !at.is_null() {
            ensure!(seen <= self.pages.count, "its allocation maps loop");
            seen += 1;
            let iam = self.pages.get(at)?;
            ensure!(iam[1] == PAGE_IAM && owns(unit.id, &iam), "page {} is not its allocation map", at.page);
            let start = page_id(&iam, HEADER + 40)?;
            // Eight single pages from mixed extents, then one bit per extent of the interval.
            let mut pages = Vec::new();
            for slot in 0..8 {
                let id = page_id(&iam, HEADER + 46 + 6 * slot)?;
                if !id.is_null() {
                    pages.push((id, false));
                }
            }
            for extent in 0..GAM_INTERVAL / 8 {
                if iam[194 + extent as usize / 8] >> (extent % 8) & 1 == 1 {
                    let page = start.page + extent * 8;
                    pages.extend((page..page + 8).map(|page| (PageId { page, file: start.file }, true)));
                }
            }
            for (id, in_extent) in pages {
                // An allocated extent may still have pages that were never used.
                let p = match self.pages.get(id) {
                    Ok(p) => p,
                    Err(_) if in_extent && self.is_unused(id)? => continue,
                    Err(e) => return Err(e),
                };
                if p[1] == PAGE_DATA && owns(unit.id, &p) {
                    visit_rows(&p, visit)?;
                }
            }
            at = page_id(&iam, 16)?;
        }
        Ok(())
    }

    /// Whether the PFS page marks `id` as not allocated (its contents then mean nothing).
    fn is_unused(&self, id: PageId) -> Result<bool> {
        const PFS_INTERVAL: u32 = 8088;
        let pfs = PageId { page: (id.page / PFS_INTERVAL * PFS_INTERVAL).max(1), file: id.file };
        let p = self.pages.get(pfs)?;
        Ok(p[HEADER + 4 + (id.page % PFS_INTERVAL) as usize] & 0x40 == 0)
    }
}

/// Whether the page's header names allocation unit `unit`.
fn owns(unit: u64, p: &[u8]) -> bool {
    matches!((u16_at(p, 6), u32_at(p, 24)), (Ok(index), Ok(object)) if u64::from(index) << 48 | u64::from(object) << 16 == unit)
}

fn visit_rows(p: &[u8], visit: &mut dyn FnMut(&Record) -> Result<()>) -> Result<()> {
    for raw in records(p)? {
        if let Some(r) = Record::parse(raw)? {
            visit(&r)?;
        }
    }
    Ok(())
}

/// Variable column `i` of a system row, which is always in-row nvarchar.
fn var_text(r: &Record, i: usize) -> Result<String> {
    let &(s, e, _) = r.vars.get(i).context("a system row has no name")?;
    types::utf16(&r.raw[s..e])
}

fn fixed_size(c: &ColPar) -> Result<usize> {
    Ok(match c.kind {
        types::DECIMAL | types::NUMERIC => match c.precision {
            0..=9 => 5,
            10..=19 => 9,
            20..=28 => 13,
            _ => 17,
        },
        types::DATETIME2 => match c.scale {
            0..=2 => 6,
            3..=4 => 7,
            _ => 8,
        },
        types::BIT => 1,
        _ => c.length,
    })
}

/// Where each page of `streams` is in the file, by the page number in its header.
fn index_pages(f: &mut File, streams: &[(u64, u64)]) -> Result<HashMap<u32, u64>> {
    const CHUNK: usize = 256 * PAGE;
    let mut index = HashMap::new();
    let mut buf = vec![0; CHUNK];
    for &(start, len) in streams {
        let mut at = start;
        f.seek(SeekFrom::Start(start))?;
        while at + PAGE as u64 <= start + len {
            let n = (CHUNK as u64).min((start + len - at) / PAGE as u64 * PAGE as u64) as usize;
            f.read_exact(&mut buf[..n]).context("the backup is cut short")?;
            for (i, p) in buf[..n].chunks_exact(PAGE).enumerate() {
                if p[0] == 1 && (1..=20).contains(&p[1]) && u16_at(p, 36)? == 1 {
                    index.insert(u32_at(p, 32)?, at + (i * PAGE) as u64);
                }
            }
            at += n as u64;
        }
    }
    Ok(index)
}

/// Microsoft Tape Format: 4-byte-tagged descriptor blocks, each followed by data streams.
pub mod tape {
    use super::*;

    const BLOCKS: [&[u8; 4]; 9] = [b"TAPE", b"SSET", b"VOLB", b"DIRB", b"FILE", b"CFIL", b"ESPB", b"ESET", b"EOTM"];
    /// SQL Server's own descriptor blocks, plus the soft file mark.
    const SQL_BLOCKS: [&[u8; 4]; 5] = [b"SFMB", b"MSCI", b"MSDA", b"MSTL", b"MSLS"];

    /// One backup on the tape.
    #[derive(Debug, Default)]
    pub struct BackupSet {
        /// When it was written, as a sortable number; 0 when unknown.
        pub written: u64,
        /// (offset, length) of the database page streams.
        pub page_streams: Vec<(u64, u64)>,
    }

    /// Whether the file starts like an uncompressed SQL Server backup.
    pub fn is_tape(path: &Path) -> bool {
        let mut magic = [0; 4];
        File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"TAPE"
    }

    /// When the newest backup in the file was written (sortable), or 0.
    pub fn written(path: &Path) -> u64 {
        File::open(path).map_err(Into::into).and_then(|mut f| backup_sets(&mut f)).ok().and_then(|s| s.last().map(|s| s.written)).unwrap_or(0)
    }

    pub fn backup_sets(f: &mut (impl Read + Seek)) -> Result<Vec<BackupSet>> {
        let end = f.seek(SeekFrom::End(0))?;
        let mut sets: Vec<BackupSet> = Vec::new();
        let mut at = 0;
        while at + 52 <= end {
            let mut head = [0; 96];
            let n = head.len().min((end - at) as usize);
            f.seek(SeekFrom::Start(at))?;
            f.read_exact(&mut head[..n])?;
            let tag: [u8; 4] = head[..4].try_into()?;
            if !BLOCKS.contains(&&tag) && !SQL_BLOCKS.contains(&&tag) {
                ensure!(at > 0, "it is not an uncompressed SQL Server backup");
                // Anything after the end-of-set marker is padding; before it, the file is broken.
                ensure!(!sets.is_empty(), "its backup headers could not be followed (offset {at})");
                break;
            }
            if &tag == b"SSET" {
                sets.push(BackupSet { written: uint_be(&head[88..93]), page_streams: Vec::new() });
            }
            let block = at;
            at += u64::from(u16_at(&head, 8)?);
            ensure!(at > block, "its backup headers could not be followed (offset {block})");
            // Streams follow until the padding stream, or the next block.
            loop {
                let mut s = [0; 22];
                if at + 22 > end {
                    break;
                }
                f.seek(SeekFrom::Start(at))?;
                f.read_exact(&mut s)?;
                let tag: [u8; 4] = s[..4].try_into()?;
                if BLOCKS.contains(&&tag) || SQL_BLOCKS.contains(&&tag) || tag == [0; 4] {
                    break;
                }
                let len = u64_at(&s, 8)?;
                let data = at + 22;
                let next = data.checked_add(len).filter(|&n| n <= end).context("the backup is cut short")?;
                if &tag == b"MQDA" && len > PAGE as u64 {
                    // Two bytes of padding align the pages to the tape's blocks.
                    let pad = len % PAGE as u64;
                    let set = sets.last_mut().context("pages come before any backup header")?;
                    set.page_streams.push((data + pad, len - pad));
                }
                at = next.next_multiple_of(4);
                if &tag == b"SPAD" {
                    break;
                }
            }
        }
        ensure!(!sets.is_empty(), "it holds no backup");
        Ok(sets)
    }

    fn uint_be(b: &[u8]) -> u64 {
        b.iter().fold(0, |n, &x| (n << 8) | u64::from(x))
    }
}

/// Column types and their text form — the same text `bcp` writes for them.
mod types {
    use super::*;

    pub const TEXT: u8 = 35;
    const GUID: u8 = 36;
    const DATE: u8 = 40;
    pub const DATETIME2: u8 = 42;
    const TINYINT: u8 = 48;
    const SMALLINT: u8 = 52;
    const INT: u8 = 56;
    const SMALLDATETIME: u8 = 58;
    const REAL: u8 = 59;
    const MONEY: u8 = 60;
    const DATETIME: u8 = 61;
    const FLOAT: u8 = 62;
    pub const NTEXT: u8 = 99;
    pub const BIT: u8 = 104;
    pub const DECIMAL: u8 = 106;
    pub const NUMERIC: u8 = 108;
    const BIGINT: u8 = 127;
    const VARCHAR: u8 = 167;
    const CHAR: u8 = 175;
    const NVARCHAR: u8 = 231;
    const NCHAR: u8 = 239;

    pub fn to_text(kind: u8, scale: u8, bit: u8, b: &[u8]) -> Result<String> {
        Ok(match kind {
            TINYINT => bytes(b, 0, 1)?[0].to_string(),
            SMALLINT => (u16_at(b, 0)? as i16).to_string(),
            INT => i32_at(b, 0)?.to_string(),
            BIGINT => (u64_at(b, 0)? as i64).to_string(),
            BIT => (bytes(b, 0, 1)?[0] >> bit & 1).to_string(),
            REAL => f32::from_bits(u32_at(b, 0)?).to_string(),
            FLOAT => f64::from_bits(u64_at(b, 0)?).to_string(),
            MONEY => {
                // High half first, in ten-thousandths.
                let v = i64::from(i32_at(b, 0)?) << 32 | i64::from(u32_at(b, 4)?);
                decimal(v < 0, v.unsigned_abs().into(), 4)
            }
            DECIMAL | NUMERIC => {
                ensure!((5..=17).contains(&b.len()), "bad decimal length");
                let digits = b[1..].iter().rev().fold(0u128, |n, &x| n << 8 | u128::from(x));
                decimal(b[0] == 0, digits, scale)
            }
            // 1/300 s ticks, then days since 1900.
            DATETIME => date_time(i64::from(i32_at(b, 4)?) + DAYS_TO_1900, u64::from(u32_at(b, 0)?) / 300),
            SMALLDATETIME => date_time(i64::from(u16_at(b, 2)?) + DAYS_TO_1900, u64::from(u16_at(b, 0)?) * 60),
            DATE => date_time(uint(bytes(b, 0, 3)?) as i64, 0)[..10].to_string(),
            DATETIME2 => {
                ensure!((6..=8).contains(&b.len()) && scale <= 7, "bad datetime2 length");
                let (time, day) = b.split_at(b.len() - 3);
                date_time(uint(day) as i64, uint(time) / 10u64.pow(scale.into()))
            }
            NVARCHAR | NCHAR | NTEXT => utf16(b)?,
            VARCHAR | CHAR | TEXT => b.iter().map(|&c| cp1252(c)).collect(),
            GUID => bail!("identifier columns are not supported"),
            k => bail!("column type {k} is not supported"),
        })
    }

    pub fn utf16(b: &[u8]) -> Result<String> {
        ensure!(b.len() % 2 == 0, "odd-length Unicode text");
        Ok(char::decode_utf16(b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])))
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect())
    }

    /// Windows-1252, the code page of the North American and French shop databases.
    fn cp1252(c: u8) -> char {
        const HIGH: [char; 32] = [
            '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“',
            '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
        ];
        if (0x80..0xa0).contains(&c) { HIGH[c as usize - 0x80] } else { c as char }
    }

    fn decimal(negative: bool, digits: u128, scale: u8) -> String {
        let scale = scale as usize;
        let s = format!("{digits:0>width$}", width = scale + 1);
        let (int, frac) = s.split_at(s.len() - scale);
        format!("{}{int}{}{frac}", if negative { "-" } else { "" }, if scale > 0 { "." } else { "" })
    }

    const DAYS_TO_1900: i64 = 693_595;

    /// `YYYY-MM-DD HH:MM:SS` from days since 0001-01-01 and seconds of the day.
    fn date_time(days: i64, secs: u64) -> String {
        // Civil-from-days over 400-year eras that start on 1 March.
        let z = days + 306;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        format!("{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn text_forms() {
            assert_eq!(to_text(INT, 0, 0, &(-5i32).to_le_bytes()).unwrap(), "-5");
            assert_eq!(to_text(BIT, 0, 2, &[0b100]).unwrap(), "1");
            assert_eq!(to_text(BIT, 0, 1, &[0b100]).unwrap(), "0");
            assert_eq!(to_text(FLOAT, 0, 0, &0.1f64.to_le_bytes()).unwrap(), "0.1");
            assert_eq!(to_text(DECIMAL, 8, 0, &[1, 0x40, 0x78, 0x7d, 1, 0, 0, 0, 0]).unwrap(), "0.25000000");
            assert_eq!(to_text(DECIMAL, 2, 0, &[0, 0x39, 0x30, 0, 0]).unwrap(), "-123.45");
            assert_eq!(to_text(DECIMAL, 0, 0, &[1, 48, 0, 0, 0]).unwrap(), "48");
            assert_eq!(to_text(NVARCHAR, 0, 0, &[0xc9, 0, b't', 0]).unwrap(), "Ét");
            assert_eq!(to_text(VARCHAR, 0, 0, &[0xc9, 0x92]).unwrap(), "É’");
            assert!(to_text(INT, 0, 0, &[1, 2]).is_err());
            assert!(to_text(165, 0, 0, &[1]).is_err());
        }

        #[test]
        fn dates() {
            let dt = |days: i32, ticks: u32| to_text(DATETIME, 0, 0, &[ticks.to_le_bytes(), days.to_le_bytes()].concat()).unwrap();
            assert_eq!(dt(0, 0), "1900-01-01 00:00:00");
            assert_eq!(dt(-53_690, 0), "1753-01-01 00:00:00");
            assert_eq!(dt(36_582, 300 * 86_399 + 299), "2000-02-28 23:59:59");
            assert_eq!(dt(36_583, 0), "2000-02-29 00:00:00");
            assert_eq!(dt(45_586, 300 * 3661), "2024-10-23 01:01:01");
            // datetime2(7): 100 ns units, then days since 0001-01-01.
            let d2 = [&(36_610_000_000u64).to_le_bytes()[..5], &(45_586 + DAYS_TO_1900).to_le_bytes()[..3]].concat();
            assert_eq!(to_text(DATETIME2, 7, 0, &d2).unwrap(), "2024-10-23 01:01:01");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn page_checks() {
        let mut p = vec![0u8; PAGE];
        p[0] = 1;
        p[1] = PAGE_DATA;
        p[32] = 7;
        p[5] = 2; // checksum protection
        p[5000] = 0x5a;
        let sum = checksum(&p);
        p[60..64].copy_from_slice(&sum.to_le_bytes());
        assert!(check_page(&p, 7).is_ok());
        assert!(check_page(&p, 8).is_err());
        p[5000] = 0x5b;
        assert!(check_page(&p, 7).unwrap_err().to_string().contains("checksum"));
        p[5] = 1;
        assert!(check_page(&p, 7).unwrap_err().to_string().contains("torn-page"));
    }

    #[test]
    fn records_with_nulls_and_variable_columns() {
        // int 258 | NULL int | "ab" | "" , with the trailing empty value not stored.
        let mut r = vec![0x30, 0, 12, 0];
        r.extend(258i32.to_le_bytes());
        r.extend([0; 4]);
        r.extend([4, 0, 0b0010]); // four columns, second NULL
        r.extend([1, 0, 0, 0]);
        let end = r.len() + 4;
        let at = r.len() - 2;
        r[at..at + 2].copy_from_slice(&(end as u16).to_le_bytes());
        r.extend([b'a', 0, b'b', 0, 0xff]);
        let rec = Record::parse(&r).unwrap().unwrap();
        let col = |null_bit, place| Column { name: "c".into(), kind: 0, scale: 0, bit: 0, null_bit, place };
        let get = |c: Column| rec.column(&c).unwrap().map(|v| v.0.to_vec());
        assert_eq!(get(col(1, Place::Fixed { offset: 4, size: 4 })), Some(vec![2, 1, 0, 0]));
        assert_eq!(get(col(2, Place::Fixed { offset: 8, size: 4 })), None);
        assert_eq!(get(col(3, Place::Var(0))), Some(vec![b'a', 0, b'b', 0]));
        assert_eq!(get(col(4, Place::Var(1))), Some(vec![]));
        assert_eq!(get(col(5, Place::Var(2))), None); // added after the row was written
        assert!(rec.column(&col(1, Place::Fixed { offset: 10, size: 4 })).is_err());
        // Forwarding stubs and ghosts are not rows; cut-off rows are errors.
        assert!(Record::parse(&[0x04, 0, 0, 0]).unwrap().is_none());
        assert!(Record::parse(&[0x0c, 0, 0, 0]).unwrap().is_none());
        assert!(Record::parse(&r[..15]).is_err());
    }

    #[test]
    fn broken_files_are_errors() {
        assert!(Database::open_mdf("empty.mdf", Cursor::new(Vec::new())).is_err());
        assert!(Database::open_mdf("zeros.mdf", Cursor::new(vec![0; 20 * PAGE])).is_err());
        let e = Database::open_mdf("ones.mdf", Cursor::new(vec![1; 20 * PAGE])).err().unwrap();
        assert!(e.to_string().contains("ones.mdf"), "{e}");
    }

    #[test]
    fn tape_streams() {
        fn block(tag: &[u8; 4], streams: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
            let mut b = vec![0; 96];
            b[..4].copy_from_slice(tag);
            b[8] = 96;
            b[88..93].copy_from_slice(&[0x1f, 0xa0, 0, 0, 9]);
            for (tag, data) in streams {
                b.extend(*tag);
                b.extend([0; 4]);
                b.extend((data.len() as u64).to_le_bytes());
                b.extend([0; 6]);
                b.extend(data);
                b.resize(b.len().next_multiple_of(4), 0);
            }
            b
        }
        let mut t = block(b"TAPE", &[(b"SPAD", vec![0; 9])]);
        t.extend(block(b"SFMB", &[]));
        t.extend(block(b"SSET", &[(b"SPAD", vec![0; 2])]));
        let data_at = t.len() + 96 + 22 + 2;
        t.extend(block(b"MSDA", &[(b"MQDA", vec![0; 2 + 2 * PAGE]), (b"MQDA", vec![]), (b"SPAD", vec![0; 6])]));
        t.extend(block(b"ESET", &[(b"SPAD", vec![0; 6])]));
        let sets = tape::backup_sets(&mut Cursor::new(&t)).unwrap();
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].page_streams, [(data_at as u64, 2 * PAGE as u64)]);
        assert_eq!(sets[0].written, 0x1fa0000009);
        assert!(tape::backup_sets(&mut Cursor::new(&t[..t.len() / 2])).is_err());
        assert!(tape::backup_sets(&mut Cursor::new(b"MSSQLBAK".repeat(40))).is_err());
    }
}
