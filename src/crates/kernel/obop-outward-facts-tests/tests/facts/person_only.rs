//! Fact 1: a command said to be for a person only (`Dispatcher::person_only`) does not exist for
//! a job account, for the token of a mobile app or for an agent token, and a signed-in session
//! runs it. A second command that is not said to be for a person is the control: the same four
//! callers all run it, so it is the mark that refuses and not a group.

use crate::support::{account, agent, app, call, probe, session};
use obop_commands::devices;
use obop_commands::{
    Authenticator, CallError, OAuthTokens, Principal, PrincipalKind, Surface, Value, Vault,
};
use obop_native::JobAccount;
use obop_registry::CommandDef;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const GROUP: &str = "probe.send";

#[test]
fn a_person_only_command_is_run_by_a_session_and_by_no_token_and_no_job() {
    let app = app();
    let module = probe(
        "probe_send",
        GROUP,
        false,
        vec![
            CommandDef::new("execute", "Send", GROUP),
            CommandDef::new("ask", "Ask to send", GROUP),
        ],
    );
    let sent = Arc::new(AtomicUsize::new(0));
    for command in ["execute", "ask"] {
        let sent = sent.clone();
        app.dispatcher.register(
            &module,
            "probe_send",
            command,
            Box::new(move |_| {
                if command == "execute" {
                    sent.fetch_add(1, Ordering::SeqCst);
                }
                Ok(Value::Null)
            }),
        );
    }
    app.dispatcher.person_only("probe_send.execute");

    let auth = account(&app, "ada", &[GROUP]);
    let person = session(&auth, "ada");
    let agent = agent(&auth, &person, &[GROUP]);
    let mobile = mobile(&app, &auth, "ada");

    assert!(person.is_person());
    assert_eq!(agent.kind, PrincipalKind::Agent);
    // A mobile app's token is the person themselves, narrowed, and no person for this purpose.
    assert_eq!(
        (mobile.id.as_str(), mobile.kind),
        ("ada", PrincipalKind::User)
    );
    assert!(!mobile.is_person());

    let resolve = {
        let auth = auth.clone();
        Arc::new(move |name: &str| auth.try_principal(name))
    };
    let job = JobAccount::open("ada", "job-1", app.dispatcher.clone(), resolve).expect("the job");

    let unknown = |r: &Result<_, CallError>| matches!(r, Err(CallError::UnknownCommand(_)));
    for (who, what) in [(&agent, "the agent"), (&mobile, "the mobile app")] {
        call(&app, who, "probe_send.ask", json!({})).unwrap_or_else(|e| panic!("{what}: {e:?}"));
        for surface in [Surface::Rest, Surface::Mcp, Surface::Cli] {
            let refused = app.dispatcher.call(
                surface,
                who,
                &mut Vault::new(),
                "probe_send.execute",
                &Value::map([]),
            );
            assert!(unknown(&refused), "{what} on {surface:?}: {refused:?}");
            assert!(
                !app.dispatcher
                    .catalog(surface, who)
                    .iter()
                    .any(|c| c.id == "probe_send.execute"),
                "{what} is shown the command on {surface:?}"
            );
        }
    }
    job.call("probe_send.ask", &Value::map([]))
        .expect("the job may ask");
    let refused = job.call("probe_send.execute", &Value::map([]));
    assert!(unknown(&refused), "the job: {refused:?}");
    assert_eq!(sent.load(Ordering::SeqCst), 0);

    call(&app, &person, "probe_send.execute", json!({})).expect("the person sends");
    assert_eq!(sent.load(Ordering::SeqCst), 1);

    // What "a person" means here is the shape of the principal, not a proof of a session: code
    // compiled into the program can make one. Compiled-in code is trusted (D130).
    let forged = Principal::user("ada", &[GROUP]);
    assert!(forged.is_person());
}

/// The principal of a mobile app signed in as `user`, made as the authorisation server makes it:
/// the access token and the record of the device.
fn mobile(app: &obop::app::App, auth: &obop_auth::Auth, user: &str) -> Principal {
    let (token, _) = auth
        .issue_mobile_access(
            user,
            &[GROUP.to_string()],
            "App (mobile)",
            3600,
            "https://instance.test/api",
            "grant-1",
            "device-1",
        )
        .expect("a mobile token");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock")
        .as_secs();
    let meta = devices::Metadata {
        name: Some("Phone".to_string()),
        platform: Some("android".to_string()),
        app_version: None,
    };
    app.store
        .backend()
        .insert(
            devices::MODEL,
            "device-1",
            &devices::new_record(user, "App", &meta, "grant-1", now, now + 86_400),
        )
        .expect("the device");
    auth.resolve(&token).expect("the mobile principal")
}
