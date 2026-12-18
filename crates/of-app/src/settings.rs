//! Settings: formula libraries (visibility), imports, display, printing and the user's data.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{div, prelude::*, px, ClickEvent, Context, Entity, FontWeight, PathPromptOptions, SharedString, Subscription};
use gpui_ce_elements::editable_text::{EditableTextState, TextChanged};
use of_core::db::Db;
use of_core::model::kind_label;
use of_core::print::Paper;
use of_import::build::{build_shop, customer_backup, default_roots, find_import_dir, import_customer_backup, is_export_dir, recognize, BuildReport};

use crate::app::{input_text, new_input, set_input, OpenFormula, Prefs, KINDS};
use crate::widgets::*;
use crate::{icons, theme};

pub struct ImportJob {
    pub progress: String,
    pub result: Option<Result<BuildReport, String>>,
    pub started: Instant,
}

pub struct SettingsPage {
    pub print_header: Entity<EditableTextState>,
    pub export_dir: Entity<EditableTextState>,
    pub with_customers: bool,
    pub job: Option<Arc<Mutex<ImportJob>>>,
    /// The library card's one status line.
    pub status: Option<(bool, String)>,
    /// The customer-file button's own line.
    pub customer_status: Option<(bool, String)>,
}

impl SettingsPage {
    pub fn new(prefs: &Prefs, cx: &mut Context<OpenFormula>) -> Self {
        let print_header = new_input(cx);
        let export_dir = new_input(cx);
        set_input(&print_header, &prefs.print_header, cx);
        let dir = if prefs.export_dir.is_empty() {
            // Development default: the export folder next to the repo's data/.
            ["scratch/export", "../../scratch/export"].iter().find(|p| is_export_dir(std::path::Path::new(p))).map(|p| {
                std::fs::canonicalize(p).map(|p| p.display().to_string()).unwrap_or_else(|_| p.to_string())
            })
        } else {
            Some(prefs.export_dir.clone())
        };
        set_input(&export_dir, dir.as_deref().unwrap_or(""), cx);
        Self { print_header, export_dir, with_customers: true, job: None, status: None, customer_status: None }
    }

    pub fn subscriptions(&self, cx: &mut Context<OpenFormula>) -> Vec<Subscription> {
        vec![
            cx.subscribe(&self.print_header, |this, e, _: &TextChanged, cx| {
                let v = e.read(cx).as_str().to_string();
                if v != this.prefs.print_header {
                    this.prefs.print_header = v.clone();
                    this.set_pref("print.header", &v);
                }
            }),
            cx.subscribe(&self.export_dir, |this, e, _: &TextChanged, cx| {
                let v = e.read(cx).as_str().trim().to_string();
                if v != this.prefs.export_dir {
                    this.prefs.export_dir = v.clone();
                    this.set_pref("import.export_dir", &v);
                }
                cx.notify();
            }),
        ]
    }
}

/// Where a library is written when none is open yet: next to the user's data.
fn fallback_library_path(app: &OpenFormula) -> PathBuf {
    app.user
        .as_ref()
        .and_then(|u| u.path().parent().map(|p| p.join("openformula.sqlite")))
        .unwrap_or_else(|| PathBuf::from("data/openformula.sqlite"))
}

impl OpenFormula {
    fn browse_export_dir(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose the folder with the FormulaPro backup or X-Rite files".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    this.update(cx, |this, cx| set_input(&this.settings.export_dir, &p.display().to_string(), cx)).ok();
                }
            }
        })
        .detach();
    }

    fn find_export_dir(&mut self, cx: &mut Context<Self>) {
        let typed = input_text(&self.settings.export_dir, cx);
        let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from));
        self.settings.status = Some(match find_import_dir(&typed, exe_dir.as_deref(), &default_roots()) {
            Some(p) => {
                let p = p.display().to_string();
                set_input(&self.settings.export_dir, &p, cx);
                match recognize(&p) {
                    Ok(found) => (true, found.into()),
                    Err(problem) => (false, problem.into()),
                }
            }
            None => (false, recognize(&typed).err().unwrap_or_default().into()),
        });
        cx.notify();
    }

    pub fn start_library_import(&mut self, cx: &mut Context<Self>) {
        if self.settings.job.is_some() {
            return;
        }
        let typed = input_text(&self.settings.export_dir, cx);
        if let Err(problem) = recognize(&typed) {
            self.settings.status = Some((false, problem.into()));
            cx.notify();
            return;
        }
        let source = PathBuf::from(typed.trim());
        let with_customers = self.settings.with_customers;
        let target = self.db_path.clone().unwrap_or_else(|| fallback_library_path(self));
        let staging = target.with_file_name("openformula.new.sqlite");
        let job = Arc::new(Mutex::new(ImportJob { progress: "Starting".into(), result: None, started: Instant::now() }));
        let j2 = job.clone();
        std::thread::spawn(move || {
            let j3 = j2.clone();
            let r = build_shop(&source, &staging, with_customers, &move |m| j3.lock().unwrap().progress = m.to_string());
            j2.lock().unwrap().result = Some(r.map_err(|e| format!("{e:#}")));
        });
        self.settings.job = Some(job);
        self.settings.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let done = this.update(cx, |this, cx| this.poll_library_import(cx)).unwrap_or(true);
            if done {
                break;
            }
        })
        .detach();
    }

    /// Returns true when the import has finished.
    fn poll_library_import(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(job) = self.settings.job.clone() else { return true };
        let result = job.lock().unwrap().result.take();
        let Some(result) = result else {
            cx.notify();
            return false;
        };
        self.settings.job = None;
        match result {
            Err(e) => self.settings.status = Some((false, format!("Import failed: {e}"))),
            Ok(report) => {
                let target = self.db_path.clone().unwrap_or_else(|| fallback_library_path(self));
                let staging = target.with_file_name("openformula.new.sqlite");
                // Swap the new library in (the old file must be closed first on Windows).
                self.db = None;
                let swapped = std::fs::rename(&staging, &target).map_err(anyhow::Error::from).and_then(|_| Db::open(&target));
                match swapped {
                    Err(e) => self.settings.status = Some((false, format!("Import finished but the library could not be opened: {e:#}"))),
                    Ok(db) => {
                        self.db = Some(db);
                        self.db_path = Some(target);
                        self.db_error = None;
                        self.refresh_library_info();
                        let mut msg = format!(
                            "Imported {} colors and {} formulas from {} libraries in {:.0} s.",
                            group(self.stats.iter().map(|s| s.2).sum()),
                            group(self.stats.iter().map(|s| s.1).sum()),
                            self.stats.len(),
                            report.seconds
                        );
                        for note in &report.notes {
                            msg.push_str(&format!(" {note}"));
                        }
                        if self.settings.with_customers {
                            if let (Some(u), Some(db)) = (self.user.as_mut(), self.db.as_ref()) {
                                match u.import_efb_customers(db) {
                                    Ok((c, f)) => msg.push_str(&format!(" New FormulaPro customer files: {c} customers, {f} formulas.")),
                                    Err(e) => msg.push_str(&format!(" Customer import failed: {e:#}")),
                                }
                            }
                            self.refresh_counts();
                            self.run_customer_search(cx);
                        }
                        self.settings.status = Some((true, msg));
                        self.run_color_search(cx);
                    }
                }
            }
        }
        cx.notify();
        true
    }

    fn import_customers_now(&mut self, cx: &mut Context<Self>) {
        if self.db.is_none() {
            self.settings.customer_status = Some((false, "Import library comes first.".into()));
            cx.notify();
            return;
        }
        let backup = customer_backup(&input_text(&self.settings.export_dir, cx));
        let (Some(u), Some(db)) = (self.user.as_mut(), self.db.as_ref()) else { return };
        let r = match &backup {
            Some(bak) => import_customer_backup(bak, db, u),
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
        self.run_color_search(cx);
    }

    pub fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let st = &self.settings;
        let running = st.job.as_ref().map(|j| {
            let j = j.lock().unwrap();
            format!("{}…  ({:.0} s)", j.progress, j.started.elapsed().as_secs_f64())
        });

        // --- libraries ---
        let built = self.db.as_ref().and_then(|d| d.built_at().ok().flatten());
        let mut libs = card().child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(labeled("File", div().child(self.db_path.as_ref().map(|p| p.display().to_string()).unwrap_or_else(|| "(none)".into()))))
                .children(built.map(|b| labeled("Built", div().child(b)))),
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
                        toggle(SharedString::from(format!("lib-{}", s.id)), on, s.name.clone(), None)
                            .child(div().flex_1())
                            .child(div().w(px(110.)).text_xs().text_color(theme::muted()).child(format!("{} colors", group(*c))))
                            .child(div().w(px(120.)).text_xs().text_color(theme::muted()).child(format!("{} formulas", group(*f))))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_source(key.clone(), cx)))
                    })),
            );
        }

        // --- import ---
        let import = card()
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Build the formula library"))
            .child(div().text_xs().text_color(theme::dim()).child(
                "Choose the folder with the FormulaPro backup (efb_data\\backups) or the X-Rite files; from Xrite update 2026, choose \
                 FM COLORPRO/ENGLISH or XRITE COLORDESIGNER, not the top folder. Import library replaces the whole library: \
                 to have both, put their folders side by side in one folder and choose that.",
            ))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap_2()
                    .child(field("Formula folder", "set-export", &st.export_dir, if cfg!(windows) { r"C:\efb_data\backups" } else { "/path/to/backups" }).flex_1())
                    .child(button("set-browse", None, "Browse…", Btn::Secondary).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.browse_export_dir(cx))))
                    .child(button("set-find", None, "Find", Btn::Secondary).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.find_export_dir(cx)))),
            )
            .child(
                toggle("set-with-customers", st.with_customers, "Also bring in new FormulaPro customer files", Some("Customers already imported are skipped"))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.settings.with_customers = !this.settings.with_customers;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(match &running {
                        Some(_) => button("set-import", Some(icons::IMPORT), "Importing…", Btn::Secondary),
                        None => button("set-import", Some(icons::IMPORT), "Import library", Btn::Primary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.start_library_import(cx))),
                    })
                    .children(running.map(|r| div().text_color(theme::accent()).child(r))),
            )
            .children(st.status.clone().map(status_line))
            .child(div().h(px(1.)).bg(theme::border()))
            .child(div().font_weight(FontWeight::SEMIBOLD).child("FormulaPro customer files"))
            .child(div().text_xs().text_color(theme::dim()).child(
                "Copies customers and their saved formulas into your data, from the FormulaPro customer backup in the folder above \
                 or else from the formula library. Customers already imported are skipped.",
            ))
            .child(
                div().flex().child(
                    button("set-import-customers", Some(icons::USERS), "Import customer files now", Btn::Secondary)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.import_customers_now(cx))),
                ),
            )
            .children(st.customer_status.clone().map(status_line));

        // --- display ---
        let display = card().child(
            toggle("set-fractions", self.prefs.fractions, "Show amounts as fractions", Some("34½ instead of 34.5 (FormulaPro style)"))
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.prefs.fractions = !this.prefs.fractions;
                    let v = if this.prefs.fractions { "1" } else { "0" };
                    this.set_pref("display.fractions", v);
                    cx.notify();
                })),
        );

        // --- printing ---
        let printing = card()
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
                                this.prefs.paper = paper;
                                this.set_pref("print.paper", paper.key());
                                cx.notify();
                            }),
                        )
                    }),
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
            ));

        // --- your data ---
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

        #[cfg(windows)]
        let updates = Some(self.render_update_settings(cx));
        #[cfg(not(windows))]
        let updates: Option<gpui::Div> = None;

        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(980.))
                    .p_8()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(div().text_2xl().font_weight(FontWeight::BOLD).child("Settings"))
                    .child(section_title("Import"))
                    .child(import)
                    .child(section_title("Formula libraries"))
                    .child(div().text_xs().text_color(theme::dim()).child("Turn a library off to hide it from Color Search."))
                    .child(libs)
                    .child(section_title("Display"))
                    .child(display)
                    .child(section_title("Printing"))
                    .child(printing)
                    .child(section_title("Your data"))
                    .child(div().text_xs().text_color(theme::dim()).child(
                        "Customers, saved formulas, My Colors and settings live in this file, separate from the formula library, so imports never touch them.",
                    ))
                    .child(data)
                    .children(updates),
            )
    }
}

fn status_line((ok, msg): (bool, String)) -> gpui::Div {
    div().text_color(if ok { theme::ok() } else { theme::danger() }).child(msg)
}
