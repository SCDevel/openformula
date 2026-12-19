# Changelog

Each later release updates this file in the same change as that release.

## Unreleased

## 0.5.0 - 2026-12-18

### Added

- **A library can be removed on its own.** Each row in Settings → Libraries has
  a Remove button. It asks first, then deletes that library and its formulas.
  Other libraries, customers, and My Colors stay.
- **The length of a printed ticket is a setting.** Settings → Printing has a
  length in millimetres for each paper size. Empty means automatic. The width
  stays the one of the paper.
- **The Windows shortcuts have the OpenFormula icon.** They had no icon of their
  own. Setup now installs `openformula.ico` and points the desktop and Start
  Menu shortcuts at it. An existing install gets it when
  `openformula-setup.exe` is run again. It is not checked on Windows yet.

### Changed

- **An import adds to the library instead of replacing it.** Importing one
  system used to delete every other one. Now the new libraries go beside the
  ones already there, and a failed import leaves everything as it was.
  Importing the same files again adds a second copy, numbered in the list, so
  the old one can be removed.
- **Each system has its own import.** PPG FormulaPro, X-Rite ColorDesigner,
  X-Rite FM ColorPro, and the X-Rite update each have their own folder and
  Import button. The X-Rite update uses one update program and one language,
  English when the folder has it.
- **Customer files import only when asked.** "Import customer files" is a
  separate FormulaPro action and needs the FormulaPro formulas first.
- **Settings opens one section at a time.** Libraries, Import, Display,
  Printing, Your data, and on Windows Updates replace the single long page.
- **Color Search shows only the systems in use.** A system has a filter button
  only when one of its libraries is imported and not hidden.
- **Updates install only from Install update.** Check for updates used to offer
  the update in a dialog, and only when no other dialog was open. Now a check
  only reports what it finds, and Settings → Updates shows an Install update
  button when the installed copy can be updated. The check at startup shows a
  notice that leads there. A portable copy gets no button. It is not checked on
  Windows yet.
- **Setup replaces every program file.** Running `openformula-setup.exe` over an
  existing install replaces the program, the icon, and both shortcuts. It now
  also removes files left by an interrupted in-app update, which could block
  later updates. Customers, colors, and settings stay. It is not checked on
  Windows yet.

### Fixed

- **The ticket shows the paint as the product.** X-Rite ColorDesigner names
  products after the library, as in "SICO FORMULAPRO 863 EVOLUTION INT LTX
  EGG", so the ticket could lead with the library. It now prints "863 EVOLUTION
  INT LTX EGG".
- **Long tickets are no longer cut off.** The 58 mm and 80 mm layouts were wider
  than their printable area, and their page size was one browsers ignore. The
  page now has the width of the paper and grows when the ticket is longer than
  the chosen length. Long names wrap.

### Removed

- **The ticket no longer prints library details.** The Series and System lines,
  the can's volume in fluid ounces, and the source line at the bottom are gone.
  For X-Rite FM ColorPro the Series line held the sheen, such as "EGGSHELL", so
  those tickets no longer show it.
- **The option to import customers together with a library is gone.** Use "Import
  customer files" instead.

## 0.4.0 - 2026-12-18

### Added

- **Settings builds the library from the files a shop already has.** Import
  reads FormulaPro backups (`FormulaData*.bak`, `CustomerData*.bak`), X-Rite
  ColorDesigner books (`FB*.ZIP`) or the ColorDesigner update program, and
  X-Rite FM ColorPro databases (`Database.zip`, `FM_DATA_*.mdf`). It needs no
  SQL Server and looks in the chosen folder and the folders directly inside it.
  Each import still replaces the whole library, so to have both FormulaPro and
  X-Rite, put their folders side by side in one folder and choose that one.
- **Customer files import straight from a FormulaPro backup.** "Import customer
  files now" reads the newest `CustomerData*.bak` in the chosen folder, or uses
  the formula library when there is none. Customers already imported are skipped.
- **The Windows installer adds a desktop icon.** Uninstall removes it along with
  the Start Menu shortcut. The in-app update replaces only the program, so an
  existing install gets the icon when `openformula-setup.exe` is run again.

### Changed

- **Find and the import messages recognize shop files.** Settings says whether a
  folder holds a FormulaPro backup, X-Rite data, customers without formulas, or
  only dispenser settings.
- **One unreadable X-Rite dataset no longer stops an import from shop files.**
  Import skips it, keeps the rest, and names it in the result.

### Fixed

- **No terminal window opens behind the app on Windows.** The app was built as a
  console program, so Windows gave it a terminal. It is now a GUI program, and
  `--version` still prints to the terminal it is started from. A fatal error
  shows in a message box when there is no terminal.

## 0.3.0 - 2026-12-17

### Added

- **Settings has a Find button for the export folder.** It checks the typed
  path, the folder around it, the folders directly inside it, the app folder,
  and on Windows `C:\efb_data` and `C:\efb_data\backups`.

### Changed

- **The window keeps an 8:5 shape after every resize.** The smallest size is now
  1100 × 688 instead of 1100 × 640. Maximized and full-screen windows are not
  affected.
- **The Settings column is centered in the window.**

### Fixed

- **Import explains why it cannot use a folder.** An empty path, a missing
  folder, and a folder of FormulaPro `.bak` backups all gave the same "not an
  export folder" message. Each now has its own message.
- **"Import customer files now" responds when no library is loaded.** The button
  did nothing in that case. It now says the library must be imported first.
- **The Import card no longer points to `tools/sql/export.sh`.** The app does not
  include that script. The card now says which folder to choose.

## 0.2.0 - 2026-12-17

### Added

- **Windows has an installer.** `openformula-setup.exe` installs the app for the
  current user without admin rights, adds a Start Menu shortcut, and starts the
  app. `--uninstall` removes the program and keeps customers, colours, and
  settings.
- **The installed Windows app updates itself.** It checks GitHub for a newer
  release at startup and from Settings → Updates, and asks before it updates.
  A portable copy checks only from Settings and does not update itself.
- **Version bumps publish ready-to-run downloads.** Pushing a new version to
  `main` builds a GitHub release with a Linux binary, a portable Windows exe,
  and the Windows installer zip.

## 0.1.0 - 2026-12-17

First version.

### Added

- **Color search covers FormulaPro and X-Rite libraries.** Search by colour
  number or name and by product name or series, with source and brand filters.
  Settings can hide a library from search.
- **My Colors keeps your own formulas.** Save a library formula or start a colour
  from scratch, then edit it or add formulas for more products.
- **Customers keep their own saved formulas.** Create, edit, and delete customers
  and the formulas saved to them.
- **Amounts show as fractions or decimals.** Fractions round to ⅛ shot, as in
  FormulaPro.
- **Settings builds the library from an export folder.** Import also brings in
  FormulaPro customer files. Customers and My Colors live in a separate file, so
  a library rebuild does not touch them.
- **Formulas print as tickets.** Print opens a page for 58 mm, 80 mm, Letter, or
  A4 paper in the browser. Direct receipt-printer output is not built yet.
- **Settings backs up your data.** "Back up now" copies the customer and colour
  file to a `backups` folder beside it.
