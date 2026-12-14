//! Guessing shop, order reference and tracking number from a label's text
//! (render.md, "Extracted fields"). Pure functions over the text that
//! `Renderer::inspect` returns; images have no text, so nothing is found.
//!
//! Deterministic patterns only, and never a wild guess: a number whose
//! format names its carrier (UPS `1Z`, PostNL `3S`, DHL `JVGL`/`JJD`, S10
//! numbers ending in `BE`) is trusted; an ambiguous one (DPD, GLS, FedEx,
//! Mondial Relay digits) needs the carrier's name on the page as well, or
//! a "tracking number:" label in front of it. `confidence` is 0.0-1.0; the
//! app pre-fills a field at 0.6 or more and otherwise only offers it.
//!
//! Carriers without their own [`Carrier`] value (Mondial Relay, Vinted Go,
//! Homerr) are [`Carrier::Other`]: the returns workstream stores the carrier
//! as one of a fixed list.

use serde::{Deserialize, Serialize};

/// What the text suggests. Every field is optional.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Fields {
    /// The shop the parcel goes back to.
    pub shop: Option<Guess>,
    /// The shop's order or return reference.
    pub order_ref: Option<Guess>,
    /// The parcel's tracking number.
    pub tracking: Option<Tracking>,
}

/// A guessed value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guess {
    /// The value as printed (trimmed).
    pub value: String,
    /// 0.0-1.0.
    pub confidence: f32,
}

/// A guessed tracking number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tracking {
    /// Upper case, spaces removed.
    pub number: String,
    /// The carrier, when the number's format or the text says.
    pub carrier: Option<Carrier>,
    /// 0.0-1.0.
    pub confidence: f32,
}

/// Parcel carriers seen on Belgian return labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Carrier {
    /// bpost.
    Bpost,
    /// PostNL.
    Postnl,
    /// DHL (Parcel, eCommerce and Express).
    Dhl,
    /// DPD.
    Dpd,
    /// GLS.
    Gls,
    /// UPS.
    Ups,
    /// FedEx.
    Fedex,
    /// Another carrier: a UPU S10 number from another post, Mondial Relay,
    /// Vinted Go, Homerr.
    Other,
}

/// Carrier names as printed on labels: (lower-case word or phrase, carrier).
const CARRIER_NAMES: &[(&str, Carrier)] = &[
    ("bpost", Carrier::Bpost),
    ("postnl", Carrier::Postnl),
    ("dhl", Carrier::Dhl),
    ("dpd", Carrier::Dpd),
    ("gls", Carrier::Gls),
    ("ups", Carrier::Ups),
    ("fedex", Carrier::Fedex),
    ("mondial relay", Carrier::Other),
    ("vinted go", Carrier::Other),
    ("homerr", Carrier::Other),
];

/// Words that introduce a tracking number.
const TRACKING_LABELS: &[&str] = &[
    "tracking",
    "trackingnummer",
    "trackingnumber",
    "track",
    "zendingnummer",
    "zendingsnummer",
    "pakketnummer",
    "sendungsnummer",
    "suivi",
    "expédition",
    "d'expédition",
];

/// Filler words between such a label and the number.
const TRACKING_FILLERS: &[&str] = &[
    "number",
    "no",
    "nr",
    "nummer",
    "code",
    "id",
    "&",
    "trace",
    "n°",
    "de",
    "du",
    "d'expédition",
];

/// Shops recognised by name: (lower-case word or phrase, display name).
const SHOPS: &[(&str, &str)] = &[
    ("zalando", "Zalando"),
    ("bol.com", "bol"),
    ("amazon", "Amazon"),
    ("coolblue", "Coolblue"),
    ("h&m", "H&M"),
    ("zara", "Zara"),
    ("asos", "ASOS"),
    ("decathlon", "Decathlon"),
    ("ikea", "IKEA"),
    ("mediamarkt", "MediaMarkt"),
    ("vinted", "Vinted"),
    ("about you", "ABOUT YOU"),
    ("aboutyou", "ABOUT YOU"),
    ("shein", "SHEIN"),
    ("temu", "Temu"),
    ("aliexpress", "AliExpress"),
    ("wehkamp", "Wehkamp"),
    ("vanden borre", "Vanden Borre"),
    ("torfs", "Torfs"),
    ("jbc", "JBC"),
    ("otto", "OTTO"),
    ("lidl", "Lidl"),
    ("hema", "HEMA"),
    ("primark", "Primark"),
    ("c&a", "C&A"),
    ("uniqlo", "Uniqlo"),
    ("nike", "Nike"),
    ("adidas", "adidas"),
];

/// Words that introduce an order reference.
const ORDER_LABELS: &[&str] = &[
    "bestelnummer",
    "bestelnr",
    "bestelling",
    "ordernummer",
    "ordernr",
    "order",
    "commande",
    "referentie",
    "reference",
    "retournummer",
    "retournr",
    "retourcode",
    "rma",
    "bestellnummer",
    "auftragsnummer",
    "order-id",
    "ordernumber",
];

/// Filler words between such a label and the value.
const ORDER_FILLERS: &[&str] = &["number", "no", "nr", "nummer", "id", "ref", "n°"];

/// Guesses the fields from a page's text.
pub fn extract_fields(text: &str) -> Fields {
    let lower = text.to_lowercase();
    let tracking = find_tracking(text, &lower);
    let order_ref = find_order_ref(text)
        .or_else(|| find_amazon_order(text))
        .filter(|g| {
            tracking
                .as_ref()
                .is_none_or(|t| !g.value.eq_ignore_ascii_case(&t.number))
        });
    Fields {
        shop: find_shop(&lower),
        order_ref,
        tracking,
    }
}

/// Words of lower-case text: runs of letters, digits and `&`.
fn words(lower: &str) -> Vec<&str> {
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '&'))
        .filter(|w| !w.is_empty())
        .collect()
}

/// Whether `needle` occurs in `lower` as a whole word (or, for a needle
/// with spaces or dots, as a phrase starting and ending at word edges).
fn mentions(lower: &str, words: &[&str], needle: &str) -> bool {
    if needle.chars().all(|c| c.is_alphanumeric() || c == '&') {
        return words.contains(&needle);
    }
    lower.match_indices(needle).any(|(at, _)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + needle.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// The carrier named on the page, when exactly one is.
fn named_carrier(lower: &str, words: &[&str]) -> Option<Carrier> {
    let mut named = CARRIER_NAMES
        .iter()
        .filter(|(needle, _)| mentions(lower, words, needle))
        .map(|(_, carrier)| *carrier);
    let first = named.next()?;
    named.all(|c| c == first).then_some(first)
}

fn find_shop(lower: &str) -> Option<Guess> {
    let words = words(lower);
    SHOPS.iter().find_map(|(needle, name)| {
        let found = mentions(lower, &words, needle);
        found.then(|| Guess {
            value: (*name).to_owned(),
            confidence: 0.8,
        })
    })
}

fn find_order_ref(text: &str) -> Option<Guess> {
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for (i, token) in tokens.iter().enumerate() {
            let word = token
                .trim_matches(|c: char| matches!(c, ':' | '#' | '.' | ','))
                .to_lowercase();
            if !ORDER_LABELS.contains(&word.as_str()) {
                continue;
            }
            let value = tokens[i + 1..]
                .iter()
                .map(|t| t.trim_matches(|c: char| matches!(c, ':' | '#' | ',' | '.' | ';')))
                .filter(|t| !t.is_empty())
                .find(|t| !ORDER_FILLERS.contains(&t.to_lowercase().as_str()));
            if let Some(value) = value.filter(|v| looks_like_reference(v)) {
                return Some(Guess {
                    value: value.to_owned(),
                    confidence: 0.7,
                });
            }
        }
    }
    None
}

/// Amazon's order numbers have their own shape: `123-1234567-1234567`.
fn find_amazon_order(text: &str) -> Option<Guess> {
    text.split(|c: char| c.is_whitespace() || matches!(c, ':' | '#' | ',' | ';' | '(' | ')'))
        .find(|t| {
            let groups: Vec<&str> = t.split('-').collect();
            groups.len() == 3
                && [3, 7, 7]
                    .iter()
                    .zip(&groups)
                    .all(|(len, g)| g.len() == *len && g.chars().all(|c| c.is_ascii_digit()))
        })
        .map(|t| Guess {
            value: t.to_owned(),
            confidence: 0.8,
        })
}

fn looks_like_reference(value: &str) -> bool {
    value.chars().count() >= 5
        && value.chars().any(|c| c.is_ascii_digit())
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '/')
}

/// Candidate strings: every token, and runs of up to six consecutive
/// tokens joined (numbers are often printed in groups).
fn candidates(text: &str) -> Vec<String> {
    let tokens: Vec<String> = text
        .split_whitespace()
        .map(|t| {
            t.chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_uppercase()
        })
        .filter(|t| !t.is_empty())
        .collect();
    let mut out = Vec::new();
    for start in 0..tokens.len() {
        let mut joined = String::new();
        for token in tokens.iter().skip(start).take(6) {
            joined.push_str(token);
            if joined.len() > 30 {
                break;
            }
            out.push(joined.clone());
        }
    }
    out
}

fn find_tracking(text: &str, lower: &str) -> Option<Tracking> {
    let words = words(lower);
    let mentions = |name: &str| mentions(lower, &words, name);
    let mut best: Option<Tracking> = None;
    let mut consider = |found: Tracking| {
        if best
            .as_ref()
            .is_none_or(|b| found.confidence > b.confidence)
        {
            best = Some(found);
        }
    };
    for candidate in candidates(text) {
        if let Some((carrier, confidence)) = classify(&candidate, &mentions) {
            consider(Tracking {
                number: candidate,
                carrier,
                confidence,
            });
        }
    }
    if let Some(number) = labelled_tracking(text) {
        // The label says it is a tracking number; the carrier is the one
        // the page names, if it names exactly one.
        let carrier = named_carrier(lower, &words);
        consider(Tracking {
            number,
            carrier,
            confidence: if carrier.is_some() { 0.65 } else { 0.55 },
        });
    }
    best
}

/// The value after a "tracking number:" style label: 8-35 letters and
/// digits (spaces between groups allowed), at least six of them digits.
fn labelled_tracking(text: &str) -> Option<String> {
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        for (i, token) in tokens.iter().enumerate() {
            let word = token
                .trim_matches(|c: char| matches!(c, ':' | '#' | '.' | ',' | '/'))
                .to_lowercase();
            if !TRACKING_LABELS.contains(&word.as_str()) {
                continue;
            }
            let rest: Vec<&str> = tokens[i + 1..]
                .iter()
                .map(|t| t.trim_matches(|c: char| matches!(c, ':' | '#' | ',' | '.' | ';' | '/')))
                .filter(|t| !t.is_empty())
                .skip_while(|t| {
                    let t = t.to_lowercase();
                    TRACKING_FILLERS.contains(&t.as_str()) || TRACKING_LABELS.contains(&t.as_str())
                })
                .collect();
            let mut number = String::new();
            for part in rest.iter().take(6) {
                if !part.chars().all(|c| c.is_ascii_alphanumeric()) {
                    break;
                }
                number.push_str(&part.to_ascii_uppercase());
            }
            let digits = number.chars().filter(char::is_ascii_digit).count();
            if (8..=35).contains(&number.len()) && digits >= 6 {
                return Some(number);
            }
        }
    }
    None
}

fn classify(s: &str, mentions: &dyn Fn(&str) -> bool) -> Option<(Option<Carrier>, f32)> {
    let digits = s.chars().all(|c| c.is_ascii_digit());
    let len = s.len();
    if len == 18 && s.starts_with("1Z") {
        return Some((Some(Carrier::Ups), 0.95));
    }
    if (13..=15).contains(&len)
        && s.starts_with("3S")
        && s[2..6].chars().all(|c| c.is_ascii_alphabetic())
        && s[6..].chars().all(|c| c.is_ascii_digit())
    {
        return Some((Some(Carrier::Postnl), 0.9));
    }
    if (16..=24).contains(&len)
        && s.starts_with("JVGL")
        && s[4..].chars().all(|c| c.is_ascii_digit())
    {
        return Some((Some(Carrier::Dhl), 0.9));
    }
    if (13..=24).contains(&len)
        && s.starts_with("JJD")
        && s[3..].chars().all(|c| c.is_ascii_digit())
    {
        return Some((Some(Carrier::Dhl), 0.85));
    }
    if len == 13
        && s[..2].chars().all(|c| c.is_ascii_alphabetic())
        && s[2..11].chars().all(|c| c.is_ascii_digit())
        && s[11..].chars().all(|c| c.is_ascii_alphabetic())
    {
        let carrier = if s.ends_with("BE") {
            Carrier::Bpost
        } else {
            Carrier::Other
        };
        let confidence = if carrier == Carrier::Bpost { 0.9 } else { 0.6 };
        return Some((Some(carrier), confidence));
    }
    if digits && len == 24 && s.starts_with("32") {
        return Some((Some(Carrier::Bpost), 0.85));
    }
    if digits && len == 14 {
        let confidence = if mentions("dpd") { 0.8 } else { 0.5 };
        return Some((Some(Carrier::Dpd), confidence));
    }
    if digits && len == 12 && mentions("fedex") {
        return Some((Some(Carrier::Fedex), 0.75));
    }
    if digits && (len == 11 || len == 12) {
        let confidence = if mentions("gls") { 0.75 } else { 0.4 };
        return Some((Some(Carrier::Gls), confidence));
    }
    if digits && len == 10 && mentions("dhl") {
        return Some((Some(Carrier::Dhl), 0.7));
    }
    // Mondial Relay's shipment number (8 digits) is only trusted next to
    // its name, and is then only offered.
    if digits && len == 8 && mentions("mondial relay") {
        return Some((Some(Carrier::Other), 0.55));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_postnl_return_label() {
        let text = "RETOUR\nZalando SE\nBestelnummer: 10203040506\n3S ABCD 1234567\nPostNL";
        let fields = extract_fields(text);
        assert_eq!(fields.shop.unwrap().value, "Zalando");
        assert_eq!(fields.order_ref.unwrap().value, "10203040506");
        let tracking = fields.tracking.unwrap();
        assert_eq!(tracking.number, "3SABCD1234567");
        assert_eq!(tracking.carrier, Some(Carrier::Postnl));
    }

    #[test]
    fn finds_ups_and_bpost() {
        let ups = extract_fields("Return to sender 1Z 999 AA1 01 2345 6784");
        assert_eq!(ups.tracking.unwrap().carrier, Some(Carrier::Ups));
        let bpost = extract_fields("bpost CD123456789BE");
        let tracking = bpost.tracking.unwrap();
        assert_eq!(tracking.number, "CD123456789BE");
        assert_eq!(tracking.carrier, Some(Carrier::Bpost));
    }

    #[test]
    fn carriers_without_a_number_format_need_their_name_or_a_label() {
        // Mondial Relay: 8 digits labelled as the shipment number next to
        // the name are filled in; next to the name alone, only offered.
        let mondial = extract_fields("Mondial Relay\nN° d'expédition 12345678\nVinted");
        assert_eq!(mondial.shop.unwrap().value, "Vinted");
        let tracking = mondial.tracking.unwrap();
        assert_eq!(tracking.number, "12345678");
        assert_eq!(tracking.carrier, Some(Carrier::Other));
        assert!(tracking.confidence >= 0.6 && tracking.confidence < 0.7);
        let bare = extract_fields("Mondial Relay\n12345678").tracking.unwrap();
        assert_eq!(bare.carrier, Some(Carrier::Other));
        assert!(bare.confidence < 0.6);
        // Eight digits alone are nothing.
        assert_eq!(extract_fields("Klantnummer 12345678").tracking, None);
        // Vinted Go and Homerr: a labelled number, carrier Other.
        let vinted_go = extract_fields("Vinted Go\nTracking number: VG 1234 5678 9012");
        let tracking = vinted_go.tracking.unwrap();
        assert_eq!(tracking.number, "VG123456789012");
        assert_eq!(tracking.carrier, Some(Carrier::Other));
        assert!(tracking.confidence >= 0.6);
        let homerr = extract_fields("Homerr\nTrack & Trace: 4012345678901");
        let tracking = homerr.tracking.unwrap();
        assert_eq!(tracking.number, "4012345678901");
        assert_eq!(tracking.carrier, Some(Carrier::Other));
        // A labelled number on a page naming no carrier: offered only.
        let unknown = extract_fields("Tracking: AB12345678CD9");
        let tracking = unknown.tracking.unwrap();
        assert_eq!(tracking.carrier, None);
        assert!(tracking.confidence < 0.6);
    }

    #[test]
    fn ambiguous_digits_need_the_carrier_named_as_a_word() {
        let dpd = extract_fields("DPD Predict\n0123 4567 8901 23");
        let tracking = dpd.tracking.unwrap();
        assert_eq!(tracking.carrier, Some(Carrier::Dpd));
        assert!(tracking.confidence >= 0.8);
        let gls = extract_fields("GLS ParcelShop Return\n12345678901");
        let tracking = gls.tracking.unwrap();
        assert_eq!(tracking.carrier, Some(Carrier::Gls));
        assert!(tracking.confidence >= 0.7);
        // "groups" is not UPS, "dpdx" is not DPD.
        let vague = extract_fields("groups dpdx 01234567890123");
        assert!(vague.tracking.unwrap().confidence < 0.6);
    }

    #[test]
    fn shops_and_order_numbers() {
        let amazon = extract_fields("Amazon.com.be retour\nBestelling 302-1234567-7654321");
        assert_eq!(amazon.shop.unwrap().value, "Amazon");
        assert_eq!(amazon.order_ref.unwrap().value, "302-1234567-7654321");
        // Amazon's order shape alone, without a label.
        let bare = extract_fields("Return 171-7654321-1234567 to Amazon EU");
        assert_eq!(bare.order_ref.unwrap().value, "171-7654321-1234567");
        let bol = extract_fields("Retourneren bij bol.com, ordernummer A1B2C3D4E5");
        assert_eq!(bol.shop.unwrap().value, "bol");
        assert_eq!(bol.order_ref.unwrap().value, "A1B2C3D4E5");
        let hm = extract_fields("H&M Hennes & Mauritz\nOrder number: 12345678");
        assert_eq!(hm.shop.unwrap().value, "H&M");
        assert_eq!(hm.order_ref.unwrap().value, "12345678");
        let coolblue = extract_fields("Coolblue retourlabel\nBestelnummer: 87654321");
        assert_eq!(coolblue.shop.unwrap().value, "Coolblue");
        // Shop names inside other words do not count.
        assert_eq!(extract_fields("Hamazonia transaction").shop, None);
    }

    #[test]
    fn empty_text_finds_nothing() {
        assert_eq!(extract_fields(""), Fields::default());
        assert_eq!(extract_fields("Hello world"), Fields::default());
    }
}
