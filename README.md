# OpenFormula

Desktop app for looking up and editing paint formulas. It reads PPG FormulaPro and X-Rite ColorDesigner / FM ColorPro libraries, and keeps your own colours and customers separate so importing or removing a library never touches them.

Version 0.5.0. MIT license.

## What you can do

- Search by colour number or name, and by product name or series.
- Save a library formula to **My Colors** or to a customer, or start a colour from scratch.
- Create, edit, and delete customers and their saved formulas.
- Show amounts as fractions (rounded to ⅛, FormulaPro-style) or as decimals.
- Build the formula library from the FormulaPro backup and X-Rite files a shop already has, and import FormulaPro customer files.
- Add and remove formula libraries one system at a time.
- Print a ticket as text or HTML (58 mm, 80 mm, Letter, or A4), with a page length you can set. Direct receipt-printer output is not built yet.

Screen-by-screen detail is in [docs/app.md](docs/app.md). The database layout is in [docs/schema.sql](docs/schema.sql).

## Build and run

Rust stable (see `rust-toolchain.toml`).

```bash
cargo build -p of-app --release
./target/release/openformula
```

Windows (per-user install, no admin rights):

```powershell
cargo build --release -p of-app -p of-setup --target x86_64-pc-windows-msvc
```

Keep `openformula.exe` and `openformula-setup.exe` (in `target\x86_64-pc-windows-msvc\release\`) in the same folder and run `openformula-setup.exe`. It copies the app to `%LOCALAPPDATA%\OpenFormula\`, adds a Start Menu shortcut and a desktop icon, and starts it (`--no-launch` skips the start, `--force` allows an older version, `--uninstall` removes the program and both shortcuts but keeps your data). Run over an existing install, it replaces the program, its icon and both shortcuts, and leaves your data and settings alone. The installed copy checks GitHub for a newer release when it starts and from Settings → Updates; a check only reports, and *Install update* there installs it; a release needs the app exe as an asset named `openformula-x86_64-pc-windows-msvc.exe`.

Releases: a version bump in the root `Cargo.toml` pushed to `main` builds and publishes release `v<version>` with three files: the Linux binary `openformula-x86_64-unknown-linux-gnu`, the Windows portable exe `openformula-x86_64-pc-windows-msvc.exe`, and the installer zip `openformula-setup-x86_64-pc-windows-msvc.zip` (`openformula.exe` and `openformula-setup.exe` at the zip root). The release notes are that version's section of `CHANGELOG.md`; without one, nothing is published. User data and formula libraries are not in the release.

Your data file is separate from the library:

- Linux: `~/.local/share/openformula/user.sqlite`
- Windows: `%APPDATA%\OpenFormula\user.sqlite`
- Override with `OPENFORMULA_USER_DB`. Point the library at another file with `OPENFORMULA_DB`.

## Add formula libraries

In the app, open Settings → Import. Each system has its own import: choose its folder and press **Import**. It reads these from that folder and the folders directly inside it, on Windows and Linux, with no SQL Server:

- PPG FormulaPro: the backup `FormulaData*.bak` (usually in `C:\efb_data\backups`)
- X-Rite ColorDesigner: the formula books (`FB*.ZIP`)
- X-Rite FM ColorPro: `Database.zip` or `FM_DATA_*.mdf`
- X-Rite update: the folder of the update download, with the ColorDesigner update program and the FM ColorPro databases. One update program and one language are used, English if it is there.

An import adds to the libraries already there, and a failed one changes nothing. Importing the same files again adds a second copy; remove the old one in Settings → Libraries. **Import customer files** is separate: it reads `CustomerData*.bak` from the FormulaPro folder into your own data.

The command line builds a whole new library file instead, from everything in one folder:

```bash
cargo run --release -p etl -- --export <folder> --out data/openformula.sqlite
```

The original dumps are not in this repo. A text export from the local `openformula-sql` container still works as the folder, for checking the readers against SQL Server:

```bash
tools/sql/export.sh scratch/export
cargo run -p etl -- --export scratch/export --out data/openformula.sqlite
```

`data/*.sqlite` stays out of git.

## Layout

| Path | Role |
|---|---|
| `crates/of-app` | The `openformula` window (GPUI) |
| `crates/of-core` | Formula model, user database, print tickets |
| `crates/of-import` | Read the shop files and build a library database |
| `tools/etl` | `of-etl` command-line build |
| `tools/sql` | Export from the SQL Server container |
| `docs/` | App guide, schema, and source-format notes |

## Not in this repo

`software/` (the original program dumps), `scratch/`, `target/`, and the generated SQLite libraries. Nothing in `software/` should be run.
