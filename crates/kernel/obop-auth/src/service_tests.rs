//! D102 part 1: service accounts. Named acceptance tests, in the order of the record.

use super::*;
use crate::EVENT_TABLE;
use crate::mfa_tests::{PW, Rig, T0, rig, user_with};
use crate::service::{SERVICE_KEY_MAX_DAYS, hash_key_for_import};
use obop_commands::{
    ADMIN_GROUP, NewKey, PrincipalKind, ServiceApi, ServiceError, ServiceLimits, ServiceUse,
};

const DAY: u64 = 86_400;
/// A long key with many different characters, as the tool wants.
const OLD_KEY: &str = "legacy-Key_0123456789-AbCdEfGhIjKlMnOp";

fn known() -> Vec<String> {
    ["reports.read", "sales.user", "hr.admin", ADMIN_GROUP]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

fn names(g: &[&str]) -> Vec<String> {
    g.iter().map(|s| s.to_string()).collect()
}

fn root() -> Principal {
    Principal::user("root", &[ADMIN_GROUP])
}

fn account(r: &Rig, name: &str, groups: &[&str]) {
    r.a.create(
        &root(),
        name,
        "a test account",
        &names(groups),
        ServiceLimits::default(),
        &known(),
    )
    .unwrap();
}

fn plain(days: u64) -> NewKey<'static> {
    NewKey {
        label: "test",
        days,
        contracts: &[],
    }
}

fn issue(r: &Rig, name: &str, days: u64) -> String {
    r.a.issue_key(&root(), name, &plain(days)).unwrap()["key"]
        .as_str()
        .unwrap()
        .to_string()
}

fn core(a: &Auth, key: &str) -> Result<Principal, ServiceError> {
    a.resolve_service(key, ServiceUse::CORE)
}

fn events(r: &Rig, kind: &str) -> Vec<(String, String, String)> {
    let mut v: Vec<_> =
        r.b.list(EVENT_TABLE)
            .unwrap()
            .into_iter()
            .filter(|(_, f)| f["kind"] == kind)
            .map(|(_, f)| {
                (
                    f["user"].as_str().unwrap().to_string(),
                    f["actor"].as_str().unwrap().to_string(),
                    f["detail"].as_str().unwrap().to_string(),
                )
            })
            .collect();
    v.sort();
    v
}

/// Everything the store holds, as one text, for "appears nowhere".
fn everything(r: &Rig) -> String {
    let mut all = String::new();
    for model in [
        "auth_service",
        "auth_token",
        "auth_user",
        EVENT_TABLE,
        "obop_setting",
    ] {
        for (id, f) in r.b.list(model).unwrap_or_default() {
            all.push_str(&format!("{model} {id} {}\n", J::Object(f)));
        }
    }
    all
}

#[test]
fn a_service_account_has_no_password_no_session_and_no_sign_in() {
    let r = rig();
    account(&r, "report", &["reports.read"]);
    // No user exists, so nothing signs in under the name, with the id or with any password.
    assert_eq!(r.a.user_count(), 0);
    for who in ["report", "service:report", "Service:Report"] {
        assert!(r.a.login(who, PW).is_err(), "{who}");
        assert!(r.a.login_step(who, PW).is_err(), "{who}");
        assert!(r.a.principal(who).is_none(), "{who}");
        assert!(r.a.password_hash(who).is_none(), "{who}");
    }
    let key = issue(&r, "report", 30);
    // `resolve` and `resolve_with_audience` never give a service principal, so a route that has
    // not asked for one cannot be reached with a key.
    assert!(r.a.resolve(&key).is_none());
    assert!(r.a.resolve_with_audience(&key).is_none());
    assert!(r.a.is_service_key(&key));
    assert!(!r.a.is_service_key("obop_not_a_key"));
    // The key as a password does nothing either.
    assert!(r.a.login("report", &key).is_err());
    let p = core(&r.a, &key).unwrap();
    assert_eq!(p.kind, PrincipalKind::Service);
    assert_eq!(p.id, "service:report");
    assert!(!p.is_person());
    assert!(p.scopes.is_none());
    assert!(p.allows("reports.read") && !p.allows("sales.user"));
    // A service account holds no session either: the table of accounts has no password field.
    let rec = r.b.get("auth_service", "report").unwrap().unwrap();
    for k in ["password_hash", "epoch", "totp", "sso"] {
        assert!(!rec.contains_key(k), "{k}");
    }
    assert!(r.a.service_principal("nobody").is_none());
    assert_eq!(
        r.a.service_principal("Report").unwrap().id,
        "service:report"
    );
}

#[test]
fn a_service_name_cannot_clash_with_a_user() {
    let r = rig();
    user_with(&r.a, "report", &["base.user"]);
    account(&r, "report", &["reports.read"]);
    let user = r.a.principal("report").unwrap();
    let svc = r.a.service_principal("report").unwrap();
    assert_ne!(user.id, svc.id);
    assert_eq!(user.kind, PrincipalKind::User);
    assert_eq!(svc.kind, PrincipalKind::Service);
    // No user name may hold the colon, which is what keeps the ids apart.
    assert!(r.a.create_user("service:x", PW, &[]).is_err());
    // And a service name is checked.
    for bad in [
        "",
        " ",
        "a b",
        "a:b",
        "-a",
        ".a",
        "a/b",
        &"x".repeat(49),
        "ä",
    ] {
        assert!(
            r.a.create(&root(), bad, "", &[], ServiceLimits::default(), &known())
                .is_err(),
            "{bad:?}"
        );
    }
    // A name is unique, whatever its case.
    assert!(
        r.a.create(
            &root(),
            "REPORT",
            "",
            &[],
            ServiceLimits::default(),
            &known()
        )
        .unwrap_err()
        .contains("exists")
    );
}

#[test]
fn a_key_needs_an_expiry_and_never_outlives_the_cap() {
    let r = rig();
    account(&r, "report", &[]);
    for days in [0, SERVICE_KEY_MAX_DAYS + 1, 10_000] {
        let e = r.a.issue_key(&root(), "report", &plain(days)).unwrap_err();
        assert!(e.contains("must end"), "{days}: {e}");
    }
    let key = issue(&r, "report", SERVICE_KEY_MAX_DAYS);
    let rows = r.a.list_keys(&root(), Some("report")).unwrap();
    assert_eq!(rows[0]["expires_at"], T0 + 180 * DAY);
    assert_eq!(rows[0]["status"], "live");
    assert_eq!(rows[0]["days_left"], 180);
    assert!(core(&r.a, &key).is_ok());
    r.a.set_clock_for_test(T0 + 180 * DAY - 1);
    assert!(core(&r.a, &key).is_ok());
    r.a.set_clock_for_test(T0 + 180 * DAY);
    assert_eq!(core(&r.a, &key), Err(ServiceError::Unknown));
    assert_eq!(r.a.list_keys(&root(), None).unwrap()[0]["status"], "ended");
    // An imported key has the same cap.
    let h = hash_key_for_import(OLD_KEY).unwrap();
    assert!(
        r.a.import_key(&root(), "report", &h, &plain(181), false)
            .is_err()
    );
}

#[test]
fn the_purge_of_ended_sign_ins_keeps_the_rows_of_service_keys() {
    let r = rig();
    account(&r, "report", &[]);
    // One key revoked at once (it would have lasted 180 days), one that simply ends.
    let revoked = issue(&r, "report", 180);
    let id = r.a.list_keys(&root(), Some("report")).unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    r.a.revoke_key(&root(), "report", &id).unwrap();
    let _short = issue(&r, "report", 30);
    // More than a day after both ended, the purge of ended sign-ins runs.
    r.a.set_clock_for_test(T0 + 40 * DAY);
    r.a.purge_tokens();
    let rows = r.a.list_keys(&root(), Some("report")).unwrap();
    let mut status: Vec<_> = rows.iter().map(|k| k["status"].as_str().unwrap()).collect();
    status.sort();
    assert_eq!(status, ["ended", "revoked"], "{rows:?}");
    assert_eq!(core(&r.a, &revoked), Err(ServiceError::Unknown));
    // The hash of the revoked key is still stored, so it cannot be brought back by an import.
    let again = hash_key_for_import(&revoked).unwrap();
    let e = r.a.import_key(&root(), "report", &again, &plain(30), false);
    assert!(e.is_err(), "a revoked key was imported again: {e:?}");
}

#[test]
fn a_third_live_key_is_refused_until_one_ends() {
    let r = rig();
    account(&r, "report", &[]);
    let a = issue(&r, "report", 30);
    let b = issue(&r, "report", 60);
    let e = r.a.issue_key(&root(), "report", &plain(30)).unwrap_err();
    assert!(e.starts_with("two_keys_live:"), "{e}");
    let rows = r.a.list_keys(&root(), Some("report")).unwrap();
    assert_eq!(rows.len(), 2);
    // Revoke one: a third may be made, and the other is untouched.
    let id = rows.iter().find(|k| k["days_left"] == 30).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    r.a.revoke_key(&root(), "report", &id).unwrap();
    assert!(core(&r.a, &a).is_err());
    assert!(core(&r.a, &b).is_ok());
    let c = issue(&r, "report", 30);
    assert!(core(&r.a, &c).is_ok());
    assert!(r.a.issue_key(&root(), "report", &plain(30)).is_err());
    // A key that has ended is no longer counted.
    r.a.set_clock_for_test(T0 + 45 * DAY);
    assert!(core(&r.a, &c).is_err(), "ended");
    let d = issue(&r, "report", 30);
    assert!(core(&r.a, &d).is_ok());
}

#[test]
fn two_keys_are_never_live_above_two_across_threads() {
    let r = rig();
    account(&r, "report", &[]);
    let a = Arc::new(r.a);
    let made: usize = (0..8)
        .map(|_| {
            let a = a.clone();
            std::thread::spawn(move || a.issue_key(&root(), "report", &plain(30)).is_ok())
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|t| usize::from(t.join().unwrap()))
        .sum();
    assert_eq!(made, 2, "exactly two of eight concurrent requests win");
    let live = a
        .list_keys(&root(), Some("report"))
        .unwrap()
        .iter()
        .filter(|k| k["status"] == "live")
        .count();
    assert_eq!(live, 2);
}

#[test]
fn keys_are_stored_as_hashes_and_the_key_appears_nowhere() {
    let r = rig();
    account(&r, "report", &["reports.read"]);
    let key = issue(&r, "report", 30);
    assert!(key.starts_with("obop_svc_") && key.len() == "obop_svc_".len() + 64);
    let h = hash_key_for_import(OLD_KEY).unwrap();
    r.a.import_key(&root(), "report", &h, &plain(30), false)
        .unwrap();
    // Use, refuse and revoke, so that every line that can be written has been.
    core(&r.a, &key).unwrap();
    let id = r.a.list_keys(&root(), None).unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    r.a.revoke_key(&root(), "report", &id).unwrap();
    let _ = core(&r.a, &key);
    let dump = everything(&r);
    assert!(!dump.contains(&key), "the key is in the store");
    assert!(!dump.contains(OLD_KEY), "the old key is in the store");
    assert!(!dump.contains(&key["obop_svc_".len()..]));
    // The hash is the id of the record of the key, and only there: the log does not hold it.
    assert!(dump.contains(&token_hash(&key)));
    let log: String =
        r.b.list(EVENT_TABLE)
            .unwrap()
            .iter()
            .map(|(_, f)| J::Object(f.clone()).to_string())
            .collect();
    assert!(!log.contains(&token_hash(&key)));
    assert!(!log.contains(&token_hash(OLD_KEY)));
    // Listing shows a key id and never the hash.
    let rows = J::Array(r.a.list_keys(&root(), None).unwrap()).to_string();
    assert!(!rows.contains(&token_hash(&key)) && !rows.contains(&key));
}

#[test]
fn an_imported_hash_authenticates_and_its_plaintext_was_never_here() {
    let r = rig();
    account(&r, "legacy", &["reports.read"]);
    let h = hash_key_for_import(OLD_KEY).unwrap();
    assert!(h.starts_with("obop-key-hash-v1:"));
    let contracts = names(&["reports@1"]);
    let row =
        r.a.import_key(
            &root(),
            "legacy",
            &h,
            &NewKey {
                label: "the dashboard",
                days: 90,
                contracts: &contracts,
            },
            false,
        )
        .unwrap();
    assert_eq!(row["imported"], true);
    assert_eq!(row["contracts"], json!(["reports@1"]));
    let door = ServiceUse {
        contract: Some("reports@1"),
        via: "route reports.list",
    };
    // The key the outside caller holds, in whatever spelling it had, now works at that door.
    let p = r.a.resolve_service(OLD_KEY, door).unwrap();
    assert_eq!(p.id, "service:legacy");
    assert!(p.allows("reports.read"));
    // A near miss does not.
    assert_eq!(
        r.a.resolve_service(&OLD_KEY.replace('K', "k"), door),
        Err(ServiceError::Unknown)
    );
    assert!(!everything(&r).contains(OLD_KEY));
    // It ends like any key.
    r.a.set_clock_for_test(T0 + 91 * DAY);
    assert_eq!(
        r.a.resolve_service(OLD_KEY, door),
        Err(ServiceError::Unknown)
    );
}

#[test]
fn a_bare_hash_needs_unchecked_and_the_tool_form_does_not() {
    let r = rig();
    account(&r, "legacy", &[]);
    let bare = token_hash(OLD_KEY);
    let e = r.a.import_key(&root(), "legacy", &bare, &plain(30), false);
    assert!(e.unwrap_err().contains("bare hash"));
    // The same bare hash with the flag, in either case.
    r.a.import_key(&root(), "legacy", &bare.to_uppercase(), &plain(30), true)
        .unwrap();
    assert!(core(&r.a, OLD_KEY).is_ok());
    // The tool's form with a wrong check is refused, flag or not: it was mistyped.
    let tool = hash_key_for_import("another-Key_0123456789-QrStUvWxYzAbCd").unwrap();
    let mut broken = tool.clone();
    broken.pop();
    broken.push(if tool.ends_with('0') { '1' } else { '0' });
    for unchecked in [false, true] {
        let e =
            r.a.import_key(&root(), "legacy", &broken, &plain(30), unchecked);
        assert!(e.unwrap_err().contains("check"), "{unchecked}");
    }
    r.a.import_key(&root(), "legacy", &tool, &plain(30), false)
        .unwrap();
    // Not a hash at all.
    for junk in ["", "abc", &"g".repeat(64), "obop-key-hash-v1:abc"] {
        assert!(
            r.a.import_key(&root(), "legacy", junk, &plain(30), true)
                .is_err()
        );
    }
}

#[test]
fn the_hash_tool_refuses_a_short_or_dull_key() {
    assert!(hash_key_for_import("short").is_err());
    assert!(
        hash_key_for_import(&"a".repeat(64)).is_err(),
        "one character"
    );
    assert!(
        hash_key_for_import(&"ab12".repeat(16)).is_err(),
        "four characters"
    );
    assert!(hash_key_for_import("has a space in it 0123456789 AbCdEfGhIj").is_err());
    assert!(hash_key_for_import("tab\there-0123456789-AbCdEfGhIjKlMnOp").is_err());
    // A line end from `echo` is not part of the key.
    assert_eq!(
        hash_key_for_import(&format!("{OLD_KEY}\n")).unwrap(),
        hash_key_for_import(OLD_KEY).unwrap()
    );
    assert_eq!(
        hash_key_for_import(&format!("{OLD_KEY}\r\n")).unwrap(),
        hash_key_for_import(OLD_KEY).unwrap()
    );
}

#[test]
fn the_hash_of_a_stored_key_is_refused() {
    let r = rig();
    account(&r, "a", &[]);
    account(&r, "b", &[]);
    let h = hash_key_for_import(OLD_KEY).unwrap();
    r.a.import_key(&root(), "a", &h, &plain(30), false).unwrap();
    for who in ["a", "b"] {
        let e = r.a.import_key(&root(), who, &h, &plain(30), false);
        assert!(e.unwrap_err().contains("already stored"), "{who}");
    }
    // One key never serves two accounts.
    assert_eq!(core(&r.a, OLD_KEY).unwrap().id, "service:a");
    // Nor can the hash of a session token or an agent token be taken over.
    user_with(&r.a, "ada", &["base.user"]);
    let session = crate::mfa_tests::session(&r.a, "ada").0;
    let e =
        r.a.import_key(&root(), "b", &token_hash(&session), &plain(30), true);
    assert!(e.unwrap_err().contains("already stored"));
}

#[test]
fn a_revoked_key_stops_at_once_in_every_process() {
    let r = rig();
    account(&r, "report", &[]);
    // A second server process on the same store.
    let other = Auth::with_test_params(r.b.clone());
    other.set_clock_for_test(T0);
    for trial in 0..100 {
        let key = issue(&r, "report", 30);
        assert!(core(&r.a, &key).is_ok(), "{trial}");
        assert!(core(&other, &key).is_ok(), "{trial}");
        let id =
            r.a.list_keys(&root(), Some("report"))
                .unwrap()
                .into_iter()
                .find(|k| k["status"] == "live")
                .map(|k| k["id"].as_str().unwrap().to_string())
                .unwrap_or_else(|| panic!("trial {trial}"));
        r.a.revoke_key(&root(), "report", &id).unwrap();
        assert_eq!(core(&other, &key), Err(ServiceError::Unknown), "{trial}");
        assert_eq!(core(&r.a, &key), Err(ServiceError::Unknown), "{trial}");
        // Revoking twice is an error and changes nothing.
        assert!(r.a.revoke_key(&root(), "report", &id).is_err());
        // The rate window of the account does not run out over the trials.
        r.b.counter_reset("auth.svc.rate:report").unwrap();
    }
}

#[test]
fn a_disabled_or_retired_account_stops_all_its_keys() {
    let r = rig();
    account(&r, "report", &["reports.read"]);
    let k1 = issue(&r, "report", 30);
    let k2 = issue(&r, "report", 30);
    r.a.set_disabled(&root(), "report", true).unwrap();
    assert_eq!(core(&r.a, &k1), Err(ServiceError::Unknown));
    assert_eq!(core(&r.a, &k2), Err(ServiceError::Unknown));
    assert!(r.a.service_principal("report").is_none());
    r.a.set_disabled(&root(), "report", false).unwrap();
    assert!(core(&r.a, &k1).is_ok() && core(&r.a, &k2).is_ok());
    let done = r.a.retire(&root(), "report", "not needed").unwrap();
    assert_eq!(done["revoked_keys"], 2);
    assert_eq!(done["account"]["retired"], true);
    assert_eq!(core(&r.a, &k1), Err(ServiceError::Unknown));
    // Enabling does not bring a retired account back, and nothing more can be made for it.
    assert!(r.a.set_disabled(&root(), "report", false).is_err());
    assert!(r.a.issue_key(&root(), "report", &plain(30)).is_err());
    assert!(r.a.set_groups(&root(), "report", &[], &known()).is_err());
    assert_eq!(core(&r.a, &k1), Err(ServiceError::Unknown));
}

#[test]
fn retire_keeps_the_record_and_revokes_for_good() {
    let r = rig();
    account(&r, "report", &[]);
    issue(&r, "report", 30);
    r.a.retire(&root(), "report", "").unwrap();
    // The record stays, so the log has a name to point at; its keys are revoked, not deleted.
    assert!(r.b.get("auth_service", "report").unwrap().is_some());
    let rows = r.a.list_keys(&root(), Some("report")).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["status"], "revoked");
    let log = events(&r, "service_account_retired");
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].0, "service:report");
    assert!(log[0].2.contains("1 live key(s) revoked for good"));
    // The name cannot be made again.
    assert!(
        r.a.create(
            &root(),
            "report",
            "",
            &[],
            ServiceLimits::default(),
            &known()
        )
        .is_err()
    );
}

#[test]
fn groups_are_read_at_every_request() {
    let r = rig();
    account(&r, "report", &["reports.read"]);
    let key = issue(&r, "report", 30);
    assert!(core(&r.a, &key).unwrap().allows("reports.read"));
    let done =
        r.a.set_groups(&root(), "report", &names(&["sales.user"]), &known())
            .unwrap();
    assert_eq!(done["before"], json!(["reports.read"]));
    assert_eq!(done["after"], json!(["sales.user"]));
    let p = core(&r.a, &key).unwrap();
    assert!(p.allows("sales.user") && !p.allows("reports.read"));
    let log = events(&r, "service_account_groups");
    assert_eq!(log.len(), 1);
    assert!(log[0].2.contains("[reports.read]") && log[0].2.contains("[sales.user]"));
}

#[test]
fn a_service_may_not_hold_an_administrative_group() {
    let r = rig();
    let mut known = known();
    known.extend(names(&["platform.audit", "billing_admin"]));
    for bad in [
        ADMIN_GROUP,
        "platform.audit",
        "hr.admin",
        "billing_admin",
        "*",
        "no.such.group",
    ] {
        let e = r.a.create(
            &root(),
            "x",
            "",
            &names(&["reports.read", bad]),
            ServiceLimits::default(),
            &known,
        );
        assert!(e.is_err(), "{bad}");
    }
    assert!(
        r.b.get("auth_service", "x").unwrap().is_none(),
        "nothing was made"
    );
    account(&r, "x", &["reports.read"]);
    let e = r.a.set_groups(&root(), "x", &names(&[ADMIN_GROUP]), &known);
    assert!(e.unwrap_err().contains("administrative"));
    assert!(
        core(&r.a, &issue(&r, "x", 30))
            .unwrap()
            .groups
            .contains("reports.read")
    );
    // The refusal does not depend on who asks: an administrator is refused as well.
    assert!(
        !core(&r.a, &issue(&r, "x", 30))
            .unwrap()
            .allows("sales.user")
    );
}

#[test]
fn a_contract_key_is_refused_on_the_core_and_a_core_key_on_a_contract() {
    let r = rig();
    account(&r, "report", &["reports.read"]);
    let core_key = issue(&r, "report", 30);
    let contracts = names(&["reports@1", "other@2"]);
    let row =
        r.a.import_key(
            &root(),
            "report",
            &hash_key_for_import(OLD_KEY).unwrap(),
            &NewKey {
                label: "c",
                days: 30,
                contracts: &contracts,
            },
            false,
        )
        .unwrap();
    assert_eq!(row["contracts"], json!(["other@2", "reports@1"]));
    let at = |c| ServiceUse {
        contract: Some(c),
        via: "route",
    };
    assert!(core(&r.a, &core_key).is_ok());
    assert_eq!(core(&r.a, OLD_KEY), Err(ServiceError::WrongSurface));
    assert!(r.a.resolve_service(OLD_KEY, at("reports@1")).is_ok());
    assert!(r.a.resolve_service(OLD_KEY, at("other@2")).is_ok());
    assert_eq!(
        r.a.resolve_service(OLD_KEY, at("reports@2")),
        Err(ServiceError::WrongSurface)
    );
    assert_eq!(
        r.a.resolve_service(&core_key, at("reports@1")),
        Err(ServiceError::WrongSurface)
    );
    // A malformed contract is refused when the key is made.
    for bad in [
        "reports",
        "Reports@1",
        "r@",
        "r@x",
        "r@12345",
        "@1",
        "r s@1",
    ] {
        let c = names(&[bad]);
        let e = r.a.issue_key(
            &root(),
            "report",
            &NewKey {
                label: "",
                days: 1,
                contracts: &c,
            },
        );
        assert!(e.is_err(), "{bad}");
    }
}

#[test]
fn the_per_minute_limit_is_the_accounts_own_and_a_refusal_says_when_to_retry() {
    let r = rig();
    r.a.create(
        &root(),
        "slow",
        "",
        &[],
        ServiceLimits {
            per_minute: 3,
            bulk_per_minute: 2,
            uploads_per_10_minutes: 1,
        },
        &known(),
    )
    .unwrap();
    account(&r, "fast", &[]);
    let (slow, fast) = (issue(&r, "slow", 30), issue(&r, "fast", 30));
    let p = core(&r.a, &slow).unwrap();
    assert_eq!(
        p.service,
        Some(ServiceLimits {
            per_minute: 3,
            bulk_per_minute: 2,
            uploads_per_10_minutes: 1
        })
    );
    assert!(core(&r.a, &slow).is_ok() && core(&r.a, &slow).is_ok());
    match core(&r.a, &slow) {
        Err(ServiceError::RateLimited { retry_after }) => {
            assert!((1..=60).contains(&retry_after), "{retry_after}")
        }
        other => panic!("{other:?}"),
    }
    // Another account has its own count.
    for _ in 0..50 {
        assert!(core(&r.a, &fast).is_ok());
    }
    // A change of limits takes effect on the next call, and is checked.
    r.a.set_limits(&root(), "slow", Some(1000), None, Some(0))
        .unwrap();
    assert!(core(&r.a, &slow).is_ok());
    let p = core(&r.a, &slow).unwrap();
    assert_eq!(p.service.unwrap().uploads_per_10_minutes, 0);
    assert_eq!(p.service.unwrap().bulk_per_minute, 2, "the others stay");
    for (a, b, c) in [
        (Some(0), None, None),
        (Some(100_001), None, None),
        (None, Some(1001), None),
        (None, None, Some(10_001)),
    ] {
        assert!(r.a.set_limits(&root(), "slow", a, b, c).is_err());
    }
    // A refused call is not an event of the log for a key nobody has.
    assert!(events(&r, "service_key_refused").is_empty());
}

#[test]
fn use_is_logged_once_an_hour_and_refusals_are_logged() {
    let r = rig();
    account(&r, "report", &[]);
    let key = issue(&r, "report", 30);
    for _ in 0..5 {
        core(&r.a, &key).unwrap();
    }
    let used = events(&r, "service_key_used");
    assert_eq!(used.len(), 1, "the first use, not every call");
    assert_eq!(used[0].0, "service:report");
    assert!(used[0].2.contains("rest"));
    // A key nobody knows leaves nothing in the log, however often it is tried.
    for _ in 0..5 {
        assert_eq!(core(&r.a, "obop_svc_0000"), Err(ServiceError::Unknown));
    }
    assert!(events(&r, "service_key_refused").is_empty());
    // A known key that is refused is logged once, with its reason.
    let id = r.a.list_keys(&root(), None).unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    r.a.revoke_key(&root(), "report", &id).unwrap();
    for _ in 0..5 {
        assert_eq!(core(&r.a, &key), Err(ServiceError::Unknown));
    }
    let refused = events(&r, "service_key_refused");
    assert_eq!(refused.len(), 1);
    assert!(refused[0].2.contains(&id) && refused[0].2.contains("revoked"));
    // The other reasons are logged on their own.
    let k2 = issue(&r, "report", 30);
    r.a.set_disabled(&root(), "report", true).unwrap();
    assert!(core(&r.a, &k2).is_err());
    assert_eq!(events(&r, "service_key_refused").len(), 2);
    // The changes are logged with the administrator as the actor.
    for kind in [
        "service_account_created",
        "service_key_issued",
        "service_key_revoked",
        "service_account_disabled",
    ] {
        let log = events(&r, kind);
        assert!(!log.is_empty(), "{kind}");
        assert_eq!(log[0].0, "service:report", "{kind}");
        assert_eq!(log[0].1, "root", "{kind}");
    }
}

#[test]
fn last_use_is_stored_at_most_every_five_minutes() {
    let r = rig();
    account(&r, "report", &[]);
    let key = issue(&r, "report", 30);
    let last = |r: &Rig| r.a.list_keys(&root(), None).unwrap()[0]["last_used_at"].as_u64();
    assert_eq!(last(&r), None);
    core(&r.a, &key).unwrap();
    assert_eq!(last(&r), Some(T0));
    r.a.set_clock_for_test(T0 + 200);
    core(&r.a, &key).unwrap();
    assert_eq!(last(&r), Some(T0), "within five minutes");
    r.a.set_clock_for_test(T0 + 300);
    core(&r.a, &key).unwrap();
    assert_eq!(last(&r), Some(T0 + 300));
    assert_eq!(
        r.a.list_accounts(&root()).unwrap()[0]["last_used_at"],
        T0 + 300
    );
}

#[test]
fn the_list_says_when_a_key_is_about_to_end() {
    let r = rig();
    account(&r, "report", &[]);
    issue(&r, "report", 10);
    issue(&r, "report", 90);
    let rows = r.a.list_keys(&root(), Some("report")).unwrap();
    let soon: Vec<bool> = rows.iter().map(|k| k["expiring_soon"] == true).collect();
    assert_eq!(soon.iter().filter(|s| **s).count(), 1);
    assert_eq!(r.a.list_accounts(&root()).unwrap()[0]["live_keys"], 2);
    r.a.set_clock_for_test(T0 + 77 * DAY);
    let rows = r.a.list_keys(&root(), None).unwrap();
    assert!(
        rows.iter()
            .all(|k| (k["status"] == "ended") == (k["days_left"] == 0))
    );
    assert_eq!(r.a.list_accounts(&root()).unwrap()[0]["live_keys"], 1);
}

#[test]
fn only_an_administrator_may_administer_and_a_key_is_not_a_session() {
    let r = rig();
    account(&r, "report", &[]);
    let key = issue(&r, "report", 30);
    user_with(&r.a, "ada", &["base.user", "reports.read"]);
    let ada = r.a.principal("ada").unwrap();
    let svc = core(&r.a, &key).unwrap();
    for who in [&ada, &svc] {
        assert!(r.a.list_accounts(who).is_err());
        assert!(r.a.get_account(who, "report").is_err());
        assert!(r.a.list_keys(who, None).is_err());
        assert!(r.a.issue_key(who, "report", &plain(30)).is_err());
        assert!(r.a.revoke_key(who, "report", "x").is_err());
        assert!(r.a.set_disabled(who, "report", true).is_err());
        assert!(r.a.retire(who, "report", "").is_err());
        assert!(
            r.a.create(who, "y", "", &[], ServiceLimits::default(), &known())
                .is_err()
        );
    }
    // A service that holds every group but is not an administrator still cannot make a key.
    let mut limited = Principal::user("root", &[ADMIN_GROUP]);
    limited.mfa_limited = true;
    assert!(r.a.issue_key(&limited, "report", &plain(30)).is_err());
    // A key is not a session token, an agent token or anything a person's routes know.
    assert!(r.a.revoke(&key));
    assert!(
        core(&r.a, &key).is_err(),
        "revoke(token) also ends a service key"
    );
    assert!(!r.a.is_service_key("not a key"));
    let session = crate::mfa_tests::session(&r.a, "ada").0;
    assert!(!r.a.is_service_key(&session));
    assert_eq!(core(&r.a, &session), Err(ServiceError::Unknown));
}
