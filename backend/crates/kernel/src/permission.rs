//! Permissions modules declare and check.

use serde::Serialize;
use utoipa::ToSchema;

/// A permission a module checks, declared in `Module::permissions`.
/// The key is `<module key>.<action>`: `returns.print`, `inventory.write`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
pub struct Permission {
    /// `<module>.<action>`.
    pub key: &'static str,
    /// Shown in the console next to the switch that grants it.
    pub description: &'static str,
}

impl Permission {
    /// Declares a permission (usable in `const`/`static`).
    pub const fn new(key: &'static str, description: &'static str) -> Self {
        Self { key, description }
    }

    /// The module part of the key (`returns` for `returns.print`).
    pub fn module(&self) -> &'static str {
        self.key.split_once('.').map_or(self.key, |(m, _)| m)
    }
}

/// Lowercase snake-case segments separated by dots, at least two segments.
/// Mirrors the CHECK on `core.permissions.key`.
pub fn is_valid_key(key: &str) -> bool {
    let mut segments = 0;
    for segment in key.split('.') {
        segments += 1;
        if !is_snake_segment(segment) {
            return false;
        }
    }
    segments >= 2
}

/// `[a-z][a-z0-9_]*`.
pub(crate) fn is_snake_segment(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_keys() {
        assert!(is_valid_key("returns.print"));
        assert!(is_valid_key("inventory.photos.write"));
        assert!(!is_valid_key("returns"));
        assert!(!is_valid_key("Returns.print"));
        assert!(!is_valid_key("returns..print"));
        assert_eq!(Permission::new("returns.print", "").module(), "returns");
    }
}
