//! Validated name types for users, projects, and memories.

use crate::prelude::*;

/// A validated name for users and projects.
///
/// Rules: matches `[a-zA-Z0-9_-]+` (C identifier characters plus `-`),
/// must not be empty, and must be at most 64 characters.
///
/// This type ensures that any name used for filesystem paths has been
/// validated. It acts as a poka-yoke device — once constructed, the
/// inner value is guaranteed to be safe for use in directory and file names.
///
/// # Examples
///
/// ```ignore
/// let name = SafeName::new("alice").unwrap();
/// assert_eq!(name.as_ref(), "alice");
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SafeName(String);

impl SafeName {
    /// Validate and construct a `SafeName`.
    ///
    /// Returns an error if the name doesn't meet the validation rules.
    pub fn new(name: impl Into<String>) -> Result<Self> {
        let s = name.into();

        if s.is_empty() {
            miette::bail!("name must not be empty");
        }
        if s.len() > 64 {
            miette::bail!("name must be at most 64 characters");
        }
        for c in s.chars() {
            if !c.is_ascii_alphanumeric() && c != '_' && c != '-' {
                miette::bail!(
                    "name contains invalid character '{c}': \
                     only [a-zA-Z0-9_-] (C identifier chars + '-') allowed"
                );
            }
        }

        Ok(SafeName(s))
    }
}

impl AsRef<str> for SafeName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SafeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_ok() {
        for name in &["alice", "bob123", "user-name", "user_name", "a", "x"] {
            assert!(SafeName::new(*name).is_ok(), "{name} should be valid");
        }
    }

    #[test]
    fn test_new_empty() {
        assert!(SafeName::new("").is_err());
    }

    #[test]
    fn test_new_too_long() {
        let long = "a".repeat(65);
        assert!(SafeName::new(&long).is_err());
    }

    #[test]
    fn test_new_invalid_chars() {
        for name in &["alice@", "user name", "user/name", ".alice", "👻"] {
            assert!(SafeName::new(*name).is_err(), "{name} should be invalid");
        }
    }

    #[test]
    fn test_as_ref_str() {
        let name = SafeName::new("alice").unwrap();
        let s: &str = name.as_ref();
        assert_eq!(s, "alice");
    }

    #[test]
    fn test_display() {
        let name = SafeName::new("alice").unwrap();
        assert_eq!(format!("{name}"), "alice");
    }

    #[test]
    fn test_clone_and_eq() {
        let a = SafeName::new("alice").unwrap();
        let b = SafeName::new("alice").unwrap();
        let c = SafeName::new("bob").unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.clone(), a);
    }

    #[test]
    fn test_ordering() {
        let a = SafeName::new("alice").unwrap();
        let b = SafeName::new("bob").unwrap();
        assert!(a < b);
    }

    #[test]
    fn test_hash() {
        use std::collections::HashSet;
        let a = SafeName::new("alice").unwrap();
        let b = SafeName::new("alice").unwrap();
        let mut set = HashSet::new();
        set.insert(a);
        assert!(set.contains(&b));
    }
}
