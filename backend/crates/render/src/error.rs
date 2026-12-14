//! Why rendering failed. The returns module maps these to problem documents
//! (render.md, "Errors").

/// A typed rendering failure. Messages are plain English for logs; the API
/// layer writes its own user-facing text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RenderError {
    /// Not a PDF, PNG or JPEG (or the bytes are not what the type says).
    #[error("unsupported file type: {0}")]
    UnsupportedType(String),
    /// The PDF needs a password to open.
    #[error("the PDF is password-protected")]
    Encrypted,
    /// The file is damaged or not really a PDF or image.
    #[error("the file could not be read")]
    Unreadable,
    /// More pages than [`crate::limits::MAX_PAGES`].
    #[error("the document has {pages} pages; at most {max} are supported")]
    TooManyPages {
        /// Pages in the document.
        pages: u32,
        /// The limit.
        max: u32,
    },
    /// More bytes than [`crate::limits::MAX_DOCUMENT_BYTES`].
    #[error("the file is {bytes} bytes; at most {max} are supported")]
    TooLarge {
        /// The document's size.
        bytes: usize,
        /// The limit.
        max: usize,
    },
    /// A page or image exceeds the size limits.
    #[error("the page or image is too large: {0}")]
    PageTooLarge(String),
    /// The page index is past the last page.
    #[error("page index {page_index} does not exist (the document has {pages} pages)")]
    NoSuchPage {
        /// The requested index (0-based).
        page_index: u32,
        /// Pages in the document.
        pages: u32,
    },
    /// The crop is not a valid frame, or misses the page.
    #[error("invalid crop: {0}")]
    InvalidCrop(String),
    /// The operation took longer than its timeout; the child was killed.
    #[error("rendering took longer than {seconds} seconds")]
    Timeout {
        /// The timeout.
        seconds: u64,
    },
    /// Every render slot stayed taken for the whole queue wait: the server
    /// is busy preparing other labels (try again shortly).
    #[error("every render slot is busy")]
    Busy,
    /// No renderer here: libpdfium missing or not loadable, the worker could
    /// not start, or this build has no PDF renderer yet.
    #[error("the renderer is not available: {0}")]
    RendererUnavailable(String),
    /// Anything else (the child crashed, ran out of memory, spoke nonsense).
    #[error("rendering failed: {0}")]
    Internal(String),
}

impl RenderError {
    /// A stable snake_case code for logs and tests.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedType(_) => "unsupported_type",
            Self::Encrypted => "encrypted",
            Self::Unreadable => "unreadable",
            Self::TooManyPages { .. } => "too_many_pages",
            Self::TooLarge { .. } => "too_large",
            Self::PageTooLarge(_) => "page_too_large",
            Self::NoSuchPage { .. } => "no_such_page",
            Self::InvalidCrop(_) => "invalid_crop",
            Self::Timeout { .. } => "timeout",
            Self::Busy => "busy",
            Self::RendererUnavailable(_) => "renderer_unavailable",
            Self::Internal(_) => "internal",
        }
    }
}
