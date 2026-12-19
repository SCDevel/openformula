//! Color Search page: colour + product search over the formula libraries and My Colors.

use gpui::{div, prelude::*, px, svg, uniform_list, AnyElement, ClickEvent, Context, FontWeight, SharedString, Window};
use of_core::model::*;

use crate::app::{search_chips, OpenFormula, Shown, RESULT_LIMIT};
use crate::editor::{Confirm, Dest, DocPane};
use crate::widgets::*;
use crate::{icons, theme};

impl OpenFormula {
    pub fn render_colors(&self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let st = &self.colors;
        let query_empty = st.query.read(cx).as_str().trim().is_empty() && st.product_query.read(cx).as_str().trim().is_empty();

        // Filter chips: source family, then brand/book within it.
        let kind_chips = search_chips(&self.sources, &self.prefs.hidden).into_iter().map(|(k, label)| {
            let active = st.kind == k;
            let k2 = k.to_string();
            let label = if k == "custom" { format!("{label} ({})", self.custom_count) } else { label.to_string() };
            chip(SharedString::from(format!("kind-{k}")), label, active, (!k.is_empty()).then(|| theme::kind_color(k)))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.colors.kind = k2.clone();
                    this.colors.source = None;
                    this.run_color_search(cx);
                }))
        });
        let brand_sources: Vec<&Source> = if st.kind.is_empty() || st.kind == "custom" {
            Vec::new()
        } else {
            self.sources.iter().filter(|s| s.kind == st.kind && !self.prefs.hidden.contains(&s.key())).collect()
        };
        let brand_chips = (brand_sources.len() > 1).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .child(chip("src-all", "All".into(), st.source.is_none(), None).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.colors.source = None;
                    this.run_color_search(cx);
                })))
                .children(brand_sources.iter().map(|s| {
                    let id = s.id;
                    chip(SharedString::from(format!("src-{id}")), s.name.clone(), st.source == Some(id), None).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.colors.source = Some(id);
                            this.run_color_search(cx);
                        },
                    ))
                }))
        });

        let header = div()
            .flex_none()
            .px_5()
            .pt_4()
            .pb_3()
            .flex()
            .flex_col()
            .gap_3()
            .border_b_1()
            .border_color(theme::border())
            .bg(theme::panel())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).flex_none().child("Color Search"))
                    .child(search_box("color-query", &st.query, "Color number or name…  e.g. 6000-11, hot ember").max_w(px(460.)))
                    .child(search_box("product-query", &st.product_query, "Product…  e.g. speedhide, pitt-tech").max_w(px(300.)))
                    .child(div().flex_1())
                    .child(
                        button("new-color", Some(icons::PLUS), "New color", Btn::Secondary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_new_editor(Dest::MyColors, None, cx))),
                    ),
            )
            .child(div().flex().flex_wrap().gap_1p5().children(kind_chips))
            .children(brand_chips);

        // Results column.
        let results = st.results.clone();
        let selected = st.selected;
        let this = cx.entity().downgrade();
        let list = uniform_list("color-results", results.len(), move |range, _w, _cx| {
            range
                .map(|ix| {
                    let h = &results[ix];
                    let this = this.clone();
                    let active = selected == Some(ix);
                    div()
                        .id(ix)
                        .h(px(52.))
                        .w_full()
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_3()
                        .cursor_pointer()
                        .border_l_2()
                        .border_color(if active { theme::accent() } else { theme::clear() })
                        .when(active, |d| d.bg(theme::selected()))
                        .when(!active, |d| d.hover(|s| s.bg(theme::hover())))
                        .child(swatch_box(h.rgb, 30.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .flex_none()
                                                .child(if h.number.is_empty() { "—".to_string() } else { h.number.clone() }),
                                        )
                                        .child(div().min_w_0().truncate().text_color(theme::text()).child(h.name.clone())),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_xs()
                                        .text_color(theme::muted())
                                        .child(div().size(px(6.)).rounded_full().bg(theme::kind_color(&h.source_kind)))
                                        .child(div().truncate().child(h.source_name.clone())),
                                ),
                        )
                        .on_click(move |_, _, cx| {
                            this.update(cx, |this, cx| this.select_color(ix, cx)).ok();
                        })
                })
                .collect()
        })
        .track_scroll(&st.scroll)
        .w_full()
        .flex_1()
        .min_h_0();

        let count_line = if query_empty && st.kind != "custom" {
            "Type a color or a product".to_string()
        } else if st.results.len() >= RESULT_LIMIT {
            format!("First {RESULT_LIMIT} · refine ({} ms)", st.elapsed_ms)
        } else {
            format!("{} color{} ({} ms)", st.results.len(), if st.results.len() == 1 { "" } else { "s" }, st.elapsed_ms)
        };

        let results_col = column(px(350.)).child(column_title("Colors", Some(count_line))).child(
            if st.results.is_empty() && st.kind == "custom" {
                empty_state("No custom colors yet", "Save a formula to My Colors, or click New color.".into()).into_any_element()
            } else if st.results.is_empty() && !query_empty {
                empty_state("No colors found", "Try part of the number, name or product.".into()).into_any_element()
            } else {
                list.into_any_element()
            },
        );

        // Products column.
        let products_col = column(px(320.)).child(column_title(
            "Products",
            st.selected.map(|_| format!("{} with a formula", st.products.len())),
        ));
        let products_col = if st.selected.is_none() {
            products_col.child(empty_state("", "Select a color".into()))
        } else {
            products_col.child(
                div().id("products").flex_1().min_h_0().overflow_y_scroll().children(st.products.iter().enumerate().map(|(ix, p)| {
                    let active = st.product == Some(ix);
                    let base = match (&p.base_name, p.base_code.as_str()) {
                        (Some(n), c) if !c.is_empty() && n != c => format!("Base: {n}  {c}"),
                        (Some(n), _) => format!("Base: {n}"),
                        (None, c) if !c.is_empty() => format!("Base: {c}"),
                        _ => String::new(),
                    };
                    div()
                        .id(("product", ix))
                        .px_3()
                        .py_2()
                        .flex()
                        .items_center()
                        .gap_2()
                        .cursor_pointer()
                        .border_l_2()
                        .border_color(if active { theme::accent() } else { theme::clear() })
                        .when(active, |d| d.bg(theme::selected()))
                        .when(!active, |d| d.hover(|s| s.bg(theme::hover())))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().font_weight(FontWeight::MEDIUM).child(p.product_name.clone()))
                                .children(p.series.clone().map(|s| div().text_xs().text_color(theme::dim()).child(s)))
                                .child(div().text_xs().text_color(theme::muted()).child(base)),
                        )
                        .child(svg().data(icons::CHEVRON).size(px(14.)).text_color(theme::muted()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select_product(ix, cx)))
                })),
            )
        };

        // Formula pane.
        let formula_pane: AnyElement = match &st.doc {
            Some(doc) => {
                let actions = self.color_actions(cx);
                self.render_doc(doc, DocPane::Colors, actions, cx).into_any_element()
            }
            None if st.selected.is_some() && !st.products.is_empty() => empty_state("", "Select a product".into()).into_any_element(),
            None => empty_state("", "".into()).into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(results_col)
                    .child(products_col)
                    .child(div().flex_1().min_w_0().h_full().child(formula_pane)),
            )
    }

    fn color_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let print = button("print", Some(icons::PRINTER), "Print", Btn::Secondary)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_print(DocPane::Colors, cx)));
        let to_customer = button("save-customer", Some(icons::USER_PLUS), "Save to customer", Btn::Secondary)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_customer_picker(cx)));
        match &self.colors.shown {
            Some(Shown::Saved(f)) => {
                let id = f.id.unwrap_or_default();
                let color = f.custom_color_id;
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("edit", Some(icons::PENCIL), "Edit formula", Btn::Primary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_editor_for_saved(DocPane::Colors, cx))),
                    )
                    .child(
                        button("add-product", Some(icons::PLUS), "Add product formula", Btn::Secondary)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_new_editor(Dest::MyColors, color, cx))),
                    )
                    .child(to_customer)
                    .child(print)
                    .child(
                        button("delete", Some(icons::TRASH), "Delete", Btn::Danger).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.confirm(Confirm::DeleteFormula(id), cx)
                        })),
                    )
                    .into_any_element()
            }
            _ => div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    button("save-mine", Some(icons::STAR), "Save to My Colors", Btn::Primary)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_editor_from_shown(Dest::MyColors, cx))),
                )
                .child(to_customer)
                .child(print)
                .into_any_element(),
        }
    }
}
