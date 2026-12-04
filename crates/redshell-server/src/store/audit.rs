//! Security-relevant events: sign-ins, failures, revocations, approvals.

use std::sync::atomic::Ordering;

use rusqlite::params;

use super::Store;
use crate::now_ms;

/// Entries older than this are dropped when the server starts, and then
/// with the first entry written each day.
const RETAIN_MS: i64 = 180 * 24 * 60 * 60 * 1000;
/// How often writing an entry prunes the log.
const PRUNE_EVERY_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditEvent {
    Setup,
    SignIn,
    SignInFailed,
    SignOut,
    PasswordChanged,
    PasswordChangeFailed,
    CredentialRevoked,
    UserAdded,
    UserRemoved,
    ApprovalAnswered,
    HostSaved,
    HostRemoved,
    PairingRequested,
    PairingApproved,
    PairingRejected,
    Paired,
    PasskeyAdded,
    PasskeyRemoved,
    PasskeyOnly,
    PasskeysReset,
    Reauthenticated,
    ReauthFailed,
}

impl AuditEvent {
    fn name(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::SignIn => "sign_in",
            Self::SignInFailed => "sign_in_failed",
            Self::SignOut => "sign_out",
            Self::PasswordChanged => "password_changed",
            Self::PasswordChangeFailed => "password_change_failed",
            Self::CredentialRevoked => "credential_revoked",
            Self::UserAdded => "user_added",
            Self::UserRemoved => "user_removed",
            Self::ApprovalAnswered => "approval_answered",
            Self::HostSaved => "host_saved",
            Self::HostRemoved => "host_removed",
            Self::PairingRequested => "pairing_requested",
            Self::PairingApproved => "pairing_approved",
            Self::PairingRejected => "pairing_rejected",
            Self::Paired => "paired",
            Self::PasskeyAdded => "passkey_added",
            Self::PasskeyRemoved => "passkey_removed",
            Self::PasskeyOnly => "passkey_only",
            Self::PasskeysReset => "passkeys_reset",
            Self::Reauthenticated => "reauthenticated",
            Self::ReauthFailed => "reauth_failed",
        }
    }
}

impl Store {
    /// Appends to the audit log. A failure is logged, never raised: the
    /// action itself already happened.
    pub fn audit(
        &self,
        event: AuditEvent,
        user_id: Option<i64>,
        username: Option<&str>,
        ip: Option<&str>,
        detail: &str,
    ) {
        let result = self.with(|c| {
            c.execute(
                "INSERT INTO audit_log (at, event, user_id, username, ip, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![now_ms(), event.name(), user_id, username, ip, detail],
            )
        });
        if let Err(err) = result {
            log::error!("audit log: {err:#}");
        }
        let now = now_ms();
        let last = self.audit_pruned_at.load(Ordering::Relaxed);
        if now - last >= PRUNE_EVERY_MS
            && self.audit_pruned_at.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_ok()
            && let Err(err) = self.prune_audit_log()
        {
            log::error!("pruning the audit log: {err:#}");
        }
    }

    pub fn prune_audit_log(&self) -> anyhow::Result<()> {
        let now = now_ms();
        self.audit_pruned_at.store(now, Ordering::Relaxed);
        self.with(|c| c.execute("DELETE FROM audit_log WHERE at < ?1", [now - RETAIN_MS]).map(drop))
    }

    #[cfg(test)]
    pub fn audit_events(&self) -> Vec<(String, Option<String>)> {
        self.with(|c| {
            c.prepare("SELECT event, username FROM audit_log ORDER BY id")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        })
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_prunes_old_entries_once_a_day() {
        let store = Store::in_memory();
        let old = |store: &Store| {
            store.with(|c| c.execute("INSERT INTO audit_log (at, event) VALUES (1, 'sign_in')", [])).unwrap();
        };
        old(&store);
        store.audit(AuditEvent::SignIn, None, None, None, "");
        assert_eq!(store.audit_events().len(), 1, "the old entry went");
        old(&store);
        store.audit(AuditEvent::SignIn, None, None, None, "");
        assert_eq!(store.audit_events().len(), 3, "not again the same day");
    }
}
