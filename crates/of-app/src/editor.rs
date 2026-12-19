//! Dialogs: the formula editor (save/edit formulas in My Colors or a customer file), the
//! customer form, the customer picker, confirmations and print preview.

use anyhow::{bail, Result};
use gpui::{div, prelude::*, px, AnyElement, ClickEvent, Context, Entity, Focusable, FontWeight, SharedString, Subscription, Window};
use gpui_ce_elements::editable_text::{EditableTextState, TextChanged};
use of_core::db::{standard_cans, Db};
use of_core::model::*;
use of_core::units::{fmt_num, frac_str, parse_amount};

use crate::app::{input_text, new_input, set_input, OpenFormula, Page, Shown};
use crate::printing::PrintPreview;
use crate::widgets::*;
use crate::{icons, theme};

/// Which page's formula pane an action refers to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DocPane {
    Colors,
    Customers,
}

/// Where a formula is saved.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Dest {
    MyColors,
    Customer(i64),
}

#[derive(Clone, Copy)]
pub enum Confirm {
    DeleteFormula(i64),
    DeleteCustomer(i64),
    /// A formula library, by `sources.id`.
    RemoveLibrary(i64),
}

pub enum Modal {
    Editor(Box<FormulaEditor>),
    CustomerForm(Box<CustomerForm>),
    PickCustomer(Box<PickCustomer>),
    Confirm(Confirm),
    Print(Box<PrintPreview>),
    /// The check at startup found a newer release (Windows only).
    #[cfg(windows)]
    UpdateNotice { version: String },
    /// The update is downloading; the app closes when it is done.
    #[cfg(windows)]
    Updating { version: String },
}

// =========================================================================================
// Formula editor
// =========================================================================================

pub struct EditRow {
    pub code: String,
    pub rgb: Option<u32>,
    pub oz: Entity<EditableTextState>,
    pub parts: Entity<EditableTextState>,
}

/// A library colorant system a formula can be written in.
#[derive(Clone)]
pub struct SystemChoice {
    pub source_key: String,
    pub source_id: i64,
    pub label: String,
    pub system: ColorantSystem,
}

pub struct FormulaEditor {
    pub dest: Dest,
    pub customer_name: Option<String>,
    /// The saved formula being edited (None = new).
    pub id: Option<i64>,
    pub custom_color_id: Option<i64>,
    pub created_at: Option<String>,
    pub number: Entity<EditableTextState>,
    pub name: Entity<EditableTextState>,
    pub swatch: Entity<EditableTextState>,
    pub product: Entity<EditableTextState>,
    pub series: Entity<EditableTextState>,
    pub base_name: Entity<EditableTextState>,
    pub base_code: Entity<EditableTextState>,
    pub job_info: Entity<EditableTextState>,
    pub job_location: Entity<EditableTextState>,
    pub comments: Entity<EditableTextState>,
    pub new_code: Entity<EditableTextState>,
    pub source_key: Option<String>,
    pub system_name: String,
    pub increments: i64,
    pub increment_label: String,
    pub rounding: Option<f64>,
    pub palette: Vec<(String, Option<u32>)>,
    pub choices: Vec<SystemChoice>,
    pub choosing_system: bool,
    pub cans: Vec<CanSize>,
    pub can: usize,
    pub rows: Vec<EditRow>,
    pub error: Option<String>,
    /// Started from scratch rather than from a shown formula.
    pub blank: bool,
    pub _subs: Vec<Subscription>,
}

fn parse_hex(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches('#');
    (s.len() == 6).then(|| u32::from_str_radix(s, 16).ok()).flatten()
}

fn opt(s: String) -> Option<String> {
    (!s.trim().is_empty()).then_some(s)
}

impl FormulaEditor {
    fn empty(dest: Dest, lib: Option<&Db>, cx: &mut Context<OpenFormula>) -> Self {
        let swatch = new_input(cx);
        let subs = vec![cx.subscribe(&swatch, |_, _, _: &TextChanged, cx| cx.notify())];
        let mut choices = Vec::new();
        if let Some(db) = lib {
            for s in db.sources().unwrap_or_default() {
                for sys in db.colorant_systems(s.id).unwrap_or_default() {
                    let label = if sys.name.eq_ignore_ascii_case(&s.name) { s.name.clone() } else { format!("{} · {}", s.name, sys.name) };
                    choices.push(SystemChoice { source_key: s.key(), source_id: s.id, label, system: sys });
                }
            }
        }
        Self {
            dest,
            customer_name: None,
            id: None,
            custom_color_id: None,
            created_at: None,
            number: new_input(cx),
            name: new_input(cx),
            swatch,
            product: new_input(cx),
            series: new_input(cx),
            base_name: new_input(cx),
            base_code: new_input(cx),
            job_info: new_input(cx),
            job_location: new_input(cx),
            comments: new_input(cx),
            new_code: new_input(cx),
            source_key: None,
            system_name: String::new(),
            increments: 48,
            increment_label: "Y".into(),
            rounding: None,
            palette: Vec::new(),
            choices,
            choosing_system: false,
            cans: standard_cans(),
            can: 2,
            rows: Vec::new(),
            error: None,
            blank: false,
            _subs: subs,
        }
    }

    /// A blank formula in the default library's first colorant system.
    pub fn blank(dest: Dest, lib: Option<&Db>, cx: &mut Context<OpenFormula>) -> Self {
        let mut e = Self::empty(dest, lib, cx);
        e.blank = true;
        let first = lib
            .and_then(|db| db.default_source().ok().flatten())
            .and_then(|s| e.choices.iter().find(|c| c.source_id == s.id).cloned())
            .or_else(|| e.choices.first().cloned());
        if let Some(c) = first {
            e.set_system(&c, lib);
        }
        e
    }

    /// Prefilled from a formula as currently displayed (amounts for `can`).
    pub fn from_doc(doc: &FormulaDoc, can: &CanSize, dest: Dest, lib: Option<&Db>, fractions: bool, cx: &mut Context<OpenFormula>) -> Self {
        let mut e = Self::empty(dest, lib, cx);
        set_input(&e.number, &doc.color_number, cx);
        set_input(&e.name, &doc.color_name, cx);
        if let Some(rgb) = doc.rgb {
            set_input(&e.swatch, &format!("#{rgb:06X}"), cx);
        }
        set_input(&e.product, &doc.product_name, cx);
        set_input(&e.series, doc.series.as_deref().unwrap_or(""), cx);
        set_input(&e.base_name, doc.base_name.as_deref().unwrap_or(""), cx);
        set_input(&e.base_code, doc.base_code.as_deref().unwrap_or(""), cx);
        set_input(&e.job_info, doc.job_info.as_deref().unwrap_or(""), cx);
        set_input(&e.job_location, doc.job_location.as_deref().unwrap_or(""), cx);
        set_input(&e.comments, &doc.comments.join("\n"), cx);
        e.source_key = doc.source_key.clone();
        e.system_name = doc.system_name.clone();
        e.increments = doc.increments;
        e.increment_label = doc.increment_label.clone();
        e.rounding = doc.rounding;
        if let Some(c) = e
            .choices
            .iter()
            .find(|c| Some(&c.source_key) == doc.source_key.as_ref() && c.system.name.eq_ignore_ascii_case(&doc.system_name))
        {
            e.palette = lib.and_then(|db| db.colorants(c.source_id, c.system.id).ok()).unwrap_or_default();
        }
        if can.amount > 0.0 {
            e.cans = doc.cans.iter().filter(|c| c.amount > 0.0).cloned().collect();
            e.can = e.cans.iter().position(|c| c.id == can.id && c.name == can.name).unwrap_or(0);
        } else {
            e.cans = vec![can.clone()];
            e.can = 0;
        }
        for (code, rgb, d) in doc.rows(can) {
            let parts = if fractions { frac_str(d.parts) } else { fmt_num(d.parts) };
            e.push_row(code, rgb, &d.whole.to_string(), &parts, cx);
        }
        e
    }

    fn push_row(&mut self, code: String, rgb: Option<u32>, oz: &str, parts: &str, cx: &mut Context<OpenFormula>) {
        let (o, p) = (new_input(cx), new_input(cx));
        set_input(&o, oz, cx);
        set_input(&p, parts, cx);
        self.rows.push(EditRow { code, rgb, oz: o, parts: p });
    }

    fn set_system(&mut self, c: &SystemChoice, lib: Option<&Db>) {
        self.source_key = Some(c.source_key.clone());
        self.system_name = c.system.name.clone();
        self.increments = c.system.increments;
        self.increment_label = c.system.increment_label.clone();
        self.rounding = c.system.rounding_factor;
        self.palette = lib.and_then(|db| db.colorants(c.source_id, c.system.id).ok()).unwrap_or_default();
        let cans = lib.and_then(|db| db.library_cans(c.source_id).ok()).filter(|v| !v.is_empty()).unwrap_or_else(standard_cans);
        let current = self.cans.get(self.can).map(|c| c.ml()).unwrap_or(0.0);
        self.can = cans
            .iter()
            .position(|x| (x.ml() - current).abs() < 1.0)
            .or_else(|| cans.iter().position(|x| x.units == "FluidOunces" && (x.amount / x.amount_uom as f64 - 128.0).abs() < 0.01))
            .unwrap_or(0);
        self.cans = cans;
        // Refresh swatches of existing rows from the new palette.
        for r in &mut self.rows {
            if let Some((_, rgb)) = self.palette.iter().find(|(c, _)| c.eq_ignore_ascii_case(&r.code)) {
                r.rgb = *rgb;
            }
        }
    }

    /// Build the record to save; validates amounts.
    fn to_saved(&self, cx: &gpui::App) -> Result<SavedFormula> {
        let inc = self.increments.max(1);
        let mut components = Vec::new();
        for r in &self.rows {
            let oz_text = input_text(&r.oz, cx);
            let parts_text = input_text(&r.parts, cx);
            let Some(oz) = parse_amount(&oz_text) else { bail!("{}: “{oz_text}” is not a number of ounces", r.code) };
            let Some(parts) = parse_amount(&parts_text) else {
                bail!("{}: “{parts_text}” is not an amount (e.g. 12, 12½, 12 1/2, 12.5)", r.code)
            };
            let shots = oz * inc as f64 + parts;
            if shots > 0.0 {
                components.push(Component { code: r.code.clone(), rgb: r.rgb, units: "FluidOunces".into(), amount_uom: inc, amount: shots });
            }
        }
        let swatch_text = input_text(&self.swatch, cx);
        let rgb = parse_hex(&swatch_text);
        if !swatch_text.is_empty() && rgb.is_none() {
            bail!("Swatch must be a hex colour like #A1B2C3");
        }
        let number = input_text(&self.number, cx);
        let name = input_text(&self.name, cx);
        if number.is_empty() && name.is_empty() {
            bail!("Give the color a number or a name");
        }
        let can = self.cans.get(self.can).cloned().filter(|c| c.amount > 0.0);
        Ok(SavedFormula {
            id: self.id,
            customer_id: match self.dest {
                Dest::Customer(c) => Some(c),
                Dest::MyColors => None,
            },
            customer_name: None,
            custom_color_id: self.custom_color_id,
            code: opt(number),
            name: opt(name),
            rgb,
            source_key: self.source_key.clone(),
            product_name: opt(input_text(&self.product, cx)),
            product_series: opt(input_text(&self.series, cx)),
            base_name: opt(input_text(&self.base_name, cx)),
            base_code: opt(input_text(&self.base_code, cx)),
            system_name: opt(self.system_name.clone()),
            increments: inc,
            increment_label: self.increment_label.clone(),
            rounding: self.rounding,
            can,
            components,
            comments: opt(self.comments.read(cx).as_str().trim().to_string()),
            job_info: opt(input_text(&self.job_info, cx)),
            job_location: opt(input_text(&self.job_location, cx)),
            created_at: self.created_at.clone(),
            modified_at: None,
        })
    }
}

// =========================================================================================
// Customer form / picker
// =========================================================================================

pub const CUSTOMER_FIELDS: [(&str, &str); 11] = [
    ("Name", "Full name"),
    ("Company", ""),
    ("Phone", ""),
    ("Email", ""),
    ("Address", "Street"),
    ("Address line 2", ""),
    ("City", ""),
    ("Province / state", ""),
    ("Postal code", ""),
    ("Country", ""),
    ("Comment", ""),
];

pub struct CustomerForm {
    pub id: i64,
    pub created_at: Option<String>,
    pub fields: Vec<Entity<EditableTextState>>,
    /// After creating the customer, continue saving this pane's formula to them.
    pub then: Option<DocPane>,
    pub error: Option<String>,
}

pub struct PickCustomer {
    pub query: Entity<EditableTextState>,
    pub results: Vec<CustomerRow>,
    pub pane: DocPane,
    pub _sub: Subscription,
}

// =========================================================================================
// Actions
// =========================================================================================

impl OpenFormula {
    fn pane_doc(&self, pane: DocPane) -> Option<(FormulaDoc, CanSize)> {
        let (doc, can) = match pane {
            DocPane::Colors => (self.colors.doc.as_ref()?, self.colors.can),
            DocPane::Customers => (self.cust.doc.as_ref()?, self.cust.can),
        };
        Some((doc.clone(), doc.can(can).clone()))
    }

    fn open_modal(&mut self, m: Modal, cx: &mut Context<Self>) {
        self.modal = Some(m);
        // Focus the first field of a form.
        let first = match &self.modal {
            Some(Modal::Editor(e)) => Some(if matches!(e.dest, Dest::MyColors) { e.number.clone() } else { e.name.clone() }),
            Some(Modal::CustomerForm(f)) => f.fields.first().cloned(),
            Some(Modal::PickCustomer(p)) => Some(p.query.clone()),
            _ => None,
        };
        self.want_focus = Some(match first {
            Some(f) => f.focus_handle(cx),
            None => self.focus.clone(),
        });
        cx.notify();
    }

    /// The dialog's primary action.
    pub fn submit_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.modal {
            Some(Modal::Editor(_)) => self.save_editor(window, cx),
            Some(Modal::CustomerForm(_)) => self.save_customer_form(window, cx),
            Some(Modal::Confirm(c)) => self.run_confirm(*c, window, cx),
            _ => {}
        }
    }

    pub fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(windows)]
        if matches!(self.modal, Some(Modal::Updating { .. })) {
            return;
        }
        if self.modal.take().is_some() {
            self.go(self.page, window, cx);
        }
    }

    pub fn open_editor_from_shown(&mut self, dest: Dest, cx: &mut Context<Self>) {
        self.open_editor_from_doc(DocPane::Colors, dest, cx);
    }

    /// Save the formula shown in `pane` to `dest` (as a new formula), via the editor.
    pub fn open_editor_from_doc(&mut self, pane: DocPane, dest: Dest, cx: &mut Context<Self>) {
        let Some((doc, can)) = self.pane_doc(pane) else { return };
        let mut e = FormulaEditor::from_doc(&doc, &can, dest, self.db.as_ref(), self.prefs.fractions, cx);
        if let Dest::Customer(c) = dest {
            e.customer_name = self.customer_display(c);
        }
        self.open_modal(Modal::Editor(Box::new(e)), cx);
    }

    /// Edit the saved formula shown in `pane`.
    pub fn open_editor_for_saved(&mut self, pane: DocPane, cx: &mut Context<Self>) {
        let saved = match pane {
            DocPane::Colors => match &self.colors.shown {
                Some(Shown::Saved(s)) => s.clone(),
                _ => return,
            },
            DocPane::Customers => match &self.cust.saved {
                Some(s) => s.clone(),
                None => return,
            },
        };
        let Some((doc, _)) = self.pane_doc(pane) else { return };
        let dest = saved.customer_id.map(Dest::Customer).unwrap_or(Dest::MyColors);
        // Edit the amounts as stored (the formula's own can), not a scaled view.
        let mut e = FormulaEditor::from_doc(&doc, &doc.formula_can.clone(), dest, self.db.as_ref(), self.prefs.fractions, cx);
        e.id = saved.id;
        e.custom_color_id = saved.custom_color_id;
        e.created_at = saved.created_at.clone();
        e.customer_name = saved.customer_name.clone();
        // Keep the stored system details even if the library no longer has them.
        e.system_name = saved.system_name.clone().unwrap_or_default();
        e.increments = saved.increments;
        e.increment_label = saved.increment_label.clone();
        e.rounding = saved.rounding;
        if e.palette.is_empty() {
            if let Some(c) = e.choices.iter().find(|c| Some(&c.source_key) == saved.source_key.as_ref()).cloned() {
                e.palette = self.db.as_ref().and_then(|db| db.colorants(c.source_id, c.system.id).ok()).unwrap_or_default();
            }
        }
        self.open_modal(Modal::Editor(Box::new(e)), cx);
    }

    /// A new formula from scratch; `color` adds a product formula to that custom colour.
    pub fn open_new_editor(&mut self, dest: Dest, color: Option<i64>, cx: &mut Context<Self>) {
        let mut e = FormulaEditor::blank(dest, self.db.as_ref(), cx);
        if let Dest::Customer(c) = dest {
            e.customer_name = self.customer_display(c);
        }
        if let (Some(id), Some(u)) = (color, &self.user) {
            if let Ok(c) = u.custom_color(id) {
                set_input(&e.number, &c.number, cx);
                set_input(&e.name, &c.name, cx);
                if let Some(rgb) = c.rgb {
                    set_input(&e.swatch, &format!("#{rgb:06X}"), cx);
                }
                e.custom_color_id = Some(id);
            }
        }
        self.open_modal(Modal::Editor(Box::new(e)), cx);
    }

    fn customer_display(&self, id: i64) -> Option<String> {
        let c = self.user.as_ref()?.customer(id).ok()?;
        c.name.filter(|s| !s.trim().is_empty()).or(c.company)
    }

    fn save_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::Editor(e)) = &self.modal else { return };
        let r = e.to_saved(cx).and_then(|mut f| {
            let Some(u) = self.user.as_mut() else { bail!("your data file is not open") };
            if e.dest == Dest::MyColors {
                let number = f.code.clone().unwrap_or_default();
                let name = f.name.clone().unwrap_or_default();
                let color = match e.custom_color_id {
                    Some(id) => {
                        let mut c = u.custom_color(id)?;
                        (c.number, c.name, c.rgb) = (number, name, f.rgb);
                        u.update_custom_color(&c)?;
                        id
                    }
                    None => u.ensure_custom_color(&number, &name, f.rgb)?,
                };
                f.custom_color_id = Some(color);
            }
            let id = u.save_formula(&f)?;
            Ok((id, f))
        });
        match r {
            Err(err) => {
                if let Some(Modal::Editor(e)) = &mut self.modal {
                    e.error = Some(format!("{err:#}"));
                }
                cx.notify();
            }
            Ok((id, f)) => {
                let editing = e.id.is_some();
                self.modal = None;
                self.refresh_counts();
                match f.customer_id {
                    Some(cid) => {
                        self.cust.selected = Some(cid);
                        self.cust.saved = None;
                        self.run_customer_search(cx);
                        self.select_customer(cid, cx);
                        self.select_saved_formula(id, cx);
                        if self.page == Page::Customers || editing {
                            self.go(self.page, window, cx);
                        } else {
                            let who = self.customer_display(cid).unwrap_or_else(|| "customer".into());
                            self.flash(format!("Saved to {who}'s file"), cx);
                            self.go(self.page, window, cx);
                        }
                    }
                    None => {
                        let color = f.custom_color_id.unwrap_or_default();
                        if self.page == Page::Colors && (editing || self.colors.kind == "custom") {
                            self.refresh_color_search(Some(("custom".into(), color)), Some(id), cx);
                        } else {
                            self.flash("Saved to My Colors", cx);
                        }
                        self.go(self.page, window, cx);
                    }
                }
            }
        }
    }

    // --- customers ---------------------------------------------------------------------------

    pub fn open_customer_form(&mut self, id: Option<i64>, cx: &mut Context<Self>) {
        self.open_customer_form_then(id, None, cx);
    }

    fn open_customer_form_then(&mut self, id: Option<i64>, then: Option<DocPane>, cx: &mut Context<Self>) {
        let fields: Vec<_> = CUSTOMER_FIELDS.iter().map(|_| new_input(cx)).collect();
        let mut created_at = None;
        if let (Some(id), Some(u)) = (id, &self.user) {
            if let Ok(c) = u.customer(id) {
                let vals = [
                    &c.name, &c.company, &c.phone, &c.email, &c.address1, &c.address2, &c.city, &c.state, &c.postal_code, &c.country,
                    &c.comment,
                ];
                for (f, v) in fields.iter().zip(vals) {
                    set_input(f, v.as_deref().unwrap_or(""), cx);
                }
                created_at = c.created_at;
            }
        }
        let form = CustomerForm { id: id.unwrap_or(0), created_at, fields, then, error: None };
        self.open_modal(Modal::CustomerForm(Box::new(form)), cx);
    }

    fn save_customer_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::CustomerForm(f)) = &self.modal else { return };
        let v: Vec<Option<String>> = f.fields.iter().map(|e| opt(input_text(e, cx))).collect();
        if v[0].is_none() && v[1].is_none() {
            if let Some(Modal::CustomerForm(f)) = &mut self.modal {
                f.error = Some("Enter a name or a company".into());
            }
            cx.notify();
            return;
        }
        let c = Customer {
            id: f.id,
            name: v[0].clone(),
            company: v[1].clone(),
            phone: v[2].clone(),
            email: v[3].clone(),
            address1: v[4].clone(),
            address2: v[5].clone(),
            city: v[6].clone(),
            state: v[7].clone(),
            postal_code: v[8].clone(),
            country: v[9].clone(),
            comment: v[10].clone(),
            created_at: f.created_at.clone(),
        };
        let then = f.then;
        let Some(u) = self.user.as_mut() else { return };
        let r = u.save_customer(&c);
        let Some(id) = self.report(r) else { return };
        self.modal = None;
        self.refresh_counts();
        self.cust.selected = Some(id);
        self.run_customer_search(cx);
        self.select_customer(id, cx);
        match then {
            Some(pane) => self.open_editor_from_doc(pane, Dest::Customer(id), cx),
            None => self.go(self.page, window, cx),
        }
    }

    pub fn open_customer_picker(&mut self, cx: &mut Context<Self>) {
        if self.colors.doc.is_none() {
            return;
        }
        let query = new_input(cx);
        let sub = cx.subscribe(&query, |this, _, _: &TextChanged, cx| this.refresh_picker(cx));
        let results = self.user.as_ref().and_then(|u| u.search_customers("").ok()).unwrap_or_default();
        let p = PickCustomer { query, results, pane: DocPane::Colors, _sub: sub };
        self.open_modal(Modal::PickCustomer(Box::new(p)), cx);
    }

    fn refresh_picker(&mut self, cx: &mut Context<Self>) {
        let Some(Modal::PickCustomer(p)) = &self.modal else { return };
        let q = input_text(&p.query, cx);
        let r = self.user.as_ref().map(|u| u.search_customers(&q)).transpose();
        if let Some(v) = self.report(r).flatten() {
            if let Some(Modal::PickCustomer(p)) = &mut self.modal {
                p.results = v;
            }
        }
        cx.notify();
    }

    // --- confirmations -----------------------------------------------------------------------

    pub fn confirm(&mut self, c: Confirm, cx: &mut Context<Self>) {
        self.modal = Some(Modal::Confirm(c));
        cx.notify();
    }

    fn run_confirm(&mut self, c: Confirm, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        if let Confirm::RemoveLibrary(id) = c {
            self.start_removal(id, cx);
            return self.go(self.page, window, cx);
        }
        let Some(u) = &self.user else { return };
        match c {
            Confirm::RemoveLibrary(_) => {}
            Confirm::DeleteFormula(id) => {
                let r = u.delete_formula(id);
                self.report(r);
                self.refresh_counts();
                if self.page == Page::Colors {
                    let keep = self.colors.selected.and_then(|i| self.colors.results.get(i)).map(|h| (h.source_kind.clone(), h.id));
                    self.refresh_color_search(keep, None, cx);
                } else {
                    self.cust.saved = None;
                    self.cust.doc = None;
                    self.run_customer_search(cx);
                }
                self.flash("Formula deleted", cx);
            }
            Confirm::DeleteCustomer(id) => {
                let r = u.delete_customer(id);
                self.report(r);
                self.refresh_counts();
                self.cust.selected = None;
                self.run_customer_search(cx);
                self.flash("Customer deleted", cx);
            }
        }
        self.go(self.page, window, cx);
    }

    // =====================================================================================
    // Rendering
    // =====================================================================================

    pub fn render_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let cancel = || {
            button("modal-cancel", None, "Cancel", Btn::Secondary)
        };
        match self.modal.as_ref().unwrap() {
            Modal::Editor(e) => self.render_editor(e, cx).into_any_element(),
            Modal::CustomerForm(f) => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div().flex().gap_3().children(f.fields.iter().zip(CUSTOMER_FIELDS).take(2).enumerate().map(|(i, (e, (l, p)))| {
                            field(l, format!("cf-{i}"), e, p).flex_1()
                        })),
                    )
                    .child(
                        div().flex().gap_3().children(f.fields.iter().zip(CUSTOMER_FIELDS).skip(2).take(2).enumerate().map(|(i, (e, (l, p)))| {
                            field(l, format!("cf-{}", i + 2), e, p).flex_1()
                        })),
                    )
                    .child(field(CUSTOMER_FIELDS[4].0, "cf-4", &f.fields[4], CUSTOMER_FIELDS[4].1))
                    .child(field(CUSTOMER_FIELDS[5].0, "cf-5", &f.fields[5], ""))
                    .child(
                        div().flex().gap_3().children(f.fields.iter().zip(CUSTOMER_FIELDS).skip(6).take(4).enumerate().map(|(i, (e, (l, p)))| {
                            field(l, format!("cf-{}", i + 6), e, p).flex_1()
                        })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(theme::muted()).child("Comment"))
                            .child(input_box("cf-10", &f.fields[10], "", true)),
                    );
                let footer = div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(f.error.clone().map(|e| div().text_color(theme::danger()).child(e)))
                    .child(div().flex_1())
                    .child(cancel().on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx))))
                    .child(
                        button("cf-save", None, if f.then.is_some() { "Save and continue" } else { "Save customer" }, Btn::Primary)
                            .on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.save_customer_form(w, cx))),
                    );
                modal_frame(if f.id == 0 { "New customer" } else { "Edit customer" }, 640., body, footer).into_any_element()
            }
            Modal::PickCustomer(p) => {
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(search_box("pick-query", &p.query, "Search customers…"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .rounded_lg()
                            .border_1()
                            .border_color(theme::border())
                            .children(p.results.iter().take(200).map(|c| {
                                let id = c.id;
                                div()
                                    .id(("pick", id as usize))
                                    .px_3()
                                    .py_2()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .cursor_pointer()
                                    .border_b_1()
                                    .border_color(theme::border())
                                    .hover(|s| s.bg(theme::hover()))
                                    .child(avatar(&c.name))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(div().font_weight(FontWeight::MEDIUM).child(c.name.clone()))
                                            .child(div().text_xs().text_color(theme::muted()).child(
                                                [c.company.clone(), c.phone.clone(), c.city.clone()]
                                                    .into_iter()
                                                    .flatten()
                                                    .filter(|s| !s.trim().is_empty() && *s != c.name)
                                                    .collect::<Vec<_>>()
                                                    .join(" · "),
                                            )),
                                    )
                                    .child(div().text_xs().text_color(theme::dim()).child(format!("{} formula{}", c.formula_count, if c.formula_count == 1 { "" } else { "s" })))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        let pane = match &this.modal {
                                            Some(Modal::PickCustomer(p)) => p.pane,
                                            _ => DocPane::Colors,
                                        };
                                        this.modal = None;
                                        this.open_editor_from_doc(pane, Dest::Customer(id), cx);
                                    }))
                            }))
                            .when(p.results.is_empty(), |d| d.child(div().p_4().text_color(theme::muted()).child("No customers found"))),
                    );
                let footer = div()
                    .flex_1()
                    .flex()
                    .gap_2()
                    .child(
                        button("pick-new", Some(icons::USER_PLUS), "New customer…", Btn::Secondary).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| {
                                let pane = match &this.modal {
                                    Some(Modal::PickCustomer(p)) => p.pane,
                                    _ => DocPane::Colors,
                                };
                                this.modal = None;
                                this.open_customer_form_then(None, Some(pane), cx);
                            },
                        )),
                    )
                    .child(div().flex_1())
                    .child(cancel().on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx))));
                modal_frame("Save to which customer?", 560., body, footer).into_any_element()
            }
            Modal::Confirm(c) => {
                let c = *c;
                let text = match c {
                    Confirm::DeleteFormula(_) => "Delete this saved formula? This cannot be undone.".to_string(),
                    Confirm::DeleteCustomer(id) => {
                        let n = self.cust.results.iter().find(|r| r.id == id).map(|r| r.formula_count).unwrap_or(0);
                        format!("Delete this customer and their {n} saved formula{}? This cannot be undone.", if n == 1 { "" } else { "s" })
                    }
                    Confirm::RemoveLibrary(id) => format!(
                        "Remove {} and its formulas from the formula library? Your own data and the other libraries stay. \
                         To get it back, import it again.",
                        self.library_label(id)
                    ),
                };
                let action = if matches!(c, Confirm::RemoveLibrary(_)) { "Remove" } else { "Delete" };
                let footer = div()
                    .flex_1()
                    .flex()
                    .gap_2()
                    .child(div().flex_1())
                    .child(cancel().on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx))))
                    .child(
                        button("confirm-delete", Some(icons::TRASH), action, Btn::Danger)
                            .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| this.run_confirm(c, w, cx))),
                    );
                modal_frame("Are you sure?", 440., div().child(text), footer).into_any_element()
            }
            Modal::Print(p) => self.render_print(p, window, cx).into_any_element(),
            #[cfg(windows)]
            Modal::UpdateNotice { version } => self.render_update_notice(version, cx),
            #[cfg(windows)]
            Modal::Updating { version } => self.render_updating(version),
        }
    }

    fn render_editor(&self, e: &FormulaEditor, cx: &mut Context<Self>) -> impl IntoElement {
        let swatch = parse_hex(&input_text(&e.swatch, cx));
        let can = e.cans.get(e.can);

        let color_section = div()
            .flex()
            .gap_3()
            .items_end()
            .child(field("Color number", "ed-number", &e.number, "e.g. 261-616").w(px(170.)))
            .child(field("Color name", "ed-name", &e.name, "e.g. Sunset Glow").flex_1())
            .child(field("Swatch", "ed-swatch", &e.swatch, "#RRGGBB").w(px(120.)))
            .child(swatch_box(swatch, 34.));

        let product_section = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(field("Product", "ed-product", &e.product, "e.g. SPEEDHIDE INT LATEX").flex_1())
                    .child(field("Series / finish", "ed-series", &e.series, "").w(px(220.))),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(field("Base", "ed-base", &e.base_name, "e.g. MIDTONE").flex_1())
                    .child(field("Base code", "ed-base-code", &e.base_code, "e.g. 6-4110").w(px(220.))),
            );

        let system_section = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(120.)).text_xs().text_color(theme::muted()).child("Colorant system"))
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).child(if e.system_name.is_empty() {
                        "(none)".to_string()
                    } else {
                        let lib = e.source_key.as_deref().and_then(|k| k.split_once(':')).map(|(_, n)| n).unwrap_or("");
                        if lib.is_empty() || lib.eq_ignore_ascii_case(&e.system_name) { e.system_name.clone() } else { format!("{} · {lib}", e.system_name) }
                    }))
                    .children((!e.choices.is_empty()).then(|| {
                        button("ed-change-system", None, if e.choosing_system { "Done" } else { "Change…" }, Btn::Secondary).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                if let Some(Modal::Editor(e)) = &mut this.modal {
                                    e.choosing_system = !e.choosing_system;
                                }
                                cx.notify();
                            }),
                        )
                    })),
            )
            .when(e.choosing_system, |d| {
                d.child(
                    div().flex().flex_wrap().gap_1p5().children(e.choices.iter().enumerate().map(|(i, c)| {
                        let active = Some(&c.source_key) == e.source_key.as_ref() && c.system.name == e.system_name;
                        chip(("ed-sys", i), c.label.clone(), active, None).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let lib = this.db.as_ref();
                            if let Some(Modal::Editor(e)) = &mut this.modal {
                                let c = e.choices[i].clone();
                                e.set_system(&c, lib);
                                e.choosing_system = false;
                            }
                            cx.notify();
                        }))
                    })),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().w(px(120.)).flex_none().text_xs().text_color(theme::muted()).child("Amounts are for"))
                    .child(div().flex().flex_wrap().gap_1p5().children(e.cans.iter().enumerate().map(|(i, c)| {
                        chip(("ed-can", i), c.name.clone(), i == e.can, None).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(Modal::Editor(e)) = &mut this.modal {
                                e.can = i;
                            }
                            cx.notify();
                        }))
                    }))),
            );

        let head = |s: String| div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::muted()).child(s);
        let rows = div()
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .bg(theme::raised())
                    .child(div().flex_1().child(head("COLORANT".into())))
                    .child(div().w(px(90.)).child(head("OZ".into())))
                    .child(div().w(px(130.)).child(head(format!("{} ({}THS)", e.increment_label, e.increments))))
                    .child(div().w(px(26.))),
            )
            .children(e.rows.iter().enumerate().map(|(i, r)| {
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(theme::border())
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(swatch_box(r.rgb, 20.))
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(r.code.clone())),
                    )
                    .child(input_box(format!("ed-oz-{i}"), &r.oz, "0", false).w(px(90.)))
                    .child(input_box(format!("ed-parts-{i}"), &r.parts, "0", false).w(px(130.)))
                    .child(icon_button(("ed-del", i), icons::CLOSE, theme::dim()).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(Modal::Editor(e)) = &mut this.modal {
                            if i < e.rows.len() {
                                e.rows.remove(i);
                            }
                        }
                        cx.notify();
                    })))
            }))
            .when(e.rows.is_empty(), |d| {
                d.child(div().px_3().py_3().border_t_1().border_color(theme::border()).text_color(theme::muted()).child("No colorants — add some below"))
            });

        let add_colorant = |this: &mut OpenFormula, code: String, rgb: Option<u32>, w: &mut Window, cx: &mut Context<OpenFormula>| {
            let Some(Modal::Editor(e)) = &mut this.modal else { return };
            if let Some(r) = e.rows.iter().find(|r| r.code.eq_ignore_ascii_case(&code)) {
                let f = r.parts.focus_handle(cx);
                w.focus(&f, cx);
                return;
            }
            e.push_row(code, rgb, "0", "", cx);
            let f = e.rows.last().unwrap().parts.focus_handle(cx);
            w.focus(&f, cx);
            cx.notify();
        };
        let palette = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1p5()
            .child(div().text_xs().text_color(theme::muted()).mr_1().child("Add colorant"))
            .children(e.palette.iter().enumerate().map(|(i, (code, rgb))| {
                let used = e.rows.iter().any(|r| r.code.eq_ignore_ascii_case(code));
                let (code2, rgb2) = (code.clone(), *rgb);
                div()
                    .id(("ed-pal", i))
                    .px_2()
                    .py_0p5()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .rounded_md()
                    .border_1()
                    .border_color(if used { theme::accent() } else { theme::border() })
                    .bg(theme::raised())
                    .cursor_pointer()
                    .hover(|s| s.border_color(theme::accent()))
                    .child(swatch_box(*rgb, 12.))
                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).child(code.clone()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| add_colorant(this, code2.clone(), rgb2, w, cx)))
            }))
            .child(input_box("ed-new-code", &e.new_code, "code", false).w(px(80.)))
            .child(button("ed-add-code", Some(icons::PLUS), "Add", Btn::Secondary).on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                let Some(Modal::Editor(e)) = &this.modal else { return };
                let code = input_text(&e.new_code, cx).to_uppercase();
                if code.is_empty() {
                    return;
                }
                let rgb = e.palette.iter().find(|(c, _)| c.eq_ignore_ascii_case(&code)).and_then(|p| p.1);
                let rgb = rgb.or_else(|| this.db.as_ref().and_then(|d| d.colorant_rgb(None, &code).ok().flatten()));
                set_input(&e.new_code.clone(), "", cx);
                add_colorant(this, code, rgb, w, cx);
            })));

        let job = matches!(e.dest, Dest::Customer(_)).then(|| {
            div()
                .flex()
                .gap_3()
                .child(field("Job", "ed-job", &e.job_info, "e.g. kitchen walls").flex_1())
                .child(field("Location", "ed-loc", &e.job_location, "").flex_1())
        });

        let body = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(color_section)
            .child(product_section)
            .child(card().child(system_section))
            .child(rows)
            .child(palette)
            .children(job)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(theme::muted()).child("Comments"))
                    .child(input_box("ed-comments", &e.comments, "", true)),
            )
            .child(div().text_xs().text_color(theme::muted()).child(format!(
                "Amounts: whole ounces + {}ths ({}). Fractions like 12½, 12 1/2 or 12.5 are fine.{}",
                e.increments,
                e.increment_label,
                can.map(|c| format!(" Stored for {}.", c.name)).unwrap_or_default()
            )));

        let title: SharedString = match (e.id, e.dest) {
            (Some(_), Dest::MyColors) => "Edit custom color formula".into(),
            (Some(_), Dest::Customer(_)) => format!("Edit formula · {}", e.customer_name.clone().unwrap_or_default()).into(),
            (None, Dest::MyColors) if e.blank && e.custom_color_id.is_some() => "Add product formula".into(),
            (None, Dest::MyColors) if e.blank => "New custom color".into(),
            (None, Dest::Customer(_)) if e.blank => format!("New formula · {}", e.customer_name.clone().unwrap_or_default()).into(),
            (None, Dest::MyColors) => "Save to My Colors".into(),
            (None, Dest::Customer(_)) => format!("Save to customer · {}", e.customer_name.clone().unwrap_or_default()).into(),
        };
        let footer = div()
            .flex_1()
            .flex()
            .items_center()
            .gap_2()
            .children(e.error.clone().map(|err| div().flex_1().text_color(theme::danger()).child(err)))
            .when(e.error.is_none(), |d| d.child(div().flex_1()))
            .child(button("ed-cancel", None, "Cancel", Btn::Secondary).on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx))))
            .child(
                button("ed-save", None, "Save formula", Btn::Primary).on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.save_editor(w, cx))),
            );
        modal_frame(title, 860., body, footer)
    }
}
