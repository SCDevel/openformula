//! The OpenFormula window: nav rail + Home / Colors / Customers / Settings, plus dialogs.
//!
//! Two databases back the app: the read-only formula library (`openformula.sqlite`, which
//! imports add to) and the user's own writable data (`user.sqlite`: customers, saved formulas,
//! the custom colour library, settings).

use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    div, prelude::*, px, svg, AnyElement, App, ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight,
    ScrollStrategy, SharedString, Subscription, UniformListScrollHandle, Window,
};
use gpui_ce_elements::editable_text::{EditableTextState, StringStorage, TextChanged};
use of_core::db::{ColorQuery, Db, SourceFilter};
use of_core::model::*;
use of_core::print::Paper;
use of_core::userdb::UserDb;
use of_import::build::System;

use crate::editor::Modal;
use crate::settings::{Section, SettingsPage};
use crate::widgets::*;
use crate::{icons, theme};

pub const RESULT_LIMIT: usize = 500;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Home,
    Colors,
    Customers,
    Settings,
}

pub const KINDS: [(&str, &str); 5] = [
    ("", "All sources"),
    ("custom", "My Colors"),
    ("ppg-efb", "PPG FormulaPro"),
    ("xrite-colordesigner", "X-Rite ColorDesigner"),
    ("xrite-fm-colorpro", "X-Rite FM ColorPro"),
];

/// The search chips as (kind, label): All, My Colors, and each system that has a library which is
/// not hidden.
pub fn search_chips(sources: &[Source], hidden: &[String]) -> Vec<(&'static str, &'static str)> {
    let shown = |kind: &str| sources.iter().any(|s| s.kind == kind && !hidden.contains(&s.key()));
    KINDS.into_iter().filter(|(kind, _)| matches!(*kind, "" | "custom") || shown(kind)).collect()
}

pub fn new_input(cx: &mut App) -> Entity<EditableTextState> {
    cx.new(|cx| EditableTextState::new(StringStorage::default(), cx))
}

pub fn input_text(e: &Entity<EditableTextState>, cx: &App) -> String {
    e.read(cx).as_str().trim().to_string()
}

pub fn set_input(e: &Entity<EditableTextState>, text: &str, cx: &mut App) {
    e.update(cx, |t, cx| t.emplace(text, cx));
}

/// User preferences (stored in the user database).
pub struct Prefs {
    pub fractions: bool,
    /// Library datasets hidden from colour search, by `Source::key`.
    pub hidden: Vec<String>,
    pub print_header: String,
    pub paper: Paper,
    /// Chosen page length in mm for each of `Paper::ALL`; 0 is automatic.
    pub lengths: [u32; Paper::ALL.len()],
    pub show_swatch: bool,
    /// The folder each of `System::ALL` was last imported from.
    pub import_dirs: [String; System::ALL.len()],
}

/// Setting that holds the folder `system` is imported from. FormulaPro has the one from before
/// each system had its own.
pub fn import_dir_key(system: System) -> String {
    match system {
        System::FormulaPro => "import.export_dir".into(),
        other => format!("import.dir.{}", other.key()),
    }
}

pub fn length_key(paper: Paper) -> String {
    format!("print.length.{}", paper.key())
}

/// Position of `paper` in `Prefs::lengths`.
pub fn paper_index(paper: Paper) -> usize {
    Paper::ALL.iter().position(|p| *p == paper).unwrap_or(0)
}

impl Prefs {
    /// The chosen page length for `paper`.
    pub fn length(&self, paper: Paper) -> Option<u32> {
        Some(self.lengths[paper_index(paper)]).filter(|mm| *mm > 0)
    }

    fn load(u: Option<&UserDb>) -> Self {
        let get = |k: &str| u.and_then(|u| u.setting(k));
        Self {
            fractions: get("display.fractions").is_none_or(|v| v != "0"),
            hidden: get("search.hidden_sources").map(|v| v.lines().map(str::to_string).collect()).unwrap_or_default(),
            print_header: get("print.header").unwrap_or_default(),
            paper: Paper::from_key(&get("print.paper").unwrap_or_default()),
            lengths: Paper::ALL.map(|p| get(&length_key(p)).and_then(|v| v.parse().ok()).unwrap_or(0)),
            show_swatch: get("print.swatch").is_none_or(|v| v != "0"),
            import_dirs: System::ALL.map(|s| get(&import_dir_key(s)).unwrap_or_default()),
        }
    }
}

/// Where a shown formula came from.
#[derive(Clone)]
pub enum Shown {
    Library(FormulaView),
    Saved(SavedFormula),
}

pub struct ColorSearch {
    pub query: Entity<EditableTextState>,
    pub product_query: Entity<EditableTextState>,
    pub kind: String,
    pub source: Option<i64>,
    pub results: Rc<Vec<ColorHit>>,
    pub scroll: UniformListScrollHandle,
    pub selected: Option<usize>,
    pub products: Vec<ColorProduct>,
    pub product: Option<usize>,
    pub shown: Option<Shown>,
    pub doc: Option<FormulaDoc>,
    pub system: Option<i64>,
    pub can: Option<i64>,
    pub elapsed_ms: u128,
}

pub struct Customers {
    pub query: Entity<EditableTextState>,
    pub results: Vec<CustomerRow>,
    pub selected: Option<i64>,
    pub customer: Option<Customer>,
    pub formulas: Vec<CustomFormulaRow>,
    pub saved: Option<SavedFormula>,
    pub doc: Option<FormulaDoc>,
    pub can: Option<i64>,
}

pub struct OpenFormula {
    pub db: Option<Db>,
    pub db_path: Option<PathBuf>,
    pub db_error: Option<String>,
    pub user: Option<UserDb>,
    pub sources: Vec<Source>,
    pub stats: Vec<(Source, i64, i64)>,
    pub custom_count: i64,
    pub customer_count: i64,
    pub page: Page,
    pub colors: ColorSearch,
    pub cust: Customers,
    pub settings: SettingsPage,
    pub prefs: Prefs,
    pub modal: Option<Modal>,
    pub error: Option<String>,
    pub notice: Option<String>,
    /// Startup colour/product selection waiting for the first search.
    pub pending: (Option<usize>, Option<usize>),
    /// Deferred searches still to come before `pending` applies.
    pub pending_runs: usize,
    pub pending_dialog: Option<String>,
    /// `--submit`: press the dialog's primary button once it is open (testing).
    pub pending_submit: bool,
    /// Focus to move to on the next render (set where no `Window` is at hand).
    pub want_focus: Option<FocusHandle>,
    pub focus: FocusHandle,
    #[cfg(windows)]
    pub updater: crate::update::Updater,
    pub _subs: Vec<Subscription>,
}

impl OpenFormula {
    pub fn new(
        db: anyhow::Result<(PathBuf, Db)>,
        user: anyhow::Result<UserDb>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let color_query = new_input(cx);
        let product_query = new_input(cx);
        let cust_query = new_input(cx);
        let mut subs = vec![
            cx.subscribe(&color_query, |this, _, _: &TextChanged, cx| this.run_color_search(cx)),
            cx.subscribe(&product_query, |this, _, _: &TextChanged, cx| this.run_color_search(cx)),
            cx.subscribe(&cust_query, |this, _, _: &TextChanged, cx| this.run_customer_search(cx)),
        ];
        let (db, db_path, db_error) = match db {
            Ok((p, db)) => (Some(db), Some(p), None),
            Err(e) => (None, None, Some(format!("{e:#}"))),
        };
        let mut error = None;
        let mut user = match user {
            Ok(u) => Some(u),
            Err(e) => {
                error = Some(format!("Your data (customers, My Colors) could not be opened: {e:#}"));
                None
            }
        };
        // First run: bring over the FormulaPro customer files from the formula library.
        if let (Some(u), Some(lib)) = (user.as_mut(), db.as_ref()) {
            if u.setting("import.efb_customers_done").is_none() {
                match u.import_efb_customers(lib) {
                    Ok((c, f)) => {
                        tracing::info!("imported {c} FormulaPro customers, {f} formulas");
                        let _ = u.set_setting("import.efb_customers_done", "1");
                    }
                    Err(e) => error = Some(format!("Importing FormulaPro customers failed: {e:#}")),
                }
            }
        }
        let prefs = Prefs::load(user.as_ref());
        let settings = SettingsPage::new(&prefs, cx);
        subs.extend(settings.subscriptions(cx));
        let mut aspect = crate::aspect::AspectLock::default();
        subs.push(cx.observe_window_bounds(window, move |_, window, _| {
            if window.is_maximized() || window.is_fullscreen() {
                return;
            }
            let now = window.viewport_size();
            if let Some((w, h)) = aspect.on_resize((now.width.as_f32(), now.height.as_f32())) {
                window.resize(gpui::size(gpui::px(w), gpui::px(h)));
            }
        }));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            db,
            db_path,
            db_error,
            user,
            sources: Vec::new(),
            stats: Vec::new(),
            custom_count: 0,
            customer_count: 0,
            page: Page::Home,
            colors: ColorSearch {
                query: color_query,
                product_query,
                kind: String::new(),
                source: None,
                results: Rc::new(Vec::new()),
                scroll: UniformListScrollHandle::new(),
                selected: None,
                products: Vec::new(),
                product: None,
                shown: None,
                doc: None,
                system: None,
                can: None,
                elapsed_ms: 0,
            },
            cust: Customers {
                query: cust_query,
                results: Vec::new(),
                selected: None,
                customer: None,
                formulas: Vec::new(),
                saved: None,
                doc: None,
                can: None,
            },
            settings,
            prefs,
            modal: None,
            error,
            notice: None,
            pending: (None, None),
            pending_runs: 0,
            pending_dialog: None,
            pending_submit: false,
            want_focus: None,
            focus,
            #[cfg(windows)]
            updater: Default::default(),
            _subs: subs,
        };
        this.refresh_library_info();
        this.run_customer_search(cx);
        this
    }

    /// Apply command-line startup state.
    pub fn apply_start(&mut self, s: &crate::Start, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(k) = &s.kind {
            self.colors.kind = k.clone();
            self.reset_lost_filter();
        }
        if let Some(section) = s.section.as_deref().and_then(Section::from_key) {
            self.settings.section = section;
        }
        let page = match s.page.as_deref() {
            Some("colors") => Page::Colors,
            Some("customers") => Page::Customers,
            Some("settings") => Page::Settings,
            _ => Page::Home,
        };
        // Setting the text fires TextChanged (delivered later), which runs the search; the
        // colour/product picks are applied when that search completes.
        self.pending = (s.color, s.product);
        self.pending_runs = usize::from(s.query.is_some()) + usize::from(s.product_query.is_some() && page != Page::Customers);
        if let Some(q) = &s.query {
            let target = if page == Page::Customers { &self.cust.query } else { &self.colors.query };
            set_input(target, q, cx);
        }
        if let Some(p) = &s.product_query {
            set_input(&self.colors.product_query, p, cx);
        }
        if s.query.is_none() && s.product_query.is_none() && page == Page::Colors {
            self.run_color_search(cx);
        }
        self.go(page, window, cx);
        self.pending_dialog = s.dialog.clone();
        self.pending_submit = s.submit;
        if self.pending_runs == 0 {
            self.open_pending_dialog(cx);
        }
    }

    /// `--dialog …` (screenshots / testing): opened once the startup selection is loaded.
    fn open_pending_dialog(&mut self, cx: &mut Context<Self>) {
        use crate::editor::{Dest, DocPane};
        match self.pending_dialog.take().as_deref() {
            Some("save-custom") => self.open_editor_from_doc(DocPane::Colors, Dest::MyColors, cx),
            Some("edit") => self.open_editor_for_saved(DocPane::Colors, cx),
            Some("edit-customer-formula") => self.open_editor_for_saved(DocPane::Customers, cx),
            Some("new-color") => self.open_new_editor(Dest::MyColors, None, cx),
            Some("save-customer") => self.open_customer_picker(cx),
            Some("new-customer") => self.open_customer_form(None, cx),
            Some(d) if d.starts_with("import-library:") => {
                if let Some(system) = System::ALL.into_iter().find(|s| s.key() == &d["import-library:".len()..]) {
                    self.start_import(system, cx);
                }
            }
            Some("delete") => {
                let id = match self.page {
                    Page::Customers => self.cust.saved.as_ref().and_then(|s| s.id),
                    _ => match &self.colors.shown {
                        Some(Shown::Saved(s)) => s.id,
                        _ => None,
                    },
                };
                if let Some(id) = id {
                    self.confirm(crate::editor::Confirm::DeleteFormula(id), cx);
                }
            }
            Some(d) if d.starts_with("save-customer:") => {
                if let Ok(id) = d["save-customer:".len()..].parse() {
                    self.open_editor_from_doc(DocPane::Colors, Dest::Customer(id), cx);
                }
            }
            Some("print") => self.open_print(if self.page == Page::Customers { DocPane::Customers } else { DocPane::Colors }, cx),
            _ => {}
        }
    }

    pub fn report<T>(&mut self, r: anyhow::Result<T>) -> Option<T> {
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                tracing::error!("{e:#}");
                self.error = Some(format!("{e:#}"));
                None
            }
        }
    }

    pub fn refresh_library_info(&mut self) {
        self.sources = self.db.as_ref().and_then(|d| d.sources().ok()).unwrap_or_default();
        self.stats = self.db.as_ref().and_then(|d| d.source_stats().ok()).unwrap_or_default();
        self.reset_lost_filter();
        self.refresh_counts();
    }

    /// Search all sources again when the chosen chip is no longer there.
    pub fn reset_lost_filter(&mut self) {
        if !search_chips(&self.sources, &self.prefs.hidden).iter().any(|(kind, _)| *kind == self.colors.kind) {
            self.colors.kind.clear();
            self.colors.source = None;
        }
        if self.colors.source.is_some_and(|id| !self.sources.iter().any(|s| s.id == id)) {
            self.colors.source = None;
        }
    }

    pub fn refresh_counts(&mut self) {
        self.custom_count = self.user.as_ref().and_then(|u| u.custom_color_count().ok()).unwrap_or(0);
        self.customer_count = self.user.as_ref().and_then(|u| u.customer_count().ok()).unwrap_or(0);
    }

    pub fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        match page {
            Page::Colors => window.focus(&self.colors.query.focus_handle(cx), cx),
            Page::Customers => window.focus(&self.cust.query.focus_handle(cx), cx),
            Page::Home | Page::Settings => window.focus(&self.focus, cx),
        }
        cx.notify();
    }

    // --- colour search -----------------------------------------------------------------

    fn filter(&self) -> SourceFilter {
        match (self.colors.source, self.colors.kind.as_str()) {
            (Some(id), _) => SourceFilter::Source(id),
            (None, "") => SourceFilter::All,
            (None, k) => SourceFilter::Kind(k.to_string()),
        }
    }

    pub fn run_color_search(&mut self, cx: &mut Context<Self>) {
        let text = input_text(&self.colors.query, cx);
        let product = input_text(&self.colors.product_query, cx);
        let kind = self.colors.kind.clone();
        let t = std::time::Instant::now();
        let mut hits = Vec::new();
        // My Colors: listed in full on their own tab, else only when something is typed.
        if self.colors.source.is_none() && (kind == "custom" || kind.is_empty() && !(text.is_empty() && product.is_empty())) {
            if let Some(u) = &self.user {
                let r = u.search_custom_colors(&text, &product, RESULT_LIMIT);
                hits.extend(self.report(r).unwrap_or_default());
            }
        }
        if kind != "custom" {
            if let Some(db) = &self.db {
                let exclude = self.sources.iter().filter(|s| self.prefs.hidden.contains(&s.key())).map(|s| s.id).collect();
                let q = ColorQuery { text, product, filter: self.filter(), exclude };
                let r = db.search_colors(&q, RESULT_LIMIT);
                hits.extend(self.report(r).unwrap_or_default());
            }
        }
        hits.truncate(RESULT_LIMIT);
        self.colors.elapsed_ms = t.elapsed().as_millis();
        self.colors.results = Rc::new(hits);
        self.colors.selected = None;
        self.colors.products.clear();
        self.colors.product = None;
        self.colors.shown = None;
        self.colors.doc = None;
        let (pc, pp) = if self.pending_runs > 1 {
            self.pending_runs -= 1;
            self.pending
        } else {
            self.pending_runs = 0;
            std::mem::take(&mut self.pending)
        };
        if !self.colors.results.is_empty() {
            self.select_color(pc.unwrap_or(0).min(self.colors.results.len() - 1), cx);
        }
        if let Some(p) = pp.filter(|p| *p < self.colors.products.len()) {
            self.select_product(p, cx);
        }
        if self.pending_runs == 0 && self.pending_dialog.is_some() {
            self.open_pending_dialog(cx);
        }
        cx.notify();
    }

    /// Re-run the search and re-select the colour/product the user was looking at.
    pub fn refresh_color_search(&mut self, keep: Option<(String, i64)>, product: Option<i64>, cx: &mut Context<Self>) {
        self.run_color_search(cx);
        let Some((kind, id)) = keep else { return };
        if let Some(ix) = self.colors.results.iter().position(|h| (h.source_kind == "custom") == (kind == "custom") && h.id == id) {
            self.select_color(ix, cx);
            if let Some(p) = product.and_then(|p| self.colors.products.iter().position(|x| x.product_id == p)) {
                self.select_product(p, cx);
            }
        }
    }

    pub fn select_color(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.colors.results.get(ix).cloned() else { return };
        self.colors.selected = Some(ix);
        self.colors.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
        let product = input_text(&self.colors.product_query, cx);
        let r = if hit.source_kind == "custom" {
            self.user.as_ref().map(|u| u.custom_color_products(hit.id, &product))
        } else {
            self.db.as_ref().map(|d| d.products_for_color(hit.source_id, hit.id, &product))
        };
        self.colors.products = r.and_then(|r| self.report(r)).unwrap_or_default();
        self.colors.product = None;
        self.colors.shown = None;
        self.colors.doc = None;
        if self.colors.products.len() == 1 {
            self.select_product(0, cx);
        }
        cx.notify();
    }

    pub fn select_product(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.colors.product = Some(ix);
        self.colors.system = None;
        self.colors.can = None;
        self.load_formula(cx);
    }

    pub fn load_formula(&mut self, cx: &mut Context<Self>) {
        let (Some(ci), Some(pi)) = (self.colors.selected, self.colors.product) else { return };
        let hit = self.colors.results[ci].clone();
        let product = self.colors.products[pi].product_id;
        if hit.source_kind == "custom" {
            let Some(u) = &self.user else { return };
            let r = u.formula(product);
            if let Some(saved) = self.report(r) {
                let doc = self.user.as_ref().unwrap().doc(&saved, self.db.as_ref());
                self.colors.can = Some(doc.formula_can.id);
                self.colors.doc = Some(doc);
                self.colors.shown = Some(Shown::Saved(saved));
            }
        } else {
            let Some(db) = &self.db else { return };
            let r = db.formula(hit.source_id, hit.id, product, self.colors.system);
            let default_can = db.default_can(hit.source_id).ok().flatten();
            if let Some(view) = self.report(r).flatten() {
                if self.colors.can.is_none_or(|c| !view.cans.iter().any(|x| x.id == c)) {
                    self.colors.can = pick_default_can(&view.cans, default_can, view.formula_can.id);
                }
                self.colors.doc = Some(view.to_doc());
                self.colors.shown = Some(Shown::Library(view));
            }
        }
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.page != Page::Colors || self.modal.is_some() {
            return;
        }
        let n = self.colors.results.len();
        if n == 0 {
            return;
        }
        let cur = self.colors.selected.map(|s| s as isize).unwrap_or(-1);
        let next = (cur + delta).clamp(0, n as isize - 1) as usize;
        self.select_color(next, cx);
    }

    // --- customers ---------------------------------------------------------------------

    pub fn run_customer_search(&mut self, cx: &mut Context<Self>) {
        let Some(u) = &self.user else { return };
        let q = input_text(&self.cust.query, cx);
        let r = u.search_customers(&q);
        if let Some(v) = self.report(r) {
            self.cust.results = v;
        }
        if let Some(first) = self.cust.results.first().map(|c| c.id) {
            let keep = self.cust.selected.filter(|id| self.cust.results.iter().any(|c| c.id == *id));
            self.select_customer(keep.unwrap_or(first), cx);
        } else {
            self.cust.selected = None;
            self.cust.customer = None;
            self.cust.formulas.clear();
            self.cust.saved = None;
            self.cust.doc = None;
        }
        if self.page == Page::Customers && self.pending_dialog.is_some() {
            if self.pending_runs > 1 {
                self.pending_runs -= 1;
            } else {
                self.pending_runs = 0;
                self.open_pending_dialog(cx);
            }
        }
        cx.notify();
    }

    pub fn select_customer(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(u) = &self.user else { return };
        let q = input_text(&self.cust.query, cx);
        let c = u.customer(id);
        // Show the customer's matching formulas, or all of them if only the customer matched.
        let mut f = u.customer_formulas(id, &q);
        if f.as_ref().is_ok_and(|v| v.is_empty()) {
            f = u.customer_formulas(id, "");
        }
        let changed = self.cust.selected != Some(id);
        self.cust.selected = Some(id);
        self.cust.customer = self.report(c);
        self.cust.formulas = self.report(f).unwrap_or_default();
        let current = self.cust.saved.as_ref().and_then(|s| s.id);
        if changed || !current.is_some_and(|x| self.cust.formulas.iter().any(|r| r.id == x)) {
            self.cust.saved = None;
            self.cust.doc = None;
            if let Some(first) = self.cust.formulas.first().map(|f| f.id) {
                self.select_saved_formula(first, cx);
            }
        } else if let Some(id) = current {
            self.select_saved_formula(id, cx);
        }
        cx.notify();
    }

    pub fn select_saved_formula(&mut self, id: i64, cx: &mut Context<Self>) {
        let Some(u) = &self.user else { return };
        let r = u.formula(id);
        if let Some(saved) = self.report(r) {
            let doc = self.user.as_ref().unwrap().doc(&saved, self.db.as_ref());
            if self.cust.saved.as_ref().and_then(|s| s.id) != Some(id) || !doc.cans.iter().any(|c| Some(c.id) == self.cust.can) {
                self.cust.can = Some(doc.formula_can.id);
            }
            self.cust.doc = Some(doc);
            self.cust.saved = Some(saved);
        }
        cx.notify();
    }

    /// Save one preference.
    pub fn set_pref(&mut self, key: &str, value: &str) {
        if let Some(u) = &self.user {
            let r = u.set_setting(key, value);
            self.report(r);
        }
    }

    pub fn flash(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        let msg = msg.into();
        self.notice = Some(msg.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
            this.update(cx, |this, cx| {
                if this.notice.as_deref() == Some(msg.as_str()) {
                    this.notice = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

pub fn pick_default_can(cans: &[CanSize], configured: Option<i64>, formula_can: i64) -> Option<i64> {
    configured
        .filter(|c| cans.iter().any(|x| x.id == *c))
        .or_else(|| cans.iter().find(|c| c.units == "FluidOunces" && (c.amount / c.amount_uom as f64 - 128.0).abs() < 0.01).map(|c| c.id))
        .or(Some(formula_can))
}

// =========================================================================================
// Rendering
// =========================================================================================

impl Render for OpenFormula {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content: AnyElement = match (&self.db_error, self.page) {
            (_, Page::Settings) => self.render_settings(cx).into_any_element(),
            (Some(err), Page::Colors | Page::Home) => div()
                .size_full()
                .flex()
                .flex_col()
                .child(empty_state("Formula library not found", err.clone()))
                .child(
                    div().flex().justify_center().pb_8().child(
                        button("goto-settings", Some(icons::GEAR), "Open Settings → Import", Btn::Primary)
                            .on_click(cx.listener(|this, _: &ClickEvent, w, cx| {
                                this.settings.section = Section::Import;
                                this.go(Page::Settings, w, cx);
                            })),
                    ),
                )
                .into_any_element(),
            (_, Page::Home) => self.render_home(cx).into_any_element(),
            (_, Page::Colors) => self.render_colors(window, cx).into_any_element(),
            (_, Page::Customers) => self.render_customers(cx).into_any_element(),
        };
        if let Some(f) = self.want_focus.take() {
            window.focus(&f, cx);
        }
        if self.pending_submit && self.modal.is_some() {
            self.pending_submit = false;
            self.submit_modal(window, cx);
        }
        let modal = self.modal.is_some().then(|| self.render_modal(window, cx));

        div()
            .size_full()
            .relative()
            .flex()
            .bg(theme::bg())
            .text_color(theme::text())
            .text_sm()
            .track_focus(&self.focus)
            .key_context("OpenFormula")
            .on_action(cx.listener(|this, _: &crate::MoveUp, _, cx| this.move_selection(-1, cx)))
            .on_action(cx.listener(|this, _: &crate::MoveDown, _, cx| this.move_selection(1, cx)))
            .on_action(cx.listener(|this, _: &crate::GoHome, w, cx| this.go(Page::Home, w, cx)))
            .on_action(cx.listener(|this, _: &crate::GoColors, w, cx| this.go(Page::Colors, w, cx)))
            .on_action(cx.listener(|this, _: &crate::GoCustomers, w, cx| this.go(Page::Customers, w, cx)))
            .on_action(cx.listener(|this, _: &crate::GoSettings, w, cx| this.go(Page::Settings, w, cx)))
            .on_action(cx.listener(|this, _: &crate::CloseDialog, w, cx| this.close_modal(w, cx)))
            .on_action(cx.listener(|_, _: &gpui_ce_elements::editable_text::actions::Tab, w, cx| w.focus_next(cx)))
            .child(self.render_rail(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(div().flex_1().min_h_0().flex().flex_col().child(content))
                    .children(self.notice.clone().map(|n| {
                        div()
                            .flex_none()
                            .px_4()
                            .py_2()
                            .bg(theme::raised())
                            .border_t_1()
                            .border_color(theme::border())
                            .text_color(theme::ok())
                            .child(n)
                    }))
                    .children(self.error.clone().map(|e| {
                        div()
                            .id("error")
                            .flex_none()
                            .px_4()
                            .py_2()
                            .bg(theme::raised())
                            .border_t_1()
                            .border_color(theme::border())
                            .text_color(theme::danger())
                            .cursor_pointer()
                            .child(format!("{e}   (click to dismiss)"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.error = None;
                                cx.notify();
                            }))
                    })),
            )
            .children(modal)
    }
}

impl OpenFormula {
    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |id: &'static str, icon: &'static [u8], label: &'static str, page: Page, cx: &mut Context<Self>| {
            let active = self.page == page;
            div()
                .id(id)
                .w(px(76.))
                .py_3()
                .flex()
                .flex_col()
                .items_center()
                .gap_1()
                .cursor_pointer()
                .border_l_2()
                .border_color(if active { theme::accent() } else { theme::clear() })
                .when(active, |d| d.bg(theme::panel()))
                .hover(|s| s.bg(theme::raised()))
                .child(svg().data(icon).size(px(22.)).text_color(if active { theme::accent() } else { theme::dim() }))
                .child(div().text_xs().text_color(if active { theme::text() } else { theme::dim() }).child(label))
                .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.go(page, w, cx)))
        };
        div()
            .flex_none()
            .w(px(78.))
            .h_full()
            .flex()
            .flex_col()
            .bg(theme::rail())
            .border_r_1()
            .border_color(theme::border())
            .child(div().py_4().flex().justify_center().child(svg().data(icons::LOGO).size(px(30.)).text_color(theme::accent())))
            .child(item("nav-home", icons::HOME, "Home", Page::Home, cx))
            .child(item("nav-colors", icons::SEARCH, "Colors", Page::Colors, cx))
            .child(item("nav-customers", icons::USERS, "Customers", Page::Customers, cx))
            .child(div().flex_1())
            .child(item("nav-settings", icons::GEAR, "Settings", Page::Settings, cx))
    }

    // --- home ----------------------------------------------------------------------------

    fn render_home(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tile = |id: &'static str, icon: &'static [u8], title: &'static str, sub: String, cx: &mut Context<Self>| {
            div()
                .id(id)
                .flex_1()
                .h(px(160.))
                .p_5()
                .flex()
                .flex_col()
                .justify_between()
                .rounded_xl()
                .bg(theme::panel())
                .border_1()
                .border_color(theme::border())
                .cursor_pointer()
                .hover(|s| s.border_color(theme::accent()).bg(theme::raised()))
                .child(svg().data(icon).size(px(34.)).text_color(theme::accent()))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xl().font_weight(FontWeight::SEMIBOLD).child(title))
                        .child(div().text_color(theme::dim()).child(sub)),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| match id {
                    "tile-mine" => {
                        this.colors.kind = "custom".into();
                        this.colors.source = None;
                        this.run_color_search(cx);
                        this.go(Page::Colors, w, cx);
                    }
                    "tile-customers" => this.go(Page::Customers, w, cx),
                    _ => {
                        this.colors.kind.clear();
                        this.colors.source = None;
                        this.go(Page::Colors, w, cx);
                    }
                }))
        };

        let total_formulas: i64 = self.stats.iter().map(|s| s.1).sum();
        let total_colors: i64 = self.stats.iter().map(|s| s.2).sum();

        type Stat = (Source, i64, i64);
        let mut by_kind: Vec<(&str, Vec<&Stat>)> = Vec::new();
        for (k, _) in KINDS.iter().skip(2) {
            by_kind.push((k, self.stats.iter().filter(|s| s.0.kind == *k).collect()));
        }

        div()
            .id("home")
            .size_full()
            .overflow_y_scroll()
            .p_8()
            .flex()
            .flex_col()
            .gap_6()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(svg().data(icons::LOGO).size(px(40.)).text_color(theme::accent()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_2xl().font_weight(FontWeight::BOLD).child("OpenFormula"))
                            .child(div().text_color(theme::dim()).child("Paint tint formula lookup")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_4()
                    .child(tile(
                        "tile-colors",
                        icons::PALETTE,
                        "Color Search",
                        format!("{} colors · {} formulas", group(total_colors), group(total_formulas)),
                        cx,
                    ))
                    .child(tile("tile-mine", icons::STAR, "My Colors", format!("{} custom color{}", self.custom_count, if self.custom_count == 1 { "" } else { "s" }), cx))
                    .child(tile("tile-customers", icons::USERS, "Customer Files", format!("{} customer{}", self.customer_count, if self.customer_count == 1 { "" } else { "s" }), cx)),
            )
            .child(section_title("Formula libraries"))
            .children(by_kind.into_iter().filter(|(_, v)| !v.is_empty()).map(|(kind, rows)| {
                div()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::panel())
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .flex()
                            .items_center()
                            .gap_2()
                            .border_b_1()
                            .border_color(theme::border())
                            .child(div().size(px(8.)).rounded_full().bg(theme::kind_color(kind)))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(kind_label(kind))),
                    )
                    .children(rows.into_iter().map(|(s, f, c)| {
                        let hidden = self.prefs.hidden.contains(&s.key());
                        div()
                            .px_4()
                            .py_1p5()
                            .flex()
                            .gap_4()
                            .when(hidden, |d| d.text_color(theme::muted()))
                            .child(div().flex_1().min_w_0().truncate().child(if hidden { format!("{} (hidden)", s.name) } else { s.name.clone() }))
                            .child(
                                div().w(px(200.)).text_color(theme::muted()).truncate().child(
                                    [s.external_key.clone(), s.version.clone().map(|v| format!("rev {v}"))]
                                        .into_iter()
                                        .flatten()
                                        .collect::<Vec<_>>()
                                        .join(" · "),
                                ),
                            )
                            .child(div().w(px(110.)).text_color(theme::dim()).child(format!("{} colors", group(*c))))
                            .child(div().w(px(120.)).text_color(theme::dim()).child(format!("{} formulas", group(*f))))
                    }))
            }))
    }

    // --- formula pane (shared by Colors and Customers) -----------------------------------------

    pub fn render_doc(
        &self,
        doc: &FormulaDoc,
        pane: crate::editor::DocPane,
        actions: AnyElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        use crate::editor::DocPane;
        let can_id = match pane {
            DocPane::Colors => self.colors.can,
            DocPane::Customers => self.cust.can,
        };
        let can = doc.can(can_id).clone();
        let rows = doc.rows(&can);

        let systems = match (&self.colors.shown, pane) {
            (Some(Shown::Library(v)), DocPane::Colors) if v.systems.len() > 1 => Some(labeled(
                "Colorant system",
                div().flex().flex_wrap().gap_1p5().children(v.systems.iter().map(|s| {
                    let id = s.id;
                    chip(SharedString::from(format!("sys-{id}")), s.name.clone(), s.id == v.system.id, None).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.colors.system = Some(id);
                            this.load_formula(cx);
                        },
                    ))
                })),
            )),
            _ => None,
        };
        let system_line = systems.is_none().then(|| doc.system_name.clone()).filter(|s| !s.is_empty());
        let cans = labeled(
            "Can size",
            div().flex().flex_wrap().gap_1p5().children(doc.cans.iter().map(|c| {
                let id = c.id;
                chip(SharedString::from(format!("can-{id}")), c.name.clone(), c.id == can.id, None).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        match pane {
                            DocPane::Colors => this.colors.can = Some(id),
                            DocPane::Customers => this.cust.can = Some(id),
                        }
                        cx.notify();
                    },
                ))
            })),
        );
        let base_line = doc.base_line();
        let title = if doc.color_number.is_empty() && doc.color_name.is_empty() { "Custom formula".to_string() } else { doc.color_number.clone() };

        div()
            .id("formula")
            .size_full()
            .overflow_y_scroll()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .gap_4()
                    .items_center()
                    .child(swatch_box(doc.rgb, 72.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(div().text_2xl().font_weight(FontWeight::BOLD).child(title))
                            .child(div().text_lg().child(doc.color_name.clone()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_xs()
                                    .text_color(theme::muted())
                                    .child(div().size(px(6.)).rounded_full().bg(theme::kind_color(&doc.origin_kind)))
                                    .child(doc.origin.clone()),
                            ),
                    ),
            )
            .child(div().flex().flex_wrap().gap_2().child(actions))
            .child(
                card()
                    .children((!doc.product_name.is_empty()).then(|| {
                        labeled("Product", div().font_weight(FontWeight::SEMIBOLD).child(doc.product_name.clone()))
                    }))
                    .children(doc.series.clone().map(|s| labeled("Series / finish", div().child(s))))
                    .children((!base_line.is_empty()).then(|| {
                        labeled("Base", div().text_color(theme::accent()).font_weight(FontWeight::SEMIBOLD).child(base_line))
                    }))
                    .children(system_line.map(|s| labeled("Colorant system", div().child(s))))
                    .children(systems)
                    .child(cans),
            )
            .child(formula_table(&rows, &doc.increment_label, doc.increments, &can, &doc.formula_can, self.prefs.fractions))
            .children((doc.job_info.is_some() || doc.job_location.is_some()).then(|| {
                card()
                    .children(doc.job_info.clone().map(|j| labeled("Job", div().child(j))))
                    .children(doc.job_location.clone().map(|j| labeled("Location", div().child(j))))
            }))
            .children((!doc.comments.is_empty()).then(|| {
                card()
                    .child(div().text_xs().text_color(theme::muted()).child("COMMENTS"))
                    .children(doc.comments.iter().map(|c| div().child(c.clone())))
            }))
            .child(div().text_xs().text_color(theme::muted()).child(doc.footer.clone()))
    }
}

impl Focusable for OpenFormula {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_follow_the_libraries() {
        let source = |id, kind: &str, name: &str| Source { id, kind: kind.into(), name: name.into(), external_key: None, version: None };
        let kinds = |sources: &[Source], hidden: &[String]| search_chips(sources, hidden).into_iter().map(|c| c.0).collect::<Vec<_>>();
        assert_eq!(kinds(&[], &[]), ["", "custom"]);
        let all = [source(1, "ppg-efb", "PPG"), source(2, "xrite-fm-colorpro", "RONA"), source(3, "xrite-fm-colorpro", "SICO")];
        // ColorDesigner was never imported, so it has no chip.
        assert_eq!(kinds(&all, &[]), ["", "custom", "ppg-efb", "xrite-fm-colorpro"]);
        // One library left to search keeps the chip; hiding the last one takes it away.
        assert_eq!(kinds(&all, &[all[1].key()]), ["", "custom", "ppg-efb", "xrite-fm-colorpro"]);
        assert_eq!(kinds(&all, &[all[1].key(), all[2].key()]), ["", "custom", "ppg-efb"]);
    }
}
