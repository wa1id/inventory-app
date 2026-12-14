//! ZPL II for the Zebra GK420d: a direct-thermal printer at 203 dpi, loaded
//! with 4×6 in labels (812 × 1218 dots).
//!
//! Every label is one `^GF` graphic (an exact 1-bit image) or, for the test
//! label, a few text and box commands. The hex is uncompressed: about 250 KB
//! for a full label, well inside the 1 MB limit, and nothing here depends on
//! the printer's compression scheme, which could not be checked on the
//! printer when this was written.
//!
//! ```text
//! ^XA
//! ^MTD                                       direct thermal media
//! ^PW812                                     print width, dots
//! ^LL1218                                    label length, dots
//! ^LH0,0                                     label home
//! ^FO0,0^GFA,124236,124236,102,<hex>^FS      812 dots = 102 bytes per row
//! ^PQ1                                       copies
//! ^XZ
//! ```

use std::fmt::Write as _;

use chrono::{DateTime, Utc};
use chrono_tz::Europe::Brussels;

use crate::error::{Error, Result};

/// Dots per inch of the GK420d.
pub const DPI: u32 = 203;
/// Width of a 4 in label, in dots.
pub const LABEL_WIDTH: u32 = 812;
/// Length of a 6 in label, in dots.
pub const LABEL_HEIGHT: u32 = 1218;
/// Largest ZPL document a job may carry (the agent refuses bigger ones too).
pub const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;
/// Most copies one job may print.
pub const MAX_COPIES: u8 = 5;

/// A 1-bit image: each dot is black or white. Rows are packed eight dots per
/// byte, most significant bit first, a set bit is a black dot (as `^GF`
/// expects), and the end of each row is padded with white.
#[derive(Clone, PartialEq, Eq)]
pub struct Bitmap {
    width: u32,
    height: u32,
    bytes_per_row: usize,
    bits: Vec<u8>,
}

impl std::fmt::Debug for Bitmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bitmap")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("black", &self.black_count())
            .finish()
    }
}

impl Bitmap {
    /// An all-white bitmap.
    pub fn white(width: u32, height: u32) -> Self {
        let bytes_per_row = (width as usize).div_ceil(8);
        Self {
            width,
            height,
            bytes_per_row,
            bits: vec![0; bytes_per_row * height as usize],
        }
    }

    /// Width in dots.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in dots.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Bytes per packed row (`ceil(width / 8)`).
    pub fn bytes_per_row(&self) -> usize {
        self.bytes_per_row
    }

    /// The packed rows.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bits
    }

    /// Paints the dot at `(x, y)`. Outside the bitmap: nothing happens.
    pub fn set(&mut self, x: u32, y: u32, black: bool) {
        if x >= self.width || y >= self.height {
            return;
        }
        let index = y as usize * self.bytes_per_row + x as usize / 8;
        let mask = 0x80u8 >> (x % 8);
        if let Some(byte) = self.bits.get_mut(index) {
            if black {
                *byte |= mask;
            } else {
                *byte &= !mask;
            }
        }
    }

    /// Whether the dot at `(x, y)` is black (false outside the bitmap).
    pub fn is_black(&self, x: u32, y: u32) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let index = y as usize * self.bytes_per_row + x as usize / 8;
        self.bits
            .get(index)
            .is_some_and(|byte| byte & (0x80u8 >> (x % 8)) != 0)
    }

    /// Number of black dots.
    pub fn black_count(&self) -> usize {
        self.bits.iter().map(|b| b.count_ones() as usize).sum()
    }
}

/// 1..=[`MAX_COPIES`], or 422.
pub fn check_copies(copies: u8) -> Result<()> {
    if (1..=MAX_COPIES).contains(&copies) {
        Ok(())
    } else {
        Err(Error::invalid(format!(
            "copies must be between 1 and {MAX_COPIES}"
        )))
    }
}

/// The ZPL for a full 4×6 label showing `bitmap` (exactly
/// [`LABEL_WIDTH`] × [`LABEL_HEIGHT`] dots), printed `copies` times.
pub fn graphic_label(bitmap: &Bitmap, copies: u8) -> Result<String> {
    check_copies(copies)?;
    if (bitmap.width, bitmap.height) != (LABEL_WIDTH, LABEL_HEIGHT) {
        return Err(Error::internal(format!(
            "a label bitmap must be {LABEL_WIDTH}x{LABEL_HEIGHT}, not {}x{}",
            bitmap.width, bitmap.height
        )));
    }
    let total = bitmap.bits.len();
    let mut zpl = String::with_capacity(total * 2 + 128);
    header(&mut zpl);
    // Infallible: writing to a String.
    let _ = write!(zpl, "^FO0,0^GFA,{total},{total},{},", bitmap.bytes_per_row);
    push_hex(&mut zpl, &bitmap.bits);
    zpl.push_str("^FS\n");
    footer(&mut zpl, copies);
    Ok(zpl)
}

/// A label to check that the printer works: a frame, "Thuis", the words
/// "test label" and the date and time in Brussels, in the person's language
/// (`nl` or `en`).
pub fn test_label(now: DateTime<Utc>, locale: &str, copies: u8) -> Result<String> {
    check_copies(copies)?;
    let local = now.with_timezone(&Brussels);
    let (title, when, line) = if locale == "en" {
        (
            "Test label",
            local.format("%-d %b %Y, %H:%M").to_string(),
            "If you can read this, printing works.",
        )
    } else {
        (
            "Testetiket",
            local.format("%d-%m-%Y %H:%M").to_string(),
            "Als je dit kunt lezen, werkt printen.",
        )
    };
    let mut zpl = String::with_capacity(512);
    header(&mut zpl);
    zpl.push_str("^CI28\n");
    zpl.push_str("^FO40,40^GB732,1138,8^FS\n");
    zpl.push_str("^FO90,110^A0N,120,120^FDThuis^FS\n");
    let _ = writeln!(zpl, "^FO90,280^A0N,64,64^FD{}^FS", field_text(title));
    let _ = writeln!(zpl, "^FO90,380^A0N,48,48^FD{}^FS", field_text(&when));
    zpl.push_str("^FO90,480^GB632,0,4^FS\n");
    let _ = writeln!(
        zpl,
        "^FO90,540^FB632,4,10,L,0^A0N,44,44^FD{}^FS",
        field_text(line)
    );
    footer(&mut zpl, copies);
    Ok(zpl)
}

/// Checks a ZPL document before it is stored or sent: at most
/// [`MAX_PAYLOAD_BYTES`], ASCII only, and one `^XA ... ^XZ` format
/// (surrounding whitespace allowed).
pub fn validate(zpl: &[u8]) -> Result<()> {
    if zpl.len() > MAX_PAYLOAD_BYTES {
        return Err(Error::invalid("the label is larger than 1 MB"));
    }
    if !zpl.is_ascii() {
        return Err(Error::invalid("printer commands must be plain ASCII"));
    }
    let trimmed = zpl.trim_ascii();
    if !trimmed.starts_with(b"^XA") || !trimmed.ends_with(b"^XZ") {
        return Err(Error::invalid(
            "printer commands must start with ^XA and end with ^XZ",
        ));
    }
    Ok(())
}

fn header(zpl: &mut String) {
    let _ = write!(
        zpl,
        "^XA\n^MTD\n^PW{LABEL_WIDTH}\n^LL{LABEL_HEIGHT}\n^LH0,0\n"
    );
}

fn footer(zpl: &mut String, copies: u8) {
    let _ = write!(zpl, "^PQ{copies}\n^XZ\n");
}

fn push_hex(out: &mut String, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0F)]));
    }
}

/// Text for `^FD`: the command prefixes `^` and `~` are dropped so text can
/// never become a command.
fn field_text(text: &str) -> String {
    text.chars().filter(|c| !matches!(c, '^' | '~')).collect()
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    /// The exact text before the hex data of a full label.
    const GOLDEN_HEADER: &str = "^XA\n^MTD\n^PW812\n^LL1218\n^LH0,0\n^FO0,0^GFA,124236,124236,102,";

    #[test]
    fn a_full_label_has_the_exact_header_byte_counts_and_rows() {
        let mut bitmap = Bitmap::white(LABEL_WIDTH, LABEL_HEIGHT);
        assert_eq!(bitmap.bytes_per_row(), 102);
        assert_eq!(bitmap.as_bytes().len(), 124_236);
        // Top-left dot, the last real dot of the first row, bottom-right dot.
        bitmap.set(0, 0, true);
        bitmap.set(811, 0, true);
        bitmap.set(811, 1217, true);

        let zpl = graphic_label(&bitmap, 2).unwrap();
        assert!(zpl.starts_with(GOLDEN_HEADER), "{}", &zpl[..80]);
        assert!(
            zpl.ends_with("^FS\n^PQ2\n^XZ\n"),
            "{}",
            &zpl[zpl.len() - 40..]
        );

        let hex = &zpl[GOLDEN_HEADER.len()..zpl.len() - "^FS\n^PQ2\n^XZ\n".len()];
        assert_eq!(hex.len(), 124_236 * 2);
        assert!(
            hex.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
        );
        // Row 0: 0x80 at byte 0; dot 811 is bit 3 of byte 101 (0x10); the
        // last four bits of each row are white padding.
        let row = |y: usize| &hex[y * 204..(y + 1) * 204];
        assert_eq!(&row(0)[..2], "80");
        assert_eq!(&row(0)[202..], "10");
        assert_eq!(row(1), "0".repeat(204));
        assert_eq!(&row(1217)[202..], "10");
        assert_eq!(
            zpl.len(),
            GOLDEN_HEADER.len() + 248_472 + "^FS\n^PQ2\n^XZ\n".len()
        );
        validate(zpl.as_bytes()).unwrap();
    }

    #[test]
    fn bitmaps_pack_msb_first_and_ignore_dots_outside() {
        let mut b = Bitmap::white(10, 2);
        assert_eq!(b.bytes_per_row(), 2);
        b.set(0, 0, true);
        b.set(9, 1, true);
        b.set(10, 0, true);
        b.set(0, 2, true);
        assert_eq!(b.as_bytes(), &[0x80, 0x00, 0x00, 0x40]);
        assert!(b.is_black(9, 1) && !b.is_black(8, 1) && !b.is_black(10, 0));
        b.set(0, 0, false);
        assert_eq!(b.black_count(), 1);
    }

    #[test]
    fn labels_have_the_right_size_and_copies() {
        let wrong = Bitmap::white(800, 1200);
        assert!(matches!(graphic_label(&wrong, 1), Err(Error::Internal(_))));
        let ok = Bitmap::white(LABEL_WIDTH, LABEL_HEIGHT);
        assert!(matches!(graphic_label(&ok, 0), Err(Error::Invalid(_))));
        assert!(matches!(graphic_label(&ok, 6), Err(Error::Invalid(_))));
        assert!(graphic_label(&ok, 5).unwrap().ends_with("^PQ5\n^XZ\n"));
    }

    #[test]
    fn the_test_label_shows_the_brussels_time_in_the_persons_language() {
        // 13 December 2026, 16:45 UTC = 17:45 in Brussels (CET).
        let now = Utc.with_ymd_and_hms(2026, 12, 13, 16, 45, 0).unwrap();
        let nl = test_label(now, "nl", 1).unwrap();
        assert!(nl.starts_with("^XA\n^MTD\n^PW812\n^LL1218\n^LH0,0\n^CI28\n"));
        assert!(nl.contains("^FDTestetiket^FS"));
        assert!(nl.contains("^FD13-12-2026 17:45^FS"));
        assert!(nl.contains("^GB732,1138,8^FS"));
        assert!(nl.ends_with("^PQ1\n^XZ\n"));
        validate(nl.as_bytes()).unwrap();

        // Summer time: 12:00 UTC = 14:00 in Brussels (CEST).
        let summer = Utc.with_ymd_and_hms(2026, 7, 1, 12, 0, 0).unwrap();
        let en = test_label(summer, "en", 3).unwrap();
        assert!(en.contains("^FDTest label^FS"));
        assert!(en.contains("^FD1 Jul 2026, 14:00^FS"));
        assert!(en.ends_with("^PQ3\n^XZ\n"));
    }

    #[test]
    fn validation_wants_one_ascii_format_of_at_most_a_megabyte() {
        validate(b"^XA^FO50,50^A0N,50,50^FDThuis^FS^XZ").unwrap();
        validate(b"\n ^XA^XZ\r\n").unwrap();
        assert!(validate(b"^XA^FDno end^FS").is_err());
        assert!(validate(b"~JC^XA^XZ").is_err());
        assert!(validate("^XA^FDcafé^FS^XZ".as_bytes()).is_err());
        let mut big = b"^XA".to_vec();
        big.resize(MAX_PAYLOAD_BYTES - 3, b' ');
        big.extend_from_slice(b"^XZ");
        validate(&big).unwrap();
        big.insert(3, b' ');
        assert!(validate(&big).is_err());
    }

    #[test]
    fn field_text_cannot_inject_commands() {
        assert_eq!(field_text("a^XZ~JUF b"), "aXZJUF b");
    }
}
