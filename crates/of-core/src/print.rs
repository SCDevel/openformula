//! Printing groundwork: a formula is laid out once as a [`Ticket`] (a list of semantic
//! lines), which renderers turn into plain text (receipt/label printers, clipboard) or a
//! self-contained HTML page (any desktop printer, via the browser's print dialog).
//! Direct printer drivers (ESC/POS, label printers) can be added as further renderers.

use crate::model::{CanSize, FormulaDoc};
use crate::units::{fmt_volume, Display};

/// Paper the ticket is laid out for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Paper {
    /// 58 mm receipt / label roll (~32 characters).
    Receipt58,
    /// 80 mm receipt roll (~42 characters).
    #[default]
    Receipt80,
    /// Letter / A4 sheet.
    Sheet,
}

impl Paper {
    pub const ALL: [Paper; 3] = [Paper::Receipt58, Paper::Receipt80, Paper::Sheet];

    pub fn key(self) -> &'static str {
        match self {
            Paper::Receipt58 => "58mm",
            Paper::Receipt80 => "80mm",
            Paper::Sheet => "sheet",
        }
    }
    pub fn from_key(s: &str) -> Self {
        Self::ALL.into_iter().find(|p| p.key() == s).unwrap_or_default()
    }
    pub fn label(self) -> &'static str {
        match self {
            Paper::Receipt58 => "58 mm label",
            Paper::Receipt80 => "80 mm receipt",
            Paper::Sheet => "Letter / A4",
        }
    }
    /// Characters per line for text output.
    pub fn columns(self) -> usize {
        match self {
            Paper::Receipt58 => 32,
            Paper::Receipt80 => 42,
            Paper::Sheet => 64,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PrintOptions {
    /// Store name / header line(s).
    pub header: String,
    pub paper: Paper,
    pub show_swatch: bool,
    /// Amounts as fractions (½) rather than decimals.
    pub fractions: bool,
    /// Printed date/time text (the caller supplies it; no clock dependency here).
    pub date: Option<String>,
    pub customer: Option<String>,
}

/// One semantic line of a ticket.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Header(String),
    Title(String),
    Text(String),
    Field(String, String),
    Rule,
    /// Colorant table heading: (oz label, parts label).
    TableHead(String, String),
    /// Colorant, whole oz, parts.
    Colorant(String, String, String),
    Swatch(Option<u32>),
    Small(String),
}

/// A laid-out formula ticket.
#[derive(Debug, Clone)]
pub struct Ticket {
    pub lines: Vec<Line>,
    pub paper: Paper,
}

/// Lay out `doc` scaled to `can`.
pub fn ticket(doc: &FormulaDoc, can: &CanSize, opts: &PrintOptions) -> Ticket {
    let mut l = Vec::new();
    for h in opts.header.lines().map(str::trim).filter(|s| !s.is_empty()) {
        l.push(Line::Header(h.to_string()));
    }
    if !opts.header.trim().is_empty() {
        l.push(Line::Rule);
    }
    let title = [doc.color_number.trim(), doc.color_name.trim()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ");
    l.push(Line::Title(if title.is_empty() { "Custom formula".into() } else { title }));
    if opts.show_swatch && doc.rgb.is_some() {
        l.push(Line::Swatch(doc.rgb));
    }
    if let Some(c) = opts.customer.as_ref().filter(|c| !c.trim().is_empty()) {
        l.push(Line::Field("Customer".into(), c.clone()));
    }
    if !doc.product_name.is_empty() {
        l.push(Line::Field("Product".into(), doc.product_name.clone()));
    }
    if let Some(s) = &doc.series {
        l.push(Line::Field("Series".into(), s.clone()));
    }
    let base = doc.base_line();
    if !base.is_empty() {
        l.push(Line::Field("Base".into(), base));
    }
    l.push(Line::Field("Can".into(), format!("{} ({})", can.name, fmt_volume(&can.units, can.amount, can.amount_uom))));
    if !doc.system_name.is_empty() {
        l.push(Line::Field("System".into(), doc.system_name.clone()));
    }
    l.push(Line::Rule);
    l.push(Line::TableHead("OZ".into(), format!("{} ({}THS)", doc.increment_label, doc.increments)));
    for (code, _, d) in doc.rows(can) {
        l.push(Line::Colorant(code, d.whole.to_string(), parts(&d, opts.fractions)));
    }
    if doc.components.is_empty() {
        l.push(Line::Text("No colorants (untinted base)".into()));
    }
    l.push(Line::Rule);
    for (k, v) in [("Job", &doc.job_info), ("Location", &doc.job_location)] {
        if let Some(v) = v {
            l.push(Line::Field(k.into(), v.clone()));
        }
    }
    for c in &doc.comments {
        l.push(Line::Text(c.clone()));
    }
    l.push(Line::Small(doc.origin.clone()));
    if let Some(d) = &opts.date {
        l.push(Line::Small(d.clone()));
    }
    Ticket { lines: l, paper: opts.paper }
}

fn parts(d: &Display, fractions: bool) -> String {
    if fractions { d.parts_frac() } else { d.parts_str() }
}

fn wrap(s: &str, width: usize) -> Vec<String> {
    if s.chars().count() <= width {
        return vec![s.to_string()];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    for w in s.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + w.chars().count() > width {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(w);
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

fn pad_left(s: &str, w: usize) -> String {
    format!("{}{s}", " ".repeat(w.saturating_sub(s.chars().count())))
}

impl Ticket {
    /// Fixed-width text (receipt printers, clipboard).
    pub fn to_text(&self) -> String {
        let w = self.paper.columns();
        let center = |s: &str| {
            let n = s.chars().count();
            format!("{}{s}", " ".repeat(w.saturating_sub(n) / 2))
        };
        let mut out = Vec::new();
        for line in &self.lines {
            match line {
                Line::Header(s) => out.extend(wrap(s, w).iter().map(|s| center(s))),
                Line::Title(s) => out.extend(wrap(s, w)),
                Line::Text(s) | Line::Small(s) => out.extend(wrap(s, w)),
                Line::Field(k, v) => {
                    let label = format!("{k}: ");
                    let body = wrap(v, w.saturating_sub(label.len()).max(8));
                    for (i, b) in body.iter().enumerate() {
                        out.push(if i == 0 { format!("{label}{b}") } else { format!("{}{b}", " ".repeat(label.len())) });
                    }
                }
                Line::Rule => out.push("-".repeat(w)),
                Line::TableHead(oz, parts) => {
                    out.push(format!("COLORANT{}{}", pad_left(oz, w - 8 - 11), pad_left(parts, 11)))
                }
                Line::Colorant(code, oz, parts) => {
                    let pw = 11;
                    let cw = w.saturating_sub(6 + pw);
                    let code: String = code.chars().take(cw).collect();
                    out.push(format!("{code}{}{}", pad_left(oz, w - code.chars().count() - pw), pad_left(parts, pw)))
                }
                Line::Swatch(_) => {}
            }
        }
        out.join("\n") + "\n"
    }

    /// A standalone printable HTML page; it opens the print dialog when loaded.
    pub fn to_html(&self, title: &str) -> String {
        let (page, width) = match self.paper {
            Paper::Receipt58 => ("58mm auto", "54mm"),
            Paper::Receipt80 => ("80mm auto", "76mm"),
            Paper::Sheet => ("auto", "160mm"),
        };
        let mut body = String::new();
        let mut in_table = false;
        for line in &self.lines {
            let is_row = matches!(line, Line::TableHead(..) | Line::Colorant(..));
            if is_row && !in_table {
                body.push_str("<table>");
                in_table = true;
            } else if !is_row && in_table {
                body.push_str("</table>");
                in_table = false;
            }
            match line {
                Line::Header(s) => body.push_str(&format!("<div class=h>{}</div>", esc(s))),
                Line::Title(s) => body.push_str(&format!("<div class=t>{}</div>", esc(s))),
                Line::Text(s) => body.push_str(&format!("<div>{}</div>", esc(s))),
                Line::Small(s) => body.push_str(&format!("<div class=s>{}</div>", esc(s))),
                Line::Field(k, v) => body.push_str(&format!("<div class=f><span>{}</span>{}</div>", esc(k), esc(v))),
                Line::Rule => body.push_str("<hr>"),
                Line::TableHead(oz, parts) => {
                    body.push_str(&format!("<tr><th>COLORANT</th><th>{}</th><th>{}</th></tr>", esc(oz), esc(parts)))
                }
                Line::Colorant(c, oz, parts) => {
                    body.push_str(&format!("<tr><td>{}</td><td>{}</td><td>{}</td></tr>", esc(c), esc(oz), esc(parts)))
                }
                Line::Swatch(Some(rgb)) => body.push_str(&format!("<div class=sw style=\"background:#{rgb:06x}\"></div>")),
                Line::Swatch(None) => {}
            }
        }
        if in_table {
            body.push_str("</table>");
        }
        format!(
            r#"<!doctype html>
<html><head><meta charset="utf-8"><title>{title}</title>
<style>
@page {{ size: {page}; margin: 4mm; }}
body {{ font: 11pt/1.35 system-ui, sans-serif; width: {width}; margin: 0 auto; color: #000; }}
.h {{ text-align: center; font-weight: 600; }}
.t {{ font-size: 15pt; font-weight: 700; margin: 4px 0; }}
.f span {{ display: inline-block; min-width: 5.5em; color: #444; }}
.s {{ font-size: 8pt; color: #555; }}
.sw {{ height: 14mm; border: 1px solid #999; border-radius: 2mm; margin: 4px 0; -webkit-print-color-adjust: exact; print-color-adjust: exact; }}
hr {{ border: 0; border-top: 1px dashed #000; }}
table {{ width: 100%; border-collapse: collapse; }}
th {{ font-size: 8pt; text-align: right; color: #444; }}
th:first-child, td:first-child {{ text-align: left; }}
td {{ font-size: 13pt; font-weight: 700; text-align: right; padding: 1px 0; }}
</style></head>
<body>{body}
<script>window.addEventListener('load', () => window.print());</script>
</body></html>
"#,
            title = esc(title)
        )
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Component;

    fn doc() -> FormulaDoc {
        let gal = CanSize { id: 8, name: "GALLON".into(), units: "FluidOunces".into(), amount: 128.0, amount_uom: 1 };
        FormulaDoc {
            color_number: "261-616".into(),
            color_name: "Sunset <Glow>".into(),
            rgb: Some(0xff8800),
            origin_kind: "custom".into(),
            origin: "My Colors".into(),
            source_key: None,
            product_name: "SPEEDHIDE".into(),
            series: None,
            base_name: Some("MIDTONE".into()),
            base_code: Some("6-4110".into()),
            system_name: "FORMULAPRO TINTS".into(),
            increments: 48,
            increment_label: "Y".into(),
            rounding: None,
            formula_can: gal.clone(),
            cans: vec![gal],
            components: vec![Component { code: "BX".into(), rgb: None, units: "FluidOunces".into(), amount_uom: 48, amount: 130.5 }],
            comments: vec![],
            job_info: None,
            job_location: None,
            footer: String::new(),
        }
    }

    #[test]
    fn text_ticket() {
        let d = doc();
        let opts = PrintOptions { header: "My Paint Store".into(), fractions: true, ..Default::default() };
        let t = ticket(&d, &d.formula_can, &opts).to_text();
        assert!(t.contains("261-616  Sunset <Glow>"));
        assert!(t.lines().any(|l| l.starts_with("BX") && l.trim_end().ends_with("34½") && l.contains(" 2 ")), "{t}");
        assert!(t.lines().all(|l| l.chars().count() <= Paper::Receipt80.columns()), "{t}");
    }

    #[test]
    fn html_escapes() {
        let d = doc();
        let h = ticket(&d, &d.formula_can, &PrintOptions { show_swatch: true, ..Default::default() }).to_html("x");
        assert!(h.contains("Sunset &lt;Glow&gt;"));
        assert!(h.contains("#ff8800"));
    }
}
