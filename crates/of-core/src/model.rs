//! Read-side domain types returned by [`crate::db::Db`].

/// One imported dataset.
#[derive(Debug, Clone)]
pub struct Source {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub external_key: Option<String>,
    pub version: Option<String>,
}

impl Source {
    /// Stable identity across library rebuilds (ids are not): "kind:name".
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.name)
    }

    /// Short label for the dataset family.
    pub fn kind_label(&self) -> &'static str {
        kind_label(&self.kind)
    }
}

pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        "ppg-efb" => "PPG FormulaPro",
        "xrite-colordesigner" => "X-Rite ColorDesigner",
        "xrite-fm-colorpro" => "X-Rite FM ColorPro",
        "custom" => "My Colors",
        "customer" => "Customer formula",
        _ => "Other",
    }
}

/// A colour search result.
#[derive(Debug, Clone)]
pub struct ColorHit {
    pub source_id: i64,
    pub source_name: String,
    pub source_kind: String,
    pub id: i64,
    pub number: String,
    pub name: String,
    pub rgb: Option<u32>,
}

/// A product/base a colour has a formula in.
#[derive(Debug, Clone)]
pub struct ColorProduct {
    pub product_id: i64,
    pub product_name: String,
    pub series: Option<String>,
    pub base_name: Option<String>,
    pub base_code: String,
    pub systems: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CanSize {
    pub id: i64,
    pub name: String,
    pub units: String,
    pub amount: f64,
    pub amount_uom: i64,
}

impl CanSize {
    pub fn ml(&self) -> f64 {
        crate::units::to_ml(&self.units, self.amount, self.amount_uom)
    }
}

#[derive(Debug, Clone)]
pub struct ColorantSystem {
    pub id: i64,
    pub name: String,
    pub increments: i64,
    pub increment_label: String,
    pub rounding_factor: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Component {
    pub code: String,
    pub rgb: Option<u32>,
    pub units: String,
    pub amount_uom: i64,
    pub amount: f64,
}

/// Everything the formula screen shows.
#[derive(Debug, Clone)]
pub struct FormulaView {
    pub source: Source,
    pub color: ColorHit,
    pub product_name: String,
    pub series: Option<String>,
    pub base_name: Option<String>,
    pub base_code: String,
    pub formula_id: i64,
    pub formula_version: i64,
    pub system: ColorantSystem,
    /// All colorant systems this colour/product has formulas in.
    pub systems: Vec<ColorantSystem>,
    /// The can the stored amounts are for.
    pub formula_can: CanSize,
    /// Cans the base is sold in (always includes `formula_can`).
    pub cans: Vec<CanSize>,
    pub components: Vec<Component>,
    pub comments: Vec<String>,
    pub notes: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CustomerRow {
    pub id: i64,
    pub name: String,
    pub company: Option<String>,
    pub phone: Option<String>,
    pub city: Option<String>,
    pub formula_count: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Customer {
    pub id: i64,
    pub name: Option<String>,
    pub company: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub address1: Option<String>,
    pub address2: Option<String>,
    pub city: Option<String>,
    pub state: Option<String>,
    pub postal_code: Option<String>,
    pub country: Option<String>,
    pub comment: Option<String>,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct CustomFormulaRow {
    pub id: i64,
    pub customer_id: Option<i64>,
    pub customer_name: Option<String>,
    pub name: Option<String>,
    pub code: Option<String>,
    pub product_name: Option<String>,
    pub base_name: Option<String>,
    pub modified_at: Option<String>,
}

/// A saved formula (customer formula or custom-library formula) as stored in the user
/// database. Denormalized, so it stays readable when the formula library is rebuilt.
/// Amounts are `amount / amount_uom` `units` for the can `can`.
#[derive(Debug, Clone, Default)]
pub struct SavedFormula {
    pub id: Option<i64>,
    pub customer_id: Option<i64>,
    pub customer_name: Option<String>,
    pub custom_color_id: Option<i64>,
    /// Colour number / name.
    pub code: Option<String>,
    pub name: Option<String>,
    pub rgb: Option<u32>,
    /// Library dataset the formula is based on, see [`Source::key`].
    pub source_key: Option<String>,
    pub product_name: Option<String>,
    pub product_series: Option<String>,
    pub base_name: Option<String>,
    pub base_code: Option<String>,
    pub system_name: Option<String>,
    pub increments: i64,
    pub increment_label: String,
    pub rounding: Option<f64>,
    pub can: Option<CanSize>,
    pub components: Vec<Component>,
    pub comments: Option<String>,
    pub job_info: Option<String>,
    pub job_location: Option<String>,
    pub created_at: Option<String>,
    pub modified_at: Option<String>,
}

/// A colour in the user's own colour library.
#[derive(Debug, Clone, Default)]
pub struct CustomColor {
    pub id: i64,
    pub number: String,
    pub name: String,
    pub rgb: Option<u32>,
    pub notes: Option<String>,
}

/// A formula ready to show, print or edit — from a formula library or a saved formula.
#[derive(Debug, Clone)]
pub struct FormulaDoc {
    pub color_number: String,
    pub color_name: String,
    pub rgb: Option<u32>,
    /// Kind used for the origin dot ("ppg-efb", …, "custom", "customer").
    pub origin_kind: String,
    /// e.g. "PPG FormulaPro · PPG CANADA", "My Colors", "Customer · Jane Doe".
    pub origin: String,
    pub source_key: Option<String>,
    pub product_name: String,
    pub series: Option<String>,
    pub base_name: Option<String>,
    pub base_code: Option<String>,
    pub system_name: String,
    pub increments: i64,
    pub increment_label: String,
    pub rounding: Option<f64>,
    /// The can the stored amounts are for (`amount == 0` → unknown, can't scale).
    pub formula_can: CanSize,
    /// Cans the formula can be scaled to (always includes `formula_can`).
    pub cans: Vec<CanSize>,
    pub components: Vec<Component>,
    pub comments: Vec<String>,
    pub job_info: Option<String>,
    pub job_location: Option<String>,
    pub footer: String,
}

impl FormulaDoc {
    /// Scale factor from the formula can to `can`.
    pub fn factor(&self, can: &CanSize) -> f64 {
        let f = self.formula_can.ml();
        if f > 0.0 && can.ml() > 0.0 { can.ml() / f } else { 1.0 }
    }

    /// The can with id `id`, or the formula can.
    pub fn can(&self, id: Option<i64>) -> &CanSize {
        id.and_then(|id| self.cans.iter().find(|c| c.id == id)).unwrap_or(&self.formula_can)
    }

    /// Display amounts for `can`: (code, swatch, amount).
    pub fn rows(&self, can: &CanSize) -> Vec<(String, Option<u32>, crate::units::Display)> {
        let factor = self.factor(can);
        self.components
            .iter()
            .map(|c| {
                (
                    c.code.clone(),
                    c.rgb,
                    crate::units::for_display(&c.units, c.amount, c.amount_uom, factor, self.increments, self.rounding),
                )
            })
            .collect()
    }

    /// "MIDTONE   7-375"
    pub fn base_line(&self) -> String {
        match (&self.base_name, self.base_code.as_deref()) {
            (Some(n), Some(code)) if !code.is_empty() && n != code => format!("{n}   {code}"),
            (Some(n), _) => n.clone(),
            (None, Some(code)) => code.to_string(),
            (None, None) => String::new(),
        }
    }
}
