//! Settings, one section at a time: formula libraries (visibility, removal), imports, display,
//! printing and the user's data.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, ClickEvent, Context, Entity, FontWeight, PathPromptOptions, SharedString, Subscription};
use gpui_ce_elements::editable_text::{EditableTextState, TextChanged};
use of_core::db::Db;
use of_core::model::{kind_label, Source};
use of_core::print::Paper;
use of_import::build::{add_library, customer_files, default_roots, find_import_dir, import_customer_files, remove_library, System};

use crate::app::{import_dir_key, input_text, length_key, new_input, paper_index, set_input, OpenFormula, Prefs, KINDS};
use crate::editor::{Confirm, Modal};
use crate::widgets::*;
use crate::{icons, theme};

/// The parts of the Settings page; one is open at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Libraries,
    Import,
    Display,
    Printing,
    Data,
    #[cfg(windows)]
    Updates,
}

impl Section {
    pub const ALL: &'static [Section] = &[
        Section::Libraries,
        Section::Import,
        Section::Display,
        Section::Printing,
        Section::Data,
        #[cfg(windows)]
        Section::Updates,
    ];

    fn key(self) -> &'static str {
        match self {
            Section::Libraries => "libraries",
            Section::Import => "import",
            Section::Display => "display",
            Section::Printing => "printing",
            Section::Data => "data",
            #[cfg(windows)]
            Section::Updates => "updates",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|s| s.key() == key)
    }

    fn label(self) -> &'static str {
        match self {
            Section::Libraries => "Libraries",
            Section::Import => "Import",
            Section::Display => "Display",
            Section::Printing => "Printing",
            Section::Data => "Your data",
            #[cfg(windows)]
            Section::Updates => "Updates",
        }
    }
}

/// Work on a copy of the formula library, off the main thread.
pub struct LibraryJob {
    /// The import this is, or `None` when a library is being removed.
    pub system: Option<System>,
    pub progress: String,
    /// When done: what to tell the person besides the counts.
    pub result: Option<Result<Vec<String>, String>>,
    pub started: Instant,
}

pub struct SettingsPage {
    pub section: Section,
    pub print_header: Entity<EditableTextState>,
    /// Page length in mm for the chosen paper; empty is automatic.
    pub print_length: Entity<EditableTextState>,
    /// The folder to import each of `System::ALL` from.
    pub import_dirs: [Entity<EditableTextState>; System::ALL.len()],
    pub job: Option<Arc<Mutex<LibraryJob>>>,
    /// How the last import of a system went, or for `None` the last removal.
    pub status: Option<(Option<System>, bool, String)>,
    /// The customer-file button's own line.
    pub customer_status: Option<(bool, String)>,
}

impl SettingsPage {
    pub fn new(prefs: &Prefs, cx: &mut Context<OpenFormula>) -> Self {
        let print_header = new_input(cx);
        set_input(&print_header, &prefs.print_header, cx);
        let print_length = new_input(cx);
        set_input(&print_length, &length_text(prefs, prefs.paper), cx);
        // Development default: the export folder next to the repo's data/.
        let export = ["scratch/export", "../../scratch/export"].iter().find_map(|p| std::fs::canonicalize(p).ok());
        let import_dirs = System::ALL.map(|system| {
            let saved = &prefs.import_dirs[system as usize];
            let dir = match &export {
                Some(p) if saved.is_empty() && system.recognize(&p.display().to_string()).is_ok() => p.display().to_string(),
                _ => saved.clone(),
            };
            let input = new_input(cx);
            set_input(&input, &dir, cx);
            input
        });
        Self { section: Section::Libraries, print_header, print_length, import_dirs, job: None, status: None, customer_status: None }
    }

    pub fn subscriptions(&self, cx: &mut Context<OpenFormula>) -> Vec<Subscription> {
        let mut subs = vec![
            cx.subscribe(&self.print_header, |this, e, _: &TextChanged, cx| {
                let v = e.read(cx).as_str().to_string();
                if v != this.prefs.print_header {
                    this.prefs.print_header = v.clone();
                    this.set_pref("print.header", &v);
                }
            }),
            cx.subscribe(&self.print_length, |this, e, _: &TextChanged, cx| {
                // Something that is not a length leaves the saved one; the page says so.
                let paper = this.prefs.paper;
                if let Some(mm) = parse_length(e.read(cx).as_str()) {
                    if mm != this.prefs.lengths[paper_index(paper)] {
                        this.prefs.lengths[paper_index(paper)] = mm;
                        this.set_pref(&length_key(paper), &mm.to_string());
                    }
                }
                cx.notify();
            }),
        ];
        subs.extend(System::ALL.into_iter().map(|system| {
            cx.subscribe(&self.import_dirs[system as usize], move |this, e, _: &TextChanged, cx| {
                let v = e.read(cx).as_str().trim().to_string();
                if v != this.prefs.import_dirs[system as usize] {
                    this.prefs.import_dirs[system as usize] = v.clone();
                    this.set_pref(&import_dir_key(system), &v);
                }
                cx.notify();
            })
        }));
        subs
    }
}

/// The longest page that can be chosen, in mm.
const MAX_LENGTH: u32 = 2000;

/// Page length typed in mm; 0 for an empty field (automatic), `None` for anything else.
fn parse_length(text: &str) -> Option<u32> {
    match text.trim() {
        "" => Some(0),
        t => t.parse().ok().filter(|mm| (1..=MAX_LENGTH).contains(mm)),
    }
}

fn length_text(prefs: &Prefs, paper: Paper) -> String {
    prefs.length(paper).map(|mm| mm.to_string()).unwrap_or_default()
}

/// Where a library is written when none is open yet: next to the user's data.
fn fallback_library_path(app: &OpenFormula) -> PathBuf {
    app.user
        .as_ref()
        .and_then(|u| u.path().parent().map(|p| p.join("openformula.sqlite")))
        .unwrap_or_else(|| PathBuf::from("data/openformula.sqlite"))
}

/// Where the changed library is written before it takes the place of `target`.
fn staging_path(target: &Path) -> PathBuf {
    target.with_file_name("openformula.new.sqlite")
}

impl OpenFormula {
    fn browse_import_dir(&mut self, system: System, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(format!("Choose the folder for {}", system.label()).into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    this.update(cx, |this, cx| set_input(&this.settings.import_dirs[system as usize], &p.display().to_string(), cx)).ok();
                }
            }
        })
        .detach();
    }

    fn find_import_dir(&mut self, system: System, cx: &mut Context<Self>) {
        let input = &self.settings.import_dirs[system as usize];
        let typed = input_text(input, cx);
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
        let found = find_import_dir(system, &typed, exe_dir.as_deref(), &default_roots());
        if let Some(p) = &found {
            set_input(input, &p.display().to_string(), cx);
        }
        let (ok, msg) = match system.recognize(&found.map(|p| p.display().to_string()).unwrap_or(typed)) {
            Ok(found) => (true, found),
            Err(problem) => (false, problem),
        };
        self.settings.status = Some((Some(system), ok, msg.into()));
        cx.notify();
    }

    /// Add what `system`'s folder has to the formula library.
    pub fn start_import(&mut self, system: System, cx: &mut Context<Self>) {
        let typed = input_text(&self.settings.import_dirs[system as usize], cx);
        if let Err(problem) = system.recognize(&typed) {
            self.settings.status = Some((Some(system), false, problem.into()));
            cx.notify();
            return;
        }
        let source = PathBuf::from(typed);
        self.start_library_job(Some(system), cx, move |target, staging, progress| {
            Ok(add_library(system, &source, target, staging, progress)?.notes)
        });
    }

    /// Take the library with `sources.id` `id` out of the file.
    pub fn start_removal(&mut self, id: i64, cx: &mut Context<Self>) {
        let done = format!("Removed {}.", self.library_label(id));
        self.start_library_job(None, cx, move |target, staging, _| {
            remove_library(target, id, staging)?;
            Ok(vec![done])
        });
    }

    /// Run `work` in the background. It reads the library (first path, which may not exist yet)
    /// and writes the changed one to the second path; that then takes the first one's place.
    fn start_library_job(
        &mut self,
        system: Option<System>,
        cx: &mut Context<Self>,
        work: impl FnOnce(&Path, &Path, &dyn Fn(&str)) -> anyhow::Result<Vec<String>> + Send + 'static,
    ) {
        if self.settings.job.is_some() {
            return;
        }
        let target = self.db_path.clone().unwrap_or_else(|| fallback_library_path(self));
        let progress = if system.is_some() { "Starting" } else { "Removing" };
        let job = Arc::new(Mutex::new(LibraryJob { system, progress: progress.into(), result: None, started: Instant::now() }));
        let j2 = job.clone();
        std::thread::spawn(move || {
            let r = work(&target, &staging_path(&target), &|m| j2.lock().unwrap().progress = m.to_string());
            j2.lock().unwrap().result = Some(r.map_err(|e| format!("{e:#}")));
        });
        self.settings.job = Some(job);
        self.settings.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let done = this.update(cx, |this, cx| this.poll_library_job(cx)).unwrap_or(true);
            if done {
                break;
            }
        })
        .detach();
    }

    /// Returns true when the job has finished.
    fn poll_library_job(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(job) = self.settings.job.clone() else { return true };
        let (system, result, seconds) = {
            let mut job = job.lock().unwrap();
            (job.system, job.result.take(), job.started.elapsed().as_secs_f64())
        };
        let Some(result) = result else {
            cx.notify();
            return false;
        };
        self.settings.job = None;
        let status = result
            .map_err(|e| format!("{}: {e}", if system.is_some() { "Import failed" } else { "It could not be removed" }))
            .and_then(|notes| {
                let before: Vec<i64> = self.sources.iter().map(|s| s.id).collect();
                self.swap_library().map_err(|e| format!("The library could not be replaced: {e:#}"))?;
                self.run_color_search(cx);
                self.run_customer_search(cx);
                let Some(system) = system else { return Ok(notes.join(" ")) };
                let new: Vec<_> = self.stats.iter().filter(|s| !before.contains(&s.0.id)).collect();
                let added = format!(
                    "Added {} colors and {} formulas from {} in {seconds:.0} s.",
                    group(new.iter().map(|s| s.2).sum()),
                    group(new.iter().map(|s| s.1).sum()),
                    system.label(),
                );
                Ok([vec![added], notes].concat().join(" "))
            });
        self.settings.status = Some(match status {
            Ok(msg) => (system, true, msg),
            Err(msg) => (system, false, msg),
        });
        cx.notify();
        true
    }

    /// Put the library a job wrote in place of the current one and open it.
    fn swap_library(&mut self) -> anyhow::Result<()> {
        let target = self.db_path.clone().unwrap_or_else(|| fallback_library_path(self));
        // Windows only replaces a file that is closed.
        let was_open = self.db.take().is_some();
        let renamed = std::fs::rename(staging_path(&target), &target);
        if renamed.is_ok() || was_open {
            self.db = Some(Db::open(&target)?);
            self.db_path = Some(target);
            self.db_error = None;
        }
        self.refresh_library_info();
        Ok(renamed?)
    }

    /// What to call a library: its system and name, and which copy it is when there are several.
    pub fn library_label(&self, id: i64) -> String {
        match self.sources.iter().find(|s| s.id == id) {
            Some(s) => format!("{} · {}", kind_label(&s.kind), copy_name(s, &self.sources)),
            None => "this library".into(),
        }
    }

    fn import_customers_now(&mut self, cx: &mut Context<Self>) {
        // The customers' formulas take their can sizes and tint colors from it.
        if !self.sources.iter().any(|s| s.kind == "ppg-efb") {
            self.settings.customer_status = Some((false, "Import the PPG FormulaPro formulas first.".into()));
            cx.notify();
            return;
        }
        let files = customer_files(&input_text(&self.settings.import_dirs[System::FormulaPro as usize], cx));
        let (Some(u), Some(db)) = (self.user.as_mut(), self.db.as_ref()) else { return };
        let r = match &files {
            Some(files) => import_customer_files(files, db, u),
            None => u.import_efb_customers(db),
        };
        if let Some((c, f)) = self.report(r) {
            self.settings.customer_status = Some((
                true,
                if c + f == 0 {
                    "No new FormulaPro customer files were found.".into()
                } else {
                    format!("Imported {c} customers and {f} formulas from FormulaPro.")
                },
            ));
            self.refresh_counts();
            self.run_customer_search(cx);
        }
        cx.notify();
    }

    /// Print on `paper` from now on.
    pub fn choose_paper(&mut self, paper: Paper, cx: &mut Context<Self>) {
        self.prefs.paper = paper;
        self.set_pref("print.paper", paper.key());
        set_input(&self.settings.print_length, &length_text(&self.prefs, paper), cx);
        cx.notify();
    }

    fn backup_user_data(&mut self, cx: &mut Context<Self>) {
        let Some(u) = &self.user else { return };
        let stamp = u.now_local().unwrap_or_default().replace([' ', ':'], "-");
        let dest = u.path().with_file_name("backups").join(format!("user-{stamp}.sqlite"));
        let r = u.backup_to(&dest);
        if self.report(r).is_some() {
            self.flash(format!("Backed up to {}", dest.display()), cx);
        }
    }

    fn toggle_source(&mut self, key: String, cx: &mut Context<Self>) {
        if let Some(i) = self.prefs.hidden.iter().position(|k| *k == key) {
            self.prefs.hidden.remove(i);
        } else {
            self.prefs.hidden.push(key);
        }
        let v = self.prefs.hidden.join("\n");
        self.set_pref("search.hidden_sources", &v);
        self.colors.source = None;
        self.reset_lost_filter();
        self.run_color_search(cx);
    }

    fn render_libraries(&self, cx: &mut Context<Self>) -> gpui::Div {
        let built = self.db.as_ref().and_then(|d| d.built_at().ok().flatten());
        let mut libs = card().child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(labeled("File", div().child(self.db_path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "(none)".into()))))
                .children(built.map(|b| labeled("Last changed", div().child(b)))),
        );
        for (kind, _) in KINDS.iter().skip(2) {
            let rows: Vec<_> = self.stats.iter().filter(|s| s.0.kind == *kind).collect();
            if rows.is_empty() {
                continue;
            }
            libs = libs.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .pt_2()
                            .child(div().size(px(8.)).rounded_full().bg(theme::kind_color(kind)))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(kind_label(kind))),
                    )
                    .children(rows.into_iter().map(|(s, f, c)| {
                        let key = s.key();
                        let on = !self.prefs.hidden.contains(&key);
                        let id = s.id;
                        let shown = toggle(SharedString::from(format!("lib-{id}")), on, copy_name(s, &self.sources), None)
                            .flex_1()
                            .min_w_0()
                            .child(div().flex_1())
                            .child(div().w(px(110.)).text_xs().text_color(theme::muted()).child(format!("{} colors", group(*c))))
                            .child(div().w(px(120.)).text_xs().text_color(theme::muted()).child(format!("{} formulas", group(*f))))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_source(key.clone(), cx)));
                        div().flex().items_center().gap_2().child(shown).when(self.settings.job.is_none(), |d| {
                            d.child(button(SharedString::from(format!("lib-remove-{id}")), Some(icons::TRASH), "Remove", Btn::Secondary).on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.modal = Some(Modal::Confirm(Confirm::RemoveLibrary(id)));
                                    cx.notify();
                                }),
                            ))
                        })
                    })),
            );
        }

        if self.stats.is_empty() {
            libs = libs.child(div().text_color(theme::dim()).child("No libraries yet. Add one in Import."));
        }
        section("Turn a library off to hide it from Color Search. Remove takes it and its formulas out of the file; nothing else changes.")
            .children(self.job_line(None))
            .child(libs)
    }

    /// Progress of the running job if it is for `system` (`None`: a removal), or else how the
    /// last one went.
    fn job_line(&self, system: Option<System>) -> Option<gpui::Div> {
        if let Some(job) = &self.settings.job {
            let j = job.lock().unwrap();
            return (j.system == system)
                .then(|| div().text_color(theme::accent()).child(format!("{}…  ({:.0} s)", j.progress, j.started.elapsed().as_secs_f64())));
        }
        self.settings.status.clone().filter(|s| s.0 == system).map(|(_, ok, msg)| status_line((ok, msg)))
    }

    fn render_import(&self, system: System, cx: &mut Context<Self>) -> gpui::Div {
        let (help, example) = match system {
            System::FormulaPro => ("The folder with the FormulaPro backup (efb_data\\backups).", r"C:\efb_data\backups"),
            System::ColorDesigner => ("The folder with the formula books (FB*.ZIP), such as Data on the ColorDesigner CD.", r"D:\Data"),
            System::FmColorPro => ("The folder with the FM ColorPro Database.zip.", r"D:\FM COLORPRO\ENGLISH"),
            System::XriteUpdate => (
                "The folder of the update X-Rite sends out. Adds its ColorDesigner books and its FM ColorPro databases, \
                 in English when there are several languages.",
                r"C:\X-Rite update",
            ),
        };
        let id = |what: &str| SharedString::from(format!("{what}-{}", system.key()));
        let import = button(id("set-import"), Some(icons::IMPORT), "Import", if self.settings.job.is_some() { Btn::Secondary } else { Btn::Primary });
        let import = if self.settings.job.is_some() {
            import.opacity(0.5)
        } else {
            import.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.start_import(system, cx)))
        };
        card()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(system.label()))
            .child(div().text_xs().text_color(theme::dim()).child(help))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .child(
                        field("Folder", id("set-dir"), &self.settings.import_dirs[system as usize], if cfg!(windows) { example } else { "/path/to/folder" })
                            .flex_1(),
                    )
                    .child(
                        button(id("set-browse"), None, "Browse…", Btn::Secondary)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.browse_import_dir(system, cx))),
                    )
                    .child(
                        button(id("set-find"), None, "Find", Btn::Secondary)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.find_import_dir(system, cx))),
                    )
                    .child(import),
            )
            .children(self.job_line(Some(system)))
            .when(system == System::FormulaPro, |d| {
                d.child(div().h(px(1.)).bg(theme::border()))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("FormulaPro customer files"))
                    .child(div().text_xs().text_color(theme::dim()).child(
                        "Copies customers and their saved formulas into your data, from the customer backup in the folder above \
                         or else from the formula library. Customers already imported are skipped.",
                    ))
                    .child(
                        div().flex().child(
                            button("set-import-customers", Some(icons::USERS), "Import customer files", Btn::Secondary)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.import_customers_now(cx))),
                        ),
                    )
                    .children(self.settings.customer_status.clone().map(status_line))
            })
    }

    fn render_imports(&self, cx: &mut Context<Self>) -> gpui::Div {
        section(
            "Each import adds to the libraries you already have. Importing the same files again adds a second copy; \
             remove the old one in Libraries.",
        )
        .children(System::ALL.map(|system| self.render_import(system, cx)))
    }

    fn render_display(&self, cx: &mut Context<Self>) -> gpui::Div {
        section("").child(card().child(
            toggle("set-fractions", self.prefs.fractions, "Show amounts as fractions", Some("34½ instead of 34.5 (FormulaPro style)"))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.prefs.fractions = !this.prefs.fractions;
                    let v = if this.prefs.fractions { "1" } else { "0" };
                    this.set_pref("display.fractions", v);
                    cx.notify();
                })),
        ))
    }

    fn render_printing(&self, cx: &mut Context<Self>) -> gpui::Div {
        let st = &self.settings;
        let length_ok = parse_length(st.print_length.read(cx).as_str()).is_some();
        let length_hint = match (length_ok, self.prefs.paper) {
            (false, _) => format!("Type a length in whole millimetres, up to {MAX_LENGTH}."),
            (true, Paper::Sheet) => "Empty uses the printer's own sheet. A longer ticket makes the page longer.".into(),
            (true, _) => "Empty is as long as the ticket. A longer ticket makes the page longer.".into(),
        };
        section("").child(card()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(theme::muted()).child("Ticket header (store name, phone — one per line)"))
                    .child(input_box("set-print-header", &st.print_header, "My Paint Store", true)),
            )
            .child(
                div().flex().items_center().gap_1p5().child(div().text_xs().text_color(theme::muted()).w(px(120.)).child("Paper")).children(
                    Paper::ALL.into_iter().map(|paper| {
                        chip(SharedString::from(format!("set-paper-{}", paper.key())), paper.label().into(), self.prefs.paper == paper, None).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.choose_paper(paper, cx);
                            }),
                        )
                    }),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(div().text_xs().text_color(theme::muted()).w(px(120.)).child("Length (mm)"))
                    .child(input_box("set-print-length", &st.print_length, "Automatic", false).w(px(120.)))
                    .child(
                        div().text_xs().text_color(if length_ok { theme::muted() } else { theme::danger() }).child(length_hint),
                    ),
            )
            .child(toggle("set-swatch", self.prefs.show_swatch, "Print the color swatch", None).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.prefs.show_swatch = !this.prefs.show_swatch;
                let v = if this.prefs.show_swatch { "1" } else { "0" };
                this.set_pref("print.swatch", v);
                cx.notify();
            })))
            .child(div().text_xs().text_color(theme::muted()).child(
                "Print opens a print-ready page in your browser; choose the printer there. Receipt/label printers use the 58 mm or 80 mm layouts.",
            )))
    }

    fn render_data(&self, cx: &mut Context<Self>) -> gpui::Div {
        let data = card()
            .child(labeled("File", div().child(self.user.as_ref().map(|u| u.path().display().to_string()).unwrap_or_else(|| "(not open)".into()))))
            .child(labeled("Contents", div().child(format!("{} customers · {} custom colors", self.customer_count, self.custom_count))))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button("set-backup", None, "Back up now", Btn::Secondary).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.backup_user_data(cx))))
                    .child(button("set-reveal", None, "Show folder", Btn::Secondary).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if let Some(u) = &this.user {
                            cx.reveal_path(u.path());
                        }
                    }))),
            );

        section(
            "Customers, saved formulas, My Colors and settings live in this file, separate from the formula library. \
             Importing or removing a library never touches them.",
        )
        .child(data)
    }

    pub fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open = self.settings.section;
        let nav = div().flex_none().w(px(170.)).flex().flex_col().gap_1().children(Section::ALL.iter().map(|&s| {
            div()
                .id(SharedString::from(format!("set-section-{}", s.key())))
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .when(s == open, |d| d.bg(theme::raised()).text_color(theme::accent()).font_weight(FontWeight::SEMIBOLD))
                .when(s != open, |d| d.text_color(theme::dim()).hover(|h| h.bg(theme::raised())))
                .child(s.label())
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.settings.section = s;
                    cx.notify();
                }))
        }));
        let content = match open {
            Section::Libraries => self.render_libraries(cx),
            Section::Import => self.render_imports(cx),
            Section::Display => self.render_display(cx),
            Section::Printing => self.render_printing(cx),
            Section::Data => self.render_data(cx),
            #[cfg(windows)]
            Section::Updates => self.render_update_settings(cx),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .p_8()
            .pb_0()
            .gap_4()
            .child(div().flex_none().text_2xl().font_weight(FontWeight::BOLD).child("Settings"))
            .child(
                div().flex_1().min_h_0().flex().gap_6().child(nav).child(
                    // A section of its own id each, so that one starts at its top.
                    div()
                        .id(SharedString::from(format!("settings-{}", open.key())))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .child(content.max_w(px(900.)).pb_8()),
                ),
            )
    }
}

/// The content of a section, under a line that explains it (none when empty).
fn section(hint: &'static str) -> gpui::Div {
    div().flex().flex_col().gap_4().when(!hint.is_empty(), |d| d.child(div().text_xs().text_color(theme::dim()).child(hint)))
}

/// A library's name; copies of the same one are numbered, the oldest first.
fn copy_name(source: &Source, all: &[Source]) -> String {
    let copies: Vec<i64> = all.iter().filter(|s| s.key() == source.key()).map(|s| s.id).collect();
    match copies.iter().position(|id| *id == source.id) {
        Some(i) if copies.len() > 1 => format!("{} (copy {} of {})", source.name, i + 1, copies.len()),
        _ => source.name.clone(),
    }
}

fn status_line((ok, msg): (bool, String)) -> gpui::Div {
    div().text_color(if ok { theme::ok() } else { theme::danger() }).child(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_lengths() {
        assert_eq!(parse_length(""), Some(0));
        assert_eq!(parse_length(" 100 "), Some(100));
        for bad in ["0", "-5", "10.5", "long", "99999"] {
            assert_eq!(parse_length(bad), None, "{bad}");
        }
    }

    #[test]
    fn copies_are_numbered() {
        let source = |id, name: &str| Source { id, kind: "xrite-fm-colorpro".into(), name: name.into(), external_key: None, version: None };
        let all = [source(1, "RONA"), source(2, "SICO"), source(5, "RONA")];
        let names: Vec<_> = all.iter().map(|s| copy_name(s, &all)).collect();
        assert_eq!(names, ["RONA (copy 1 of 2)", "SICO", "RONA (copy 2 of 2)"]);
    }

    #[test]
    fn systems_index_their_folders() {
        for (i, system) in System::ALL.into_iter().enumerate() {
            assert_eq!(system as usize, i);
        }
        assert!(Section::ALL.iter().all(|s| Section::from_key(s.key()) == Some(*s)));
    }
}
