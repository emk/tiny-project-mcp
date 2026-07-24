//! User account management with argon2 password hashing.

use std::{fs, path::PathBuf};

use argon2::{
    Argon2,
    password_hash::{
        PasswordHash, PasswordHasher, SaltString,
        rand_core::{OsRng, RngCore},
    },
};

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
///
/// All username parameters are [`SafeName`] values, ensuring that only
/// validated names reach the filesystem.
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
    pub fn user_dir(&self, name: &SafeName) -> PathBuf {
        self.users_dir().join(name.as_ref())
    }

    /// Path to the password hash file for a user.
    pub fn password_path(&self, name: &SafeName) -> PathBuf {
        self.user_dir(name).join("password.argon2")
    }

    /// Create a new user with the given password.
    ///
    /// Creates the user's directory and writes the password hash file.
    /// Errors if the user already exists.
    pub fn add_user(&self, name: &SafeName, password: &str) -> Result<()> {
        let user_dir = self.user_dir(name);
        let password_path = self.password_path(name);

        if user_dir.is_dir() {
            miette::bail!("user '{name}' already exists");
        }

        let hash = hash_password(password)?;

        fs::create_dir_all(&user_dir)
            .map_err(|e| miette!("failed to create user directory: {e}"))?;

        fs::write(&password_path, &hash)
            .map_err(|e| miette!("failed to write password file: {e}"))?;

        Ok(())
    }

    /// Change a user's password.
    ///
    /// Rewrites the password hash file with the new password.
    /// Errors if the user doesn't exist.
    pub fn change_password(
        &self,
        name: &SafeName,
        new_password: &str,
    ) -> Result<()> {
        let password_path = self.password_path(name);

        if !password_path.is_file() {
            miette::bail!("user '{name}' does not exist");
        }

        let hash = hash_password(new_password)?;

        fs::write(&password_path, &hash)
            .map_err(|e| miette!("failed to write password file: {e}"))?;

        Ok(())
    }

    /// List all users registered in the state directory.
    ///
    /// Only returns names that pass [`SafeName::new`] validation.
    /// Names that fail validation are silently skipped (they may be
    /// filesystem cruft from other tools).
    pub fn list_users(&self) -> Result<Vec<SafeName>> {
        let users_dir = self.users_dir();

        if !users_dir.is_dir() {
            return Ok(Vec::new());
        }

        let mut users = Vec::new();

        let entries = fs::read_dir(&users_dir)
            .map_err(|e| miette!("failed to read users directory: {e}"))?;

        for entry in entries {
            let entry = entry
                .map_err(|e| miette!("failed to read directory entry: {e}"))?;
            let path = entry.path();

            // Skip non-directory entries (files, symlinks, etc.)
            if !path.is_dir() {
                continue;
            }

            // Get the directory name; error if not valid UTF-8
            let name_str =
                path.file_name().and_then(|n| n.to_str()).ok_or_else(|| {
                    miette!(
                        "non-UTF-8 filename in users directory: {}",
                        path.display()
                    )
                })?;

            if let Ok(name) = SafeName::new(name_str) {
                users.push(name);
            }
        }

        users.sort();
        Ok(users)
    }

    /// Check whether a user exists (has a directory in the users dir).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Will use once server hooked up.")
    )]
    pub fn user_exists(&self, name: &SafeName) -> bool {
        self.user_dir(name).is_dir()
    }

    /// Verify a user's password against the stored argon2 hash.
    ///
    /// Returns `Ok(true)` if the password matches, `Ok(false)` if the user
    /// doesn't exist or the password doesn't match.
    pub fn verify_user(&self, name: &SafeName, password: &str) -> Result<bool> {
        let password_path = self.password_path(name);

        let stored = match fs::read_to_string(&password_path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(false);
            }
            Err(e) => {
                return Err(miette!("failed to read password file: {e}"));
            }
        };

        let parsed = PasswordHash::new(stored.trim())
            .map_err(|e| miette!("invalid password hash: {e}"))?;

        let valid = parsed
            .verify_password(&[&Argon2::default()], password.as_bytes())
            .is_ok();

        Ok(valid)
    }
}

/// Generate a cryptographically random password for bearer-token auth.
///
/// Produces a 64-character hex string (256 bits of entropy). The password
/// is used once: hashed with argon2 for storage, then embedded in a bearer
/// token printed to the user. After that, it's forgotten.
pub fn generate_token_password() -> String {
    let mut buf = [0u8; 32];
    // OsRng::fill_bytes reads from /dev/urandom (or Windows equivalent);
    // it's infallible on any platform that has a Rust std::fs.
    OsRng.fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hash a password using argon2id with a random salt.
fn hash_password(password: &str) -> Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| miette!("failed to hash password: {e}"))?;
    Ok(hash.to_string())
}

#[cfg(test)]
mod tests {
    use assert_fs::{TempDir, prelude::*};

    use super::*;

    fn setup() -> (UserManager, TempDir) {
        let dir = TempDir::new().unwrap();
        let mgr = UserManager::new(dir.path());
        (mgr, dir)
    }

    fn safe(name: &str) -> SafeName {
        SafeName::new(name).unwrap()
    }

    #[test]
    fn test_add_user_creates_dir_and_password() {
        let (mgr, dir) = setup();
        mgr.add_user(&safe("alice"), "hunter2").unwrap();

        // Verify the directory and password file exist
        assert!(dir.child("users").child("alice").path().is_dir());
        assert!(
            dir.child("users")
                .child("alice")
                .child("password.argon2")
                .path()
                .is_file()
        );

        // Verify the hash file contains a valid argon2 string
        let stored =
            fs::read_to_string(mgr.password_path(&safe("alice"))).unwrap();
        assert!(PasswordHash::new(stored.trim()).is_ok());
    }

    #[test]
    fn test_add_user_duplicate() {
        let (mgr, _dir) = setup();
        mgr.add_user(&safe("alice"), "hunter2").unwrap();
        let err = mgr.add_user(&safe("alice"), "newpass").unwrap_err();
        assert!(err.to_string().contains("already exists"));
    }

    #[test]
    fn test_add_user_invalid_name_is_impossible() {
        // SafeName::new rejects invalid names before they reach add_user,
        // so this test just confirms the type-level guard works.
        assert!(SafeName::new("").is_err());
    }

    #[test]
    fn test_change_password_updates_hash() {
        let (mgr, _dir) = setup();
        mgr.add_user(&safe("alice"), "hunter2").unwrap();
        mgr.change_password(&safe("alice"), "newpassword123")
            .unwrap();

        // Old password should no longer work
        assert!(!mgr.verify_user(&safe("alice"), "hunter2").unwrap());
        // New password should work
        assert!(mgr.verify_user(&safe("alice"), "newpassword123").unwrap());
    }

    #[test]
    fn test_change_password_nonexistent_user() {
        let (mgr, _dir) = setup();
        let err = mgr.change_password(&safe("nobody"), "newpass").unwrap_err();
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
        mgr.add_user(&safe("bob"), "pass1").unwrap();
        mgr.add_user(&safe("alice"), "pass2").unwrap();
        mgr.add_user(&safe("charlie"), "pass3").unwrap();

        let users = mgr.list_users().unwrap();
        assert_eq!(users, vec![safe("alice"), safe("bob"), safe("charlie")]);
    }

    #[test]
    fn test_list_users_skips_invalid_dirs() {
        let (mgr, dir) = setup();

        // Add a valid user
        mgr.add_user(&safe("alice"), "pass").unwrap();

        // Create an invalid-named directory (simulates filesystem cruft)
        dir.child("users")
            .child(".hidden")
            .create_dir_all()
            .unwrap();

        // Also create a file (not a directory)
        dir.child("users")
            .child("not-a-dir")
            .write_str("not a directory")
            .unwrap();

        let users = mgr.list_users().unwrap();
        assert_eq!(users, vec![safe("alice")]);
    }

    #[test]
    fn test_verify_user_correct_password() {
        let (mgr, _dir) = setup();
        mgr.add_user(&safe("alice"), "hunter2").unwrap();
        assert!(mgr.verify_user(&safe("alice"), "hunter2").unwrap());
    }

    #[test]
    fn test_verify_user_wrong_password() {
        let (mgr, _dir) = setup();
        mgr.add_user(&safe("alice"), "hunter2").unwrap();
        assert!(!mgr.verify_user(&safe("alice"), "wrongpassword").unwrap());
    }

    #[test]
    fn test_verify_user_nonexistent() {
        let (mgr, _dir) = setup();
        assert!(!mgr.verify_user(&safe("nobody"), "anypass").unwrap());
    }

    #[test]
    fn test_user_exists_after_add() {
        let (mgr, _dir) = setup();
        assert!(!mgr.user_exists(&safe("alice")));
        mgr.add_user(&safe("alice"), "pass").unwrap();
        assert!(mgr.user_exists(&safe("alice")));
    }

    #[test]
    fn test_user_exists_after_delete() {
        let (mgr, dir) = setup();
        mgr.add_user(&safe("alice"), "pass").unwrap();
        assert!(mgr.user_exists(&safe("alice")));

        // Verify the dir exists before removal
        assert!(dir.child("users").child("alice").path().is_dir());
        std::fs::remove_dir_all(mgr.user_dir(&safe("alice"))).unwrap();
        assert!(!mgr.user_exists(&safe("alice")));
    }
}
