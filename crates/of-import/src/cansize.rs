//! Can-size volumes from free-text names (X-Rite FM ColorPro only stores names such as
//! "One Gallon", "Five Gallons", "2.5Gallon", "Half Pint", "11.4L").

/// (units, amount) in OpenFormula's encoding: `("FluidOunces", 128.0)`, `("Milliliters", 7000.0)`.
pub fn parse_volume(name: &str) -> Option<(&'static str, f64)> {
    let n = name.trim().to_lowercase();
    let words = [
        ("half", 0.5), ("one", 1.0), ("two", 2.0), ("three", 3.0), ("four", 4.0), ("five", 5.0),
    ];
    // leading quantity: number or word, default 1
    let (qty, rest) = {
        let num: String = n.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
        if !num.is_empty() {
            (num.replace(',', ".").parse::<f64>().ok()?, n[num.len()..].trim())
        } else if let Some((w, q)) = words.iter().find(|(w, _)| n.starts_with(&format!("{w} "))) {
            (*q, n[w.len()..].trim())
        } else {
            (1.0, n.as_str())
        }
    };
    let unit = rest.trim_start_matches(['-', ' ']);
    let (units, per) = if unit.starts_with("gal") {
        ("FluidOunces", 128.0)
    } else if unit.starts_with("quart") || unit == "qt" {
        ("FluidOunces", 32.0)
    } else if unit.starts_with("pint") || unit == "pt" {
        ("FluidOunces", 16.0)
    } else if unit.starts_with("oz") || unit.starts_with("ounce") {
        ("FluidOunces", 1.0)
    } else if unit == "l" || unit.starts_with("lit") {
        ("Milliliters", 1000.0)
    } else if unit == "ml" {
        ("Milliliters", 1.0)
    } else {
        return None;
    };
    Some((units, qty * per))
}

#[cfg(test)]
mod tests {
    use super::parse_volume;

    #[test]
    fn names_seen_in_xrite_data() {
        assert_eq!(parse_volume("One Gallon"), Some(("FluidOunces", 128.0)));
        assert_eq!(parse_volume("Five Gallons"), Some(("FluidOunces", 640.0)));
        assert_eq!(parse_volume("2.5Gallon"), Some(("FluidOunces", 320.0)));
        assert_eq!(parse_volume("3 Gallons"), Some(("FluidOunces", 384.0)));
        assert_eq!(parse_volume("Half Pint"), Some(("FluidOunces", 8.0)));
        assert_eq!(parse_volume("Quart"), Some(("FluidOunces", 32.0)));
        assert_eq!(parse_volume("11.4L"), Some(("Milliliters", 11400.0)));
        assert_eq!(parse_volume("Mystery"), None);
    }
}
