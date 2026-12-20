//! The control plane's hosted-plan settings, read from the environment (D110,
//! `docs/DEPLOY.md` "Hosted plans, Stripe and the llmproxy").

use crate::{Platform, billing, llmproxy};
use obop_connectors::net::{Client, ClientConfig};
use std::sync::Arc;

const STRIPE_BASE: &str = "https://api.stripe.com";

fn get(env: &dyn Fn(&str) -> Option<String>, k: &str) -> Option<String> {
    env(k)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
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
            llmproxy::LiteLlm::new(Client::new(ClientConfig::default()), &url, &key)
                .map(|l| Some(Arc::new(l) as Arc<dyn llmproxy::LlmProxy>))
        }
        (None, _) => Err("OBOP_LLMPROXY_URL is not set".into()),
        (_, None) => Err("OBOP_LLMPROXY_MASTER_KEY is not set".into()),
    }
}

impl Platform {
    /// Read the Stripe and llmproxy settings from the environment, set them up, start the
    /// retry timer for key changes and print the notices to stderr. An error means a setting
    /// is half given or wrong; the control plane should not start.
    pub fn configure_from_env(self: &Arc<Self>) -> Result<(), String> {
        let env = |k: &str| std::env::var(k).ok();
        self.set_billing(billing_from(&env)?);
        self.set_llmproxy(llmproxy_from(&env)?);
        for line in self.announce() {
            eprintln!("platform: {line}");
        }
        self.spawn_reconciler(std::time::Duration::from_secs(300));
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
