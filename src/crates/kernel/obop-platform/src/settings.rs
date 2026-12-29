//! The control plane's hosted-plan settings, read from the environment (D110,
//! `docs/DEPLOY.md` "Hosted plans, Stripe and the llmproxy").

use crate::{Platform, billing, llmproxy};
use obop_connectors::net::{Client, ClientConfig};
use std::sync::Arc;

const STRIPE_BASE: &str = "https://api.stripe.com";

/// The most an AI key of a new instance may spend while Stripe is in test mode, unless the
/// operator says the proxy has funds for test sign-ups (`OBOP_STRIPE_TEST_FUNDS=1`): a test
/// sign-up costs real tokens but pays nothing.
pub const TEST_MODE_KEY_CAP_USD: f64 = 0.50;

fn flag(env: &dyn Fn(&str) -> Option<String>, k: &str) -> bool {
    get(env, k)
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

/// Whether `bind` (`--addr`) listens on this machine only.
pub fn is_loopback(bind: &str) -> bool {
    if let Ok(a) = bind.parse::<std::net::SocketAddr>() {
        return a.ip().is_loopback();
    }
    let host = bind
        .rsplit_once(':')
        .map_or(bind, |(h, _)| h)
        .trim_matches(['[', ']']);
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn get(env: &dyn Fn(&str) -> Option<String>, k: &str) -> Option<String> {
    env(k)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// The most sign-ups one client address may be allowed in an hour by `OBOP_PLATFORM_SIGNUPS_PER_HOUR`.
pub const MAX_SIGNUPS_PER_HOUR: u64 = 10_000;

/// The sign-up limit of one client address from the settings: `Ok(None)` when it is not set (the
/// default of `SIGNUPS_PER_ADDRESS_PER_HOUR` stands), an error naming the setting when it is not a
/// whole number from 1 to `MAX_SIGNUPS_PER_HOUR`.
pub fn signup_limit_from(env: &dyn Fn(&str) -> Option<String>) -> Result<Option<u64>, String> {
    let Some(v) = get(env, "OBOP_PLATFORM_SIGNUPS_PER_HOUR") else {
        return Ok(None);
    };
    match v.parse::<u64>() {
        Ok(n) if (1..=MAX_SIGNUPS_PER_HOUR).contains(&n) => Ok(Some(n)),
        _ => Err(format!(
            "OBOP_PLATFORM_SIGNUPS_PER_HOUR must be a whole number from 1 to {MAX_SIGNUPS_PER_HOUR}"
        )),
    }
}

/// The most days `OBOP_PAST_DUE_AI_DAYS` may give an instance that has not paid.
pub const MAX_PAST_DUE_AI_DAYS: u64 = 90;

/// How many days an instance whose payment failed keeps its AI (`OBOP_PAST_DUE_AI_DAYS`, 0: not
/// at all; `settle::PAST_DUE_AI_DAYS` when it is not set).
pub fn past_due_ai_days_from(env: &dyn Fn(&str) -> Option<String>) -> Result<u64, String> {
    let Some(v) = get(env, "OBOP_PAST_DUE_AI_DAYS") else {
        return Ok(crate::settle::PAST_DUE_AI_DAYS);
    };
    match v.parse::<u64>() {
        Ok(n) if n <= MAX_PAST_DUE_AI_DAYS => Ok(n),
        _ => Err(format!(
            "OBOP_PAST_DUE_AI_DAYS must be a whole number from 0 to {MAX_PAST_DUE_AI_DAYS}"
        )),
    }
}

/// Billing from the settings: `Ok(None)` when none of the Stripe variables is set, an error
/// naming what is missing when only some are.
pub fn billing_from(
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Arc<dyn billing::Billing>>, String> {
    let (key, hook) = (
        get(env, "OBOP_STRIPE_SECRET_KEY"),
        get(env, "OBOP_STRIPE_WEBHOOK_SECRET"),
    );
    let prices: Vec<(String, String)> = crate::plans::PLANS
        .iter()
        .filter_map(|p| {
            get(
                env,
                &format!("OBOP_STRIPE_PRICE_{}", p.id.to_ascii_uppercase()),
            )
            .map(|v| (p.id.to_string(), v))
        })
        .collect();
    if key.is_none() && hook.is_none() && prices.is_empty() {
        return Ok(None);
    }
    let missing =
        |k: &str| format!("{k} is not set (all of the Stripe settings are needed together)");
    let key = key.ok_or_else(|| missing("OBOP_STRIPE_SECRET_KEY"))?;
    // A key that is neither a live nor a test key is a mistake (a pasted publishable key, a
    // webhook secret, a placeholder): refuse it rather than guess which money it moves. The
    // key is never put into the message.
    if billing::Mode::of_key(&key).is_none() {
        return Err("OBOP_STRIPE_SECRET_KEY is not a Stripe secret key: it must start with sk_live_ or rk_live_ (live mode) or sk_test_ or rk_test_ (test mode)".into());
    }
    let hook = hook.ok_or_else(|| missing("OBOP_STRIPE_WEBHOOK_SECRET"))?;
    let public = get(env, "OBOP_PUBLIC_URL").ok_or_else(|| missing("OBOP_PUBLIC_URL"))?;
    // Stripe's address can be pointed at a stand-in for a trial run; the host allow-list is its
    // host either way.
    let base = get(env, "OBOP_STRIPE_API_BASE").unwrap_or_else(|| STRIPE_BASE.into());
    let loopback = base.starts_with("http://127.0.0.1") || base.starts_with("http://localhost");
    let client = Client::new(ClientConfig {
        allow_loopback: loopback,
        ..ClientConfig::default()
    });
    billing::Stripe::new(client, &base, &key, &hook, prices, &public)
        .map(|s| Some(Arc::new(s) as Arc<dyn billing::Billing>))
}

/// The llmproxy from the settings: `Ok(None)` when neither variable is set.
pub fn llmproxy_from(
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Arc<dyn llmproxy::LlmProxy>>, String> {
    match (
        get(env, "OBOP_LLMPROXY_URL"),
        get(env, "OBOP_LLMPROXY_MASTER_KEY"),
    ) {
        (None, None) => Ok(None),
        (Some(url), Some(key)) => {
            // A proxy on this machine (a trial run, the stand-in of the browser tests) is reached
            // at its loopback address, as Stripe's stand-in is. At any other address the client
            // keeps to public ones.
            let client = Client::new(ClientConfig {
                allow_loopback: crate::google::on_this_machine(&url),
                ..ClientConfig::default()
            });
            llmproxy::LiteLlm::new(client, &url, &key)
                .map(|l| Some(Arc::new(l) as Arc<dyn llmproxy::LlmProxy>))
        }
        (None, _) => Err("OBOP_LLMPROXY_URL is not set".into()),
        (_, None) => Err("OBOP_LLMPROXY_MASTER_KEY is not set".into()),
    }
}

/// The address that is told about the alerts (D116): `Ok(None)` when it is not set. The error
/// names the setting and what is wrong with it, never its value: whoever has the address can
/// write to it.
pub fn alert_hook_from(
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<Arc<obop_alert_hook::Hook>>, String> {
    get(env, "OBOP_PLATFORM_ALERT_URL")
        .map(|url| obop_alert_hook::Hook::new(&url, "obop control plane").map(Arc::new))
        .transpose()
        .map_err(|e| format!("OBOP_PLATFORM_ALERT_URL: {e}"))
}

/// "Continue with Google" from the settings: `Ok(None)` when none of the Google variables is set,
/// an error naming what is missing when only some are. The redirect address Google must be told
/// about is made from `OBOP_PUBLIC_URL`. `OBOP_GOOGLE_TEST_BASE` points the sign-in at a stand-in
/// on this machine (tests). It is refused when people reach the site at any other address, because
/// whatever answers there is believed about who a person is; it means nothing without the other
/// two.
pub fn google_from(
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<crate::google::Google>, String> {
    let (id, secret, base) = (
        get(env, "OBOP_GOOGLE_CLIENT_ID"),
        get(env, "OBOP_GOOGLE_CLIENT_SECRET"),
        get(env, "OBOP_GOOGLE_TEST_BASE"),
    );
    let missing =
        |k: &str| format!("{k} is not set (both of the Google settings are needed together)");
    match (id, secret) {
        (None, None) if base.is_none() => Ok(None),
        (None, None) | (None, Some(_)) => Err(missing("OBOP_GOOGLE_CLIENT_ID")),
        (Some(_), None) => Err(missing("OBOP_GOOGLE_CLIENT_SECRET")),
        (Some(client_id), Some(client_secret)) => {
            let public_url = get(env, "OBOP_PUBLIC_URL").ok_or_else(|| {
                "OBOP_PUBLIC_URL is not set (the redirect address of Google sign-in is made from it)"
                    .to_string()
            })?;
            if base.is_some() && !crate::google::on_this_machine(&public_url) {
                return Err("OBOP_GOOGLE_TEST_BASE is for tests on this machine: it is not used while OBOP_PUBLIC_URL is a public address".into());
            }
            crate::google::Google::new(crate::google::GoogleConfig {
                client_id,
                client_secret,
                public_url,
                test_base: base,
            })
            .map(Some)
        }
    }
}

/// The hosted Microsoft client is independent of every instance's tenant-pinned SSO.
pub fn microsoft_from(
    env: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<crate::google::HostedClient>, String> {
    let id = get(env, "OBOP_MICROSOFT_CLIENT_ID");
    let secret = get(env, "OBOP_MICROSOFT_CLIENT_SECRET");
    if id.is_none() && secret.is_none() {
        return Ok(None);
    }
    crate::google::HostedClient::configured(
        crate::google::GoogleConfig {
            client_id: id.ok_or("OBOP_MICROSOFT_CLIENT_ID is not set")?,
            client_secret: secret.ok_or("OBOP_MICROSOFT_CLIENT_SECRET is not set")?,
            public_url: get(env, "OBOP_PUBLIC_URL").ok_or("OBOP_PUBLIC_URL is not set")?,
            test_base: None,
        },
        crate::Provider::Microsoft,
    )
    .map(Some)
}

impl Platform {
    /// Read the Stripe and llmproxy settings and the address of the control plane from the
    /// environment, set them up, start the timer that retries and recovers (it runs once at
    /// once, so what a restart left is taken up, with everything set) and print the notices to
    /// stderr. `bind` is the address the control plane listens on. An error means a setting is
    /// half given or wrong, or that the control plane would give AI away free on a public
    /// address; it should not start.
    pub fn configure_from_env(self: &Arc<Self>, bind: &str) -> Result<(), String> {
        self.configure_and_run(
            &|k: &str| std::env::var(k).ok(),
            bind,
            std::time::Duration::from_secs(300),
        )
    }

    /// `configure_with`, and only then the timer, which runs once at once: the order is the
    /// point. The first pass sets up what a restart left half made, and the spec it hands the
    /// provisioner carries the address of the control plane, so that address has to be set
    /// before the timer starts (audit PRX5). If the settings are refused, no timer is started.
    pub(crate) fn configure_and_run(
        self: &Arc<Self>,
        env: &dyn Fn(&str) -> Option<String>,
        bind: &str,
        every: std::time::Duration,
    ) -> Result<(), String> {
        self.configure_with(env, bind)?;
        self.mention(crate::alerts::told::STARTED);
        self.spawn_reconciler(every);
        Ok(())
    }

    /// `configure_from_env` with the settings given, and without the timer.
    pub fn configure_with(
        self: &Arc<Self>,
        env: &dyn Fn(&str) -> Option<String>,
        bind: &str,
    ) -> Result<(), String> {
        let billing = billing_from(env)?;
        let llm = llmproxy_from(env)?;
        let signups = signup_limit_from(env)?;
        let trial = crate::trial::policy_from(env)?;
        let past_due_ai = past_due_ai_days_from(env)?;
        let alert_hook = alert_hook_from(env)?;
        // One more way in, not something the site stands on: a Google setting that is wrong or
        // is missing its other half leaves the button off, and `announce` says so. It does not
        // stop the start, because a host restarts the control plane at every changed setting, so
        // half a pair is what an operator passes through while setting it up or taking it away.
        let google = google_from(env);
        let microsoft = microsoft_from(env);
        // No Stripe but an AI proxy: every sign-up on a public address would get an instance
        // and a funded key for nothing, at the operator's cost. That is for a trial on this
        // machine, or for an operator who says so (D110, audit SGN1 and PRX3).
        if billing.is_none()
            && llm.is_some()
            && !is_loopback(bind)
            && !flag(env, "OBOP_ALLOW_FREE_HOSTED")
        {
            return Err(format!(
                "OBOP_LLMPROXY_URL is set but Stripe is not (OBOP_STRIPE_SECRET_KEY, OBOP_STRIPE_WEBHOOK_SECRET, OBOP_STRIPE_PRICE_*), and the control plane listens on {bind}: every sign-up would get an instance and an AI allowance free. Set the Stripe variables, listen on a loopback address, or set OBOP_ALLOW_FREE_HOSTED=1 to give both away on purpose"
            ));
        }
        let mode = get(env, "OBOP_STRIPE_SECRET_KEY").and_then(|k| billing::Mode::of_key(&k));
        let cap = (mode == Some(billing::Mode::Test) && !flag(env, "OBOP_STRIPE_TEST_FUNDS"))
            .then_some(TEST_MODE_KEY_CAP_USD);
        self.set_billing(billing);
        self.set_llmproxy(llm);
        self.set_key_cap_usd(cap);
        self.set_trial(trial);
        self.set_past_due_ai_days(past_due_ai);
        self.set_alert_hook(alert_hook);
        self.set_google_from(google);
        // Activate only after the provisioner points at an image with the hosted callback.
        self.owner_launch.store(
            get(env, "OBOP_HOSTED_OWNER_LOGIN").as_deref() == Some("1"),
            std::sync::atomic::Ordering::Relaxed,
        );
        *self
            .microsoft
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            microsoft.map(|v| v.map(std::sync::Arc::new));
        if let Some(n) = signups {
            self.set_signup_limit(n);
        }
        // The address instances are told to reach this control plane at (their update token and
        // `OBOP_UPDATE_URL`, D63): `OBOP_CONTROL_URL`, else `OBOP_PUBLIC_URL`. It is set here and
        // not by the caller afterwards, so it is there before `configure_from_env` starts the
        // timer: the timer's first pass sets up what a restart left half made, and the spec of
        // that instance carries this address (audit PRX5).
        if let Some(u) = get(env, "OBOP_CONTROL_URL").or_else(|| get(env, "OBOP_PUBLIC_URL")) {
            self.set_public_url(&u);
        }
        for line in self.announce() {
            eprintln!("platform: {line}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }

    #[test]
    fn nothing_set_means_no_billing_and_no_proxy() {
        assert!(billing_from(&env(&[])).unwrap().is_none());
        assert!(llmproxy_from(&env(&[])).unwrap().is_none());
    }

    #[test]
    fn the_sign_up_limit_is_a_setting_with_a_default_and_a_bound() {
        const KEY: &str = "OBOP_PLATFORM_SIGNUPS_PER_HOUR";
        assert_eq!(signup_limit_from(&env(&[])), Ok(None));
        assert_eq!(signup_limit_from(&env(&[(KEY, "  ")])), Ok(None));
        assert_eq!(signup_limit_from(&env(&[(KEY, " 40 ")])), Ok(Some(40)));
        assert_eq!(signup_limit_from(&env(&[(KEY, "1")])), Ok(Some(1)));
        assert_eq!(
            signup_limit_from(&env(&[(KEY, "10000")])),
            Ok(Some(MAX_SIGNUPS_PER_HOUR))
        );
        for bad in [
            "0",
            "-1",
            "abc",
            "1.5",
            "10001",
            "99999999999999999999",
            "5 an hour",
        ] {
            let e = signup_limit_from(&env(&[(KEY, bad)])).unwrap_err();
            assert!(e.contains(KEY), "{bad}: {e}");
        }
        // The value itself is not printed back (the line goes to a log).
        let e = signup_limit_from(&env(&[(KEY, "zebra-9")])).unwrap_err();
        assert!(!e.contains("zebra"), "{e}");
    }

    #[test]
    fn a_configured_sign_up_limit_is_the_one_the_control_plane_counts_by() {
        const KEY: &str = "OBOP_PLATFORM_SIGNUPS_PER_HOUR";
        // The default stands when the setting is absent, and the notice says it.
        let p = platform();
        p.configure_with(&lookup(&[]), "127.0.0.1:8090").unwrap();
        assert_eq!(p.signup_limit(), crate::SIGNUPS_PER_ADDRESS_PER_HOUR);
        assert!(
            p.announce()
                .iter()
                .any(|l| l.contains("limited to 5 an hour"))
        );
        // A bigger number is counted and said.
        let p = platform();
        p.configure_with(&lookup(&[(KEY, "7".into())]), "127.0.0.1:8090")
            .unwrap();
        assert_eq!(p.signup_limit(), 7);
        assert!(
            p.announce()
                .iter()
                .any(|l| l.contains("limited to 7 an hour"))
        );
        for n in 1..=7 {
            assert!(p.signup_allowed("203.0.113.9").is_ok(), "sign-up {n}");
        }
        assert!(
            p.signup_allowed("203.0.113.9").is_err(),
            "the eighth is refused"
        );
        // A bad number stops the start and changes nothing.
        let p = platform();
        let e = p
            .configure_with(&lookup(&[(KEY, "0".into())]), "127.0.0.1:8090")
            .unwrap_err();
        assert!(e.contains(KEY), "{e}");
        assert_eq!(p.signup_limit(), crate::SIGNUPS_PER_ADDRESS_PER_HOUR);
    }

    #[test]
    fn how_long_an_unpaid_instance_keeps_its_ai_is_a_setting_with_a_default_and_a_bound() {
        const KEY: &str = "OBOP_PAST_DUE_AI_DAYS";
        for (set, want) in [
            (None, 7),
            (Some(" "), 7),
            (Some("0"), 0),
            (Some(" 90 "), 90),
        ] {
            let p = platform();
            let pairs: Vec<(&str, String)> = set.iter().map(|v| (KEY, v.to_string())).collect();
            p.configure_with(&lookup(&pairs), "127.0.0.1:8090").unwrap();
            assert_eq!(p.past_due_ai_days(), want, "{set:?}");
        }
        // A bad number stops the start, names the setting and does not print what was typed.
        for bad in ["91", "-1", "1.5", "a week", "99999999999999999999"] {
            let p = platform();
            let e = p
                .configure_with(&lookup(&[(KEY, bad.into())]), "127.0.0.1:8090")
                .unwrap_err();
            assert!(e.contains(KEY) && !e.contains(bad), "{e}");
        }
    }

    #[test]
    fn the_address_instances_are_told_is_the_control_url_else_the_public_url() {
        let told = |pairs: &[(&str, &str)]| {
            let p = platform();
            p.configure_with(&env(pairs), "127.0.0.1:8090").unwrap();
            p.public_url()
        };
        assert_eq!(told(&[]), "", "nothing set, nothing told");
        assert_eq!(
            told(&[("OBOP_PUBLIC_URL", "https://obop.test/")]),
            "https://obop.test",
            "the trailing slash goes"
        );
        assert_eq!(
            told(&[
                ("OBOP_PUBLIC_URL", "https://obop.test"),
                ("OBOP_CONTROL_URL", "https://control.test"),
            ]),
            "https://control.test",
            "the control address wins for what instances are told"
        );
        assert_eq!(
            told(&[
                ("OBOP_PUBLIC_URL", "https://obop.test"),
                ("OBOP_CONTROL_URL", "  "),
            ]),
            "https://obop.test",
            "a blank setting is no setting"
        );
        // Settings that are refused set nothing.
        let p = platform();
        assert!(
            p.configure_with(
                &env(&[
                    ("OBOP_PUBLIC_URL", "https://obop.test"),
                    ("OBOP_STRIPE_SECRET_KEY", "sk_test_x"),
                ]),
                "127.0.0.1:8090",
            )
            .is_err()
        );
        assert_eq!(p.public_url(), "");
    }

    fn full_env(key: &str) -> Vec<(&'static str, String)> {
        vec![
            ("OBOP_STRIPE_SECRET_KEY", key.to_string()),
            ("OBOP_STRIPE_WEBHOOK_SECRET", "whsec_x".into()),
            ("OBOP_PUBLIC_URL", "https://obop.test".into()),
            ("OBOP_STRIPE_PRICE_SOLO", "price_1".into()),
            ("OBOP_STRIPE_PRICE_TEAM", "price_2".into()),
            ("OBOP_STRIPE_PRICE_BUSINESS", "price_3".into()),
        ]
    }

    fn lookup(pairs: &[(&str, String)]) -> impl Fn(&str) -> Option<String> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        move |k| m.get(k).cloned()
    }

    fn platform() -> Arc<Platform> {
        let backend = obop_storage::open("memory:").unwrap();
        Platform::new(
            Arc::new(obop_auth::Auth::with_test_params(backend.clone())),
            backend,
            Arc::new(crate::provision::Fake::default()),
        )
    }

    const PROXY: [(&str, &str); 2] = [
        ("OBOP_LLMPROXY_URL", "https://proxy.test"),
        ("OBOP_LLMPROXY_MASTER_KEY", "m"),
    ];

    #[test]
    fn an_ai_proxy_without_stripe_on_a_public_address_does_not_start() {
        let proxy: Vec<(&str, String)> = PROXY.iter().map(|(k, v)| (*k, v.to_string())).collect();
        for bind in [
            "0.0.0.0:8090",
            "10.1.2.3:8090",
            "[::]:8090",
            "obop.example:8090",
        ] {
            let e = platform()
                .configure_with(&lookup(&proxy), bind)
                .unwrap_err();
            assert!(
                e.contains("OBOP_ALLOW_FREE_HOSTED") && e.contains("OBOP_STRIPE_SECRET_KEY"),
                "{bind}: {e}"
            );
        }
        // On this machine, or when the operator says so, it starts, free, with a loud notice.
        for bind in ["127.0.0.1:8090", "[::1]:8090", "localhost:8090"] {
            let p = platform();
            p.configure_with(&lookup(&proxy), bind).unwrap();
            assert!(p.announce().iter().any(|l| l.contains("not charged")));
        }
        let mut on = proxy.clone();
        on.push(("OBOP_ALLOW_FREE_HOSTED", "1".into()));
        platform()
            .configure_with(&lookup(&on), "0.0.0.0:8090")
            .unwrap();
        // No proxy and no Stripe is the plain trial of the control plane: nothing to give away.
        platform()
            .configure_with(&lookup(&[]), "0.0.0.0:8090")
            .unwrap();
        // With Stripe the address does not matter.
        let mut paid = proxy.clone();
        paid.extend(full_env("sk_test_abc"));
        platform()
            .configure_with(&lookup(&paid), "0.0.0.0:8090")
            .unwrap();
    }

    #[test]
    fn a_stripe_key_is_live_or_test_and_anything_else_stops_the_start_without_being_printed() {
        assert_eq!(
            billing::Mode::of_key("sk_live_abc"),
            Some(billing::Mode::Live)
        );
        assert_eq!(
            billing::Mode::of_key(" rk_live_abc "),
            Some(billing::Mode::Live)
        );
        assert_eq!(
            billing::Mode::of_key("sk_test_abc"),
            Some(billing::Mode::Test)
        );
        assert_eq!(
            billing::Mode::of_key("rk_test_abc"),
            Some(billing::Mode::Test)
        );
        for bad in [
            "pk_test_abc",
            "whsec_abc",
            "sk-abc",
            "changeme",
            "SK_TEST_abc",
        ] {
            assert_eq!(billing::Mode::of_key(bad), None, "{bad}");
            let e = billing_from(&lookup(&full_env(bad))).err().unwrap();
            assert!(e.contains("sk_test_") && e.contains("sk_live_"), "{e}");
            assert!(!e.contains(bad), "the key is never printed: {e}");
        }
        assert!(
            billing_from(&lookup(&full_env("sk_live_abc")))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn in_test_mode_a_new_key_is_capped_unless_the_operator_funds_test_sign_ups() {
        let p = platform();
        p.configure_with(&lookup(&full_env("sk_test_abc")), "127.0.0.1:1")
            .unwrap();
        let solo = crate::plans::plan("solo").unwrap();
        let business = crate::plans::plan("business").unwrap();
        assert_eq!(p.key_limits(solo).max_budget_usd, 0.5);
        assert_eq!(p.key_limits(business).max_budget_usd, 0.5);
        assert!(
            p.announce().iter().any(|l| l.contains("TEST mode")),
            "{:?}",
            p.announce()
        );

        let mut funded = full_env("sk_test_abc");
        funded.push(("OBOP_STRIPE_TEST_FUNDS", "1".into()));
        let p = platform();
        p.configure_with(&lookup(&funded), "127.0.0.1:1").unwrap();
        assert_eq!(p.key_limits(business).max_budget_usd, 35.0);

        // A live key is never capped.
        let p = platform();
        p.configure_with(&lookup(&full_env("sk_live_abc")), "127.0.0.1:1")
            .unwrap();
        assert_eq!(p.key_limits(business).max_budget_usd, 35.0);
        assert!(!p.announce().iter().any(|l| l.contains("TEST mode")));
    }

    #[test]
    fn a_proxy_on_this_machine_is_reached_and_a_name_that_only_looks_like_it_is_not() {
        let (port, seen) = crate::testhttp::serve(|_| {
            (
                200,
                r#"{"info":{"spend":1.0,"max_budget":4.0,"budget_reset_at":"2027-01-01T00:00:00Z"}}"#
                    .to_string(),
            )
        });
        let at = |url: &str| {
            llmproxy_from(&env(&[
                ("OBOP_LLMPROXY_URL", url),
                ("OBOP_LLMPROXY_MASTER_KEY", "master-1"),
            ]))
            .unwrap()
            .unwrap()
        };
        let info = at(&format!("http://127.0.0.1:{port}")).info("hash-1");
        assert_eq!(info.unwrap().spend_usd, 1.0);
        assert_eq!(seen.lock().unwrap().len(), 1);
        // The switch is for this machine only: a private address is refused as before, and a host
        // whose name begins like the loopback address is not this machine.
        assert!(at("http://10.0.0.5:1").info("hash-1").is_err());
        assert!(!crate::google::on_this_machine(
            "http://127.0.0.1.example.test:1"
        ));
    }

    #[test]
    fn a_half_given_setting_is_an_error_that_names_the_gap() {
        let e = billing_from(&env(&[("OBOP_STRIPE_SECRET_KEY", "sk_test_x")]))
            .err()
            .unwrap();
        assert!(e.contains("OBOP_STRIPE_WEBHOOK_SECRET"), "{e}");
        let all = [
            ("OBOP_STRIPE_SECRET_KEY", "sk_test_x"),
            ("OBOP_STRIPE_WEBHOOK_SECRET", "whsec_x"),
            ("OBOP_PUBLIC_URL", "https://obop.test"),
            ("OBOP_STRIPE_PRICE_SOLO", "price_1"),
            ("OBOP_STRIPE_PRICE_TEAM", "price_2"),
        ];
        let e = billing_from(&env(&all)).err().unwrap();
        assert!(e.contains("OBOP_STRIPE_PRICE_BUSINESS"), "{e}");
        let mut full = all.to_vec();
        full.push(("OBOP_STRIPE_PRICE_BUSINESS", "price_3"));
        assert!(billing_from(&env(&full)).unwrap().is_some());
        assert!(llmproxy_from(&env(&[("OBOP_LLMPROXY_URL", "https://p.test")])).is_err());
        assert!(
            llmproxy_from(&env(&[
                ("OBOP_LLMPROXY_URL", "https://p.test"),
                ("OBOP_LLMPROXY_MASTER_KEY", "m")
            ]))
            .unwrap()
            .is_some()
        );
    }
}
