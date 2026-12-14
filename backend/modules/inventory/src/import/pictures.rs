//! Where the command-line imports find photo bytes: a directory the
//! operator filled, the Worker (household photos, or a phone account's
//! photos), or a mirror of R2. Secrets stay in [`Zeroizing`] buffers and
//! never appear in errors.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

use image::ImageFormat;
use image::codecs::jpeg::JpegEncoder;
use zeroize::Zeroizing;

/// The full picture or the thumbnail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The full picture.
    Full,
    /// The thumbnail.
    Thumb,
}

impl Kind {
    fn query(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Thumb => "thumb",
        }
    }
}

/// Longest wait for one download.
const TIMEOUT: Duration = Duration::from_secs(60);
/// Largest photo download.
pub const MAX_PHOTO_BYTES: u64 = 10 * 1024 * 1024;
/// Largest backup download (the Worker's own limit).
pub const MAX_BACKUP_BYTES: u64 = 32 * 1024 * 1024;
/// Thumbnails made for phone backups: longest side.
pub const THUMB_SIDE: u32 = 320;

/// A source of photo bytes.
pub enum Pictures {
    /// No source: rows only.
    None,
    /// `<dir>/<id>.webp` and `<dir>/<id>-thumb.webp` (`.jpg`, `.jpeg`, `.png`
    /// too).
    Dir(PathBuf),
    /// `GET <origin>/v1/household/photos/<id>?kind=full|thumb`.
    HouseholdWorker {
        /// HTTP client.
        client: reqwest::Client,
        /// The Worker's origin.
        origin: String,
        /// The household photo secret.
        secret: Zeroizing<String>,
    },
    /// `GET <origin>/v1/photos/<id>` with the recovery code (no thumbnails).
    PhoneWorker {
        /// HTTP client.
        client: reqwest::Client,
        /// The Worker's origin.
        origin: String,
        /// The recovery code.
        code: Zeroizing<String>,
        /// The app key (`x-inventory-key`), when the Worker wants one.
        app_key: Option<Zeroizing<String>>,
    },
    /// `<dir>/photos/<account>/<id>.jpg` (no thumbnails).
    PhoneMirror(PathBuf),
}

impl std::fmt::Debug for Pictures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let what = match self {
            Self::None => "none",
            Self::Dir(_) => "directory",
            Self::HouseholdWorker { .. } => "household worker",
            Self::PhoneWorker { .. } => "phone worker",
            Self::PhoneMirror(_) => "phone mirror",
        };
        f.debug_tuple("Pictures").field(&what).finish()
    }
}

/// An HTTP client for the Worker.
pub fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(TIMEOUT)
        .user_agent("thuis-import")
        .build()
        .map_err(|e| format!("cannot make an HTTP client: {e}"))
}

/// A Worker origin without the trailing slash; `https://` or `http://`.
pub fn origin(raw: &str) -> Result<String, String> {
    let o = raw.trim().trim_end_matches('/');
    if o.starts_with("https://") || o.starts_with("http://") {
        Ok(o.to_owned())
    } else {
        Err(
            "the Worker origin must start with https:// (or http:// for a local test server)"
                .into(),
        )
    }
}

/// A photo id that is safe in a path or URL (today's ids: UUIDs).
fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

async fn read_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

/// Downloads `url` (at most `max` bytes); `None` on 404.
pub async fn download(
    request: reqwest::RequestBuilder,
    max: u64,
) -> Result<Option<(Vec<u8>, reqwest::header::HeaderMap)>, String> {
    let mut response = request
        .send()
        .await
        .map_err(|e| format!("the Worker did not answer: {}", e.without_url()))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(format!("the Worker answered {status}"));
    }
    if response.content_length().is_some_and(|n| n > max) {
        return Err(format!(
            "the download is larger than {} MB",
            max / (1024 * 1024)
        ));
    }
    let headers = response.headers().clone();
    let mut out = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("the download broke off: {}", e.without_url()))?
    {
        out.extend_from_slice(&chunk);
        if u64::try_from(out.len()).unwrap_or(u64::MAX) > max {
            return Err(format!(
                "the download is larger than {} MB",
                max / (1024 * 1024)
            ));
        }
    }
    Ok(Some((out, headers)))
}

impl Pictures {
    /// Whether thumbnails come from the source (else the import makes them).
    pub fn has_thumbnails(&self) -> bool {
        matches!(self, Self::Dir(_) | Self::HouseholdWorker { .. })
    }

    /// The bytes of photo `id`, `None` when the source does not have them.
    pub async fn fetch(&self, id: &str, kind: Kind) -> Result<Option<Vec<u8>>, String> {
        if !safe_id(id) {
            return Err("the photo id cannot be used in a path".into());
        }
        match self {
            Self::None => Ok(None),
            Self::Dir(dir) => {
                let stem = match kind {
                    Kind::Full => id.to_owned(),
                    Kind::Thumb => format!("{id}-thumb"),
                };
                for ext in ["webp", "jpg", "jpeg", "png"] {
                    if let Some(bytes) = read_file(&dir.join(format!("{stem}.{ext}"))).await? {
                        return Ok(Some(bytes));
                    }
                }
                Ok(None)
            }
            Self::HouseholdWorker {
                client,
                origin,
                secret,
            } => {
                let url = format!("{origin}/v1/household/photos/{id}?kind={}", kind.query());
                let request = client.get(url).bearer_auth(secret.as_str());
                Ok(download(request, MAX_PHOTO_BYTES).await?.map(|(b, _)| b))
            }
            Self::PhoneWorker {
                client,
                origin,
                code,
                app_key,
            } => {
                if kind == Kind::Thumb {
                    return Ok(None);
                }
                let mut request = client
                    .get(format!("{origin}/v1/photos/{id}"))
                    .bearer_auth(code.as_str());
                if let Some(key) = app_key {
                    request = request.header("x-inventory-key", key.as_str());
                }
                Ok(download(request, MAX_PHOTO_BYTES).await?.map(|(b, _)| b))
            }
            Self::PhoneMirror(dir) => {
                if kind == Kind::Thumb {
                    return Ok(None);
                }
                read_file(&dir.join(format!("{id}.jpg"))).await
            }
        }
    }
}

/// A 320 px JPEG thumbnail of a JPEG or PNG picture; `None` for other
/// types (WebP, HEIC: not decoded here).
pub fn thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
    let format = image::guess_format(bytes).ok()?;
    if !matches!(format, ImageFormat::Jpeg | ImageFormat::Png) {
        return None;
    }
    let picture = image::load_from_memory_with_format(bytes, format).ok()?;
    let small = picture.thumbnail(THUMB_SIDE, THUMB_SIDE).to_rgb8();
    let mut out = Cursor::new(Vec::new());
    JpegEncoder::new_with_quality(&mut out, 80)
        .encode_image(&small)
        .ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_jpeg_thumbnails_of_jpeg_and_png() {
        let picture = image::RgbImage::from_pixel(800, 400, image::Rgb([200, 30, 30]));
        let mut png = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(picture)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let thumb = thumbnail(png.get_ref()).unwrap();
        assert_eq!(image::guess_format(&thumb).unwrap(), ImageFormat::Jpeg);
        let decoded = image::load_from_memory(&thumb).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (320, 160));
        assert!(thumbnail(b"RIFF\0\0\0\0WEBPVP8 ").is_none());
    }

    #[test]
    fn ids_must_be_path_safe() {
        assert!(safe_id("4b6f0d6e-2f6c-4f1f-9a51-1d3c0f0e9d10"));
        assert!(!safe_id("../etc/passwd"));
        assert!(!safe_id(""));
        assert_eq!(origin("https://w.example/").unwrap(), "https://w.example");
        assert!(origin("ftp://x").is_err());
    }
}
