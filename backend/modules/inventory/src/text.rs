//! Text rules: trimming and limits, the one normalising function used for
//! search documents, tag names and queries, and the query tokenizer (a port
//! of today's `src/core/tokenize.ts`).
//!
//! Normalising: Unicode NFKD, combining marks dropped, lower case, runs of
//! whitespace collapsed to one space, trimmed. So "Café" and "cafe" are the
//! same word, and "Ｆｕｌｌ" is "full". (Today's app lower-cases first and
//! only drops U+0300-U+036F; folding first and all marks is the same for
//! Latin text and also folds compatibility capitals.)

use thuis_kernel::{Error, Result};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// Most terms a query is split into (today's `MAX_TERMS`).
pub const MAX_TERMS: usize = 12;
/// Longest accepted query, in characters.
pub const MAX_QUERY_CHARS: usize = 200;

/// NFKD, without combining marks, lower case, whitespace collapsed.
pub fn normalise(text: &str) -> String {
    let folded: String = text.nfkd().filter(|c| !is_combining_mark(*c)).collect();
    let lower = folded.to_lowercase();
    lower.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// [`normalise`] without anything but letters and digits: `USB-C`,
/// `usb c` and `usb/c` all become `usbc` (today's `compactAlphanumeric`).
pub fn compact(text: &str) -> String {
    normalise(text)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// Splits a search query into normalised, distinct terms: anything that is
/// not a letter, digit or dash separates terms; dashes at a term's ends are
/// dropped (they stay inside, for short codes like `box-7k2m`); at most
/// [`MAX_TERMS`] (today's `tokenizeQuery`).
pub fn tokenize(query: &str) -> Vec<String> {
    let normal = normalise(query);
    let mut terms: Vec<String> = Vec::new();
    for raw in normal.split(|c: char| !(c.is_alphanumeric() || c == '-')) {
        let term = raw.trim_matches('-');
        if term.is_empty() || terms.iter().any(|t| t == term) {
            continue;
        }
        terms.push(term.to_owned());
        if terms.len() >= MAX_TERMS {
            break;
        }
    }
    terms
}

/// A `LIKE` pattern that finds `term` anywhere, with `%`, `_` and `\`
/// matched literally (today's `toLikePattern`).
pub fn like_pattern(term: &str) -> String {
    let mut out = String::with_capacity(term.len() + 2);
    out.push('%');
    for c in term.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Joins normalised parts with single spaces, skipping empty ones.
fn join(parts: impl IntoIterator<Item = String>) -> String {
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `places.search_doc`: the name.
pub fn place_doc(name: &str) -> String {
    normalise(name)
}

/// `containers.search_doc`: the name, the short code, and the short code
/// without dashes.
pub fn container_doc(name: Option<&str>, short_code: &str) -> String {
    join([
        name.map(normalise).unwrap_or_default(),
        normalise(short_code),
        normalise(&short_code.replace('-', "")),
    ])
}

/// `items.search_doc`: the name, the name without `- _ / . '`, the category
/// and the tag names.
pub fn item_doc<'a>(
    name: &str,
    category: Option<&str>,
    tags: impl IntoIterator<Item = &'a str>,
) -> String {
    let squeezed: String = name
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | '/' | '.' | '\''))
        .collect();
    let name_doc = normalise(name);
    let squeezed_doc = normalise(&squeezed);
    let mut parts = vec![name_doc.clone()];
    if squeezed_doc != name_doc {
        parts.push(squeezed_doc);
    }
    parts.push(category.map(normalise).unwrap_or_default());
    parts.extend(tags.into_iter().map(normalise));
    join(parts)
}

/// Trims `value` and checks its length in characters; `what` names the field
/// in the 422.
pub fn required(value: &str, what: &str, max: usize) -> Result<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(Error::invalid(format!("{what} is empty")));
    }
    if trimmed.chars().count() > max {
        return Err(Error::invalid(format!(
            "{what} is longer than {max} characters"
        )));
    }
    Ok(trimmed.to_owned())
}

/// An optional text field: trimmed; empty means none.
pub fn optional(value: Option<&str>, what: &str, max: usize) -> Result<Option<String>> {
    match value.map(str::trim) {
        None | Some("") => Ok(None),
        Some(v) if v.chars().count() > max => Err(Error::invalid(format!(
            "{what} is longer than {max} characters"
        ))),
        Some(v) => Ok(Some(v.to_owned())),
    }
}

/// Trims and cuts `value` to `max` characters (imports: "trimmed and cut to
/// the column limits").
pub fn cut(value: &str, max: usize) -> String {
    value
        .trim()
        .chars()
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// [`cut`] for an optional field; empty becomes none.
pub fn cut_optional(value: Option<&str>, max: usize) -> Option<String> {
    value.map(|v| cut(v, max)).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from src/core/__tests__/tokenize.test.ts.

    #[test]
    fn lowercases_and_splits_on_whitespace() {
        assert_eq!(tokenize("Cordless Drill"), ["cordless", "drill"]);
    }

    #[test]
    fn returns_nothing_for_empty_input() {
        assert!(tokenize("").is_empty());
        assert!(tokenize("   ").is_empty());
        assert!(tokenize("!!! ??? ...").is_empty());
    }

    #[test]
    fn deduplicates_repeated_terms() {
        assert_eq!(tokenize("drill drill DRILL"), ["drill"]);
    }

    #[test]
    fn keeps_dashes_inside_short_codes() {
        assert_eq!(tokenize("BOX-7K2M"), ["box-7k2m"]);
        assert_eq!(tokenize("-drill-"), ["drill"]);
        assert_eq!(tokenize("a--b- --c"), ["a--b", "c"]);
    }

    #[test]
    fn splits_on_punctuation_that_is_not_a_dash() {
        assert_eq!(
            tokenize("screws, nails; bolts"),
            ["screws", "nails", "bolts"]
        );
        assert_eq!(tokenize("under_score"), ["under", "score"]);
        assert_eq!(tokenize("o'neil"), ["o", "neil"]);
    }

    #[test]
    fn strips_accents() {
        assert_eq!(tokenize("Café"), ["cafe"]);
        assert_eq!(normalise("Küche"), "kuche");
        assert_eq!(normalise("Кухня"), "кухня");
    }

    #[test]
    fn keeps_digits_and_other_scripts() {
        assert_eq!(tokenize("18v battery"), ["18v", "battery"]);
        assert_eq!(tokenize("ワイヤー"), ["ワイヤー"]);
        // The dakuten is a combining mark: dropped, so the word stays whole.
        assert_eq!(tokenize("ガラス"), ["カラス"]);
    }

    #[test]
    fn folds_compatibility_characters_before_lower_casing() {
        assert_eq!(tokenize("ﬁle Ⅻ ①"), ["file", "xii", "1"]);
        assert_eq!(tokenize("Ｆｕｌｌ"), ["full"]);
        assert_eq!(tokenize("ΟΔΟΣ"), ["οδος"]);
        assert_eq!(tokenize("emoji 🔧x"), ["emoji", "x"]);
    }

    #[test]
    fn caps_the_number_of_terms() {
        let query: Vec<String> = (0..40).map(|i| format!("term{i}")).collect();
        assert_eq!(tokenize(&query.join(" ")).len(), MAX_TERMS);
    }

    #[test]
    fn like_patterns_escape_wildcards() {
        assert_eq!(like_pattern("drill"), "%drill%");
        assert_eq!(like_pattern("50%"), "%50\\%%");
        assert_eq!(like_pattern("a_b"), "%a\\_b%");
        assert_eq!(like_pattern("a\\b"), "%a\\\\b%");
    }

    #[test]
    fn compact_folds_punctuation() {
        for input in ["USB-C", "usb c", "usb/c", "usbc"] {
            assert_eq!(compact(input), "usbc", "{input}");
        }
        assert_eq!(compact("BOX-7K2M"), "box7k2m");
    }

    #[test]
    fn documents() {
        assert_eq!(place_doc("  Garage  Links "), "garage links");
        assert_eq!(
            container_doc(Some("Tool chest"), "BOX-7K2M"),
            "tool chest box-7k2m box7k2m"
        );
        assert_eq!(container_doc(None, "DROP-ZONE"), "drop-zone dropzone");
        assert_eq!(
            item_doc("USB-C cable", Some("Kabels"), ["Werk", "Café"]),
            "usb-c cable usbc cable kabels werk cafe"
        );
        assert_eq!(item_doc("Lamp", None, []), "lamp");
        assert_eq!(item_doc("", None, []), "");
    }

    #[test]
    fn text_fields() {
        assert_eq!(required("  Drill ", "name", 80).unwrap(), "Drill");
        assert!(required("   ", "name", 80).is_err());
        assert!(required(&"x".repeat(81), "name", 80).is_err());
        assert_eq!(optional(Some("  "), "notes", 10).unwrap(), None);
        assert_eq!(optional(None, "notes", 10).unwrap(), None);
        assert!(optional(Some("12345678901"), "notes", 10).is_err());
        assert_eq!(cut("  abcdef ", 3), "abc");
        assert_eq!(cut_optional(Some("   "), 3), None);
    }
}
