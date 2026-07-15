use std::fs;
use std::path::PathBuf;

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, SaltString};
use argon2::password_hash::rand_core::OsRng;

use crate::prelude::*;

/// Manages users on disk within a state directory.
///
/// Layout:
/// ```text
/// {state_dir}/
///   users/
///     {username}/
///       password.argon2
///     {username2}/
///       password.argon2
/// ```
#[derive(Debug, Clone)]
pub struct UserManager {
    state_dir: PathBuf,
}

impl UserManager {
    /// Create a new `UserManager` rooted at the given state directory.
    pub fn new(state_dir: impl Into<PathBuf>) -> Self {
        Self {
            state_dir: state_dir.into(),
        }
    }

    /// Path to the users directory.
    pub fn users_dir(&self) -> PathBuf {
        self.state_dir.join("users")
    }

    /// Path to a specific user's directory.
    pub fn user_dir(&self, username: &str) -> PathBuf {
        self.users_dir().join(username)
    }

    /// Path to the password hash file for a user.
    pub fn password_path(&self, username: &str) -> PathBuf {
        self.user_dir(username).join("password.argon2")
    }

    /// Validate a username string.
    ///
    /// Usernames must match `[a-zA-Z0-9_-]+` (C identifier characters plus `-`).
    /// Must not be empty, and must be at most 64 characters.
    pub fn validate_username(username: &str) -> Result<()> {
        if username.is_empty() {
            miette::bail!("username must not be empty");
        }
        if username.len() > 64 {
            miette::bail!("username must be at most 64 characters");
        }
        for c in username.chars() {
            if !c.is_ascii_alphanumeric() && c != '_' && c != '-' {
                miette::bail!(
                    "username contains invalid character '{c}': \
                     only [a-zA-Z0-9_-] (C identifier chars + '-') allowed"
                );
            }
        }
        Ok(())
    }

    /// Create a new user with the given password.
    ///
    /// Creates the user's directory and writes the password hash file.
    /// Errors if the username is invalid or the user already exists.
    pub fn add_user(&self, username: &str, password: &str) -> Result<()> {
        Self::validate_username(username)?;

        let user_dir = self.user_dir(username);
        let password_path = self.password_path(username);

        if user_dir.is_dir() {
            miette::bail!("user '{username}' already exists");
        }

        let hash = hash_password(password)?;

        fs::create_dir_all(&user_dir).map_err(|e| {
            miette::miette!("failed to create user directory: {e}")
        })?;

        fs::write(&password_path, &hash).map_err(|e| {
            miette::miette!("failed to write password file: {e}")
        })?;

        Ok(())
    }

    /// Change a user's password.
    ///
    /// Rewrites the password hash file with the new password.
    /// Errors if the user doesn't exist.
    pub fn change_password(
        &self,
        username: &str,
        new_password: &str,
    ) -> Result<()> {
        Self::validate_username(username)?;

        let password_path = self.password_path(username);

        if !password_path.is_file() {
            miette::bail!("user '{username}' does not exist");
        }

        let hash = hash_password(new_password)?;

        fs::write(&password_path, &hash).map_err(|e| {
            miette::miette!("failed to write password file: {e}")
        })?;

        Ok(())
    }

    /// List all users registered in the state directory.
    ///
    /// Only returns names that pass [`validate_username`](Self::validate_username).
    pub fn list_users(&self) -> Result<Vec<String>> {
        let users_dir = self.users_dir();

        if !users_dir.is_dir() {
            return Ok(Vec::new());
        }

        let mut users = Vec::new();

        let entries = fs::read_dir(&users_dir).map_err(|e| {
            miette::miette!("failed to read users directory: {e}")
        })?;

        for entry in entries {
            let entry = entry.map_err(|e| {
                miette::miette!("failed to read directory entry: {e}")
            })?;
            let path = entry.path();

            // Skip non-directory entries (files, symlinks, etc.)
            if !path.is_dir() {
                continue;
            }

            // Get the directory name; error if not valid UTF-8
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| {
                    miette::miette!(
                        "non-UTF-8 filename in users directory: {}",
                        path.display()
                    )
                })?;

            if Self::validate_username(name).is_ok() {
                users.push(name.to_string());
            }
        }

        users.sort();
        Ok(users)
    }

    /// Check whether a user exists (has a directory in the users dir).
    pub fn user_exists(&self, username: &str) -> bool {
        self.user_dir(username).is_dir()
    }

    /// Verify a user's password against the stored argon2 hash.
    ///
    /// Returns `Ok(true)` if the password matches, `Ok(false)` if the user
    /// doesn't exist or the password doesn't match.
    pub fn verify_user(&self, username: &str, password: &str) -> Result<bool> {
        let password_path = self.password_path(username);

        let stored = match fs::read_to_string(&password_path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(false);
            }
            Err(e) => {
                return Err(miette::miette!(
                    "failed to read password file: {e}"
                ));
            }
        };

        let parsed = PasswordHash::new(stored.trim())
            .map_err(|e| miette::miette!("invalid password hash: {e}"))?;

        let valid = parsed
            .verify_password(&[&Argon2::default()], password.as_bytes())
            .is_ok();

        Ok(valid)
    }
}

/// Hash a password using argon2id with a random salt.
fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| miette::miette!("failed to hash password: {e}"))?;
    Ok(hash.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::prelude::*;
    use assert_fs::TempDir;

    fn setup() -> (UserManager, TempDir) {
        let dir = TempDir::new().unwrap();
        let mgr = UserManager::new(dir.path());
        (mgr, dir)
    }

    #[test]
    fn test_validate_username_ok() {
        for name in &["alice", "bob123", "user-name", "user_name", "a", "x"] {
            assert!(
                UserManager::validate_username(name).is_ok(),
                "{name} should be valid"
            );
        }
    }

    #[test]
    fn test_validate_username_empty() {
        assert!(UserManager::validate_username("").is_err());
    }

    #[test]
    fn test_validate_username_too_long() {
        let long = "a".repeat(65);
        assert!(UserManager::validate_username(&long).is_err());
    }

    #[test]
    fn test_validate_username_invalid_chars() {
        for name in &["alice@", "user name", "user/name", ".alice", "👻"] {
            assert!(
                UserManager::validate_username(name).is_err(),
                "{name} should be invalid"
            );
        }
    }

    #[test]
    fn test_add_user_creates_dir_and_password() {
        let (mgr, dir) = setup();
        mgr.add_user("alice", "hunter2").unwrap();

        // Verify the directory and password file exist
        assert!(dir.child("users").child("alice").path().is_dir());
        assert!(dir.child("users").child("alice").child("password.argon2").path().is_file());

        // Verify the hash file contains a valid argon2 string
        let stored = fs::read_to_string(mgr.password_path("alice")).unwrap();
        assert!(PasswordHash::new(stored.trim()).is_ok());
    }

    #[test]
    fn test_add_user_duplicate() {
        let (mgr, _dir) = setup();
        mgr.add_user("alice", "hunter2").unwrap();
        let err = mgr.add_user("alice", "newpass").unwrap_err();
        assert!(err.to_string().contains("already exists"));
    }

    #[test]
    fn test_add_user_invalid_name() {
        let (mgr, _dir) = setup();
        let err = mgr.add_user("", "hunter2").unwrap_err();
        assert!(err.to_string().contains("empty"));
    }

    #[test]
    fn test_change_password_updates_hash() {
        let (mgr, _dir) = setup();
        mgr.add_user("alice", "hunter2").unwrap();
        mgr.change_password("alice", "newpassword123").unwrap();

        // Old password should no longer work
        assert!(!mgr.verify_user("alice", "hunter2").unwrap());
        // New password should work
        assert!(mgr.verify_user("alice", "newpassword123").unwrap());
    }

    #[test]
    fn test_change_password_nonexistent_user() {
        let (mgr, _dir) = setup();
        let err = mgr.change_password("nobody", "newpass").unwrap_err();
        assert!(err.to_string().contains("does not exist"));
    }

    #[test]
    fn test_list_users_empty() {
        let (mgr, _dir) = setup();
        let users = mgr.list_users().unwrap();
        assert!(users.is_empty());
    }

    #[test]
    fn test_list_users_sorted() {
        let (mgr, _dir) = setup();
        mgr.add_user("bob", "pass1").unwrap();
        mgr.add_user("alice", "pass2").unwrap();
        mgr.add_user("charlie", "pass3").unwrap();

        let users = mgr.list_users().unwrap();
        assert_eq!(users, vec!["alice", "bob", "charlie"]);
    }

    #[test]
    fn test_list_users_skips_invalid_dirs() {
        let (mgr, dir) = setup();

        // Add a valid user
        mgr.add_user("alice", "pass").unwrap();

        // Create an invalid-named directory (simulates filesystem cruft)
        dir.child("users").child(".hidden").create_dir_all().unwrap();

        // Also create a file (not a directory)
        dir.child("users").child("not-a-dir").write_str("not a directory").unwrap();

        let users = mgr.list_users().unwrap();
        assert_eq!(users, vec!["alice"]);
    }

    #[test]
    fn test_verify_user_correct_password() {
        let (mgr, _dir) = setup();
        mgr.add_user("alice", "hunter2").unwrap();
        assert!(mgr.verify_user("alice", "hunter2").unwrap());
    }

    #[test]
    fn test_verify_user_wrong_password() {
        let (mgr, _dir) = setup();
        mgr.add_user("alice", "hunter2").unwrap();
        assert!(!mgr.verify_user("alice", "wrongpassword").unwrap());
    }

    #[test]
    fn test_verify_user_nonexistent() {
        let (mgr, _dir) = setup();
        assert!(!mgr.verify_user("nobody", "anypass").unwrap());
    }

    #[test]
    fn test_user_exists_after_add() {
        let (mgr, _dir) = setup();
        assert!(!mgr.user_exists("alice"));
        mgr.add_user("alice", "pass").unwrap();
        assert!(mgr.user_exists("alice"));
    }

    #[test]
    fn test_user_exists_after_delete() {
        let (mgr, dir) = setup();
        mgr.add_user("alice", "pass").unwrap();
        assert!(mgr.user_exists("alice"));

        // Verify the dir exists before removal
        assert!(dir.child("users").child("alice").path().is_dir());
        std::fs::remove_dir_all(mgr.user_dir("alice")).unwrap();
        assert!(!mgr.user_exists("alice"));
    }
}
