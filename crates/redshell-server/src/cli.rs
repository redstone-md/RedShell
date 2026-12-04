//! `redshell-server user …`: accounts from the command line, straight in
//! the database (also while the server runs).

use std::io::BufRead as _;
use std::path::Path;

use anyhow::{Context as _, bail};

use crate::auth::{password, valid_username};
use crate::store::{AuditEvent, Store};

/// Where a new password comes from.
pub enum PasswordSource {
    /// Asked twice on the terminal.
    Prompt,
    /// The first line of standard input (scripts).
    Stdin,
}

fn open(config_dir: &Path) -> anyhow::Result<Store> {
    std::fs::create_dir_all(config_dir)?;
    crate::config::restrict_dir(config_dir)?;
    Store::open(&config_dir.join("server.sqlite3"))
}

fn read_password(source: PasswordSource) -> anyhow::Result<String> {
    let password = match source {
        PasswordSource::Stdin => {
            let mut line = String::new();
            std::io::stdin().lock().read_line(&mut line)?;
            line.trim_end_matches(['\r', '\n']).to_owned()
        }
        PasswordSource::Prompt => {
            let first = rpassword::prompt_password("New password: ")?;
            let second = rpassword::prompt_password("Again: ")?;
            if first != second {
                bail!("the passwords differ");
            }
            first
        }
    };
    password::check_new(&password).map_err(anyhow::Error::msg)?;
    Ok(password)
}

pub fn add_user(config_dir: &Path, username: &str, source: PasswordSource) -> anyhow::Result<()> {
    valid_username(username).map_err(anyhow::Error::msg)?;
    let store = open(config_dir)?;
    if store.find_user(username)?.is_some() {
        bail!("{username} exists already");
    }
    let hash = password::hash_blocking(&read_password(source)?)?;
    let user = store.create_user(username, &hash)?.with_context(|| format!("{username} exists already"))?;
    store.audit(AuditEvent::UserAdded, Some(user.id), Some(&user.username), None, "cli");
    println!("added {}", user.username);
    Ok(())
}

/// Sets a new password and signs the user out everywhere. Their passkeys
/// stay unless `revoke_passkeys`: a password reset after a lost device or a
/// takeover may need them gone too, so they are listed.
pub fn set_password(
    config_dir: &Path,
    username: &str,
    source: PasswordSource,
    revoke_passkeys: bool,
) -> anyhow::Result<()> {
    let store = open(config_dir)?;
    let user = store.find_user(username)?.with_context(|| format!("no user {username}"))?.user;
    let hash = password::hash_blocking(&read_password(source)?)?;
    store.set_password(user.id, &hash)?;
    store.revoke_all_except(user.id, None)?;
    store.audit(AuditEvent::PasswordChanged, Some(user.id), Some(&user.username), None, "cli");
    println!("changed the password of {}; every browser and device of theirs is signed out", user.username);
    let passkeys = store.passkeys(user.id)?;
    if revoke_passkeys {
        let removed = store.reset_passkeys(user.id)?;
        store.audit(AuditEvent::PasskeysReset, Some(user.id), Some(&user.username), None, "cli");
        println!("removed {removed} passkey(s); password sign-in is on");
    } else if !passkeys.is_empty() {
        println!("{} keeps {} passkey(s), which still sign in:", user.username, passkeys.len());
        for passkey in &passkeys {
            println!("    {}", passkey.name);
        }
        println!("run it again with --revoke-passkeys to remove them");
    }
    Ok(())
}

pub fn remove_user(config_dir: &Path, username: &str) -> anyhow::Result<()> {
    let store = open(config_dir)?;
    let user = store.find_user(username)?.with_context(|| format!("no user {username}"))?.user;
    store.remove_user(&user.username)?;
    store.audit(AuditEvent::UserRemoved, Some(user.id), Some(&user.username), None, "cli");
    println!("removed {}", user.username);
    Ok(())
}

/// Removes every passkey of a user and turns passkey-only sign-in off, for
/// someone who lost theirs: the password signs them in again.
pub fn reset_passkeys(config_dir: &Path, username: &str) -> anyhow::Result<()> {
    let store = open(config_dir)?;
    let user = store.find_user(username)?.with_context(|| format!("no user {username}"))?.user;
    let removed = store.reset_passkeys(user.id)?;
    store.audit(AuditEvent::PasskeysReset, Some(user.id), Some(&user.username), None, "cli");
    println!("removed {removed} passkey(s) of {}; password sign-in is on", user.username);
    Ok(())
}

pub fn list_users(config_dir: &Path) -> anyhow::Result<()> {
    for user in open(config_dir)?.users()? {
        println!("{}", user.username);
    }
    Ok(())
}
