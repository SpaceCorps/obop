//! `obop admin users|groups|offboard|disable|enable|import` (D69): account administration for the
//! operator. Database access is the authority here, as for `admin create`; every change is
//! written to the security log with the actor `operator`.

use super::{Exit, Opts, csv, fail, open_app};
use crate::app::App;
use obop_auth::Auth;
use obop_commands::{ADMIN_GROUP, MfaApi, Principal};
use std::process::ExitCode;

fn accounts_app(o: &Opts) -> Result<(App, Auth), ExitCode> {
    let app = open_app(&Opts {
        demo: false,
        ..o.clone()
    })?;
    let auth = Auth::new(app.store.backend());
    Ok((app, auth))
}

fn operator() -> Principal {
    Principal::user("operator", &[ADMIN_GROUP])
}

/// `obop admin users`
pub fn users(o: &Opts) -> Exit {
    let (_, auth) = accounts_app(o)?;
    let list = auth
        .users(&operator())
        .map_err(|e| fail(&format!("{e:?}")))?;
    for u in list["users"].as_array().into_iter().flatten() {
        let status = if u["offboarded"] == true {
            "offboarded"
        } else if u["disabled"] == true {
            "disabled"
        } else if u["must_change_password"] == true {
            "must-change-password"
        } else {
            "active"
        };
        let groups: Vec<&str> = u["groups"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| g.as_str())
            .collect();
        println!(
            "{:<24} {:<20} 2fa={:<3} sessions={}  {}",
            u["name"].as_str().unwrap_or(""),
            status,
            if u["mfa_enabled"] == true {
                "on"
            } else {
                "off"
            },
            u["sessions"],
            groups.join(",")
        );
    }
    Ok(())
}

/// `obop admin groups USER [--groups a,b]`
pub fn groups(o: &Opts, user: &str, groups: Option<&str>) -> Exit {
    let (app, auth) = accounts_app(o)?;
    let Some(groups) = groups else {
        let list = auth
            .users(&operator())
            .map_err(|e| fail(&format!("{e:?}")))?;
        let name = user.trim().to_lowercase();
        let u = list["users"]
            .as_array()
            .and_then(|a| a.iter().find(|u| u["name"].as_str() == Some(&name)))
            .ok_or_else(|| fail(&format!("no user {name}")))?;
        println!("{name}: {}", u["groups"]);
        return Ok(());
    };
    let done = auth
        .operator_set_groups(user, &csv(Some(groups)), &app.dispatcher.known_groups())
        .map_err(|e| fail(&e))?;
    println!(
        "{}: {} -> {}{}",
        done["user"].as_str().unwrap_or(user),
        done["before"],
        done["after"],
        if done["changed"] == true {
            "  (takes effect on the next request; recorded in the security log)"
        } else {
            "  (no change)"
        }
    );
    Ok(())
}

/// `obop admin offboard USER [--note TEXT]`
pub fn offboard(o: &Opts, user: &str, note: Option<&str>) -> Exit {
    let (_, auth) = accounts_app(o)?;
    let done = auth
        .operator_offboard(user, note.unwrap_or(""))
        .map_err(|e| fail(&e))?;
    println!(
        "{} is disabled and offboarded: {} session(s), {} agent token(s), {} connected app(s) and {} device(s) of mobile apps ended for good; recorded in the security log",
        done["user"].as_str().unwrap_or(user),
        done["revoked_sessions"],
        done["revoked_agent_tokens"],
        done["revoked_apps"],
        done["revoked_devices"]
    );
    Ok(())
}

/// `obop admin disable|enable USER`
pub fn disable(o: &Opts, user: &str, disabled: bool) -> Exit {
    let (_, auth) = accounts_app(o)?;
    auth.operator_set_disabled(user, disabled)
        .map_err(|e| fail(&e))?;
    println!(
        "{user} is {}",
        if disabled {
            "disabled; its sessions ended"
        } else {
            "enabled (credentials revoked by an offboarding stay revoked)"
        }
    );
    Ok(())
}

/// `obop admin sso status`: the provider, who is bound, who signs in with Microsoft only, and the
/// administrators who are the way in when Microsoft cannot be reached (D91).
pub fn sso_status(o: &Opts) -> Exit {
    let (_, auth) = accounts_app(o)?;
    let s = auth.operator_sso_status().map_err(|e| fail(&e))?;
    match s["provider"].as_object() {
        Some(p) => println!(
            "provider: Microsoft Entra, tenant {}, client id {}, {}, client secret {}",
            p["tenant"].as_str().unwrap_or(""),
            p["client_id"].as_str().unwrap_or(""),
            if p["enabled"] == true {
                "enabled"
            } else {
                "not enabled"
            },
            if p["secret_set"] == true {
                "stored"
            } else {
                "not stored"
            }
        ),
        None => println!("provider: none configured"),
    }
    if let Some(p) = s["provider"].as_object() {
        print_open(&serde_json::Value::Object(p.clone()));
    }
    for a in s["accounts"].as_array().into_iter().flatten() {
        if a["bound"] == true || a["sso_only"] == true {
            println!(
                "{:<24} oid={}  {}; {}{}",
                a["name"].as_str().unwrap_or(""),
                a["oid"].as_str().unwrap_or("-"),
                if a["sso_only"] == true {
                    "signs in with Microsoft only"
                } else {
                    "bound"
                },
                match a["last_login_at"].as_str() {
                    Some(t) => format!("last signed in with Microsoft {t}"),
                    None => "has not signed in with Microsoft yet".to_string(),
                },
                if a["binding_current"] == false {
                    "; the binding is not to the tenant of the provider"
                } else {
                    ""
                }
            );
        }
    }
    let bg: Vec<&str> = s["break_glass"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n.as_str())
        .collect();
    println!(
        "break-glass administrators (password and a second factor): {}{}",
        if bg.is_empty() {
            "none".to_string()
        } else {
            bg.join(", ")
        },
        if s["break_glass_enough"] == true {
            String::new()
        } else {
            format!(
                "  (fewer than {}: no account can be made SSO-only yet)",
                min_words(auth.break_glass_min())
            )
        }
    );
    Ok(())
}

/// `obop admin sso configure --tenant GUID --client-id GUID [--secret-stdin] [--enabled|--disabled]`. The
/// client secret is read from stdin, never from an argument, and sealed under `OBOP_SECRET_KEY`.
pub fn sso_configure(
    o: &Opts,
    tenant: Option<&str>,
    client_id: Option<&str>,
    secret_stdin: bool,
    enabled: Option<bool>,
) -> Exit {
    let tenant = tenant.ok_or_else(|| fail("give --tenant (the tenant id, a GUID)"))?;
    let client_id = client_id
        .ok_or_else(|| fail("give --client-id (the application id of the app registration)"))?;
    let secret = if secret_stdin {
        eprintln!("client secret of the app registration, then Enter:");
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| fail(&e.to_string()))?;
        Some(line.trim_end_matches(['\r', '\n']).to_string())
    } else {
        None
    };
    let (_, auth) = accounts_app(o)?;
    let p = auth
        .operator_sso_configure(tenant, client_id, secret.as_deref(), enabled)
        .map_err(|e| fail(&e))?;
    println!(
        "Microsoft sign-in: tenant {}, client id {}, {}; recorded in the security log",
        p.tenant,
        p.client_id,
        if p.enabled { "enabled" } else { "not enabled" }
    );
    Ok(())
}

/// `obop admin sso clear`
pub fn sso_clear(o: &Opts) -> Exit {
    let (_, auth) = accounts_app(o)?;
    auth.operator_sso_clear().map_err(|e| fail(&e))?;
    println!(
        "Microsoft sign-in configuration removed (bindings stay); recorded in the security log"
    );
    Ok(())
}

/// `obop admin sso google configure --client-id ID [--secret-stdin] [--domains a,b|-]
/// [--enabled|--disabled]` (D125). The client secret is read from stdin, never from an argument.
pub fn google_configure(
    o: &Opts,
    client_id: Option<&str>,
    secret_stdin: bool,
    domains: Option<&str>,
    enabled: Option<bool>,
) -> Exit {
    let client_id = client_id
        .ok_or_else(|| fail("give --client-id (the client id of the Google OAuth client)"))?;
    let secret = if secret_stdin {
        eprintln!("client secret of the Google OAuth client, then Enter:");
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| fail(&e.to_string()))?;
        Some(line.trim_end_matches(['\r', '\n']).to_string())
    } else {
        None
    };
    let mut change = obop_commands::GoogleSsoChange::of(client_id);
    change.client_secret = secret;
    change.enabled = enabled;
    // `-` is the empty list: every connected Google account.
    change.allowed_domains = domains.map(|d| {
        d.split([',', ';', '|', ' '])
            .map(str::trim)
            .filter(|x| !x.is_empty() && *x != "-")
            .map(String::from)
            .collect()
    });
    let (_, auth) = accounts_app(o)?;
    let p = auth
        .operator_google_configure(&change)
        .map_err(|e| fail(&e))?;
    println!(
        "Google sign-in: client id {}, {}, allowed domains: {}; recorded in the security log",
        p.client_id,
        if p.enabled { "enabled" } else { "not enabled" },
        if p.allowed_domains.is_empty() {
            "any".to_string()
        } else {
            p.allowed_domains.join(", ")
        }
    );
    Ok(())
}

/// `obop admin sso google status | clear | bind USER EMAIL | unbind USER` (D125).
pub fn google(o: &Opts, words: &[&str]) -> Exit {
    let usage = || {
        fail(
            "usage: obop admin sso google status | configure --client-id ID [--secret-stdin] [--domains LIST] [--enabled|--disabled] | clear | bind USER EMAIL | unbind USER",
        )
    };
    match words {
        ["status"] => {
            let (_, auth) = accounts_app(o)?;
            let s = auth.operator_google_status().map_err(|e| fail(&e))?;
            match s["provider"].as_object() {
                Some(p) => {
                    let domains: Vec<&str> = p["allowed_domains"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|d| d.as_str())
                        .collect();
                    println!(
                        "provider: Google, client id {}, {}, client secret {}, allowed domains: {}",
                        p["client_id"].as_str().unwrap_or(""),
                        if p["enabled"] == true {
                            "enabled"
                        } else {
                            "not enabled"
                        },
                        if p["secret_set"] == true {
                            "stored"
                        } else {
                            "not stored"
                        },
                        if domains.is_empty() {
                            "any".to_string()
                        } else {
                            domains.join(", ")
                        }
                    );
                }
                None => println!("provider: Google is not configured"),
            }
            for a in s["accounts"].as_array().into_iter().flatten() {
                println!(
                    "{:<24} {:<10} {}{}",
                    a["name"].as_str().unwrap_or(""),
                    a["state"].as_str().unwrap_or(""),
                    a["email"].as_str().unwrap_or(""),
                    if a["passwordless"] == true {
                        "  (no password of its own)"
                    } else {
                        ""
                    }
                );
            }
        }
        ["clear"] => {
            let (_, auth) = accounts_app(o)?;
            auth.operator_google_clear().map_err(|e| fail(&e))?;
            println!(
                "Google sign-in configuration removed (connections stay); recorded in the security log"
            );
        }
        ["bind", user, email] => {
            let (_, auth) = accounts_app(o)?;
            let done = auth
                .operator_google_bind(user, email)
                .map_err(|e| fail(&e))?;
            println!("{done}");
        }
        ["unbind", user] => {
            let (_, auth) = accounts_app(o)?;
            let done = auth.operator_google_unbind(user).map_err(|e| fail(&e))?;
            println!("{done}");
        }
        _ => return Err(usage()),
    }
    Ok(())
}

/// `obop admin sso bind USER OID | unbind USER | only USER on|off`
pub fn sso_account(o: &Opts, verb: &str, user: &str, arg: Option<&str>) -> Exit {
    let (_, auth) = accounts_app(o)?;
    let done = match (verb, arg) {
        ("bind", Some(oid)) => auth.operator_sso_bind(user, oid),
        ("unbind", None) => auth.operator_sso_unbind(user),
        ("only", Some("on")) => auth.operator_sso_only(user, true),
        ("only", Some("off")) => auth.operator_sso_only(user, false),
        _ => {
            return Err(fail(
                "usage: obop admin sso bind USER OID | unbind USER | only USER on|off",
            ));
        }
    }
    .map_err(|e| fail(&e))?;
    println!("{done}");
    Ok(())
}

/// `obop admin sso set auto_create|trust_idp_for_admins on|off` and `obop admin sso set
/// allowed_domains|default_groups LIST` (D106): the open sign-in of the provider. A list is
/// separated by commas, semicolons, bars or spaces; `-` is the empty list.
pub fn sso_set(o: &Opts, setting: &str, value: &str) -> Exit {
    let mut change = obop_commands::SsoOpenChange::default();
    let flag = || match value {
        "on" | "true" => Ok(true),
        "off" | "false" => Ok(false),
        _ => Err(fail(&format!("{setting} is on or off, not {value:?}"))),
    };
    let list = || {
        if value == "-" {
            Vec::new()
        } else {
            split_cell_groups(value)
        }
    };
    match setting {
        "auto_create" => change.auto_create = Some(flag()?),
        "trust_idp_for_admins" => change.trust_idp_for_admins = Some(flag()?),
        "allowed_domains" => change.allowed_domains = Some(list()),
        "default_groups" => change.default_groups = Some(list()),
        _ => {
            return Err(fail(
                "usage: obop admin sso set auto_create|trust_idp_for_admins on|off, or set allowed_domains|default_groups LIST (- for none)",
            ));
        }
    }
    let (app, auth) = accounts_app(o)?;
    let s = auth
        .operator_sso_set_open(&change, &app.dispatcher.known_groups())
        .map_err(|e| fail(&e))?;
    print_open(&s);
    println!("recorded in the security log");
    Ok(())
}

fn words_of(v: &serde_json::Value) -> String {
    let w: Vec<&str> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str())
        .collect();
    if w.is_empty() {
        "none".into()
    } else {
        w.join(", ")
    }
}

fn print_open(s: &serde_json::Value) {
    let on = |k: &str| if s[k] == true { "on" } else { "off" };
    println!(
        "open sign-in: auto_create {}, allowed_domains {}, default_groups {}, trust_idp_for_admins {}",
        on("auto_create"),
        words_of(&s["allowed_domains"]),
        words_of(&s["default_groups"]),
        on("trust_idp_for_admins")
    );
}

/// The break-glass number as these lines say it: `two`, the default, which the scripts of a
/// deployment match, else the digits (`OBOP_SSO_BREAK_GLASS_MIN`).
fn min_words(min: usize) -> String {
    if min == 2 {
        "two".into()
    } else {
        min.to_string()
    }
}

/// What a change of the grant list did to the accounts. `min` is the break-glass number.
fn print_applied(done: &serde_json::Value, min: usize) {
    for a in done["applied"].as_array().into_iter().flatten() {
        println!(
            "  {}: added {}; removed {}{}{}",
            a["user"].as_str().unwrap_or(""),
            words_of(&a["added"]),
            words_of(&a["removed"]),
            if a["kept"].as_array().is_some_and(|k| !k.is_empty()) {
                format!(
                    "; kept {} (last enabled administrator)",
                    words_of(&a["kept"])
                )
            } else {
                String::new()
            },
            if a["held"].as_array().is_some_and(|h| !h.is_empty()) {
                format!(
                    "; held back {} (fewer than {} break-glass administrators)",
                    words_of(&a["held"]),
                    min_words(min)
                )
            } else {
                String::new()
            }
        );
    }
}

/// `obop admin sso grants [list] | get EMAIL | add EMAIL GROUPS | remove EMAIL | import FILE [--dry-run] |
/// export [--out FILE] | apply` (D106): the grant list of the instance.
pub fn sso_grants(o: &Opts, words: &[&str], dry_run: bool, out: Option<&str>) -> Exit {
    let (app, auth) = accounts_app(o)?;
    let known = app.dispatcher.known_groups();
    match words {
        [] | ["list"] => {
            let g = auth.operator_grants().map_err(|e| fail(&e))?;
            print_open(&g["settings"]);
            let entries = g["entries"].as_array().cloned().unwrap_or_default();
            if entries.is_empty() {
                println!("the grant list is empty");
            }
            for e in &entries {
                println!(
                    "{:<40} {}  (accounts: {})",
                    e["email"].as_str().unwrap_or(""),
                    words_of(&e["groups"]),
                    words_of(&e["accounts"])
                );
            }
            Ok(())
        }
        ["get", email] => {
            let g = auth.operator_grants().map_err(|e| fail(&e))?;
            let want = email.trim().to_lowercase();
            let entries = g["entries"].as_array().cloned().unwrap_or_default();
            let Some(e) = entries
                .iter()
                .find(|e| e["email"].as_str() == Some(want.as_str()))
            else {
                return Err(fail(&format!("{want} is not on the grant list")));
            };
            println!("email: {want}");
            println!("groups: {}", words_of(&e["groups"]));
            println!("accounts: {}", words_of(&e["accounts"]));
            Ok(())
        }
        ["add", email, groups] => {
            let done = auth
                .operator_grant_set(email, &split_cell_groups(groups), &known)
                .map_err(|e| fail(&e))?;
            println!(
                "{email}: the grant list now gives {}",
                words_of(&done["groups"])
            );
            print_applied(&done, auth.break_glass_min());
            Ok(())
        }
        ["remove", email] => {
            let done = auth.operator_grant_remove(email).map_err(|e| fail(&e))?;
            println!("{email}: removed from the grant list");
            print_applied(&done, auth.break_glass_min());
            Ok(())
        }
        ["import", file] => {
            let bytes =
                std::fs::read(file).map_err(|e| fail(&format!("cannot read {file}: {e}")))?;
            let rows = obop_pkg::grant_rows(&bytes).map_err(|e| fail(&format!("{file}: {e}")))?;
            let done = auth
                .operator_grants_import(&rows, &known, dry_run)
                .map_err(|e| fail(&e))?;
            println!(
                "{}{} entries: added {}; changed {}; removed {}",
                if dry_run {
                    "dry run, nothing changed: "
                } else {
                    ""
                },
                done["entries"],
                words_of(&done["added"]),
                words_of(&done["changed"]),
                words_of(&done["removed"])
            );
            print_applied(&done, auth.break_glass_min());
            Ok(())
        }
        ["export"] => {
            let g = auth.operator_grants().map_err(|e| fail(&e))?;
            let text = obop_pkg::grants_csv(&g["entries"]);
            match out {
                Some(path) => {
                    write_private(path, &text)
                        .map_err(|e| fail(&format!("cannot write {path}: {e}")))?;
                    println!("grant list written to {path}");
                }
                None => print!("{text}"),
            }
            Ok(())
        }
        ["apply"] => {
            let done = auth.operator_grants_apply().map_err(|e| fail(&e))?;
            println!("grant list applied");
            print_applied(&done, auth.break_glass_min());
            Ok(())
        }
        _ => Err(fail(
            "usage: obop admin sso grants [list] | get EMAIL | add EMAIL GROUPS | remove EMAIL | import FILE [--dry-run] | export [--out FILE] | apply",
        )),
    }
}

/// Groups in a cell of an import file: separated by commas, semicolons, bars or spaces.
pub fn split_cell_groups(cell: &str) -> Vec<String> {
    cell.split([',', ';', '|', ' '])
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(String::from)
        .collect()
}

/// Write `text` to a new file that only its owner can read. Refuses to overwrite.
pub fn write_private(path: &str, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(text.as_bytes())
}

/// `obop admin import FILE.csv [--dry-run] [--out FILE]`
pub fn import(o: &Opts, file: &str, dry_run: bool, out: Option<&str>) -> Exit {
    let bytes = std::fs::read(file).map_err(|e| fail(&format!("cannot read {file}: {e}")))?;
    let table = obop_commands::csv::parse(&bytes, obop_commands::csv::MAX_ROWS)
        .map_err(|e| fail(&format!("{file}: {e}")))?;
    let col = |names: &[&str]| {
        table
            .headers
            .iter()
            .position(|h| names.contains(&h.as_str()))
    };
    let (Some(name_col), groups_col) = (col(&["name", "username"]), col(&["groups"])) else {
        return Err(fail(&format!(
            "{file}: the first line must name the columns: name (required) and groups (optional)"
        )));
    };
    if let Some((_, bad)) = table
        .headers
        .iter()
        .enumerate()
        .find(|(i, _)| *i != name_col && Some(*i) != groups_col)
    {
        return Err(fail(&format!(
            "{file}: unknown column {bad:?}; the columns are name and groups"
        )));
    }
    if let Some(path) = out
        && !dry_run
        && std::path::Path::new(path).exists()
    {
        return Err(fail(&format!(
            "{path} exists already; choose a new file (it will hold passwords)"
        )));
    }
    let rows: Vec<obop_auth::ImportRow> = table
        .rows
        .iter()
        .zip(&table.lines)
        .map(|(r, line)| obop_auth::ImportRow {
            line: *line,
            name: r[name_col].clone(),
            groups: groups_col
                .map(|c| split_cell_groups(&r[c]))
                .unwrap_or_default(),
        })
        .collect();
    let (app, auth) = accounts_app(o)?;
    let outcomes = auth.import_users(&rows, &app.dispatcher.known_groups(), dry_run);
    let bad: Vec<_> = outcomes.iter().filter(|r| r.error.is_some()).collect();
    for r in &bad {
        eprintln!(
            "line {}: {}: {}",
            r.line,
            r.name,
            r.error.as_deref().unwrap_or("")
        );
    }
    if !bad.is_empty() {
        return Err(fail(&format!(
            "{} of {} row(s) refused; nothing was created",
            bad.len(),
            outcomes.len()
        )));
    }
    if dry_run {
        for r in &outcomes {
            println!(
                "would create {} with groups: {}",
                r.name,
                r.groups.join(", ")
            );
        }
        println!(
            "{} account(s) would be created (dry run: nothing was written)",
            outcomes.len()
        );
        return Ok(());
    }
    let text: String = outcomes
        .iter()
        .map(|r| {
            format!(
                "{},{}\n",
                r.name,
                r.temporary_password.as_deref().unwrap_or("")
            )
        })
        .collect();
    match out {
        Some(path) => {
            write_private(path, &format!("name,temporary_password\n{text}")).map_err(|e| {
                fail(&format!(
                    "accounts were created but {path} could not be written: {e}"
                ))
            })?;
            eprintln!(
                "temporary passwords written to {path} (readable by you only); each person changes theirs at the first sign-in"
            );
        }
        None => {
            println!("name,temporary_password");
            print!("{text}");
            eprintln!("shown once; each person changes their password at the first sign-in");
        }
    }
    eprintln!("created {} account(s)", outcomes.len());
    Ok(())
}
