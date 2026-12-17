//! Colour-search text normalization.
//!
//! EFB's `FindColorsByNameAndNumber` matches with `Latin1_General_CI_AI` collation: case- and
//! accent-insensitive *substring* search over `Number + '~' + Name`. We reproduce that by
//! storing a normalized `colors.search_key` at import time and normalizing the query the same
//! way, then using `LIKE '%query%'`. Both sides MUST use [`normalize`].

use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// Lowercase and strip diacritics: `"Houpette Rosé"` → `"houpette rose"`.
pub fn normalize(s: &str) -> String {
    s.nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// The searchable text for one (number, name) pair, matching EFB's `Number + '~' + Name`.
pub fn key_part(number: &str, name: &str) -> String {
    normalize(&format!("{number}~{name}"))
}

/// Join several key parts one per line, dropping duplicates and empty parts.
pub fn join_keys(parts: impl IntoIterator<Item = String>) -> String {
    let mut out: Vec<String> = Vec::new();
    for p in parts {
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    }
    out.join("\n")
}

/// Normalized free text from several optional fields (customer/custom formula search).
pub fn text_key<'a>(fields: impl IntoIterator<Item = Option<&'a str>>) -> String {
    join_keys(fields.into_iter().flatten().map(|f| normalize(f.trim())))
}

/// Escape a user query for use inside `LIKE '%…%' ESCAPE '\'`.
pub fn like_pattern(query: &str) -> String {
    let q = normalize(query.trim());
    let mut out = String::with_capacity(q.len() + 2);
    out.push('%');
    for c in q.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_case_and_accents() {
        assert_eq!(normalize("HOUPETTE ROSÉ"), "houpette rose");
        assert_eq!(normalize("Champagne Doré"), "champagne dore");
    }

    #[test]
    fn key_joins_like_efb() {
        assert_eq!(key_part("0445 OR 3538", "DEEP YELLOW"), "0445 or 3538~deep yellow");
    }

    #[test]
    fn like_escapes_wildcards() {
        assert_eq!(like_pattern(" 50%_x "), "%50\\%\\_x%");
    }
}
