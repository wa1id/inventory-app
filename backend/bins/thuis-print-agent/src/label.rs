//! What the agent will send to the printer: a ZPL check (the same rules as
//! the server) and a local test label that needs no server.

use chrono::{DateTime, TimeZone};

/// Labels are at most 1 MiB (a full 4×6 graphic is about 250 KB).
pub const MAX_ZPL_BYTES: usize = 1024 * 1024;

/// Refuses anything that is not one plain ZPL document: ASCII only, at most
/// 1 MiB, starting with `^XA` and ending with `^XZ`.
pub fn validate(zpl: &str) -> Result<(), String> {
    if zpl.len() > MAX_ZPL_BYTES {
        return Err(format!("the label is larger than {MAX_ZPL_BYTES} bytes"));
    }
    if !zpl.is_ascii() {
        return Err("the label has non-ASCII bytes".to_owned());
    }
    let trimmed = zpl.trim();
    if !trimmed.starts_with("^XA") || !trimmed.ends_with("^XZ") {
        return Err("the label does not start with ^XA and end with ^XZ".to_owned());
    }
    Ok(())
}

/// A test label made on this computer (`thuis-print-agent test`): a frame,
/// "Thuis", and when and where it was made. 812 × 1218 dots (4×6 inch at
/// 203 dpi).
pub fn local_test_label<Tz: TimeZone>(now: &DateTime<Tz>, host: &str) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let when = now.format("%-d %b %Y, %H:%M").to_string();
    let host: String = host
        .chars()
        .filter(|c| c.is_ascii_graphic() && !matches!(c, '^' | '~'))
        .take(40)
        .collect();
    format!(
        "^XA\n^CI28\n^PW812\n^LL1218\n^LH0,0\n\
         ^FO40,40^GB732,1138,8^FS\n\
         ^FO0,180^FB812,1,0,C^A0N,120,120^FDThuis^FS\n\
         ^FO100,360^GB612,4,4^FS\n\
         ^FO0,440^FB812,1,0,C^A0N,70,70^FDPrinter test^FS\n\
         ^FO0,560^FB812,1,0,C^A0N,45,45^FD{when}^FS\n\
         ^FO0,640^FB812,1,0,C^A0N,40,40^FD{host}^FS\n\
         ^FO80,800^FB652,3,10,C^A0N,40,40^FDPrinted by the print agent on this computer, without the server.^FS\n\
         ^PQ1\n^XZ\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn only_plain_zpl_documents_pass() {
        assert!(validate("^XA^FDx^FS^XZ").is_ok());
        assert!(validate("\n ^XA^FDx^FS^XZ\n").is_ok());
        assert!(validate("^XA^FDx^FS").is_err());
        assert!(validate("~JUF^XA^XZ").is_err());
        assert!(validate("^XA^FDé^FS^XZ").is_err());
        let big = format!("^XA{}^XZ", "0".repeat(MAX_ZPL_BYTES));
        assert!(validate(&big).is_err());
    }

    #[test]
    fn the_local_test_label_is_valid_and_safe() {
        let label = local_test_label(&Utc::now(), "zebra-pc^XZ~JUF");
        assert!(validate(&label).is_ok());
        assert!(label.contains("^FDzebra-pcXZJUF^FS"), "{label}");
        assert_eq!(label.matches("^XZ").count(), 1);
    }
}
