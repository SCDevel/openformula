# X-Rite formula data formats (as imported by OpenFormula)

Both X-Rite sources are SQL Server databases. `crates/of-import/src/shop.rs` finds them in the
shop's zips and update program, `mssql_file.rs` reads their tables, and
`{fm_colorpro,colordesigner}.rs` import the rows. A text export from the local `openformula-sql`
container (`tools/sql/export.sh`) gives the same rows.

## FM ColorPro (`FM_DATA_<Brand>.mdf`, one database per brand)

| table | use |
|---|---|
| `tblBrand` | brand name, part number (`SW2976`), revision letter, type (`MfgFormulaBook`) |
| `tblKeyInfo` | meaning of `FormulaKeys.Key1..Key10`: "Color Number", "Formula Number", "Product", "Finish", "Finish / Description", "Color Name", "Formula Name", "Formula Name-French", "Base" (may appear twice: code, then name), "DisplayField*" |
| `FormulaKeys` + `tblFormula` | one row per formula: keys, ingredient list id, formula can size, available-sizes group |
| `tblFormulaIngredientsLink` | ingredient list: ingredient id, **amount as text**, order |
| `tblIngredient` | colorant codes (BX, CX, … the same PPG tint codes) |
| `tblContainerSize` / `tblAvailableSizes` | can names only ("One Gallon", "2.5Gallon", "11.4L"), so the volume is parsed from the name |
| `tblParsingInfo` | amount syntax: delimiter `Y`, 48 shots per unit, implied unit 1 = ounce (the same in every brand) |

Amount text: `"2Y34"` = 2 oz + 34 shots, `"4Y"` = 4 oz, `"14"` = 14 shots (no ounces), `".5"` = ½ shot.
These match ColorDesigner book FB2198 for the same colour. For example, RONA 261-616 MEDIUM
GREY, L40-22X FLAT, gallon: BX 2Y34, CX 14, DX 3, WX 2Y44. `fldRGB` is always NULL, so swatches
are borrowed from PPG colour standards with the same colour number.

`FM_DATA_Custom` is empty. `FM_DATA_MistintProcess` holds 2 utility formulas.

## ColorDesigner formula books (2026 update: `FB*.ZIP` → `formulabook.mdf`)

The update is a 7z-extractable self-extractor. The `FD*.ZIP` files are fandecks (spectral
standards), `FB*.ZIP` files are formula books, and `P*.ZIP` files are program data.

| table | use |
|---|---|
| `MATCHRITEDATABASE` | book name, part number (`CF705-2198`), version |
| `DELIMITERS` | `MajorUnit 1 / MinorUnit 48 / SubMinorUnit 8 / SubSubMinorUnit 0` |
| `COLORANTS` | code + R,G,B |
| `CANSIZES` | name + `CanVolume` in fl oz |
| `PRODUCTLINES` | Option1–4, ProductName, BaseId (a product line = product + base) |
| `BASES`, `COLORS`, `COLORCOLLECTIONS` | names |
| `FORMULAS` | ColorId × ProductLineId → NativeCanSizeId |
| `COLORANTQUANTITIES` | Major / Minor / SubMinor / SubSubMinor per colorant |
| `ALLOWEDCANSIZES` | per-formula can sizes (unioned per product line) |

Shots = `Major·48 + Minor + SubMinor/8`. The FM and ColorDesigner copies of Valspar, Cabot,
Krylon and Minwax import with identical formula and component counts and identical amounts.
