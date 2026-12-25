//! `obop platform delete-account EMAIL` (D115, AA7): the operator deletes an account of the control
//! plane with everything it has, for a person who asks for it and cannot do it in the app.
//!
//! Without `--yes` it says what would go and changes nothing. With it the deletion begins: nobody
//! signs in to the account any more, and an account without an instance is gone when the command
//! returns. The instances are for the control plane that runs on the database to take down: this
//! command has no access to where they run, and two programs must not work on one instance.

use super::{Arc, Auth, Exit, fail};
use crate::ops::{guard_database, has, open_existing, take, usage};
use obop_platform::account_end::{self, Found};
use obop_storage::Backend;

/// `obop platform delete-account EMAIL [--yes] [--db URL]`.
pub(crate) fn delete_account(args: &mut Vec<String>) -> Exit {
    let url = take(args, "--db")
        .or_else(|| std::env::var("OBOP_DATABASE_URL").ok())
        .unwrap_or_else(|| "sqlite://obop-platform.db".into());
    let yes = has(args, "--yes");
    let [name] = args.as_slice() else {
        return Err(usage());
    };
    if name.starts_with("--") {
        return Err(usage());
    }
    let backend = open_existing(&url)?;
    guard_database(&backend, &url)?;
    let auth = Auth::new(backend.clone());
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let said = run(&backend, &auth, name, yes, at).map_err(|e| fail(&format!("error: {e}")))?;
    for l in said {
        println!("{l}");
    }
    Ok(())
}

/// What the command does, and the lines it prints.
pub(crate) fn run(
    b: &Arc<dyn Backend>,
    auth: &Auth,
    name: &str,
    yes: bool,
    at: u64,
) -> Result<Vec<String>, String> {
    let name = name.trim().to_lowercase();
    let found = account_end::look(&**b, &name)?;
    if found.is_nothing() {
        return Err(format!(
            "this database has no account {name} and no instance of it"
        ));
    }
    if !yes {
        let mut lines = goes(&name, &found);
        lines.push("nothing was changed; run it again with --yes to delete all of this".into());
        return Ok(lines);
    }
    account_end::begin(b, auth, &name, "operator", at)?;
    if found.standing.is_empty() && account_end::finish(b, auth, &name, at)? {
        return Ok(vec![format!("{name} is deleted")]);
    }
    let mut lines = goes(&name, &found);
    lines.push(
        "the deletion has begun: nobody can sign in to this account any more. The control plane that runs on this database takes the instances down, which it begins within five minutes, and then deletes the account"
            .into(),
    );
    lines.push("run the same command without --yes to see what is still there".into());
    Ok(lines)
}

/// What there is of the account, a line each.
fn goes(name: &str, found: &Found) -> Vec<String> {
    let mut lines = vec![if found.ending {
        format!("{name} is being deleted. Still there:")
    } else {
        format!("{name} would be deleted for good, with:")
    }];
    if found.account {
        lines.push("  the account, its password and everything that is signed in to it".into());
    }
    for i in &found.standing {
        let plan = if i.plan.is_empty() {
            String::new()
        } else {
            format!(", {}", i.plan)
        };
        let paid = if i.billing {
            "; its subscription is cancelled"
        } else {
            ""
        };
        lines.push(format!(
            "  the instance \"{}\" ({}, {}{plan}) and everything in it{paid}",
            i.name, i.slug, i.status
        ));
    }
    if found.gone > 0 {
        lines.push(format!(
            "  its name on {} of instances that are gone already",
            if found.gone == 1 {
                "the record".to_string()
            } else {
                format!("the {} records", found.gone)
            }
        ));
    }
    lines
}
