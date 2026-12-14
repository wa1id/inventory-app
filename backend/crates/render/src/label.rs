//! The rendered label: 812 x 1218 one-bit dots, packed exactly as the
//! printing ZPL encoder expects, plus a PNG of the same dots
//! (render.md, "LabelBitmap and the print path").

use std::io::Cursor;

use bytes::Bytes;
use image::ImageEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};

use crate::Warning;
use crate::error::RenderError;
use crate::limits::{
    BLANK_MAX_BLACK_DOTS, BYTES_PER_ROW, LABEL_HEIGHT_DOTS, LABEL_WIDTH_DOTS, PACKED_LEN, THRESHOLD,
};

/// Padding bits at the end of each packed row (812 is not a multiple of 8).
const PAD_MASK: u8 = 0b0000_1111;

/// One label, ready to print.
///
/// * `packed`: 1218 rows of 102 bytes, most significant bit first, a set
///   bit is a black dot; the last 4 bits of each row are 0. This is
///   `thuis_kernel::printing::zpl::Bitmap`'s layout byte for byte.
/// * `png`: 8-bit grayscale PNG, 812 x 1218, only the values 0 (black) and
///   255 (white). Decoding it with `printing::raster::image_to_bitmap`
///   gives back exactly `packed`, so printing it through
///   `printing::Source::Image` prints these dots.
#[derive(Debug, Clone, PartialEq)]
pub struct LabelBitmap {
    packed: Vec<u8>,
    png: Bytes,
    scale_percent: f64,
    warnings: Vec<Warning>,
    black_dots: u32,
}

impl LabelBitmap {
    /// From packed rows ([`PACKED_LEN`] bytes). Clears the padding bits,
    /// counts black dots, adds [`Warning::Blank`] when there are fewer than
    /// [`BLANK_MAX_BLACK_DOTS`], and encodes the PNG.
    pub fn from_packed(
        mut packed: Vec<u8>,
        scale_percent: f64,
        mut warnings: Vec<Warning>,
    ) -> Result<Self, RenderError> {
        if packed.len() != PACKED_LEN {
            return Err(RenderError::Internal(format!(
                "a label has {PACKED_LEN} packed bytes, not {}",
                packed.len()
            )));
        }
        for row in packed.chunks_exact_mut(BYTES_PER_ROW) {
            if let Some(last) = row.last_mut() {
                *last &= !PAD_MASK;
            }
        }
        let black_dots = packed.iter().map(|b| b.count_ones()).sum::<u32>();
        if black_dots < BLANK_MAX_BLACK_DOTS && !warnings.contains(&Warning::Blank) {
            warnings.push(Warning::Blank);
        }
        let png = encode_png(&packed)?;
        Ok(Self {
            packed,
            png,
            scale_percent,
            warnings,
            black_dots,
        })
    }

    /// From 812 x 1218 gray values (row by row): black where the value is
    /// below [`THRESHOLD`], no dithering.
    pub fn from_gray(
        gray: &[u8],
        scale_percent: f64,
        warnings: Vec<Warning>,
    ) -> Result<Self, RenderError> {
        let width = LABEL_WIDTH_DOTS as usize;
        if gray.len() != width * LABEL_HEIGHT_DOTS as usize {
            return Err(RenderError::Internal(format!(
                "a label has {} gray values, not {}",
                width * LABEL_HEIGHT_DOTS as usize,
                gray.len()
            )));
        }
        let mut packed = vec![0_u8; PACKED_LEN];
        for (y, row) in gray.chunks_exact(width).enumerate() {
            let out = &mut packed[y * BYTES_PER_ROW..(y + 1) * BYTES_PER_ROW];
            for (x, value) in row.iter().enumerate() {
                if *value < THRESHOLD {
                    out[x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        Self::from_packed(packed, scale_percent, warnings)
    }

    /// The packed rows (see the type's documentation).
    pub fn packed(&self) -> &[u8] {
        &self.packed
    }

    /// The PNG of the same dots.
    pub fn png(&self) -> &Bytes {
        &self.png
    }

    /// The frame's scale (100 = actual size).
    pub fn scale_percent(&self) -> f64 {
        self.scale_percent
    }

    /// Warnings for the person, in the order found.
    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    /// Black dots on the label.
    pub fn black_dots(&self) -> u32 {
        self.black_dots
    }

    /// Whether dot `(x, y)` is black (false outside the label).
    pub fn is_black(&self, x: u32, y: u32) -> bool {
        if x >= LABEL_WIDTH_DOTS || y >= LABEL_HEIGHT_DOTS {
            return false;
        }
        let (x, y) = (x as usize, y as usize);
        self.packed
            .get(y * BYTES_PER_ROW + x / 8)
            .is_some_and(|b| b & (0x80 >> (x % 8)) != 0)
    }
}

fn encode_png(packed: &[u8]) -> Result<Bytes, RenderError> {
    let width = LABEL_WIDTH_DOTS as usize;
    let mut gray = Vec::with_capacity(width * LABEL_HEIGHT_DOTS as usize);
    for row in packed.chunks_exact(BYTES_PER_ROW) {
        for x in 0..width {
            let black = row[x / 8] & (0x80 >> (x % 8)) != 0;
            gray.push(if black { 0 } else { 255 });
        }
    }
    let mut out = Cursor::new(Vec::new());
    PngEncoder::new_with_quality(&mut out, CompressionType::Best, FilterType::Adaptive)
        .write_image(
            &gray,
            LABEL_WIDTH_DOTS,
            LABEL_HEIGHT_DOTS,
            image::ExtendedColorType::L8,
        )
        .map_err(|err| RenderError::Internal(format!("PNG encoding failed: {err}")))?;
    Ok(Bytes::from(out.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_msb_first_and_clears_padding() {
        let mut gray = vec![255_u8; (LABEL_WIDTH_DOTS * LABEL_HEIGHT_DOTS) as usize];
        // Dot (0, 0) and (811, 1217) black; a 20 x 20 block for "not blank".
        gray[0] = 0;
        let last = gray.len() - 1;
        gray[last] = 10;
        for y in 100..120 {
            for x in 100..120 {
                gray[y * LABEL_WIDTH_DOTS as usize + x] = 0;
            }
        }
        let label = LabelBitmap::from_gray(&gray, 100.0, Vec::new()).unwrap();
        assert_eq!(label.packed().len(), PACKED_LEN);
        assert_eq!(label.packed()[0], 0x80);
        assert!(label.is_black(811, 1217));
        assert!(!label.is_black(812, 0));
        assert_eq!(label.black_dots(), 402);
        assert!(label.warnings().is_empty());
        assert!(label.png().starts_with(b"\x89PNG"));

        let mut packed = label.packed().to_vec();
        packed[BYTES_PER_ROW - 1] = 0xFF;
        let cleaned = LabelBitmap::from_packed(packed, 100.0, Vec::new()).unwrap();
        assert_eq!(cleaned.packed()[BYTES_PER_ROW - 1], 0xF0);
    }

    #[test]
    fn a_white_label_is_blank() {
        let label = LabelBitmap::from_packed(vec![0; PACKED_LEN], 100.0, Vec::new()).unwrap();
        assert_eq!(label.warnings(), &[Warning::Blank]);
        assert!(LabelBitmap::from_packed(vec![0; 10], 100.0, Vec::new()).is_err());
    }

    #[test]
    fn png_decodes_to_the_same_dots() {
        let mut packed = vec![0_u8; PACKED_LEN];
        for (i, byte) in packed.iter_mut().enumerate() {
            *byte = if i % 3 == 0 { 0xA5 } else { 0 };
        }
        let label = LabelBitmap::from_packed(packed, 100.0, Vec::new()).unwrap();
        let decoded = image::load_from_memory(label.png()).unwrap().to_luma8();
        assert_eq!(decoded.dimensions(), (LABEL_WIDTH_DOTS, LABEL_HEIGHT_DOTS));
        for (x, y, pixel) in decoded.enumerate_pixels() {
            assert_eq!(pixel.0[0] < THRESHOLD, label.is_black(x, y), "({x}, {y})");
        }
    }
}
