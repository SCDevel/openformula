# OpenFormula app

## Data files

| File | What | Written by |
|---|---|---|
| `openformula.sqlite` (formula library) | PPG FormulaPro, X-Rite ColorDesigner and FM ColorPro formulas (`docs/schema.sql`), plus FormulaPro's customer files as imported | `of-etl`, or Settings → Import |
| `user.sqlite` (your data) | customers, saved formulas, My Colors, settings (`crates/of-core/src/userdb.rs`) | the app |

The library is opened read-only and can be rebuilt at any time; nothing in it is edited.
Your data lives in a separate file so rebuilding the library never touches it:

* Linux: `$XDG_DATA_HOME/openformula/user.sqlite` (usually `~/.local/share/openformula/`)
* Windows: `%APPDATA%\OpenFormula\user.sqlite`
* override: `OPENFORMULA_USER_DB=/path/user.sqlite` (and `OPENFORMULA_DB=` for the library)

Saved formulas are denormalized: product, base, colorant system and can size are copied in,
and the library dataset is referenced by name (`kind:name`), because library ids change
between builds. Amounts are stored as shots: `amount / amount_uom` fl oz, with
`amount_uom` = the system's increments (48), so ½ shot is stored exactly.

On first start, FormulaPro customers and their formulas are copied from the library into
your data. Settings → Import → “Import customer files now” repeats that, skipping
customers/formulas already imported (by FormulaPro id).

## Screens

* **Colors** — colour number/name box, **product box** (product name or series, e.g.
  `speedhide`, `pitt-tech`; either box alone works), source and brand filters. **My Colors**
  is a source of its own and is listed in full on its tab.
  * library formula → *Save to My Colors*, *Save to customer*, *Print*
  * My Colors formula → *Edit formula*, *Add product formula*, *Save to customer*, *Print*, *Delete*
* **Customers** — *New customer*, edit/delete customer (pencil/bin), *New* saved formula;
  saved formula → *Edit formula*, *Save to My Colors*, *Print*, *Delete*.
* **Formula editor** — colour number/name/swatch, product, series, base, base code,
  colorant system (*Change…* lists every library system), the can the amounts are for,
  colorant rows (oz + 48ths; `12`, `12½`, `12 1/2`, `12.5` all work), add colorants from the
  system's palette or by code, job/location (customer formulas), comments.
* **Settings** — Import (build the library from a folder with the FormulaPro backup or
  X-Rite files, in the background; import FormulaPro customer files), Formula libraries (hide a library from search), Display
  (fractions on/off), Printing (ticket header, paper, swatch), Your data (path, backup).

Amounts display as fractions by default: shots are rounded to ⅛ (FormulaPro rounding) and
shown as `34½`, `⅜`; turn this off in Settings → Display for decimals.

## Printing

`of_core::print` lays a formula out once as a `Ticket` — semantic lines (header, title,
fields, colorant rows, swatch) — and renders it as fixed-width text (`to_text`, for
receipt/label printers and the clipboard) or a printable HTML page (`to_html`, page size per
paper: 58 mm, 80 mm, Letter/A4). *Print…* writes the HTML next to your data (`prints/`) and
opens it with the system, which shows the print dialog for any installed printer.
Direct printer output (ESC/POS receipt printers, label printers) can be added as another
renderer of the same `Ticket`.

## Startup flags (testing / screenshots)

```
openformula --page colors|customers|settings --query TEXT --product-query TEXT
            --kind ppg-efb|xrite-colordesigner|xrite-fm-colorpro|custom
            --color N --product N
            --dialog save-custom|save-customer|save-customer:ID|new-color|new-customer|
                     edit|edit-customer-formula|print|delete|import-library
            --submit        # press the dialog's primary button
```
