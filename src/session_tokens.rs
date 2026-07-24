//! Session tokens for identifying active project sessions.

use base64::Engine;

use crate::prelude::*;

/// An opaque token that identifies an active project session.
///
/// Internally, this is a base64-encoded project name. The token exists
/// as a "digital poka-yoke device" — it ensures that the LLM calls
/// `create_or_load_project` before using other tools. No server-side
/// session state is required.
///
/// # Design
///
/// The `session_token` is **not** a real session token. It could be a
/// per-project constant or an encoded version of the project name.
/// Expiry, revocation, and session stores are unnecessary because
/// the token carries no authentication data — it's purely a forcing
/// function.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionToken(String);

impl SessionToken {
    /// Create a `SessionToken` from a raw base64 string (as received
    /// from an MCP client's `session_token` parameter).
    ///
    /// TODO: Should we actually store session tokens decoded and encode them
    /// for display?
    pub fn from_raw(raw: String) -> Self {
        SessionToken(raw)
    }
}

impl From<&SafeName> for SessionToken {
    fn from(name: &SafeName) -> Self {
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(name.as_ref());
        SessionToken(encoded)
    }
}

impl TryFrom<&SessionToken> for SafeName {
    type Error = miette::Report;

    fn try_from(token: &SessionToken) -> Result<SafeName> {
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&token.0)
            .map_err(|e| miette::miette!("invalid session token: {e}"))?;

        let decoded_str = String::from_utf8(decoded)
            .map_err(|e| miette::miette!("invalid session token: {e}"))?;

        SafeName::new(decoded_str)
    }
}

impl AsRef<str> for SessionToken {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_roundtrip() {
        let name = SafeName::new("my-project").unwrap();
        let token = SessionToken::from(&name);
        let recovered = SafeName::try_from(&token).unwrap();
        assert_eq!(recovered, name);
    }

    #[test]
    fn test_roundtrip_multiple_names() {
        for raw in &[
            "a",
            "project-42",
            "alice_test",
            "CamelCase",
            "x",
            "a".repeat(64).as_str(),
        ] {
            let name = SafeName::new(*raw).unwrap();
            let token = SessionToken::from(&name);
            let recovered = SafeName::try_from(&token).unwrap();
            assert_eq!(recovered, name, "roundtrip failed for {raw}");
        }
    }

    #[test]
    fn test_invalid_token_fails_decode() {
        let token = SessionToken("not-valid-base64!!".into());
        let err = SafeName::try_from(&token).unwrap_err();
        assert!(err.to_string().contains("invalid session token"));
    }

    #[test]
    fn test_token_from_invalid_base64_returns_error() {
        let token = SessionToken("@@@".into());
        let err = SafeName::try_from(&token).unwrap_err();
        assert!(err.to_string().contains("invalid session token"));
    }

    #[test]
    fn test_token_from_valid_base64_invalid_name() {
        // base64("hello/world") — contains '/' which is invalid for SafeName
        let encoded =
            base64::engine::general_purpose::STANDARD.encode("hello/world");
        let token = SessionToken(encoded);
        let err = SafeName::try_from(&token).unwrap_err();
        assert!(err.to_string().contains("invalid character"));
    }

    #[test]
    fn test_token_from_valid_base64_empty_string() {
        // base64("") — empty string should fail SafeName validation
        let encoded = base64::engine::general_purpose::STANDARD.encode("");
        let token = SessionToken(encoded);
        let err = SafeName::try_from(&token).unwrap_err();
        assert!(err.to_string().contains("name must not be empty"));
    }

    #[test]
    fn test_display_and_as_ref() {
        let name = SafeName::new("display-test").unwrap();
        let token = SessionToken::from(&name);

        // AsRef<str>
        let s: &str = token.as_ref();
        assert!(!s.is_empty());

        // Display
        let display = format!("{token}");
        assert_eq!(display, token.as_ref());
    }

    #[test]
    fn test_clone_and_eq() {
        let name = SafeName::new("clone-test").unwrap();
        let a = SessionToken::from(&name);
        let b = SessionToken::from(&name);
        assert_eq!(a, b);
        assert_eq!(a.clone(), a);
    }

    #[test]
    fn test_hash() {
        use std::collections::HashSet;
        let name = SafeName::new("hash-test").unwrap();
        let a = SessionToken::from(&name);
        let b = SessionToken::from(&name);
        let mut set = HashSet::new();
        set.insert(a);
        assert!(set.contains(&b));
    }
}
