//! Operator tools that work on a whole database: backup, restore and verification
//! ([`backup`]), scheduled backups with retention and off-host copies ([`schedule`],
//! [`retention`], [`sink`], [`catalog`]), migration gates ([`gates`]), restore drills ([`drill`]),
//! storage checks ([`doctor`], [`pgadmin`]), and secret rotation ([`secrets`]). The `obop`
//! binary wires them to the command line; nothing here talks to a network except the database
//! it is given and the sinks it is handed.

pub use obop_backup::{backup, fsutil, modbackup};
pub use obop_backup_schedule::{catalog, retention, schedule, sink};
pub mod doctor;
pub mod drill;
pub mod gates;
pub mod indexes;
pub mod pgadmin;
pub mod secrets;
#[cfg(test)]
use obop_ops_testkit as testkit;

/// One line of the security log (`security_event`) in the shape `obop-commands` writes it, as
/// `(id, fields)`, so that a migration rollback shows up beside the other things that happened to
/// the instance, written in the same transaction as the action it records.
pub(crate) fn audit_row(
    at: u64,
    actor: &str,
    kind: &str,
    detail: &str,
) -> (String, obop_storage::Fields) {
    let mut f = obop_storage::Fields::new();
    f.insert("user".into(), actor.into());
    f.insert("kind".into(), kind.into());
    f.insert("actor".into(), actor.into());
    f.insert("detail".into(), detail.into());
    f.insert("at".into(), backup::rfc3339(at).into());
    let id = format!("{at:012}-{}", obop_keys::hex(&obop_keys::random::<6>()));
    (id, f)
}

/// Write a security event on its own, for an action that has no transaction of its own. A
/// failure to write is reported and never stops the action being logged.
pub fn audit_event(
    backend: &dyn obop_storage::Backend,
    at: u64,
    actor: &str,
    kind: &str,
    detail: &str,
) {
    if let Err(e) = try_audit_event(backend, at, actor, kind, detail) {
        eprintln!("could not write security event {kind}: {e}");
    }
}

/// [`audit_event`] for a caller that must know whether the line was written (an operator command
/// whose action has already been committed and must not be reported as fully logged when it was
/// not).
pub fn try_audit_event(
    backend: &dyn obop_storage::Backend,
    at: u64,
    actor: &str,
    kind: &str,
    detail: &str,
) -> Result<(), String> {
    let (id, f) = audit_row(at, actor, kind, detail);
    backend
        .insert("security_event", &id, &f)
        .map_err(|e| e.to_string())
}
