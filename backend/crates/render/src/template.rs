//! Recognising a layout seen before (render.md, "Templates"). A template is
//! a saved crop plus the [`Signature`] of the page it was made on; a new
//! page with a matching signature gets the template's crop suggested.
//!
//! Only PDF pages with text match: images carry no text, and page size
//! alone says too little (every screenshot from one phone has the same
//! size).

use serde::{Deserialize, Serialize};

use crate::PageInfo;
use crate::geometry::round_u32;

/// Bump when the way signatures are computed changes; older signatures then
/// never match (their templates still list, but suggest nothing).
pub const SIGNATURE_VERSION: u8 = 1;

/// Words kept in a signature.
pub const MAX_SIGNATURE_WORDS: usize = 40;

/// Shortest word kept, in characters.
pub const MIN_WORD_CHARS: usize = 4;

/// Page sizes must agree within this many points (each side).
pub const SIZE_TOLERANCE_PT: u32 = 2;

/// A match needs at least this score.
pub const MATCH_THRESHOLD: f32 = 0.6;

/// What identifies a page's layout. Stored as JSON with the template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    /// [`SIGNATURE_VERSION`] when computed.
    pub version: u8,
    /// Page width in whole points (crop space).
    pub width_pt: u32,
    /// Page height in whole points (crop space).
    pub height_pt: u32,
    /// Distinct words of at least [`MIN_WORD_CHARS`] letters, lower case,
    /// in order of first appearance, at most [`MAX_SIGNATURE_WORDS`]. Words
    /// with digits are left out: order and tracking numbers change per
    /// label, the printed boilerplate does not.
    pub words: Vec<String>,
}

/// The signature of an inspected page.
pub fn signature(page: &PageInfo) -> Signature {
    let mut words: Vec<String> = Vec::new();
    for raw in page.text.split(|c: char| !c.is_alphanumeric()) {
        if words.len() >= MAX_SIGNATURE_WORDS {
            break;
        }
        if raw.chars().count() < MIN_WORD_CHARS || !raw.chars().all(char::is_alphabetic) {
            continue;
        }
        let word = raw.to_lowercase();
        if !words.contains(&word) {
            words.push(word);
        }
    }
    Signature {
        version: SIGNATURE_VERSION,
        width_pt: round_u32(page.size.width),
        height_pt: round_u32(page.size.height),
        words,
    }
}

/// How well `page` matches `template`: 0.0 (no match) to 1.0. Zero when the
/// versions differ, the sizes differ by more than [`SIZE_TOLERANCE_PT`] or
/// either has no words; otherwise the share of words in common (Jaccard).
pub fn score(page: &Signature, template: &Signature) -> f32 {
    if page.version != template.version
        || page.width_pt.abs_diff(template.width_pt) > SIZE_TOLERANCE_PT
        || page.height_pt.abs_diff(template.height_pt) > SIZE_TOLERANCE_PT
        || page.words.is_empty()
        || template.words.is_empty()
    {
        return 0.0;
    }
    let common = page
        .words
        .iter()
        .filter(|w| template.words.contains(w))
        .count();
    let union = page.words.len() + template.words.len() - common;
    ratio(common, union)
}

/// The best candidate scoring at least [`MATCH_THRESHOLD`]; the first one
/// wins a tie (pass candidates newest first).
pub fn best_match<'a, T>(
    page: &Signature,
    candidates: impl IntoIterator<Item = (T, &'a Signature)>,
) -> Option<(T, f32)> {
    let mut best: Option<(T, f32)> = None;
    for (candidate, template) in candidates {
        let s = score(page, template);
        if s >= MATCH_THRESHOLD && best.as_ref().is_none_or(|(_, b)| s > *b) {
            best = Some((candidate, s));
        }
    }
    best
}

fn ratio(part: usize, whole: usize) -> f32 {
    // Word counts are at most 2 * MAX_SIGNATURE_WORDS: exact in f32.
    let part = u16::try_from(part).unwrap_or(u16::MAX);
    let whole = u16::try_from(whole).unwrap_or(u16::MAX);
    if whole == 0 {
        0.0
    } else {
        f32::from(part) / f32::from(whole)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Size;

    fn page(text: &str, width: f64, height: f64) -> PageInfo {
        PageInfo {
            index: 0,
            size: Size::new(width, height),
            text: text.to_owned(),
            source_pixels: None,
        }
    }

    #[test]
    fn same_layout_other_numbers_matches() {
        let a = signature(&page(
            "Retourlabel Zalando Bestelnummer 123456 Afzender Postbus",
            595.3,
            841.9,
        ));
        let b = signature(&page(
            "Retourlabel Zalando Bestelnummer 987654 Afzender Postbus",
            595.0,
            842.0,
        ));
        assert_eq!(a.width_pt, 595);
        assert_eq!(
            a.words,
            [
                "retourlabel",
                "zalando",
                "bestelnummer",
                "afzender",
                "postbus"
            ]
        );
        assert!((score(&a, &b) - 1.0).abs() < f32::EPSILON);
        let found = best_match(&a, [("old", &b)]);
        assert_eq!(found.map(|(t, _)| t), Some("old"));
    }

    #[test]
    fn other_size_or_no_text_does_not_match() {
        let a = signature(&page("Retourlabel Zalando", 595.0, 842.0));
        let letter = signature(&page("Retourlabel Zalando", 612.0, 792.0));
        assert!(score(&a, &letter) < f32::EPSILON);
        let image = signature(&page("", 595.0, 842.0));
        assert!(score(&image, &image) < f32::EPSILON);
        assert!(best_match(&a, [(1, &letter)]).is_none());
    }
}
