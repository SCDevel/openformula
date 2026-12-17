//! Colorant amounts: volume conversion, can-size scaling and FormulaPro-style display.
//!
//! Ported from `PPG.Utilities.Units` / `PPG.EFB.Client.DTO` (see `docs/efb-data-model.md` §5):
//! * stored volume = `amount / amount_uom`, in `units`;
//! * scaled to another can by `factor = target can volume / formula can volume`;
//! * shown as a whole number of the display unit (fl oz) plus a numerator over the colorant
//!   system's `increments` (48 → "Y", i.e. 48ths of an ounce = "shots"), the numerator rounded
//!   half-away-from-zero to a multiple of the rounding factor (default 1/8), with no carry.

pub const ML_PER_FL_OZ: f64 = 29.5735295625;
pub const ML_PER_METRIC_OZ: f64 = 31.246;
pub const DEFAULT_ROUNDING: f64 = 0.125;

/// Millilitres in one `units` (EFB unit names).
pub fn ml_per_unit(units: &str) -> f64 {
    match units {
        "Milliliters" | "Millilitres" | "ml" => 1.0,
        "Liters" | "Litres" => 1000.0,
        "MetricOunces" => ML_PER_METRIC_OZ,
        "Gallons" => ML_PER_FL_OZ * 128.0,
        _ => ML_PER_FL_OZ, // FluidOunces
    }
}

/// Volume in mL of `amount / amount_uom` `units`.
pub fn to_ml(units: &str, amount: f64, amount_uom: i64) -> f64 {
    amount / amount_uom.max(1) as f64 * ml_per_unit(units)
}

/// An amount ready for display: `whole` units and `parts` / increments.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Display {
    pub whole: i64,
    pub parts: f64,
}

impl Display {
    pub fn is_zero(&self) -> bool {
        self.whole == 0 && self.parts == 0.0
    }
    /// `"1"`, `"19.5"`, `"0"`, trailing zeros trimmed.
    pub fn parts_str(&self) -> String {
        fmt_num(self.parts)
    }
    /// `"1"`, `"19½"`, `"⅜"`: eighths as fractions, anything else as decimals.
    pub fn parts_frac(&self) -> String {
        frac_str(self.parts)
    }
}

const EIGHTHS: [&str; 8] = ["", "⅛", "¼", "⅜", "½", "⅝", "¾", "⅞"];

/// Format a value with its eighths as a vulgar fraction ("34½", "⅛", "2"); values that are
/// not a whole number of eighths fall back to decimals.
pub fn frac_str(v: f64) -> String {
    let a = v.abs();
    let mut whole = a.floor();
    let e8 = (a - whole) * 8.0;
    let mut e = e8.round();
    if (e8 - e).abs() > 1e-6 {
        return fmt_num(v);
    }
    if e >= 8.0 {
        whole += 1.0;
        e = 0.0;
    }
    let f = EIGHTHS[e as usize];
    let s = match (whole as i64, f) {
        (0, "") => "0".to_string(),
        (0, f) => f.to_string(),
        (w, f) => format!("{w}{f}"),
    };
    if v < 0.0 && s != "0" { format!("-{s}") } else { s }
}

/// Parse a typed amount: "34", "34.5", "34½", "34 1/2", "1/8", "" (= 0).
pub fn parse_amount(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return Some(0.0);
    }
    let mut total = 0.0;
    let mut rest = s.to_string();
    // vulgar fraction suffix
    for (i, f) in EIGHTHS.iter().enumerate().skip(1) {
        if let Some(head) = rest.strip_suffix(f) {
            total += i as f64 / 8.0;
            rest = head.trim().to_string();
            break;
        }
    }
    for (f, v) in [("⅓", 1.0 / 3.0), ("⅔", 2.0 / 3.0)] {
        if let Some(head) = rest.strip_suffix(f) {
            total += v;
            rest = head.trim().to_string();
        }
    }
    let mut parts = rest.split_whitespace();
    let (a, b) = (parts.next(), parts.next());
    if parts.next().is_some() {
        return None;
    }
    let frac = |t: &str| -> Option<f64> {
        match t.split_once('/') {
            Some((n, d)) => {
                let (n, d): (f64, f64) = (n.trim().parse().ok()?, d.trim().parse().ok()?);
                (d != 0.0).then(|| n / d)
            }
            None => t.replace(',', ".").parse().ok(),
        }
    };
    match (a, b) {
        (None, _) => {}
        (Some(a), None) => total += frac(a)?,
        (Some(a), Some(b)) => {
            if a.contains('/') || !b.contains('/') {
                return None;
            }
            total += frac(a)? + frac(b)?;
        }
    }
    (total.is_finite() && total >= 0.0).then_some(total)
}

/// Convert a stored component to display form in fluid ounces + 1/`increments`.
pub fn for_display(units: &str, amount: f64, amount_uom: i64, factor: f64, increments: i64, rounding: Option<f64>) -> Display {
    let inc = increments.max(1) as f64;
    let oz = to_ml(units, amount, amount_uom) / ML_PER_FL_OZ * factor;
    let total_parts = oz * inc;
    let whole = ((total_parts + 1e-9) / inc).floor();
    let parts = total_parts - whole * inc;
    let r = rounding.filter(|r| *r > 0.0).unwrap_or(DEFAULT_ROUNDING);
    let q = parts / r;
    // half away from zero, with a little slack for binary noise (x.4999999 → x.5)
    let parts = (q + 1e-7_f64.copysign(q)).round() * r;
    Display { whole: whole as i64, parts: if parts.abs() < 1e-12 { 0.0 } else { parts } }
}

/// Format a number with up to 3 decimals, trailing zeros trimmed.
pub fn fmt_num(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// Human-readable volume, e.g. "128 fl oz", "3.79 L".
pub fn fmt_volume(units: &str, amount: f64, amount_uom: i64) -> String {
    let v = amount / amount_uom.max(1) as f64;
    match units {
        "Milliliters" if v >= 1000.0 => format!("{} L", fmt_num(v / 1000.0)),
        "Milliliters" => format!("{} mL", fmt_num(v)),
        "MetricOunces" => format!("{} metric oz", fmt_num(v)),
        _ => format!("{} fl oz", fmt_num(v)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn efb_quart_formula() {
        // HOT EMBER / PPG PITT-TECH quart: OX 100/48 oz → 2 oz 4 Y.
        let d = for_display("FluidOunces", 100.0, 48, 1.0, 48, Some(0.125));
        assert_eq!(d, Display { whole: 2, parts: 4.0 });
        // MX 10.5/48 → 0 oz 10.5 Y
        assert_eq!(for_display("FluidOunces", 10.5, 48, 1.0, 48, None), Display { whole: 0, parts: 10.5 });
    }

    #[test]
    fn scaling_to_gallon_and_rounding() {
        // quart → gallon ×4: 10.5 → 42; 1/48 → 4
        assert_eq!(for_display("FluidOunces", 10.5, 48, 4.0, 48, None), Display { whole: 0, parts: 42.0 });
        // gallon → quart ÷4: 7/48 → 1.75 Y
        assert_eq!(for_display("FluidOunces", 7.0, 48, 0.25, 48, None), Display { whole: 0, parts: 1.75 });
        // 1/48 ÷ 3 = 0.333 → rounds to 0.375 (nearest 1/8)
        assert_eq!(for_display("FluidOunces", 1.0, 48, 1.0 / 3.0, 48, None).parts, 0.375);
    }

    #[test]
    fn formats() {
        assert_eq!(fmt_num(19.5), "19.5");
        assert_eq!(fmt_num(4.0), "4");
        assert_eq!(fmt_volume("FluidOunces", 128.0, 1), "128 fl oz");
        assert_eq!(fmt_volume("Milliliters", 11400.0, 1), "11.4 L");
    }

    #[test]
    fn fractions() {
        assert_eq!(frac_str(0.0), "0");
        assert_eq!(frac_str(34.5), "34½");
        assert_eq!(frac_str(0.375), "⅜");
        assert_eq!(frac_str(4.0), "4");
        assert_eq!(frac_str(0.3), "0.3");
        assert_eq!(parse_amount("34½"), Some(34.5));
        assert_eq!(parse_amount("34 1/2"), Some(34.5));
        assert_eq!(parse_amount("1/8"), Some(0.125));
        assert_eq!(parse_amount("2,25"), Some(2.25));
        assert_eq!(parse_amount(""), Some(0.0));
        assert_eq!(parse_amount("abc"), None);
        assert_eq!(parse_amount("-1"), None);
    }
}
