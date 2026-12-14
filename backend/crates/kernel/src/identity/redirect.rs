//! Where a browser may be sent after signing in: only paths on our own
//! origin (no open redirects).

/// Longest return path we keep.
pub const MAX_RETURN_TO: usize = 512;

/// Where a web sign-in ends when no (valid) return path was given.
pub const DEFAULT_RETURN_TO: &str = "/";

/// `raw` if it is a safe local path, else `None`.
///
/// Safe means: starts with a single `/` (not `//` or `/\`, which browsers
/// treat as another host), has no backslash and no control or whitespace
/// characters, does not start with an encoded slash or backslash, is at most
/// [`MAX_RETURN_TO`] bytes, and is not one of the sign-in routes themselves
/// (which would loop).
pub fn safe_return_to(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if raw.is_empty() || raw.len() > MAX_RETURN_TO {
        return None;
    }
    if bytes.first() != Some(&b'/') {
        return None;
    }
    if matches!(bytes.get(1), Some(b'/' | b'\\')) {
        return None;
    }
    if raw
        .chars()
        .any(|c| c == '\\' || c.is_control() || c.is_whitespace())
    {
        return None;
    }
    // Percent-encoded slashes and backslashes at the start are decoded by
    // some servers and proxies before the browser sees them.
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("/%2f") || lower.starts_with("/%5c") {
        return None;
    }
    if lower.starts_with("/auth/") || lower.starts_with("/invite/") {
        return None;
    }
    Some(raw.to_owned())
}

/// [`safe_return_to`], or [`DEFAULT_RETURN_TO`].
pub fn return_to_or_default(raw: Option<&str>) -> String {
    raw.and_then(safe_return_to)
        .unwrap_or_else(|| DEFAULT_RETURN_TO.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_local_paths() {
        for ok in ["/", "/people", "/people/1?tab=sessions#x", "/a/b%20c"] {
            assert_eq!(safe_return_to(ok).as_deref(), Some(ok), "{ok}");
        }
    }

    #[test]
    fn refuses_anything_that_could_leave_the_site() {
        for bad in [
            "",
            "//evil.example",
            "///evil.example",
            "/\\evil.example",
            "\\\\evil.example",
            "https://evil.example",
            "http:/evil.example",
            "javascript:alert(1)",
            "evil.example",
            " /people",
            "/\t/evil.example",
            "/\n/evil.example",
            "/%2F/evil.example",
            "/%5c/evil.example",
            "/a\\b",
            "/auth/login",
            "/invite/x",
        ] {
            assert_eq!(safe_return_to(bad), None, "{bad:?}");
        }
        assert_eq!(safe_return_to(&format!("/{}", "a".repeat(600))), None);
        assert_eq!(return_to_or_default(Some("//evil")), "/");
        assert_eq!(return_to_or_default(None), "/");
    }
}
