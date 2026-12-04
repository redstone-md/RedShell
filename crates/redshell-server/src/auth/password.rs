//! Argon2id password hashes (PHC strings), computed off the async workers.

use std::sync::LazyLock;

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher as _, PasswordVerifier as _, SaltString};
use rand_core::OsRng;

/// Shortest password accepted.
pub const MIN_LENGTH: usize = 10;
/// Longest password hashed, so a huge body cannot keep a CPU busy.
pub const MAX_LENGTH: usize = 1024;

/// Checked against when the user does not exist, so an unknown name takes
/// as long as a wrong password.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| hash_now("not a real password").unwrap_or_default());

/// Why a new password is refused, if it is.
pub fn check_new(password: &str) -> Result<(), String> {
    let length = password.chars().count();
    if length < MIN_LENGTH {
        Err(format!("the password needs at least {MIN_LENGTH} characters"))
    } else if password.len() > MAX_LENGTH {
        Err(format!("the password can have at most {MAX_LENGTH} bytes"))
    } else {
        Ok(())
    }
}

/// Argon2id with the crate's defaults (19 MiB, 2 passes), as OWASP advises.
fn hash_now(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(anyhow::Error::msg)?.to_string())
}

fn verify_now(password: &str, hash: &str) -> bool {
    password.len() <= MAX_LENGTH
        && PasswordHash::new(hash)
            .is_ok_and(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
}

pub async fn hash(password: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || hash_now(&password)).await?
}

/// Verifies `password` against `hash`, or against a dummy hash when there
/// is no user, which always fails but costs the same.
pub async fn verify(password: String, hash: Option<String>) -> bool {
    tokio::task::spawn_blocking(move || {
        let ok = verify_now(&password, hash.as_deref().unwrap_or(&DUMMY_HASH));
        ok && hash.is_some()
    })
    .await
    .unwrap_or(false)
}

/// For the CLI, which has no runtime.
pub fn hash_blocking(password: &str) -> anyhow::Result<String> {
    hash_now(password)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hashes_verify_and_unknown_users_fail() {
        let h = hash("correct horse".into()).await.unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify("correct horse".into(), Some(h.clone())).await);
        assert!(!verify("wrong horse".into(), Some(h)).await);
        assert!(!verify("not a real password".into(), None).await);
        assert!(check_new("short").is_err());
        assert!(check_new("long enough").is_ok());
    }
}
