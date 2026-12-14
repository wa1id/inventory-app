//! The worker's image side: PNG and JPEG previews and labels. Decoding a
//! photo takes up to a few hundred megabytes (a 50 MP picture is 200 MB as
//! RGBA), so it happens in the child process, under its memory limit and
//! first in line for the OOM killer, never in the server
//! ([`crate::worker`]). Only the header-only work (the page size for
//! inspect and suggest) stays in the parent.

use crate::error::RenderError;
use crate::geometry::Crop;
use crate::protocol::{Request, Response};
use crate::raster;

/// Whether `bytes` start like a PNG or a JPEG (what the worker answers
/// without pdfium).
pub(crate) fn is_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// Answers one request on an image: the response header and its payload.
pub(crate) fn handle(request: &Request, bytes: &[u8]) -> (Response, Vec<u8>) {
    match run(request, bytes) {
        Ok(answer) => answer,
        Err(error) => (
            Response::Failed {
                error: error.into(),
            },
            Vec::new(),
        ),
    }
}

fn only_page(page_index: u32) -> Result<(), RenderError> {
    if page_index == 0 {
        Ok(())
    } else {
        Err(RenderError::NoSuchPage {
            page_index,
            pages: 1,
        })
    }
}

fn run(request: &Request, bytes: &[u8]) -> Result<(Response, Vec<u8>), RenderError> {
    match *request {
        Request::Preview { page_index, max_px } => {
            only_page(page_index)?;
            let decoded = raster::decode(bytes)?;
            let (png, width_px, height_px, pixels_per_point) =
                raster::image_preview(decoded, max_px)?;
            Ok((
                Response::Preview {
                    width_px,
                    height_px,
                    pixels_per_point,
                },
                png,
            ))
        }
        Request::Label {
            page_index,
            rect,
            rotation,
        } => {
            let crop = Crop::new(page_index, rect, rotation)?;
            only_page(page_index)?;
            let decoded = raster::decode(bytes)?;
            let page = decoded.page_size();
            crop.check_page(page)?;
            let gray = raster::to_gray(decoded.image);
            let dots = raster::sample_label(&gray, &crop);
            drop(gray);
            Ok((
                Response::Label {
                    page_width: page.width,
                    page_height: page.height,
                },
                raster::pack(&dots),
            ))
        }
        // The parent reads an image's size from its header itself.
        Request::Inspect | Request::Suggest { .. } => Err(RenderError::Internal(
            "images are inspected without a worker".to_owned(),
        )),
    }
}
