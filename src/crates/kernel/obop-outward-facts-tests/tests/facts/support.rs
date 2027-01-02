//! The app, the principals and the small probe module the tests share.

use obop::Build;
use obop::app::App;
use obop_auth::Auth;
use obop_commands::{Authenticator, CallError, Principal, Response, Surface, Value, Vault};
use obop_registry::{CommandDef, FieldDef, ModelDef, Module};
use obop_types::DataClass;
use serde_json::Value as J;
use std::sync::Arc;

const PASSWORD: &str = "a password of these tests";

pub fn app() -> App {
    App::in_memory(&Build::stock()).expect("the stock build")
}

pub fn call(app: &App, who: &Principal, command: &str, input: J) -> Result<Response, CallError> {
    app.dispatcher.call(
        Surface::Rest,
        who,
        &mut Vault::new(),
        command,
        &Value::from_json(&input),
    )
}

/// The identity provider over the app's store, with the account `name` holding `groups`.
pub fn account(app: &App, name: &str, groups: &[&str]) -> Arc<Auth> {
    let auth = Arc::new(Auth::with_test_params(app.store.backend()));
    let groups: Vec<String> = groups.iter().map(|g| (*g).to_string()).collect();
    auth.create_user(name, PASSWORD, &groups)
        .expect("the account");
    auth
}

/// The principal of a session, signed in with the password.
pub fn session(auth: &Auth, name: &str) -> Principal {
    let token = auth.login(name, PASSWORD).expect("sign in");
    auth.resolve(&token).expect("the session")
}

/// The principal of an agent token that `person` made for `scopes`.
pub fn agent(auth: &Auth, person: &Principal, scopes: &[&str]) -> Principal {
    let scopes: Vec<String> = scopes.iter().map(|g| (*g).to_string()).collect();
    let token = auth
        .issue_agent_token(person, &scopes, "a bot")
        .expect("an agent token");
    auth.resolve(&token).expect("the agent")
}

/// A module `probe` with one model, `model`, of one text field `key`.
pub fn probe(
    model: &'static str,
    group: &'static str,
    unique_key: bool,
    commands: Vec<CommandDef>,
) -> Module {
    let key = FieldDef::new(
        "key",
        "What the record is of",
        DataClass::None,
        false,
        group,
    );
    let key = if unique_key { key.unique() } else { key };
    Module {
        id: "probe".to_string(),
        name: "Probe".to_string(),
        models: vec![ModelDef {
            name: model,
            description: "A record of these tests",
            read_group: group,
            write_group: group,
            access: None,
            fields: vec![key],
            commands,
            ext: Default::default(),
        }],
        ..Module::default()
    }
}
