#!/usr/bin/env bash
# Export everything OpenFormula imports from the local `openformula-sql` container into
# delimited text files for `of-etl`:
#
#   OUT/efb/        PPG EFB FormulaData (restored from FormulaData_*.bak)
#   OUT/customers/  PPG EFB CustomerData (customers + custom formulas)
#   OUT/fm/<DB>/    X-Rite FM ColorPro brand databases   (attached as FM_DATA_*)
#   OUT/xcd/<DB>/   X-Rite ColorDesigner formula books   (attached as XCD_FB*)
#
# Format: bcp character mode, UTF-8 (-C 65001), field separator 0x1F, row terminator 0x1E
# (neither occurs in the data). NULL is written as an empty field.
#
# Usage: tools/sql/export.sh [OUT_DIR]   (default: scratch/export)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="${1:-$ROOT/scratch/export}"
PW="$(cat "$ROOT/scratch/mssql.pw")"

# export <dir> <name> <query>
export_q() {
  local dir="$1" name="$2" query="$3"
  mkdir -p "$dir"
  docker exec -e SQLCMDPASSWORD="$PW" openformula-sql bash -c \
    "/opt/mssql-tools18/bin/bcp \"$query\" queryout /tmp/x.txt -c -C 65001 -t 0x1f -r 0x1e -S localhost -U sa -P \"\$SQLCMDPASSWORD\" -u >/tmp/x.log 2>&1 || { cat /tmp/x.log; exit 1; }"
  docker cp -q openformula-sql:/tmp/x.txt "$dir/$name.txt"
  printf '  %-26s %9s rows\n' "$name" "$(tr -cd '\036' < "$dir/$name.txt" | wc -c)"
}

dbs_like() { # list databases matching a LIKE pattern
  docker exec -e SQLCMDPASSWORD="$PW" openformula-sql /opt/mssql-tools18/bin/sqlcmd -C -S localhost -U sa \
    -h -1 -W -Q "SET NOCOUNT ON; SELECT name FROM sys.databases WHERE name LIKE '$1' ORDER BY name"
}

# --- PPG EFB FormulaData --------------------------------------------------------------
echo "efb (FormulaData)"
D="$OUT/efb"; F="FormulaData.dbo"
declare -A EFB=(
  [Source]="Id, Name, [Key]"
  [Language]="Id, Name, Culture"
  [ColorantSystem]="Id, Name, Increments, IncrementLabel, LiquidTypeId, RoundingFactor"
  [Colorant]="Id, ColorantSystemId, Name, SortOrder, Units, LiquidTypeId, Red, Green, Blue"
  [CanSize]="Id, Name, Units, AmountUOM, Amount"
  [CanSizeLabel]="Id, LanguageId, Name"
  [Product]="SourceId, Id, Line, Series"
  [ProductLabel]="SourceId, Id, LanguageId, Line, Series"
  [ProductBase]="SourceId, Id, ProductId, Name, ComponentABase, ComponentBBase, AvailableCanSizes, NominalFill, MinFill, MaxFill"
  [ProductBaseLabel]="SourceId, Id, LanguageId, Name"
  [ProductGroup]="SourceId, Id, Name, Type"
  [ProductGroupProduct]="SourceId, ProductGroupId, ProductId"
  [ColorGroup]="SourceId, Id, Name, Type"
  [ColorGroupLabel]="SourceId, Id, LanguageId, Name"
  [ColorGroupColor]="SourceId, ColorGroupId, ColorId"
  [Color]="SourceId, Id, Number, Name, IsCompetitorColor, ColorStandardId"
  [ColorLabel]="SourceId, Id, LanguageId, Number, Name"
  [ColorStandard]="SourceId, Id, Red, Green, Blue"
  [Formula]="SourceId, Id, Version, ColorantSystemId, CanSizeId, BaseColorantSystemId, Notes"
  [FormulaComponent]="SourceId, Id, FormulaId, Version, ColorantId, Units, AmountUOM, Amount"
  [ProductFormula]="SourceId, ProductId, ColorId, ProductBaseId, ProductBaseRuleId, FormulaId, FormulaVersion"
  [Comment]="SourceId, Id, Comment"
  [CommentLabel]="SourceId, Id, LanguageId, Comment"
  [FormulaComment]="SourceId, FormulaId, Version, CommentId"
  [Configuration]="SourceId, [Key], Value"
)
for t in $(printf '%s\n' "${!EFB[@]}" | sort); do
  export_q "$D" "$t" "SELECT ${EFB[$t]} FROM $F.[$t]"
done
export_q "$D" ColorStandardLab "SELECT SourceId, ColorStandardId, LAB_L, LAB_A, LAB_B FROM $F.ColorStandardMeasurement WHERE MeasurementClass = 1"

# --- PPG EFB CustomerData -------------------------------------------------------------
echo "customers (CustomerData)"
D="$OUT/customers"; C="CustomerData.dbo"
export_q "$D" Customer "SELECT Id, Name, Company, PhoneNumber, Email, AddressLine1, AddressLine2, City, State, PostalCode, Country, CAST(Comment AS nvarchar(max)), CONVERT(varchar(19), DateCreated, 120) FROM $C.Customer"
export_q "$D" CustomFormula "SELECT Id, CustomerId, Name, Code, CanSizeId, ProductId, ProductBaseId, ProductLine, ProductSeries, BaseName, BaseComponentA, ColorantSystemId, ColorantSystemName, Increments, IncrementsLabel, Comments, JobInfo, JobLocation, CONVERT(varchar(19), DateCreated, 120), CONVERT(varchar(19), LastModified, 120), ProductSourceId FROM $C.CustomFormula"
export_q "$D" CustomFormulaComponent "SELECT CustomFormulaId, ISNULL(SortOrder, 0), ColorantId, ColorantName, Units, AmountUOM, Amount FROM $C.CustomFormulaComponent"

# --- X-Rite FM ColorPro ---------------------------------------------------------------
for DB in $(dbs_like 'FM[_]DATA[_]%'); do
  echo "fm ($DB)"
  D="$OUT/fm/$DB"; X="[$DB].dbo"
  export_q "$D" Brand "SELECT fldBrandName, fldPartNumber, fldRevision, fldBrandType FROM $X.tblBrand"
  export_q "$D" KeyInfo "SELECT fldOrder, fldKeyName, fldKeyValue FROM $X.tblKeyInfo"
  export_q "$D" Parsing "SELECT fldShotDelimiter, fldShotsPerUnit, fldImpliedUnit FROM $X.tblParsingInfo"
  export_q "$D" ContainerSize "SELECT fldContainerSizeID, fldContainerSize FROM $X.tblContainerSize"
  export_q "$D" AvailableSizes "SELECT fldAvailableSizesID, fldContainerSizeID FROM $X.tblAvailableSizes"
  export_q "$D" Ingredient "SELECT fldIngredientID, fldIngredient, fldDispensable FROM $X.tblIngredient"
  export_q "$D" Formula "SELECT CAST(k.FormulaID AS int), k.Key1, k.Key2, k.Key3, k.Key4, k.Key5, k.Key6, k.Key7, k.Key8, k.Key9, k.Key10, f.fldFormulaIngredientsID, f.fldFormulaSizeID, f.fldAvailableSizesID FROM $X.FormulaKeys k JOIN $X.tblFormula f ON f.fldFormulaKeysID = CAST(k.FormulaID AS int)"
  export_q "$D" FormulaIngredient "SELECT fldFormulaIngredientsID, RTRIM(fldIngredientID), RTRIM(fldAmount), fldOrder FROM $X.tblFormulaIngredientsLink"
done

# --- X-Rite ColorDesigner formula books ------------------------------------------------
for DB in $(dbs_like 'XCD[_]%'); do
  echo "xcd ($DB)"
  D="$OUT/xcd/$DB"; X="[$DB].dbo"
  export_q "$D" Database "SELECT DatabaseName, DatabasePartNumber, RTRIM(DatabaseVersion) FROM $X.MATCHRITEDATABASE"
  export_q "$D" Delimiters "SELECT MajorUnit, MinorUnit, SubMinorUnit, SubSubMinorUnit FROM $X.DELIMITERS"
  export_q "$D" Colorants "SELECT ColorantId, ColorantName, R, G, B FROM $X.COLORANTS"
  export_q "$D" CanSizes "SELECT CanSizeId, CanName, CanVolume, IsDefault FROM $X.CANSIZES"
  export_q "$D" Bases "SELECT BaseId, BaseName, DisplayName FROM $X.BASES"
  export_q "$D" ProductLines "SELECT ProductLineId, Option1, Option2, Option3, Option4, ProductName, BaseId FROM $X.PRODUCTLINES"
  export_q "$D" Collections "SELECT CollectionId, CollectionName FROM $X.COLORCOLLECTIONS"
  export_q "$D" Colors "SELECT ColorId, ColorNumber, ColorName, CollectionId FROM $X.COLORS"
  export_q "$D" Formulas "SELECT FormulaId, ColorId, NativeCanSizeId, ProductLineId FROM $X.FORMULAS"
  export_q "$D" Quantities "SELECT FormulaId, ColorantId, MajorAmount, MinorAmount, SubMinorAmount, SubSubMinorAmount FROM $X.COLORANTQUANTITIES"
  export_q "$D" LineCanSizes "SELECT f.ProductLineId, a.CanSizeId FROM $X.ALLOWEDCANSIZES a JOIN $X.FORMULAS f ON f.FormulaId = a.FormulaId GROUP BY f.ProductLineId, a.CanSizeId"
done

docker exec openformula-sql rm -f /tmp/x.txt /tmp/x.log
echo "exported to $OUT"
