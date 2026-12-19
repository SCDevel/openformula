//! OpenFormula — paint tint formula lookup (a FormulaPro-style app) on GPUI-CE.

// A GUI program on Windows, so no terminal opens behind the window.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod app;
mod aspect;
mod colors;
#[cfg(windows)]
mod console_win;
mod customers;
mod editor;
mod icons;
mod printing;
mod settings;
mod theme;
// Pure update logic; on Linux only its tests use it.
#[cfg_attr(not(windows), allow(dead_code))]
mod update;
#[cfg(windows)]
mod update_win;
mod widgets;

use std::path::PathBuf;

use anyhow::{bail, Result};
use gpui::{px, size, App, AppContext, Bounds, KeyBinding, QuitMode, TitlebarOptions, WindowBounds, WindowOptions};
use gpui_ce_elements::editable_text::actions::{default_bindings, DEFAULT_INPUT_CONTEXT};
use of_core::db::Db;
use of_core::userdb::{self, UserDb};

gpui::actions!(openformula, [MoveUp, MoveDown, GoHome, GoColors, GoCustomers, GoSettings, CloseDialog]);

/// Where the bundled database is: `$OPENFORMULA_DB`, `./data/`, or next to the executable
/// (also `../../data` for `target/<profile>/` during development).
fn find_db() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("OPENFORMULA_DB") {
        let p = PathBuf::from(p);
        return Ok(std::fs::canonicalize(&p).unwrap_or(p));
    }
    let mut candidates = vec![PathBuf::from("data/openformula.sqlite")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("data/openformula.sqlite"));
            candidates.push(dir.join("openformula.sqlite"));
            candidates.push(dir.join("../../data/openformula.sqlite"));
        }
    }
    // Libraries imported from Settings when none was found.
    if let Some(dir) = userdb::default_path().parent() {
        candidates.push(dir.join("openformula.sqlite"));
    }
    for c in &candidates {
        if c.exists() {
            return Ok(std::fs::canonicalize(c).unwrap_or_else(|_| c.clone()));
        }
    }
    bail!(
        "Looked for openformula.sqlite in: {}. Build it with `of-etl` or set OPENFORMULA_DB.",
        candidates.iter().map(|c| c.display().to_string()).collect::<Vec<_>>().join(", ")
    )
}

/// Optional startup state: `--page colors|customers|settings --query TEXT --product-query TEXT
/// --section import|… (of Settings) --kind KIND --color N --product N --dialog save-custom|save-customer|new-customer|print`.
#[derive(Default)]
pub struct Start {
    pub page: Option<String>,
    pub query: Option<String>,
    pub product_query: Option<String>,
    pub dialog: Option<String>,
    pub submit: bool,
    pub kind: Option<String>,
    /// Section of the Settings page.
    pub section: Option<String>,
    pub color: Option<usize>,
    pub product: Option<usize>,
}

impl Start {
    fn parse() -> Self {
        let mut s = Self::default();
        let mut it = std::env::args().skip(1);
        while let Some(a) = it.next() {
            if a == "--submit" {
                s.submit = true;
                continue;
            }
            let v = it.next();
            match a.as_str() {
                "--page" => s.page = v,
                "--query" => s.query = v,
                "--product-query" => s.product_query = v,
                "--dialog" => s.dialog = v,
                "--kind" => s.kind = v,
                "--section" => s.section = v,
                "--color" => s.color = v.and_then(|v| v.parse().ok()),
                "--product" => s.product = v.and_then(|v| v.parse().ok()),
                _ => with_console(|| eprintln!("ignoring argument {a:?}")),
            }
        }
        s
    }
}

/// Print to the terminal the app was started from; a Windows GUI program has to ask for it.
fn with_console(print: impl FnOnce()) {
    #[cfg(windows)]
    console_win::with_parent_console(print);
    #[cfg(not(windows))]
    print();
}

fn main() {
    // Before any database or window is opened: the installer reads this.
    if std::env::args().skip(1).any(|a| a == "--version") {
        with_console(|| println!("openformula {}", update::VERSION));
        return;
    }
    #[cfg(windows)]
    console_win::report_fatal_errors();
    tracing_subscriber::fmt().with_target(false).init();
    let start = Start::parse();
    let db = find_db().and_then(|p| {
        tracing::info!("formula library: {}", p.display());
        Db::open(&p).map(|db| (p, db))
    });
    let user_path = userdb::default_path();
    tracing::info!("user data: {}", user_path.display());
    let user = UserDb::open(&user_path);

    gpui_ce_platform::application().with_quit_mode(QuitMode::LastWindowClosed).run(move |cx: &mut App| {
        cx.bind_keys(default_bindings().as_keybindings(Some(DEFAULT_INPUT_CONTEXT)));
        cx.bind_keys([
            KeyBinding::new("up", MoveUp, Some("OpenFormula")),
            KeyBinding::new("down", MoveDown, Some("OpenFormula")),
            KeyBinding::new("ctrl-1", GoHome, None),
            KeyBinding::new("ctrl-2", GoColors, None),
            KeyBinding::new("ctrl-3", GoCustomers, None),
            KeyBinding::new("ctrl-f", GoColors, None),
            KeyBinding::new("ctrl-4", GoSettings, None),
            KeyBinding::new("ctrl-,", GoSettings, None),
            KeyBinding::new("escape", CloseDialog, Some("OpenFormula")),
        ]);
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("OpenFormula".into()), ..Default::default() }),
            window_min_size: Some(size(px(1100.), px(640.))),
            app_id: Some("openformula".into()),
            ..Default::default()
        };
        let window = cx.open_window(options, |window, cx| {
            cx.new(|cx| {
                let mut app = app::OpenFormula::new(db, user, window, cx);
                app.apply_start(&start, window, cx);
                app
            })
        })
            .expect("open window");
        cx.activate(true);
        #[cfg(windows)]
        window.update(cx, |app, _, cx| app.after_window_shown(cx)).ok();
        #[cfg(not(windows))]
        let _ = window;
    });
}
