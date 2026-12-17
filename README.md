# OpenFormula

Desktop app for looking up and editing paint formulas. It reads PPG FormulaPro and X-Rite ColorDesigner / FM ColorPro libraries, and keeps your own colours and customers separate so a library rebuild never touches them.

Version 0.3.0. MIT license.

## What you can do

- Search by colour number or name, and by product name or series.
- Save a library formula to **My Colors** or to a customer, or start a colour from scratch.
- Create, edit, and delete customers and their saved formulas.
- Show amounts as fractions (rounded to ⅛, FormulaPro-style) or as decimals.
- Rebuild the formula library from an export folder, and import FormulaPro customer files.
- Print a ticket as text or HTML (58 mm, 80 mm, Letter, or A4). Direct receipt-printer output is not built yet.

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

Keep `openformula.exe` and `openformula-setup.exe` (in `target\x86_64-pc-windows-msvc\release\`) in the same folder and run `openformula-setup.exe`. It copies the app to `%LOCALAPPDATA%\OpenFormula\`, adds a Start Menu shortcut and starts it (`--no-launch` skips the start, `--force` allows an older version, `--uninstall` removes the program and shortcut but keeps your data). The installed copy checks GitHub for a newer release when it starts and from Settings → Updates; a release needs the app exe as an asset named `openformula-x86_64-pc-windows-msvc.exe`.

Releases: a version bump in the root `Cargo.toml` pushed to `main` builds and publishes release `v<version>` with three files: the Linux binary `openformula-x86_64-unknown-linux-gnu`, the Windows portable exe `openformula-x86_64-pc-windows-msvc.exe`, and the installer zip `openformula-setup-x86_64-pc-windows-msvc.zip` (`openformula.exe` and `openformula-setup.exe` at the zip root). User data and formula libraries are not in the release.

Your data file is separate from the library:

- Linux: `~/.local/share/openformula/user.sqlite`
- Windows: `%APPDATA%\OpenFormula\user.sqlite`
- Override with `OPENFORMULA_USER_DB`. Point the library at another file with `OPENFORMULA_DB`.

## Rebuild the library

The original FormulaPro and X-Rite dumps are not in this repo. With those loaded in the local `openformula-sql` container:

```bash
tools/sql/export.sh scratch/export
cargo run -p etl -- --export scratch/export --out data/openformula.sqlite
```

The same build also runs from Settings → Import. `data/*.sqlite` stays out of git.

## Layout

| Path | Role |
|---|---|
| `crates/of-app` | The `openformula` window (GPUI) |
| `crates/of-core` | Formula model, user database, print tickets |
| `crates/of-import` | Build a library database from an export |
| `tools/etl` | `of-etl` command-line build |
| `tools/sql` | Export from the SQL Server container |
| `docs/` | App guide, schema, and source-format notes |

## Not in this repo

`software/` (the original program dumps), `scratch/`, `target/`, and the generated SQLite libraries. Nothing in `software/` should be run.
