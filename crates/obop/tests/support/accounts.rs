use crate::app::App;
use crate::login::PW;
use crate::mfa::Rig;
use obop_auth::{Auth, AuthConfig};
use obop_commands::Authenticator;
use std::sync::Arc;

pub(crate) struct AccountsRig {
    pub(crate) rig: Rig,
    pub(crate) app: App,
}

pub(crate) fn rig() -> AccountsRig {
    let app = App::new();
    app.seed_demo();
    let auth = Arc::new(Auth::with_test_config(
        app.store.backend(),
        AuthConfig::insecure_dev(),
    ));
    for (name, groups) in [
        ("root", vec!["platform.admin"]),
        ("ada", vec!["base.user"]),
        ("bob", vec!["base.user"]),
    ] {
        auth.create_user(
            name,
            PW,
            &groups.into_iter().map(String::from).collect::<Vec<_>>(),
        )
        .unwrap();
    }
    app.register_accounts(auth.clone() as Arc<dyn Authenticator>);
    let r = obop_http::router(
        obop_http::HttpState::new(app.dispatcher.clone(), auth.clone()),
        None,
    );
    AccountsRig {
        rig: Rig { r, auth },
        app,
    }
}
