use super::{Auth, Exit, Opts, csv, fail, open_app};
use std::io::BufRead;

pub(super) fn admin_create(o: &Opts, user: &str, groups: Option<&str>, all: bool) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let groups = if all { app.all_groups() } else { csv(groups) };
    eprintln!("password for {user} (min 12 characters), then Enter:");
    let mut pw = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut pw)
        .map_err(|e| fail(&e.to_string()))?;
    // The lock of the set-up page, so the two cannot both make a first account, and a line in the
    // security log (D96).
    Auth::new(app.store.backend())
        .create_user_from_cli(user, pw.trim_end_matches(['\r', '\n']), &groups)
        .map_err(|e| fail(&e))?;
    println!(
        "created {user} with groups: {}",
        if groups.is_empty() {
            "(none)".into()
        } else {
            groups.join(", ")
        }
    );
    Ok(())
}

/// `obop service-key hash` (D102): read a key from standard input and print the line that
/// `service_key.import` takes. The key is never printed, stored or sent anywhere; no database is
/// opened. A key that is too short or too dull is refused, which is the check a bare hash cannot
/// have.
pub(super) fn service_key_hash() -> Exit {
    use std::io::IsTerminal;
    let line = service_key_line(&mut std::io::stdin().lock(), std::io::stdin().is_terminal())
        .map_err(|e| fail(&e))?;
    println!("{line}");
    Ok(())
}

/// The line `obop service-key hash` prints for the key on the first line of `input`. A key typed
/// at a terminal would be echoed on the screen and stay in its scrollback, which is what this tool
/// exists to avoid, so a terminal is refused: the key is piped in.
pub(crate) fn service_key_line(
    input: &mut impl std::io::BufRead,
    is_terminal: bool,
) -> Result<String, String> {
    if is_terminal {
        return Err(concat!(
            "the key is read from standard input and is not typed at a terminal, where it would be ",
            "shown and kept in the scrollback; pipe it in, for example ",
            "`printf '%s\n' \"$OLD_KEY\" | obop service-key hash`"
        )
        .into());
    }
    let mut key = String::new();
    input.read_line(&mut key).map_err(|e| e.to_string())?;
    obop_auth::service::hash_key_for_import(&key)
}

/// `obop admin reset-mfa USER`: the operator's way back in when a user lost both the device and
/// the recovery codes. Needs direct database access, which is the proof of authority.
pub(super) fn admin_reset_mfa(o: &Opts, user: &str) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    Auth::new(app.store.backend())
        .operator_reset_mfa(user)
        .map_err(|e| fail(&e))?;
    println!(
        "two-factor removed for {user}; their sessions are revoked; the reset is in the security log"
    );
    Ok(())
}

pub(super) fn clone_opts(o: &Opts) -> Opts {
    Opts {
        db: o.db.clone(),
        token: o.token.clone(),
        demo: o.demo,
        dev_auth: o.dev_auth,
        public_site: o.public_site,
        trust_proxy: o.trust_proxy,
        admin_prefix: o.admin_prefix.clone(),
        build: o.build.clone(),
    }
}

pub(super) fn agent_token(o: &Opts, user: &str, scopes: Option<&str>, label: Option<&str>) -> Exit {
    let app = open_app(&Opts {
        demo: false,
        ..clone_opts(o)
    })?;
    let auth = Auth::new(app.store.backend());
    let owner = auth
        .try_principal(user)
        .map_err(|e| fail(&format!("cannot read the user {user}: {e}")))?
        .ok_or_else(|| fail(&format!("no user {user}")))?;
    let t = auth
        .issue_agent_token_by_operator(
            &owner,
            &csv(scopes),
            label.unwrap_or("agent"),
            &app.dispatcher.known_groups(),
        )
        .map_err(|e| fail(&e))?;
    println!("{t}");
    eprintln!("shown once; store it like a password");
    Ok(())
}
