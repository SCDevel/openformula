# PPG EFB (FormulaPro) data model — reverse-engineering notes

Source of truth for OpenFormula's canonical schema. Derived from the shipped assemblies in
`software/FORMULAPRO/EFB_APP/` (EFB client v2.1.16.12334, .NET Framework 4.5, unobfuscated).

Legend: **[O]** observed directly in metadata/CIL · **[D]** derived from reading CIL control flow ·
**[I]** inferred, needs confirmation against restored data · **[?]** open.

Method: REA `inspect_managed_artifact` / `inspect_managed_members` to confirm complete, clean
metadata (evidence `ev_2bd64327…`, `ev_a2a60fb7…`), then local `monodis` IL dumps for bulk reading.
`PPG.EFB.Client.UI.dll` could not be fully dumped (monodis crashes) — see open items.

---

## 1. Storage schema (SQL Server, database `FormulaData`)

The EF6 model embeds its exact store schema: `PPG.EFB.Client.Data.dll` manifest resources
`FormulaData.{csdl,ssdl,msl}` and `CustomerData.{csdl,ssdl,msl}` **[O]**. 43 tables in `FormulaData`.

Almost every table is partitioned by **`SourceId`** (a data distribution / brand source; `Source(Id, Name, Key)`),
and most keys are composite `(Id, SourceId)`. **Formulas are versioned.**

### Lookup-critical tables [O]

| Table | PK | Columns |
|---|---|---|
| `Source` | Id | Name, Key, LastModified |
| `Product` | Id, SourceId | Line (= product name), Series?, FormulationTypeId?, ColorMatchKey? |
| `ProductBase` | Id, SourceId | ProductId, Name?, ComponentABase, ComponentBBase?, **AvailableCanSizes** (int bitmask), NominalFill, MinFill?, MaxFill?, CorrectionFill? |
| `ProductBaseRule` | Id, SourceId | ProductBaseId, TintPC, MaxTint?, MaxTintUOM, Units, MaxTintCanSizeId, CheckOverfill |
| `Color` | Id, SourceId | Number, Name, IsCompetitorColor, ColorStandardId |
| `ColorStandard` | Id, SourceId | Red?, Green?, Blue? (tinyint) → **swatch RGB** |
| `ColorGroup` | Id, SourceId | Name, Type (1=Company, 2=Collection) → **color card / fan deck** |
| `ColorGroupColor` | ColorId, ColorGroupId, SourceId | (link) |
| `Formula` | **Id, Version, SourceId** | ColorantSystemId, **CanSizeId**, BaseColorantSystemId?, Notes?, FormulaKey (guid), IsMasterProductFormula? |
| `FormulaComponent` | Id, SourceId | FormulaId, **Version**, ColorantId, **Units** (nvarchar), **AmountUOM** (int), **Amount** (decimal?) |
| `ProductFormula` | SourceId, ProductFormulaId(bigint), ProductFormulaVersion | ProductId, ProductBaseId, ProductBaseRuleId, FormulaId, FormulaVersion, **ColorId** |
| `ColorFormula` | SourceId, FormulaId, FormulaVersion, ColorId | (link color↔formula, product-independent) |
| `ColorantSystem` | Id | Name, **Increments** (display denominator), IncrementLabel, LiquidTypeId, **RoundingFactor?** |
| `Colorant` | Id | Name (code, e.g. "B"), ColorantSystemId, SortOrder, Units, LowLevelUOM, LowLevel, LiquidTypeId, Red?/Green?/Blue? |
| `CanSize` | Id | Name, Units, AmountUOM, Amount |
| `CanSizeRatio` | SourceCanSizeId, TargetCanSizeId | Ratio (decimal) |
| `Configuration` | Id | SourceId, Key, Value (see `FormulaConfigKey`) |

Localized display names live in `*Label` tables keyed `(Id, SourceId, LanguageId)`:
`ColorLabel(Number, Name)`, `ProductLabel(Line, Series)`, `ProductBaseLabel(Name)`, `CanSizeLabel(Name)`,
`ColorGroupLabel(Name)`, `ColorantSystemLabel(Name, IncrementLabel)`, `FormulaLabel(Notes)`. `Language(Id, Name, Culture)`.

Comments: `Comment`/`CommentLabel`, attached via `FormulaComment` (per formula version) and
`ProductFormulaComment`.

Spectral data (future colour-matching phase): `ColorStandardMeasurement` — reflectance 400–700 nm
in 10 nm steps, plus LAB/XYZ with illuminant/observer.

### Key relationships [O] (SSDL referential constraints)

```
FormulaComponent(SourceId, FormulaId, Version) → Formula(SourceId, Id, Version)
FormulaComponent(ColorantId)                   → Colorant(Id) → ColorantSystem(Id)
Formula(CanSizeId)                             → CanSize(Id)
Formula(ColorantSystemId / BaseColorantSystemId) → ColorantSystem(Id)
ProductFormula(SourceId, FormulaId, FormulaVersion) → Formula
ProductFormula(SourceId, ColorId)              → Color
ProductFormula(SourceId, ProductId)            → Product
ProductFormula(SourceId, ProductBaseId)        → ProductBase
ProductFormula(SourceId, ProductBaseRuleId)    → ProductBaseRule
ProductBase(SourceId, ProductId)               → Product
ColorGroupColor → Color, ColorGroup
CanSizeRatio(Source/TargetCanSizeId)           → CanSize
```

### Stored procedures [O]
- `dbo.FindColorsByNameAndNumber(SearchString, SourceId, LanguageId, ProductId, ColorGroupId, ColorantSystemId)` — the color search box.
- `dbo.GetBestMatchByLAB(L, A, B, …)` / `dbo.GetBestMatchByXYZ(X, Y, Z, …)` — closest-colour search (future).

Bodies are not in the assemblies; they come out of the `.bak` restore **[?]**.

---

## 2. What a "formula" is

A **formula** is a `Formula` row (one specific `Version`), defined **for one can size** (`Formula.CanSizeId`)
in one colorant system, with N `FormulaComponent` rows (one per colorant).

What the user looks up is a `ProductFormula`, which binds:

```
(Color, Product)  →  ProductBase + ProductBaseRule  →  Formula@Version  →  FormulaComponent[]
```

i.e. *for this colour in this product, use this base, and add these colorants*.

## 3. Lookup navigation (as implemented by EFB) [D]

1. **Find a colour** — `ColorService.FindColorByNameAndNumber(search, sourceId, productId?, colorGroupId?, colorantSystemId?)`
   → `ColorRepository.FindColorByNameAndNumberDB` → stored proc `FindColorsByNameAndNumber`.
   Optional filters: product, color group (fan deck), colorant system.
2. **Pick product / base** — `ColorService.GetColorWithBaseInformation(...)` returns colours with the
   bases they're available in.
3. **Get the formula** — `FormulaService.GetFormula(colorId, productId, sourceId, colorantSystemId?)`
   → `FormulaRepository.GetProductFormulas(productId, colorId, sourceId)`:
   ```
   ProductFormulas
     .Include(Color.ColorLabels, Formula.CanSize.CanSizeLabels, Formula.Source,
              Formula.ColorantSystem.Colorants, Formula.BaseColorantSystem,
              Formula.FormulaComments.Comment.CommentLabels,
              Formula.FormulaComponents.Colorant.ColorantSystem,
              ProductFormulaComments.Comment, Product.ProductLabels,
              ProductBaseRule.ProductBase.{ProductBaseBarcodes,ProductBaseLabels,ProductBaseCanImages},
              ProductBaseRule.MaxTintCanSize)
     .AsNoTracking()
     .Where(pf => pf.ProductId == productId
               && (colorId.HasValue ? pf.ColorId == colorId : true)
               && pf.SourceId == sourceId)
   ```
   then `FormulaService.ToFormulaDTO(productFormulas, colorantSystemId)` chooses the formula and
   builds a `FormulaDTO` (ColorCode, ColorName, ProductName, ColorantSystemId, Increments,
   IncrementsLabel, Components[], Versions[], RelatedFormulas[] = same colour in other colorant systems, Rules[]).
   How `ToFormulaDTO` picks among several rows (versions / colorant systems) is still **[?]**.
4. **Pick can size** — the formula is scaled by a factor (see §4.3).

Enums used: `ProductSearchType {ProductTypeSearch=0, ProductBaseSearch=1, SearchAll=2}`,
`ColorGroupType {Company=1, Collection=2}`, `ProductGroupType {Brand=1, Product=2}`,
`FormulaType {Standard=1, Custom=2, ColorMatch=3}`, `LiquidTypeEnum {Tint=1, Base=2}`.

---

## 4. Amounts, units and rounding (`PPG.Utilities.Units.dll`) [D]

### 4.1 Storage → volume
`FormulaComponent.set_Amount` builds the volume as
`Volume.FromUnits(Units, integer: 0, numerator: Amount, denominator: AmountUOM)`.

> **volume = Amount / AmountUOM, in `Units`.** Example: `Units="oz"`, `AmountUOM=48`, `Amount=13` → 13/48 fl oz.

`CanSize` uses the same encoding (`Amount`, `AmountUOM`, `Units`).

Units (`VolumeUnits`): `FluidOunces=0`, `Milliliters=1`, `MetricOunces=2`. Suffixes `" fl oz| mL| mt oz"`.
Constants: **1 fl oz = 29.5735295625 mL**, **1 metric oz = 31.246 mL**,
fl oz per metric oz = 1.0565529533417863. Precision 1e-7 (7 decimals).

### 4.2 RationalNumber normalization
A volume is a `RationalNumber { integer, numerator?, denominator? }`. Constructor
`(int integer, decimal? numerator, uint? denominator)`:
- denominator 0 → error. Integer must be whole.
- if `numerator ≥ denominator`: `integer += trunc(numerator) / denominator` (integer division);
  `numerator = numerator mod denominator` (decimal modulus — keeps fractional shots).
- mixed-sign fixups: `integer > 0 && numerator < 0` → `integer -= 1; numerator += denominator`;
  `integer < 0 && numerator > 0` → `integer += 1; numerator -= denominator`;
  `numerator ≤ -denominator` → `integer -= 1; numerator += denominator`.

So 50/48 oz → **1 oz + 2/48**. `ImproperNumerator = denominator × integer + numerator`.

### 4.3 Display pipeline (`ComponentDTO` constructors)
```
v  = component.Volume.ForDisplay(currentUnits, increments)
v  = v × factor                      (if factor ≠ 1)
v  = applyRounding ? (roundingFactor.HasValue ? v.Round(roundingFactor) : v.Round()) : v
display: Ounces = v.Integer, Numerator = v.Numerator, Increments label = ColorantSystem.IncrementLabel
```
- `ForDisplay(volume, units, increments)`: convert to `units`; if the resulting denominator ≠ `increments`,
  re-express as `FromCurrentUnits(0, absoluteValue × increments, increments)` (which normalizes per §4.2).
- `increments` = `ColorantSystem.Increments` (`Increments` enum: 4, 8, 16, 32, 48, 64, 72, 96, 100).
- `roundingFactor` = `ColorantSystem.RoundingFactor` when set.
- `factor` = can-size scaling. **[I]** Most likely `CanSizeRatio(Formula.CanSizeId → selected).Ratio`,
  or `selected.Volume / formulaCan.Volume`. The code that computes it lives in the UI assembly **[?]**.

### 4.4 Rounding (exact)
`Volume.Round()` only sets a flag; it's applied lazily when the value is read. It rounds **only the
numerator** (integer untouched, no re-normalization):
- default factor `f = 0.125` (`new Decimal(125, 0, 0, false, 3)`), i.e. 1/8 of an increment.
- `round(n, f)`: `a = |n|; r = a mod f; a' = a − r; if r ≥ f/2 then a' += f; return sign(n)·a'`
  → **round half away from zero, to a multiple of f**.
- Edge case **[?]**: a numerator that rounds up to exactly `denominator` is not carried into the integer.

### 4.5 Format mini-language
`RationalNumber.ToString` uses a custom format language. Default format string
`"a0.########|m0.########|I w+ n0.########|i0 n0 s0.########&"`, codes from `"aAiInNdDFwWmstTrR"`
(a=absolute, I/i=integer, n=numerator, d=denominator, s=shots, w=whole-sep…; `|` separates
per-display-setting variants, `&` splits number from suffix).
`VolumeDisplaySetting {AbsoluteValue=0, ImproperNumerator=1, RationalNumber=2, ShotsView=3}`,
`ComponentDisplayFormat {Default=0, Shots=1}`. Exact rendering gets pinned down in Phase 3 by
reading `RationalNumber.ToString(string, IFormatProvider)`.

---

## 5. `engine.dat` (ZIP of JSON) [O]

Colour-matching engine reference data (Innovatint). **Not needed for v1 lookup.** Kept for a future
matching phase — it holds Kubelka-Munk optical constants:

| File | Shape |
|---|---|
| `SystemsRef.JSON` | `{id: {SystemName, ProductNames[], ProductIds[], Colorants[{Id, ColorantCode, LiquidId, Score, IsTopOff, SG}], ColorantPairs[]}}` |
| `ProductsRef.JSON` | `{id: {ProductName, ProductCode, SystemId, Overfill, Bases[{BaseCode, LiquidId, BaseAmount, SG, Min/Max/CorrectAmount, Chaset, Rules…}], ProductRules[]}}` |
| `ChaSetsRef.JSON` | `{id: {ChaSetName, Chaset{chaliquids, isopaque, ke[], ki[], wlinterval}}}` — K/S data |
| `LiquidsRef.JSON` | `{id: {LiquidCode, LiquidName, LiquidType, ChaLiquids[]}}` |
| `SubstratesRef.JSON` | `{Name, RB[31], RW[31]}` — substrate reflectance over black/white |
| `ToleranceLevels.JSON` | `[{maxde, maxmetamerism, maxopade, costratio, …}]` |
| `CostsRef.JSON`, `EngineDefaults.JSON` | costs; `{MinShot, RoundingStep, MinCmpCount, MaxCmpCount, …}` |

---

## 6. Findings from the restored database (2026-12-17)

Restored `FormulaData_item_10_23_2024T0259.bak` into SQL Server 2022 (Docker container
`openformula-sql`, `127.0.0.1:14330`; query helper `tools/sql/q.sh`). Distribution: one
`Source` = `CANADA` (Key `335-40-630-20240619`, DistributionId 260, build 306, generated 2024-06-19).

**Row counts:** ProductFormula 1,735,897 · FormulaComponent 420,593 · ColorFormula 239,788 ·
ColorGroupColor 176,436 · Formula 137,791 · Color 84,028 · ColorStandard 71,114 ·
ColorStandardMeasurement 69,116 · ColorLabel 22,491 · ProductBaseRule 2,184 · ProductBase 984 ·
Product 423 · ColorGroup 144 · Colorant 61 · CanSize 19 · ColorantSystem 5 · Language 3 (en=9, es=10, fr=12).

### Resolved
1. **Formula selection (`ToFormulaDTO`)** [D]+[O]. 98% of (product, colour) pairs have exactly 1
   `ProductFormula`; the rest (≈49.5k) have 2–3, and **in every case they differ by colorant system**.
   Target system = explicit `colorantSystemId` → tinter system (if a tinter is configured and present) →
   user's `DefaultColorantSystemId` (if present) → first row's system. Within that system:
   `OrderByDescending(FormulaVersion).First()`. The other systems become `RelatedFormulas`.
2. **Can-size factor** [D]. The UI calls `CanSizeDTO.TryGetRatio(target)`:
   `factor = target.TotalVolume / formulaCan.TotalVolume`, both in the formula can's units
   (volume-based, **not** the `CanSizeRatio` table — which agrees anyway, e.g. gal→¼ L 0.06604302).
3. **`AvailableCanSizes`** [O]: `CanSize.Id` values are powers of two; `ProductBase.AvailableCanSizes`
   and config `AvailableCanSizesFlag` (4127 = ½pt|pt|qt|gal|5gal|3gal) are bitmasks of them.
4. **Colour search** [O] (`scratch/FindColorsByNameAndNumber.sql`): case- and accent-insensitive
   *contains* on `Number + '~' + Name` (label overrides base), exact number/name matches first;
   each colour joined to its first colour group by `(Type, Name)` (or the requested group);
   `HasFormula` only when a product is given; swatch RGB + LAB from `ColorStandard`/`ColorStandardMeasurement`(class 1).

### Data facts
- `CanSize.Units` stores enum names (`FluidOunces`, `Milliliters`), AmountUOM always 1. Ids:
  1 ½ Pint 8oz · 2 Pint 16oz · 4 Quart 32oz · 8 Gallon 128oz · 16 5 Gal 640oz · 4096 3 Gal 384oz ·
  32768 2 Gal 256oz · 131072/262144 "5 Gallons" 320/512oz · metric 32…65536 (250 mL…100 mL).
- Formulas are stored for: quart 128,849 · ½ pint 6,276 · pint 1,807 · gallon 859.
- Every `ColorantSystem` has Increments 48, label "Y", RoundingFactor 0.125:
  FORMULAPRO TINTS (2), 896-LINE (13), 4257-LINE (15), 844-LINE (16), PSX (24).
- `FormulaComponent`: Units always `FluidOunces`; AmountUOM 48 (420,590 rows; 291k have fractional
  `Amount`, min 0.03125 = 1/32 shot). **Anomaly:** 3 rows with AmountUOM **49** (amounts 6.125–7080.5) —
  the ETL keeps and flags them.
- Formula versions: v1 132,079 · v2 5,605 · v3 105 · v4 2.

### Still open
5. **RationalNumber.ToString** exact rendering (§4.5) and the carry edge case (§4.4) — Phase 3.
6. No displayed-formula ground truth in the logs (EFBMatch.log holds only match-engine JSON-RPC:
   `synthesize`, `match`, `set_match_config`). Parity cases need spot checks in the original app on Windows.
7. `CustomerData` DB (custom/customer formulas) — out of scope for v1.
