//! The files a paint shop already has: which of them OpenFormula can read, and their tables.
//!
//! | file                                             | holds                                  |
//! |--------------------------------------------------|----------------------------------------|
//! | `FormulaData*.bak`, `CustomerData*.bak`          | FormulaPro SQL Server backups          |
//! | `FB*.ZIP` / `formulabook.mdf`                    | one X-Rite ColorDesigner formula book  |
//! | `Database.zip` / `FM_DATA_*.mdf`                 | X-Rite FM ColorPro brand databases     |
//! | 7-Zip self-extractor (`.exe`)                    | ColorDesigner updater with `FB*.ZIP`s  |
//!
//! Programs are only read as archives, never run. Table contents follow the queries in
//! `tools/sql/export.sh`, so the importers see the same columns either way.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{ensure, Context, Result};
use zip::ZipArchive;

use crate::export::{Table, Tables};
use crate::mssql_file::{tape, Database, ReadSeek, Value};

const BOOK_MDF: &str = "formulabook.mdf";
/// Larger archive members are refused; the biggest real one is about 150 MB.
const MAX_MEMBER: u64 = 2 << 30;

// --- recognition ---------------------------------------------------------------------------------

/// The readable files of one folder.
#[derive(Debug, Default, PartialEq)]
pub struct ShopFiles {
    pub formula_baks: Vec<PathBuf>,
    pub customer_baks: Vec<PathBuf>,
    /// Zips or loose files holding a `formulabook.mdf`.
    pub books: Vec<PathBuf>,
    /// ColorDesigner update programs.
    pub updaters: Vec<PathBuf>,
    /// Zips or loose files holding `FM_DATA_*.mdf`.
    pub brands: Vec<PathBuf>,
    /// There are other backups, which FormulaPro writes for dispenser settings.
    pub dispenser_baks: bool,
}

impl ShopFiles {
    /// Look at the files directly in `dir` and, with `children`, in its immediate child folders.
    pub fn scan(dir: &Path, children: bool) -> Self {
        let (mut files, dirs) = list(dir);
        if children {
            dirs.iter().for_each(|d| files.extend(list(d).0));
        }
        Self::sort_out(files)
    }

    /// Look through an X-Rite update, whose FM ColorPro databases are two folders down, once per
    /// language (`FM COLORPRO/ENGLISH/Database.zip`). Only one language is kept, English if there:
    /// the others repeat its brands.
    pub fn scan_update(dir: &Path) -> Self {
        let (mut files, dirs) = list(dir);
        for d in &dirs {
            let (below, deeper) = list(d);
            files.extend(below);
            let brand = |p: &PathBuf| lower_name(p) == "database.zip" || is_brand_mdf(&lower_name(p));
            files.extend(deeper.iter().flat_map(|d| list(d).0).filter(brand));
        }
        let all = Self::sort_out(files);
        let brands = match (english_only(&all.brands), all.brands.first()) {
            (Some(english), _) => english,
            (None, Some(first)) => all.brands.iter().filter(|p| p.parent() == first.parent()).cloned().collect(),
            (None, None) => Vec::new(),
        };
        Self { updaters: all.updaters, brands, ..Self::default() }
    }

    fn sort_out(files: Vec<PathBuf>) -> Self {
        let mut found = Self::default();
        for path in files {
            let name = lower_name(&path);
            let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, ""));
            match ext {
                "bak" => match () {
                    _ if stem.starts_with("formuladata") => push_if(&mut found.formula_baks, path, tape::is_tape),
                    _ if stem.starts_with("customerdata") => push_if(&mut found.customer_baks, path, tape::is_tape),
                    _ => found.dispenser_baks = true,
                },
                "zip" => {
                    // An unreadable zip with the right name is kept, so that importing it says why.
                    let members = open_zip(&path).map(|z| member_names(&z).iter().map(|m| m.to_lowercase()).collect::<Vec<_>>());
                    let holds = |by_name: bool, want: fn(&str) -> bool| members.as_ref().map_or(by_name, |m| m.iter().any(|m| want(m)));
                    if holds(stem.starts_with("fb"), |m| m == BOOK_MDF) {
                        found.books.push(path);
                    } else if holds(stem == "database", is_brand_mdf) {
                        found.brands.push(path);
                    }
                }
                "mdf" if name == BOOK_MDF => found.books.push(path),
                "mdf" if is_brand_mdf(&name) => found.brands.push(path),
                "exe" => push_if(&mut found.updaters, path, |p| File::open(p).is_ok_and(|mut f| archive_start(&mut f).is_ok())),
                _ => {}
            }
        }
        found
    }

    pub fn has_xrite(&self) -> bool {
        !(self.books.is_empty() && self.updaters.is_empty() && self.brands.is_empty())
    }

    /// Whether a formula library can be built from these files.
    pub fn has_formulas(&self) -> bool {
        !self.formula_baks.is_empty() || self.has_xrite()
    }
}

/// The databases in the first folder called English, if there is one; the folders of the other
/// languages beside it repeat its brands.
pub fn english_only(brands: &[PathBuf]) -> Option<Vec<PathBuf>> {
    let folder = brands.iter().filter_map(|p| p.parent()).find(|d| lower_name(d).contains("english"))?;
    Some(brands.iter().filter(|p| p.parent() == Some(folder)).cloned().collect())
}

fn push_if(list: &mut Vec<PathBuf>, path: PathBuf, test: impl Fn(&Path) -> bool) {
    if test(&path) {
        list.push(path);
    }
}

/// (files, folders) directly in `dir`, by name.
fn list(dir: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
    all.sort();
    let (dirs, files): (Vec<_>, Vec<_>) = all.into_iter().partition(|p| p.is_dir());
    (files.into_iter().filter(|p| p.is_file()).collect(), dirs)
}

fn lower_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().to_lowercase()
}

/// File name of an archive member, without its folders.
fn base_name(member: &str) -> &str {
    member.rsplit(['/', '\\']).next().unwrap_or(member)
}

fn is_brand_mdf(lower: &str) -> bool {
    lower.starts_with("fm_data_") && lower.ends_with(".mdf")
}

/// The most recently written of several backups.
pub fn newest(baks: &[PathBuf]) -> Option<&PathBuf> {
    baks.iter().max_by_key(|p| (tape::written(p), *p))
}

// --- archives --------------------------------------------------------------------------------------

type Zip = ZipArchive<Box<dyn ReadSeek>>;

fn open_zip(path: &Path) -> Result<Zip> {
    let f = io::BufReader::new(File::open(path)?);
    ZipArchive::new(Box::new(f) as Box<dyn ReadSeek>).with_context(|| format!("{} could not be opened", path.display()))
}

/// File names in the zip, by index; a name that cannot be read is empty.
fn member_names(zip: &Zip) -> Vec<String> {
    zip.file_names().map(|n| n.map(|n| base_name(&n).to_string()).unwrap_or_default()).collect()
}

/// The first member whose lower-case file name is `name`, unpacked in memory.
fn read_member(zip: &mut Zip, name: &str) -> Result<Option<Vec<u8>>> {
    let Some(i) = member_names(zip).iter().position(|n| n.to_lowercase() == name) else { return Ok(None) };
    let member = zip.by_index(i)?;
    let size = member.size();
    read_all(member, size).with_context(|| format!("unpack {name}")).map(Some)
}

fn read_all(from: impl Read, size: u64) -> Result<Vec<u8>> {
    ensure!(size <= MAX_MEMBER, "it is too large");
    let mut data = Vec::with_capacity(size as usize);
    from.take(size + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 == size, "it is not the size the archive says");
    Ok(data)
}

/// Offset of the 7z archive in a 7-Zip self-extracting program, which follows the Windows image
/// and an install script.
fn archive_start(f: &mut (impl Read + Seek)) -> Result<u64> {
    const START: &[u8] = b";!@Install@!UTF-8!";
    const END: &[u8] = b";!@InstallEnd@!";
    const SIGNATURE: &[u8] = b"7z\xbc\xaf\x27\x1c";
    let mut read = |at: u64, n: u64| -> Result<Vec<u8>> {
        f.seek(SeekFrom::Start(at))?;
        let mut b = Vec::new();
        (&mut *f).take(n).read_to_end(&mut b)?;
        Ok(b)
    };
    let u16_at = |b: &[u8], at: usize| b.get(at..at + 2).map(|b| u64::from(u16::from_le_bytes([b[0], b[1]]))).context("short header");
    let u32_at = |b: &[u8], at: usize| b.get(at..at + 4).map(|b| u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))).context("short header");

    let dos = read(0, 64)?;
    ensure!(dos.starts_with(b"MZ"), "not a Windows program");
    let pe_at = u32_at(&dos, 60)?;
    let pe = read(pe_at, 24)?;
    ensure!(pe.starts_with(b"PE\0\0"), "not a Windows program");
    let sections = u16_at(&pe, 6)?;
    let table = read(pe_at + 24 + u16_at(&pe, 20)?, 40 * sections)?;
    let mut image_end = 0;
    for s in table.chunks_exact(40) {
        image_end = image_end.max(u32_at(s, 16)? + u32_at(s, 20)?);
    }
    let script = read(image_end, 64 << 10)?;
    ensure!(script.starts_with(START), "no install script after the program");
    let end = find(&script, END).context("the install script does not end")? + END.len();
    let archive = find(&script[end..], SIGNATURE).filter(|&gap| gap <= 4).context("no archive after the install script")?;
    Ok(image_end + (end + archive) as u64)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The rest of a file from `start`, as its own file.
struct Tail<R> {
    inner: R,
    start: u64,
}

impl<R: Read> Read for Tail<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<R: Seek> Seek for Tail<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(n) => SeekFrom::Start(n.checked_add(self.start).ok_or(io::ErrorKind::InvalidInput)?),
            other => other,
        };
        self.inner.seek(to)?.checked_sub(self.start).ok_or_else(|| io::ErrorKind::InvalidInput.into())
    }
}

// --- X-Rite databases --------------------------------------------------------------------------------

/// Where one database file is.
enum Place {
    File(PathBuf),
    /// Member `.1` (lower-case name) of the zip `.0`.
    InZip(PathBuf, String),
    /// `formulabook.mdf` inside a formula-book zip that came out of an update program.
    Packed(Vec<u8>),
}

/// One formula book or brand database, not opened yet.
pub struct Dataset {
    /// Database name: `XCD_FB2198`, `FM_DATA_RONA`.
    pub name: String,
    /// What the person knows it as: the part number `CF705-2198`, the brand `RONA`.
    pub label: String,
    version: Vec<u32>,
    place: Place,
}

impl Dataset {
    pub fn open(&self) -> Result<ShopTables> {
        let unpack = |zip: &mut Zip, member: &str| -> Result<Database> {
            let data = read_member(zip, member)?.with_context(|| format!("{member} is not in the zip"))?;
            Database::open_mdf(member, Cursor::new(data))
        };
        let db = match &self.place {
            Place::File(p) => Database::open_mdf(&p.display().to_string(), File::open(p)?)?,
            Place::InZip(p, member) => unpack(&mut open_zip(p)?, member)?,
            Place::Packed(zip) => unpack(&mut ZipArchive::new(Box::new(Cursor::new(zip.clone())) as Box<dyn ReadSeek>)?, BOOK_MDF)?,
        };
        Ok(ShopTables { name: self.name.clone(), db })
    }
}

/// What could not be used, or was left out on purpose, in words for the person.
pub type Notes = Vec<String>;

/// Every ColorDesigner formula book, one per part number (the newest version wins). When there
/// are several update programs only the first is used: the others repeat its books or have them
/// in another language.
pub fn books(files: &ShopFiles) -> (Vec<Dataset>, Notes) {
    let mut books: Vec<Dataset> = Vec::new();
    let mut notes = Vec::new();
    let mut add = |found: Result<Dataset>, from: &Path, notes: &mut Notes| match found {
        Err(e) => notes.push(format!("{} could not be read: {e:#}", file_name(from))),
        Ok(b) => match books.iter_mut().find(|o| o.label == b.label) {
            Some(old) if b.version > old.version => *old = b,
            Some(_) => {}
            None => books.push(b),
        },
    };
    for path in &files.books {
        add(book(path), path, &mut notes);
    }
    for path in files.updaters.iter().take(1) {
        match updater_books(path) {
            Err(e) => notes.push(format!("{} could not be read: {e:#}", file_name(path))),
            Ok(found) => found.into_iter().for_each(|b| add(b, path, &mut notes)),
        }
    }
    if let [used, others @ ..] = &files.updaters[..] {
        if !others.is_empty() {
            notes.push(format!("Only {} was used; to import another update program, put it in a folder of its own.", file_name(used)));
        }
    }
    books.sort_by(|a, b| a.name.cmp(&b.name));
    (books, notes)
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

fn book(path: &Path) -> Result<Dataset> {
    if lower_name(path).ends_with(".zip") {
        return zipped_book(open_zip(path)?, &file_name(path), |member| Place::InZip(path.to_path_buf(), member));
    }
    // A loose formulabook.mdf says what it is only inside; its folder is usually the book's name.
    let folder = path.parent().map(file_name).unwrap_or_default();
    let mut b = Dataset { name: format!("XCD_{folder}"), label: String::new(), version: Vec::new(), place: Place::File(path.to_path_buf()) };
    let info = b.open()?.load("Database", 3)?;
    let info = info.rows().next().context("MATCHRITEDATABASE is empty")??;
    b.label = info.os(1).unwrap_or(&folder).to_string();
    b.version = version(info.os(2).unwrap_or(""));
    Ok(b)
}

fn zipped_book(mut zip: Zip, name: &str, place: impl FnOnce(String) -> Place) -> Result<Dataset> {
    // NAME.DAT: part number, version, title, then the units.
    let info = read_member(&mut zip, "name.dat")?.unwrap_or_default();
    let info = String::from_utf8_lossy(&info);
    let mut lines = info.lines().map(str::trim);
    let name = stem(name);
    Ok(Dataset {
        name: format!("XCD_{name}"),
        label: lines.next().filter(|l| !l.is_empty()).unwrap_or(name).to_string(),
        version: version(lines.next().unwrap_or("")),
        place: place(BOOK_MDF.into()),
    })
}

/// `1.80` → [1, 80].
fn version(text: &str) -> Vec<u32> {
    text.trim().split('.').map_while(|p| p.parse().ok()).collect()
}

/// The formula-book zips inside an update program. The program is read, never run.
fn updater_books(path: &Path) -> Result<Vec<Result<Dataset>>> {
    let mut f = io::BufReader::new(File::open(path)?);
    let start = archive_start(&mut f)?;
    let mut tail = Tail { inner: f, start };
    tail.seek(SeekFrom::Start(0))?;
    let mut archive = sevenz_rust2::ArchiveReader::new(tail, sevenz_rust2::Password::empty())?;
    let mut books = Vec::new();
    archive.for_each_entries(|entry, data| {
        let name = base_name(entry.name());
        let lower = name.to_lowercase();
        if !entry.is_directory() && lower.starts_with("fb") && lower.ends_with(".zip") {
            books.push(read_all(data, entry.size()).and_then(|bytes| {
                let zip = ZipArchive::new(Box::new(Cursor::new(bytes.clone())) as Box<dyn ReadSeek>)?;
                zipped_book(zip, name, |_| Place::Packed(bytes))
            }));
        }
        Ok(true)
    })?;
    ensure!(!books.is_empty(), "it has no formula books");
    Ok(books)
}

/// Every FM ColorPro brand database, the first one when several files have the same brand.
pub fn brands(files: &ShopFiles) -> (Vec<Dataset>, Notes) {
    let mut brands = Vec::new();
    let mut notes = Vec::new();
    let mut seen = HashSet::new();
    for path in &files.brands {
        let found: Vec<(String, Place)> = if lower_name(path).ends_with(".zip") {
            match open_zip(path) {
                Err(e) => {
                    notes.push(format!("{} could not be read: {e:#}", file_name(path)));
                    continue;
                }
                Ok(zip) => member_names(&zip)
                    .into_iter()
                    .filter(|m| is_brand_mdf(&m.to_lowercase()))
                    .map(|m| (m.clone(), Place::InZip(path.clone(), m.to_lowercase())))
                    .collect(),
            }
        } else {
            vec![(file_name(path), Place::File(path.clone()))]
        };
        let total = found.len();
        let before = brands.len();
        for (file, place) in found {
            if seen.insert(file.to_lowercase()) {
                let name = stem(&file).to_string();
                let label = name["FM_DATA_".len()..].to_string();
                brands.push(Dataset { name, label, version: Vec::new(), place });
            }
        }
        if brands.len() - before < total {
            notes.push(format!("{} repeats brands that were already found, so those were left out.", path.display()));
        }
    }
    brands.sort_by(|a, b| a.name.cmp(&b.name));
    (brands, notes)
}

// --- tables --------------------------------------------------------------------------------------------

/// A shop database seen through the queries of `tools/sql/export.sh`.
pub struct ShopTables {
    name: String,
    db: Database,
}

impl ShopTables {
    pub fn open_bak(path: &Path) -> Result<Self> {
        Ok(Self { name: file_name(path), db: Database::open_bak(path)? })
    }

    pub fn database(&self) -> &Database {
        &self.db
    }
}

/// (table name for the importers, SQL Server table, columns).
const SELECTS: &[(&str, &str, &str)] = &[
    // FormulaPro FormulaData
    ("Source", "Source", "Id Name Key"),
    ("Language", "Language", "Id Name Culture"),
    ("ColorantSystem", "ColorantSystem", "Id Name Increments IncrementLabel LiquidTypeId RoundingFactor"),
    ("Colorant", "Colorant", "Id ColorantSystemId Name SortOrder Units LiquidTypeId Red Green Blue"),
    ("CanSize", "CanSize", "Id Name Units AmountUOM Amount"),
    ("CanSizeLabel", "CanSizeLabel", "Id LanguageId Name"),
    ("Product", "Product", "SourceId Id Line Series"),
    ("ProductLabel", "ProductLabel", "SourceId Id LanguageId Line Series"),
    ("ProductBase", "ProductBase", "SourceId Id ProductId Name ComponentABase ComponentBBase AvailableCanSizes NominalFill MinFill MaxFill"),
    ("ProductBaseLabel", "ProductBaseLabel", "SourceId Id LanguageId Name"),
    ("ProductGroup", "ProductGroup", "SourceId Id Name Type"),
    ("ProductGroupProduct", "ProductGroupProduct", "SourceId ProductGroupId ProductId"),
    ("ColorGroup", "ColorGroup", "SourceId Id Name Type"),
    ("ColorGroupLabel", "ColorGroupLabel", "SourceId Id LanguageId Name"),
    ("ColorGroupColor", "ColorGroupColor", "SourceId ColorGroupId ColorId"),
    ("Color", "Color", "SourceId Id Number Name IsCompetitorColor ColorStandardId"),
    ("ColorLabel", "ColorLabel", "SourceId Id LanguageId Number Name"),
    ("ColorStandard", "ColorStandard", "SourceId Id Red Green Blue"),
    ("ColorStandardLab", "ColorStandardMeasurement", "SourceId ColorStandardId LAB_L LAB_A LAB_B MeasurementClass"),
    ("Formula", "Formula", "SourceId Id Version ColorantSystemId CanSizeId BaseColorantSystemId Notes"),
    ("FormulaComponent", "FormulaComponent", "SourceId Id FormulaId Version ColorantId Units AmountUOM Amount"),
    ("ProductFormula", "ProductFormula", "SourceId ProductId ColorId ProductBaseId ProductBaseRuleId FormulaId FormulaVersion"),
    ("Comment", "Comment", "SourceId Id Comment"),
    ("CommentLabel", "CommentLabel", "SourceId Id LanguageId Comment"),
    ("FormulaComment", "FormulaComment", "SourceId FormulaId Version CommentId"),
    ("Configuration", "Configuration", "SourceId Key Value"),
    // FormulaPro CustomerData
    ("Customer", "Customer", "Id Name Company PhoneNumber Email AddressLine1 AddressLine2 City State PostalCode Country Comment DateCreated"),
    (
        "CustomFormula",
        "CustomFormula",
        "Id CustomerId Name Code CanSizeId ProductId ProductBaseId ProductLine ProductSeries BaseName BaseComponentA ColorantSystemId \
         ColorantSystemName Increments IncrementsLabel Comments JobInfo JobLocation DateCreated LastModified ProductSourceId",
    ),
    ("CustomFormulaComponent", "CustomFormulaComponent", "CustomFormulaId SortOrder ColorantId ColorantName Units AmountUOM Amount"),
    // X-Rite FM ColorPro
    ("Brand", "tblBrand", "fldBrandName fldPartNumber fldRevision fldBrandType"),
    ("KeyInfo", "tblKeyInfo", "fldOrder fldKeyName fldKeyValue"),
    ("Parsing", "tblParsingInfo", "fldShotDelimiter fldShotsPerUnit fldImpliedUnit"),
    ("ContainerSize", "tblContainerSize", "fldContainerSizeID fldContainerSize"),
    ("AvailableSizes", "tblAvailableSizes", "fldAvailableSizesID fldContainerSizeID"),
    ("Ingredient", "tblIngredient", "fldIngredientID fldIngredient fldDispensable"),
    ("FormulaIngredient", "tblFormulaIngredientsLink", "fldFormulaIngredientsID fldIngredientID fldAmount fldOrder"),
    // X-Rite ColorDesigner
    ("Database", "MATCHRITEDATABASE", "DatabaseName DatabasePartNumber DatabaseVersion"),
    ("Delimiters", "DELIMITERS", "MajorUnit MinorUnit SubMinorUnit SubSubMinorUnit"),
    ("Colorants", "COLORANTS", "ColorantId ColorantName R G B"),
    ("CanSizes", "CANSIZES", "CanSizeId CanName CanVolume IsDefault"),
    ("Bases", "BASES", "BaseId BaseName DisplayName"),
    ("ProductLines", "PRODUCTLINES", "ProductLineId Option1 Option2 Option3 Option4 ProductName BaseId"),
    ("Collections", "COLORCOLLECTIONS", "CollectionId CollectionName"),
    ("Colors", "COLORS", "ColorId ColorNumber ColorName CollectionId"),
    ("Formulas", "FORMULAS", "FormulaId ColorId NativeCanSizeId ProductLineId"),
    ("Quantities", "COLORANTQUANTITIES", "FormulaId ColorantId MajorAmount MinorAmount SubMinorAmount SubSubMinorAmount"),
];

impl Tables for ShopTables {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn load(&self, name: &str, columns: usize) -> Result<Table> {
        let mut t = Table::new(name, columns);
        match name {
            // FormulaKeys JOIN tblFormula ON fldFormulaKeysID = FormulaID.
            "Formula" if self.db.has_table("FormulaKeys") => {
                let mut formulas: HashMap<i64, Vec<Vec<Value>>> = HashMap::new();
                self.db.scan(
                    "tblFormula",
                    &["fldFormulaKeysID", "fldFormulaIngredientsID", "fldFormulaSizeID", "fldAvailableSizesID"],
                    |r| {
                        if let Some(key) = &r[0] {
                            formulas.entry(whole(key)?).or_default().push(r[1..].to_vec());
                        }
                        Ok(())
                    },
                )?;
                let keys = ["FormulaID", "Key1", "Key2", "Key3", "Key4", "Key5", "Key6", "Key7", "Key8", "Key9", "Key10"];
                self.db.scan("FormulaKeys", &keys, |r| {
                    let Some(id) = r[0].as_deref().map(whole).transpose()? else { return Ok(()) };
                    for f in formulas.get(&id).into_iter().flatten() {
                        let mut row = r.to_vec();
                        row[0] = Some(id.to_string());
                        row.extend_from_slice(f);
                        t.push(&row)?;
                    }
                    Ok(())
                })?;
            }
            // Distinct (product line, can size) over the formulas' allowed sizes.
            "LineCanSizes" => {
                let mut lines: HashMap<Value, Value> = HashMap::new();
                self.db.scan("FORMULAS", &["FormulaId", "ProductLineId"], |r| {
                    lines.insert(r[0].clone(), r[1].clone());
                    Ok(())
                })?;
                let mut seen = HashSet::new();
                self.db.scan("ALLOWEDCANSIZES", &["FormulaId", "CanSizeId"], |r| {
                    if let Some(line) = lines.get(&r[0]) {
                        let row = [line.clone(), r[1].clone()];
                        if seen.insert(row.clone()) {
                            t.push(&row)?;
                        }
                    }
                    Ok(())
                })?;
            }
            _ => {
                let &(_, table, cols) = SELECTS.iter().find(|s| s.0 == name).with_context(|| format!("unknown table {name}"))?;
                let cols: Vec<&str> = cols.split_whitespace().collect();
                self.db.scan(table, &cols, |r| match name {
                    "ColorStandardLab" if r[5].as_deref() == Some("1") => t.push(&r[..5]),
                    "ColorStandardLab" => Ok(()),
                    "CustomFormulaComponent" if r[1].is_none() => {
                        let mut row = r.to_vec();
                        row[1] = Some("0".into());
                        t.push(&row)
                    }
                    _ => t.push(r),
                })?;
            }
        }
        Ok(t)
    }
}

/// `CAST(x AS int)` for ids kept as text or decimals.
fn whole(text: &str) -> Result<i64> {
    let t = text.trim();
    t.split('.').next().unwrap_or(t).parse().with_context(|| format!("{text:?} is not a whole number"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// A zip with empty members of these names.
    pub fn zip_with(path: &Path, members: &[(&str, &[u8])]) {
        let mut z = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, data) in members {
            z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    /// A tiny Windows program with `overlay` after its only section.
    pub fn program(overlay: &[u8]) -> Vec<u8> {
        let mut b = vec![0; 512];
        b[..2].copy_from_slice(b"MZ");
        b[60] = 64;
        b[64..68].copy_from_slice(b"PE\0\0");
        b[70] = 1; // one section, no optional header
        b[64 + 24 + 16..][..4].copy_from_slice(&256u32.to_le_bytes());
        b[64 + 24 + 20..][..4].copy_from_slice(&256u32.to_le_bytes());
        b.extend(overlay);
        b
    }

    #[test]
    fn updater_archive_offset() {
        let script = b";!@Install@!UTF-8!\nRunProgram=\"x\"\n;!@InstallEnd@!7z\xbc\xaf\x27\x1crest";
        let exe = program(script);
        let at = archive_start(&mut Cursor::new(&exe)).unwrap() as usize;
        assert!(exe[at..].starts_with(b"7z\xbc\xaf"));
        assert!(archive_start(&mut Cursor::new(program(b"other overlay"))).is_err());
        assert!(archive_start(&mut Cursor::new(program(b""))).is_err());
        assert!(archive_start(&mut Cursor::new(b"MZ")).is_err());
        assert!(archive_start(&mut Cursor::new(b"PK")).is_err());
    }

    #[test]
    fn versions_order_numerically() {
        assert!(version("1.80") > version("1.50"));
        assert!(version("1.10") > version("1.9"));
        assert!(version("") < version("1.00"));
    }

    #[test]
    fn newest_book_per_part_number() {
        let d = std::env::temp_dir().join(format!("of-books-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for (file, info) in [("FB1.ZIP", "CF1\r\n1.50\r\n"), ("FB2.ZIP", "CF1\r\n1.80\r\n"), ("FB3.ZIP", "CF3\r\n1.00\r\n")] {
            zip_with(&d.join(file), &[(BOOK_MDF, b""), ("NAME.DAT", info.as_bytes())]);
        }
        std::fs::write(d.join("FB4.ZIP"), b"broken").unwrap();
        let (found, notes) = books(&ShopFiles::scan(&d, false));
        let found: Vec<_> = found.iter().map(|b| (b.name.as_str(), b.label.as_str())).collect();
        assert_eq!(found, [("XCD_FB2", "CF1"), ("XCD_FB3", "CF3")]);
        assert!(notes.len() == 1 && notes[0].starts_with("FB4.ZIP could not be read"), "{notes:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
