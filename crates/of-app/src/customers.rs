//! Customer Files page: customers, their details and saved formulas.

use gpui::{div, prelude::*, px, svg, AnyElement, ClickEvent, Context, FontWeight};

use crate::app::OpenFormula;
use crate::editor::{Confirm, Dest, DocPane};
use crate::widgets::*;
use crate::{icons, theme};

impl OpenFormula {
    pub fn render_customers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let st = &self.cust;
        let header = div()
            .flex_none()
            .px_5()
            .py_4()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(theme::border())
            .bg(theme::panel())
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).flex_none().child("Customer Files"))
            .child(search_box("cust-query", &st.query, "Search customers, phone, formula name, job…").max_w(px(560.)))
            .child(div().flex_1())
            .child(
                button("new-customer", Some(icons::USER_PLUS), "New customer", Btn::Primary)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_customer_form(None, cx))),
            );

        let list = column(px(310.))
            .child(column_title("Customers", Some(format!("{}", st.results.len()))))
            .child(if st.results.is_empty() {
                empty_state("", if self.customer_count == 0 { "No customers yet".into() } else { "No matches".into() }).into_any_element()
            } else {
                div()
                    .id("customers")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(st.results.iter().map(|c| {
                        let id = c.id;
                        let active = st.selected == Some(id);
                        div()
                            .id(("cust", id as usize))
                            .px_3()
                            .py_2()
                            .flex()
                            .items_center()
                            .gap_3()
                            .cursor_pointer()
                            .border_l_2()
                            .border_color(if active { theme::accent() } else { theme::clear() })
                            .when(active, |d| d.bg(theme::selected()))
                            .when(!active, |d| d.hover(|s| s.bg(theme::hover())))
                            .child(avatar(&c.name))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().font_weight(FontWeight::MEDIUM).truncate().child(c.name.clone()))
                                    .child(div().text_xs().text_color(theme::muted()).truncate().child(
                                        [c.company.clone(), c.city.clone()]
                                            .into_iter()
                                            .flatten()
                                            .filter(|s| !s.trim().is_empty() && *s != c.name)
                                            .collect::<Vec<_>>()
                                            .join(" · "),
                                    )),
                            )
                            .child(div().text_xs().text_color(theme::dim()).child(format!("{}", c.formula_count)))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select_customer(id, cx)))
                    }))
                    .into_any_element()
            });

        let middle = column(px(350.));
        let middle = match &st.customer {
            None => middle.child(empty_state("", "No customer selected".into())),
            Some(c) => {
                let cid = c.id;
                let field = |label: &'static str, v: Option<String>| v.filter(|s| !s.trim().is_empty()).map(|v| labeled(label, div().child(v)));
                let addr = [
                    c.address1.clone(),
                    c.address2.clone(),
                    {
                        let l = [c.city.clone(), c.state.clone(), c.postal_code.clone()]
                            .into_iter()
                            .flatten()
                            .filter(|s| !s.trim().is_empty())
                            .collect::<Vec<_>>()
                            .join(", ");
                        (!l.is_empty()).then_some(l)
                    },
                    c.country.clone(),
                ]
                .into_iter()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n");
                let display = c
                    .name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or(c.company.clone())
                    .unwrap_or_else(|| "(no name)".into());
                middle
                    .child(
                        div()
                            .p_4()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .border_b_1()
                            .border_color(theme::border())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(avatar(&display))
                                    .child(div().flex_1().min_w_0().text_lg().font_weight(FontWeight::SEMIBOLD).truncate().child(display.clone()))
                                    .child(
                                        icon_button("edit-customer", icons::PENCIL, theme::dim())
                                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_customer_form(Some(cid), cx))),
                                    )
                                    .child(
                                        icon_button("delete-customer", icons::TRASH, theme::danger())
                                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.confirm(Confirm::DeleteCustomer(cid), cx))),
                                    ),
                            )
                            .children(field("Company", c.company.clone().filter(|s| *s != display)))
                            .children(field("Phone", c.phone.clone()))
                            .children(field("Email", c.email.clone()))
                            .children(field("Address", (!addr.is_empty()).then_some(addr)))
                            .children(field("Comment", c.comment.clone()))
                            .children(field("Customer since", c.created_at.clone().map(|d| d.chars().take(10).collect()))),
                    )
                    .child(
                        column_title("Saved formulas", Some(format!("{}", st.formulas.len()))).child(
                            button("new-cust-formula", Some(icons::PLUS), "New", Btn::Secondary)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.open_new_editor(Dest::Customer(cid), None, cx))),
                        ),
                    )
                    .child(if st.formulas.is_empty() {
                        empty_state("", "No saved formulas. Find a color and use Save to customer, or click New.".into()).into_any_element()
                    } else {
                        div()
                            .id("custom-formulas")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(st.formulas.iter().map(|f| {
                                let id = f.id;
                                let active = st.saved.as_ref().is_some_and(|x| x.id == Some(id));
                                let title = [f.code.clone(), f.name.clone()]
                                    .into_iter()
                                    .flatten()
                                    .filter(|s| !s.trim().is_empty())
                                    .collect::<Vec<_>>()
                                    .join("  ");
                                div()
                                    .id(("cf", id as usize))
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
                                    .child(svg().data(icons::FLASK).size(px(16.)).text_color(theme::dim()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(div().font_weight(FontWeight::MEDIUM).truncate().child(if title.is_empty() {
                                                format!("Formula {id}")
                                            } else {
                                                title
                                            }))
                                            .child(div().text_xs().text_color(theme::muted()).truncate().child(
                                                [f.product_name.clone(), f.base_name.clone()].into_iter().flatten().collect::<Vec<_>>().join(" · "),
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::muted())
                                            .child(f.modified_at.clone().map(|d| d.chars().take(10).collect::<String>()).unwrap_or_default()),
                                    )
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.select_saved_formula(id, cx)))
                            }))
                            .into_any_element()
                    })
            }
        };

        let right: AnyElement = match &st.doc {
            Some(doc) => {
                let id = st.saved.as_ref().and_then(|s| s.id).unwrap_or_default();
                let actions = div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        button("edit-cf", Some(icons::PENCIL), "Edit formula", Btn::Primary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_editor_for_saved(DocPane::Customers, cx))),
                    )
                    .child(
                        button("cf-to-mine", Some(icons::STAR), "Save to My Colors", Btn::Secondary).on_click(cx.listener(
                            |this, _: &ClickEvent, _, cx| this.open_editor_from_doc(DocPane::Customers, Dest::MyColors, cx),
                        )),
                    )
                    .child(
                        button("print-cf", Some(icons::PRINTER), "Print", Btn::Secondary)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.open_print(DocPane::Customers, cx))),
                    )
                    .child(
                        button("delete-cf", Some(icons::TRASH), "Delete", Btn::Danger)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.confirm(Confirm::DeleteFormula(id), cx))),
                    )
                    .into_any_element();
                self.render_doc(doc, DocPane::Customers, actions, cx).into_any_element()
            }
            None => empty_state("", if st.customer.is_some() { "No saved formula selected" } else { "" }.into()).into_any_element(),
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
                    .child(list)
                    .child(middle)
                    .child(div().flex_1().min_w_0().h_full().child(right)),
            )
    }
}
