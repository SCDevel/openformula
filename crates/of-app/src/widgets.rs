//! Reusable UI building blocks.

use gpui::{div, prelude::*, px, svg, Entity, FontWeight, Rgba, SharedString};
use gpui_ce_elements::editable_text::{text_area, text_input, EditableTextState};
use of_core::model::CanSize;
use of_core::units::{fmt_volume, Display};

use crate::{icons, theme};

pub fn group(n: i64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn column(width: gpui::Pixels) -> gpui::Div {
    div().flex_none().w(width).h_full().flex().flex_col().border_r_1().border_color(theme::border()).bg(theme::bg())
}

pub fn column_title(title: &'static str, sub: Option<String>) -> gpui::Div {
    div()
        .flex_none()
        .px_3()
        .py_2()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .border_b_1()
        .border_color(theme::border())
        .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::dim()).child(title.to_uppercase()))
        .children(sub.map(|s| div().text_xs().text_color(theme::muted()).truncate().child(s)))
}

pub fn empty_state(title: &'static str, body: String) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_1()
        .p_6()
        .when(!title.is_empty(), |d| d.child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title)))
        .child(div().text_color(theme::muted()).child(body))
}

fn input_element(id: SharedString, state: &Entity<EditableTextState>, placeholder: &'static str, multiline: bool) -> impl IntoElement {
    let el = if multiline { text_area(id) } else { text_input(id) };
    el.state(state.downgrade())
        .placeholder(placeholder)
        .placeholder_color(theme::muted())
        .caret_color(gpui::rgb_to_hsla(theme::accent()))
        .selection_color(gpui::rgb_to_hsla(gpui::rgba((theme::ACCENT << 8) | 0x55)))
        .caret_blink_interval_500ms()
        .flex_1()
        .min_w_0()
        .when(!multiline, |e| e.min_h_auto().max_h_auto().whitespace_nowrap())
        .when(multiline, |e| e.min_h(px(64.)))
        .py_1p5()
}

pub fn search_box(id: &'static str, state: &Entity<EditableTextState>, placeholder: &'static str) -> gpui::Div {
    div()
        .flex_1()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .rounded_lg()
        .bg(theme::bg())
        .border_1()
        .border_color(theme::border())
        .child(svg().data(icons::SEARCH).size(px(16.)).text_color(theme::muted()))
        .child(input_element(id.into(), state, placeholder, false))
}

/// A boxed single-line (or multi-line) text field.
pub fn input_box(id: impl Into<SharedString>, state: &Entity<EditableTextState>, placeholder: &'static str, multiline: bool) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .px_2p5()
        .rounded_md()
        .bg(theme::bg())
        .border_1()
        .border_color(theme::border())
        .child(input_element(id.into(), state, placeholder, multiline))
}

/// A labelled text field (label above).
pub fn field(label: &'static str, id: impl Into<SharedString>, state: &Entity<EditableTextState>, placeholder: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .child(div().text_xs().text_color(theme::muted()).child(label))
        .child(input_box(id, state, placeholder, false))
}

pub fn chip(id: impl Into<gpui::ElementId>, label: String, active: bool, dot: Option<Rgba>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .px_3()
        .py_1()
        .flex()
        .items_center()
        .gap_1p5()
        .rounded_full()
        .text_xs()
        .cursor_pointer()
        .border_1()
        .when(active, |d| d.bg(theme::accent()).border_color(theme::accent()).text_color(theme::on_accent()).font_weight(FontWeight::SEMIBOLD))
        .when(!active, |d| d.bg(theme::raised()).border_color(theme::border()).text_color(theme::text()).hover(|s| s.border_color(theme::accent())))
        .children(dot.filter(|_| !active).map(|c| div().size(px(7.)).rounded_full().bg(c)))
        .child(label)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Btn {
    Primary,
    Secondary,
    Danger,
}

pub fn button(id: impl Into<gpui::ElementId>, icon: Option<&'static [u8]>, label: impl Into<SharedString>, kind: Btn) -> gpui::Stateful<gpui::Div> {
    let (bg, fg, border) = match kind {
        Btn::Primary => (theme::accent(), theme::on_accent(), theme::accent()),
        Btn::Secondary => (theme::raised(), theme::text(), theme::border()),
        Btn::Danger => (theme::raised(), theme::danger(), theme::border()),
    };
    div()
        .id(id.into())
        .flex_none()
        .px_3()
        .py_1p5()
        .flex()
        .items_center()
        .gap_1p5()
        .rounded_md()
        .bg(bg)
        .border_1()
        .border_color(border)
        .text_color(fg)
        .text_sm()
        .font_weight(if kind == Btn::Primary { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
        .cursor_pointer()
        .hover(move |s| if kind == Btn::Primary { s.bg(gpui::rgb(0xffd65c)) } else { s.border_color(theme::accent()) })
        .children(icon.map(|i| svg().data(i).size(px(15.)).text_color(fg)))
        .child(label.into())
}

/// A small square icon-only button.
pub fn icon_button(id: impl Into<gpui::ElementId>, icon: &'static [u8], color: Rgba) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex_none()
        .size(px(26.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .hover(|s| s.bg(theme::hover()))
        .child(svg().data(icon).size(px(15.)).text_color(color))
}

/// An on/off switch with a label.
pub fn toggle(id: impl Into<gpui::ElementId>, on: bool, label: impl Into<SharedString>, hint: Option<&'static str>) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex()
        .items_center()
        .gap_3()
        .py_1()
        .cursor_pointer()
        .child(
            div()
                .flex_none()
                .w(px(34.))
                .h(px(20.))
                .p(px(2.))
                .rounded_full()
                .flex()
                .when(on, |d| d.justify_end().bg(theme::accent()))
                .when(!on, |d| d.justify_start().bg(theme::border()))
                .child(div().size(px(16.)).rounded_full().bg(if on { theme::on_accent() } else { theme::dim() })),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(div().child(label.into()))
                .children(hint.map(|h| div().text_xs().text_color(theme::muted()).child(h))),
        )
}

pub fn card() -> gpui::Div {
    div().p_4().flex().flex_col().gap_3().rounded_lg().bg(theme::panel()).border_1().border_color(theme::border())
}

pub fn section_title(title: &'static str) -> impl IntoElement {
    div().text_lg().font_weight(FontWeight::SEMIBOLD).child(title)
}

pub fn labeled(label: &'static str, value: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .gap_3()
        .child(div().w(px(120.)).flex_none().text_xs().text_color(theme::muted()).pt_0p5().child(label))
        .child(div().flex_1().min_w_0().child(value))
}

pub fn swatch_box(rgb: Option<u32>, size: f32) -> impl IntoElement {
    div()
        .flex_none()
        .size(px(size))
        .rounded(px((size / 5.).min(10.)))
        .bg(theme::swatch(rgb))
        .border_1()
        .border_color(gpui::rgba(0xffffff1a))
}

pub fn avatar(name: &str) -> impl IntoElement {
    let initials: String = name.split_whitespace().filter_map(|w| w.chars().next()).take(2).flat_map(char::to_uppercase).collect();
    div()
        .flex_none()
        .size(px(32.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::raised())
        .border_1()
        .border_color(theme::border())
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::accent())
        .child(initials)
}

pub type Row3 = (String, Option<u32>, Display);

/// FormulaPro-style colorant table: colorant | oz | 48ths ("Y").
pub fn formula_table(rows: &[Row3], label: &str, increments: i64, can: &CanSize, formula_can: &CanSize, fractions: bool) -> impl IntoElement {
    let scaled = can.id != formula_can.id && formula_can.amount > 0.0;
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child(format!("Formula for {}", can.name)))
                .children((can.amount > 0.0).then(|| {
                    div().text_xs().text_color(theme::muted()).child(format!(
                        "{}{}",
                        fmt_volume(&can.units, can.amount, can.amount_uom),
                        if scaled { format!(" · scaled from {}", formula_can.name) } else { String::new() }
                    ))
                })),
        )
        .child(formula_table_plain(rows, label, increments, fractions))
}

pub fn formula_table_plain(rows: &[Row3], label: &str, increments: i64, fractions: bool) -> impl IntoElement {
    let head = |s: String| div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(theme::muted()).child(s);
    div()
        .flex()
        .flex_col()
        .rounded_lg()
        .overflow_hidden()
        .border_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .px_4()
                .py_2()
                .bg(theme::raised())
                .child(div().flex_1().child(head("COLORANT".into())))
                .child(div().w(px(90.)).flex().justify_end().child(head("OZ".into())))
                .child(div().w(px(120.)).flex().justify_end().child(head(format!("{label} ({increments}THS)")))),
        )
        .children(rows.iter().enumerate().map(|(i, (code, rgb, d))| {
            div()
                .flex()
                .items_center()
                .px_4()
                .py_2p5()
                .when(i % 2 == 1, |r| r.bg(theme::panel()))
                .border_t_1()
                .border_color(theme::border())
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(swatch_box(*rgb, 22.))
                        .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(code.clone())),
                )
                .child(
                    div()
                        .w(px(90.))
                        .flex()
                        .justify_end()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if d.whole == 0 { theme::muted() } else { theme::text() })
                        .child(d.whole.to_string()),
                )
                .child(
                    div()
                        .w(px(120.))
                        .flex()
                        .justify_end()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::accent())
                        .child(if fractions { d.parts_frac() } else { d.parts_str() }),
                )
        }))
        .when(rows.is_empty(), |d| d.child(div().px_4().py_3().text_color(theme::muted()).child("No colorants (untinted base)")))
}

/// A centred dialog frame over a dimmed backdrop.
pub fn modal_frame(title: impl Into<SharedString>, width: f32, body: impl IntoElement, footer: impl IntoElement) -> impl IntoElement {
    div()
        .id("modal-backdrop")
        .absolute()
        .inset_0()
        .occlude()
        .bg(theme::backdrop())
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .id("modal")
                .w(px(width))
                .max_h(gpui::relative(0.92))
                .flex()
                .flex_col()
                .rounded_xl()
                .bg(theme::panel())
                .border_1()
                .border_color(theme::border())
                .shadow_lg()
                .child(
                    div()
                        .flex_none()
                        .px_5()
                        .py_3()
                        .border_b_1()
                        .border_color(theme::border())
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .child(div().id("modal-body").flex_1().min_h_0().overflow_y_scroll().p_5().child(body))
                .child(
                    div()
                        .flex_none()
                        .px_5()
                        .py_3()
                        .border_t_1()
                        .border_color(theme::border())
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(footer),
                ),
        )
}
