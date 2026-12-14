//! QR codes for invite links: SVG for the console, text for the terminal.

use qrcode::render::{svg, unicode};
use qrcode::{EcLevel, QrCode};

use crate::error::{Error, Result};

fn code(data: &str) -> Result<QrCode> {
    QrCode::with_error_correction_level(data.as_bytes(), EcLevel::M)
        .map_err(|e| Error::internal(format!("QR code: {e}")))
}

/// An SVG image of a QR code for `data` (black on white, with a quiet zone).
pub fn svg(data: &str) -> Result<String> {
    Ok(code(data)?
        .render::<svg::Color<'_>>()
        .min_dimensions(240, 240)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .quiet_zone(true)
        .build())
}

/// A QR code drawn with Unicode half blocks, for printing in a terminal.
pub fn terminal(data: &str) -> Result<String> {
    Ok(code(data)?
        .render::<unicode::Dense1x2>()
        .dark_color(unicode::Dense1x2::Light)
        .light_color(unicode::Dense1x2::Dark)
        .quiet_zone(true)
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_svg_and_text() {
        let url =
            "https://thuis.example/invite/thuis_i_0123456789abcdefghijklmnopqrstuvwxyzABCDEFG";
        let image = svg(url).unwrap();
        assert!(image.starts_with("<?xml"));
        assert!(image.contains("<svg"));
        assert!(!terminal(url).unwrap().is_empty());
    }
}
