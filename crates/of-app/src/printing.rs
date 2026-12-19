//! Print preview: lays the shown formula out as an `of_core::print::Ticket`, previews it as
//! text, and prints by writing a printable HTML page and handing it to the system (the
//! browser's print dialog reaches every installed printer on Linux and Windows).

use std::path::PathBuf;

use gpui::{div, prelude::*, px, ClickEvent, ClipboardItem, Context, SharedString, Window};
use of_core::model::{CanSize, FormulaDoc};
use of_core::print::{ticket, Line, Paper, PrintOptions};

use crate::app::OpenFormula;
use crate::editor::{DocPane, Modal};
use crate::widgets::*;
use crate::{icons, theme};

pub struct PrintPreview {
    pub doc: FormulaDoc,
    pub can: CanSize,
    pub customer: Option<String>,
    pub paper: Paper,
    pub show_swatch: bool,
    pub saved_to: Option<PathBuf>,
}

impl PrintPreview {
    fn options(&self, app: &OpenFormula) -> PrintOptions {
        PrintOptions {
            header: app.prefs.print_header.clone(),
            paper: self.paper,
            length_mm: app.prefs.length(self.paper),
            show_swatch: self.show_swatch,
            fractions: app.prefs.fractions,
            date: app.user.as_ref().and_then(|u| u.now_local()),
            customer: self.customer.clone(),
        }
    }
}

fn slug(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() { "formula".into() } else { s.chars().take(60).collect() }
}

impl OpenFormula {
    pub fn open_print(&mut self, pane: DocPane, cx: &mut Context<Self>) {
        let (doc, can, customer) = match pane {
            DocPane::Colors => match &self.colors.doc {
                Some(d) => (d.clone(), d.can(self.colors.can).clone(), None),
                None => return,
            },
            DocPane::Customers => match &self.cust.doc {
                Some(d) => (d.clone(), d.can(self.cust.can).clone(), self.cust.saved.as_ref().and_then(|s| s.customer_name.clone())),
                None => return,
            },
        };
        self.modal = Some(Modal::Print(Box::new(PrintPreview {
            doc,
            can,
            customer,
            paper: self.prefs.paper,
            show_swatch: self.prefs.show_swatch,
            saved_to: None,
        })));
        cx.notify();
    }

    fn print_dir(&self) -> PathBuf {
        self.user
            .as_ref()
            .and_then(|u| u.path().parent().map(|p| p.join("prints")))
            .unwrap_or_else(|| std::env::temp_dir().join("openformula-prints"))
    }

    fn print_now(&mut self, cx: &mut Context<Self>) {
        let Some(Modal::Print(p)) = &self.modal else { return };
        let t = ticket(&p.doc, &p.can, &p.options(self));
        let title = format!("{} {}", p.doc.color_number, p.doc.color_name).trim().to_string();
        let html = t.to_html(&title);
        let dir = self.print_dir();
        let path = dir.join(format!("{}.html", slug(&title)));
        let r = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, html)).map_err(anyhow::Error::from);
        if self.report(r).is_some() {
            cx.open_with_system(&path);
            if let Some(Modal::Print(p)) = &mut self.modal {
                p.saved_to = Some(path);
            }
        }
        cx.notify();
    }

    pub fn render_print(&self, p: &PrintPreview, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = ticket(&p.doc, &p.can, &p.options(self));
        let paper = div().flex().items_center().gap_1p5().child(div().text_xs().text_color(theme::muted()).mr_1().child("Paper")).children(
            Paper::ALL.into_iter().map(|paper| {
                chip(SharedString::from(format!("paper-{}", paper.key())), paper.label().into(), p.paper == paper, None).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(Modal::Print(p)) = &mut this.modal {
                            p.paper = paper;
                            p.saved_to = None;
                        }
                        this.choose_paper(paper, cx);
                    }),
                )
            }),
        );
        let width = match p.paper {
            Paper::Receipt58 => 230.,
            Paper::Receipt80 => 310.,
            Paper::Sheet => 500.,
        };
        // The chosen length at the preview's scale; a longer ticket makes the paper longer.
        let length = t.length_mm.map(|mm| mm as f32 * width / p.paper.width_mm() as f32);
        let ink = gpui::rgb(0x111111);
        let grey = gpui::rgb(0x555555);
        let rule = || div().my_1().h(px(1.)).bg(gpui::rgb(0x888888));
        let preview = div().flex().justify_center().p_4().rounded_lg().bg(theme::bg()).child(
            div()
                .w(px(width))
                .when_some(length, |d, mm| d.min_h(px(mm)))
                .px_4()
                .py_3()
                .bg(gpui::rgb(0xF4F1EA))
                .text_color(ink)
                .rounded_sm()
                .text_xs()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(t.lines.iter().map(|l| match l {
                    Line::Header(s) => div().flex().justify_center().font_weight(gpui::FontWeight::SEMIBOLD).child(s.clone()),
                    Line::Title(s) => div().py_1().text_base().font_weight(gpui::FontWeight::BOLD).child(s.clone()),
                    Line::Text(s) => div().child(s.clone()),
                    Line::Small(s) => div().text_color(grey).child(s.clone()),
                    Line::Field(k, v) => div().flex().child(div().w(px(64.)).flex_none().text_color(grey).child(k.clone())).child(div().flex_1().min_w_0().child(v.clone())),
                    Line::Rule => rule(),
                    Line::TableHead(oz, parts) => div()
                        .flex()
                        .text_color(grey)
                        .child(div().flex_1().child("COLORANT"))
                        .child(div().w(px(40.)).flex().justify_end().child(oz.clone()))
                        .child(div().w(px(80.)).flex().justify_end().child(parts.clone())),
                    Line::Colorant(c, oz, parts) => div()
                        .flex()
                        .text_sm()
                        .font_weight(gpui::FontWeight::BOLD)
                        .child(div().flex_1().min_w_0().child(c.clone()))
                        .child(div().w(px(40.)).flex().justify_end().child(oz.clone()))
                        .child(div().w(px(80.)).flex().justify_end().child(parts.clone())),
                    Line::Swatch(rgb) => div().my_1().h(px(28.)).rounded_sm().bg(theme::swatch(*rgb)).border_1().border_color(gpui::rgb(0x999999)),
                })),
        );
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(paper)
            .child(
                toggle("print-swatch", p.show_swatch, "Print color swatch", None).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    if let Some(Modal::Print(p)) = &mut this.modal {
                        p.show_swatch = !p.show_swatch;
                        this.prefs.show_swatch = p.show_swatch;
                    }
                    let v = if this.prefs.show_swatch { "1" } else { "0" };
                    this.set_pref("print.swatch", v);
                    cx.notify();
                })),
            )
            .child(preview)
            .children(p.saved_to.as_ref().map(|path| {
                div().text_xs().text_color(theme::muted()).child(format!("Opened {} — use the print dialog to pick a printer.", path.display()))
            }))
            .when(self.prefs.print_header.trim().is_empty(), |d| {
                d.child(div().text_xs().text_color(theme::muted()).child("Tip: set your store name for the ticket header in Settings → Printing."))
            });
        let footer = div()
            .flex_1()
            .flex()
            .gap_2()
            .child(
                button("print-copy", None, "Copy text", Btn::Secondary).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(Modal::Print(p)) = &this.modal {
                        let text = ticket(&p.doc, &p.can, &p.options(this)).to_text();
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        this.flash("Formula copied to the clipboard", cx);
                    }
                })),
            )
            .child(div().flex_1())
            .child(button("print-close", None, "Close", Btn::Secondary).on_click(cx.listener(|this, _: &ClickEvent, w, cx| this.close_modal(w, cx))))
            .child(
                button("print-go", Some(icons::PRINTER), "Print…", Btn::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.print_now(cx))),
            );
        modal_frame("Print formula", 620., body, footer)
    }
}
