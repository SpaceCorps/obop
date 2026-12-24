//! Stripe subscriptions for the hosted plans (D110, `docs/spec/hosted-ai.md` section 2).
//!
//! - Calls go through the connectors' one hardened egress client, to Stripe's host only. The
//!   secret key is sent as a bearer header and never logged or put into an error.
//! - Checkout is mode `subscription`. The only things sent are the price of the plan, the
//!   instance id as `client_reference_id`, the plan name and the return addresses: no email, no
//!   name. The person types those into Stripe's page.
//! - Webhooks are verified on the raw body (`Stripe-Signature`, HMAC-SHA256 over
//!   `timestamp.body`, five minutes either way, constant time) before the body is read as JSON.
//!   The HMAC key is the whole `whsec_...` string as typed (it is not base64-decoded). Replays
//!   are the caller's to ignore by event id.
//! - A refused webhook writes one `ALERT obop-platform: stripe webhook refused (<reason>)` line
//!   to stderr: the reason class only, never the body, a header or a secret.
//! - Nothing Stripe says in an error reaches a customer: the callers log it and answer with a
//!   sentence of their own.
//!
//! Not run against Stripe itself: the encodings, the signature and the event handling are tested
//! against a local stand-in that speaks the same shapes. Stripe test mode only, until the owner
//! says otherwise.

use crate::alerts;
use obop_connectors::net::{Client, Request};
use obop_connectors::webhook::{self, Scheme, VerifyError};
use obop_http::platform_billing::HookError;
use serde_json::Value as J;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutRequest {
    pub instance_id: String,
    pub plan: &'static str,
    pub success_url: String,
    pub cancel_url: String,
    /// Which page of the instance this is. A new instance has one, page 0. A free trial that is to
    /// become a plan can have several, numbered from 1 (`subscribe`): each is a call of its own to
    /// Stripe, with an idempotency key of its own.
    pub page: u64,
    /// When the page stops taking a payment (seconds since the epoch), 30 minutes to 24 hours from
    /// now by Stripe's rule; `None` leaves it to Stripe, which means 24 hours.
    pub expires_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub id: String,
    pub url: String,
}

/// What a verified webhook says, reduced to what the platform acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// `checkout.session.completed`, or `checkout.session.async_payment_succeeded` (a bank debit
    /// that went through later), which is the same thing with `paid` true.
    CheckoutCompleted {
        instance: String,
        customer: String,
        subscription: String,
        /// The session's `payment_status` is `paid` or `no_payment_required`. A delayed method
        /// (a bank debit) completes the session as `unpaid`; the instance then waits.
        paid: bool,
        /// The plan the page was for (`metadata.plan`, which `checkout` sent along), when it is one
        /// of ours. A new instance has its plan on the record already; a free trial gets it from
        /// here.
        plan: Option<String>,
    },
    /// `checkout.session.async_payment_failed`: a delayed payment did not go through.
    CheckoutPaymentFailed {
        instance: String,
        /// The subscription the page had made; empty when the event names none.
        subscription: String,
    },
    InvoicePaid {
        subscription: String,
        period_end: Option<u64>,
    },
    PaymentFailed {
        subscription: String,
    },
    SubscriptionDeleted {
        subscription: String,
    },
    SubscriptionUpdated {
        subscription: String,
        /// The plan its price stands for, when the price is one of ours.
        plan: Option<String>,
        period_end: Option<u64>,
    },
    /// Signed and well formed, but not one of ours to act on.
    Ignored,
    /// Signed and well formed, but made by the other Stripe (a test event at a live key or the
    /// reverse): somebody's mix-up of keys or endpoints. Nothing is applied and the event is not
    /// written down as seen, so a resend from the Dashboard after the key is right applies it
    /// (audit BIL7).
    WrongMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub kind: Kind,
    /// Stripe's `created` (seconds since the epoch), when the event carries it. Events can
    /// arrive in any order; the platform keeps the newest one it applied to an instance.
    pub created: Option<u64>,
}

/// Which Stripe the secret key belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Live,
    Test,
}

impl Mode {
    /// `sk_live_` and `rk_live_` keys are live, `sk_test_` and `rk_test_` keys are test; any
    /// other text says nothing.
    pub fn of_key(key: &str) -> Option<Mode> {
        let key = key.trim();
        if key.starts_with("sk_live_") || key.starts_with("rk_live_") {
            Some(Mode::Live)
        } else if key.starts_with("sk_test_") || key.starts_with("rk_test_") {
            Some(Mode::Test)
        } else {
            None
        }
    }
}

pub trait Billing: Send + Sync {
    fn checkout(&self, r: &CheckoutRequest) -> Result<Checkout, String>;
    fn portal(&self, customer: &str, return_url: &str) -> Result<String, String>;
    /// Put the subscription on the price of `plan`. A move to a dearer plan is invoiced and paid
    /// at once or it does not happen; a move to a cheaper one is credited at the next invoice.
    fn change_plan(&self, subscription: &str, plan: &str) -> Result<(), String>;
    /// End the subscription now; one that is already gone is fine.
    fn cancel(&self, subscription: &str) -> Result<(), String>;
    /// Check the signature of a webhook on the raw body, then read it.
    fn verify(
        &self,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
        now: u64,
    ) -> Result<Event, HookError>;
    /// The address people come back to after Stripe (`OBOP_PUBLIC_URL`).
    fn public_url(&self) -> String;
}

pub struct Stripe {
    client: Client,
    base: String,
    hosts: Vec<String>,
    secret_key: String,
    webhook_secret: String,
    /// `(plan id, Stripe price id)`.
    prices: Vec<(String, String)>,
    public_url: String,
}

/// A text from Stripe made fit for a log: one line, no key or secret in it (Stripe's own
/// messages echo the tail of a key: `Invalid API Key provided: sk_test_****abcd`), at most 200
/// characters. It is for logs only; a customer is never shown what Stripe said.
fn clip(s: &str) -> String {
    s.split_whitespace()
        .map(|w| {
            if ["sk_", "rk_", "pk_", "whsec_"]
                .iter()
                .any(|k| w.contains(k))
            {
                "<key>"
            } else {
                w
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect::<String>()
}

fn form(pairs: &[(&str, &str)]) -> Vec<u8> {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
        .into_bytes()
}

fn s(v: &J) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// The three price ids must each look like a Stripe price (`price_` and letters, digits or
/// underscores) and must be three different ones: a repeated or swapped id sells one plan at
/// another's price and maps every renewal of one plan to the other (audit BIL10, SGN7). The
/// message names the three variables and never a value. What each price costs is Stripe's to
/// say and is not asked here: the operator checks in the Dashboard that they are EUR 19, 49 and
/// 129 a month (docs/DEPLOY.md, "Operator steps").
fn check_price_ids(prices: &[(String, String)]) -> Result<(), String> {
    let ids: Vec<&str> = crate::plans::PLANS
        .iter()
        .filter_map(|p| {
            prices
                .iter()
                .find(|(id, _)| id == p.id)
                .map(|(_, v)| v.as_str())
        })
        .collect();
    let vars = "OBOP_STRIPE_PRICE_SOLO, OBOP_STRIPE_PRICE_TEAM and OBOP_STRIPE_PRICE_BUSINESS";
    let shaped = |v: &&str| {
        v.len() > "price_".len()
            && v.starts_with("price_")
            && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    if !ids.iter().all(shaped) {
        return Err(format!(
            "{vars} must each be a Stripe price id (price_ followed by letters and digits)"
        ));
    }
    let distinct: std::collections::HashSet<&str> = ids.iter().copied().collect();
    if distinct.len() != ids.len() {
        return Err(format!(
            "{vars} must be three different Stripe prices, one for each plan"
        ));
    }
    Ok(())
}

/// The reason class of a refused signature, for the operator's log.
fn refusal(e: VerifyError) -> &'static str {
    match e {
        VerifyError::MissingHeader => "missing signature header",
        VerifyError::BadTimestamp => "bad signature timestamp",
        VerifyError::Stale => "stale timestamp",
        VerifyError::BadSignature => "bad signature",
        VerifyError::Replay => "replay",
        VerifyError::Storage => "store busy",
    }
}

impl Stripe {
    pub fn new(
        client: Client,
        base: &str,
        secret_key: &str,
        webhook_secret: &str,
        prices: Vec<(String, String)>,
        public_url: &str,
    ) -> Result<Stripe, String> {
        let base = base.trim_end_matches('/').to_string();
        let u = url::Url::parse(&base).map_err(|_| "the Stripe address is not a URL")?;
        if secret_key.trim().is_empty() || webhook_secret.trim().is_empty() {
            return Err("the Stripe keys are empty".into());
        }
        for p in crate::plans::PLANS {
            if !prices
                .iter()
                .any(|(id, price)| id == p.id && !price.is_empty())
            {
                return Err(format!(
                    "OBOP_STRIPE_PRICE_{} is not set",
                    p.id.to_ascii_uppercase()
                ));
            }
        }
        check_price_ids(&prices)?;
        if !public_url.starts_with("http") {
            return Err("OBOP_PUBLIC_URL is needed for the return addresses".into());
        }
        Ok(Stripe {
            client,
            hosts: vec![u.host_str().unwrap_or("").to_string()],
            base,
            secret_key: secret_key.trim().to_string(),
            webhook_secret: webhook_secret.trim().to_string(),
            prices,
            public_url: public_url.trim_end_matches('/').to_string(),
        })
    }

    /// Which Stripe the secret key belongs to, from its prefix (`None` for any other text).
    pub fn mode(&self) -> Option<Mode> {
        Mode::of_key(&self.secret_key)
    }

    fn price(&self, plan: &str) -> Option<&str> {
        self.prices
            .iter()
            .find(|(p, _)| p == plan)
            .map(|(_, v)| v.as_str())
    }

    fn plan_of_price(&self, price: &str) -> Option<String> {
        self.prices
            .iter()
            .find(|(_, v)| v == price)
            .map(|(p, _)| p.clone())
    }

    fn call(
        &self,
        method: &str,
        path: &str,
        body: &[(&str, &str)],
        idempotency_key: Option<&str>,
    ) -> Result<(u16, J), String> {
        let url = format!("{}{path}", self.base);
        let mut headers = vec![
            (
                "authorization".to_string(),
                format!("Bearer {}", self.secret_key),
            ),
            ("accept".to_string(), "application/json".to_string()),
        ];
        let has_body = method == "POST";
        if has_body {
            headers.push((
                "content-type".to_string(),
                "application/x-www-form-urlencoded".to_string(),
            ));
        }
        if let Some(k) = idempotency_key {
            headers.push(("idempotency-key".to_string(), k.to_string()));
        }
        let resp = self
            .client
            .send(Request {
                method,
                url: &url,
                headers,
                body: has_body.then(|| form(body)),
                allowed_hosts: &self.hosts,
            })
            .map_err(|e| format!("Stripe could not be reached: {}", clip(&e.to_string())))?;
        let v: J = serde_json::from_slice(&resp.body).unwrap_or(J::Null);
        Ok((resp.status, v))
    }

    fn ok(&self, r: (u16, J)) -> Result<J, String> {
        match r {
            (200..=299, v) => Ok(v),
            (code, v) => Err(format!(
                "Stripe answered {code}: {}",
                clip(
                    v["error"]["message"]
                        .as_str()
                        .unwrap_or("the request was refused")
                )
            )),
        }
    }
}

fn subscription_of_invoice(o: &J) -> String {
    // Older API versions put it on the invoice, newer ones under `parent`.
    let a = s(&o["subscription"]);
    if !a.is_empty() {
        return a;
    }
    s(&o["parent"]["subscription_details"]["subscription"])
}

fn period_end_of_invoice(o: &J) -> Option<u64> {
    o["lines"]["data"][0]["period"]["end"].as_u64()
}

impl Billing for Stripe {
    fn checkout(&self, r: &CheckoutRequest) -> Result<Checkout, String> {
        let price = self.price(r.plan).ok_or("no Stripe price for this plan")?;
        let key = match r.page {
            0 => format!("obop-checkout-{}", r.instance_id),
            n => format!("obop-checkout-{}-{n}", r.instance_id),
        };
        let expires = r.expires_at.map(|t| t.to_string());
        let mut form = vec![
            ("mode", "subscription"),
            ("line_items[0][price]", price),
            ("line_items[0][quantity]", "1"),
            ("success_url", r.success_url.as_str()),
            ("cancel_url", r.cancel_url.as_str()),
            ("client_reference_id", r.instance_id.as_str()),
            ("metadata[instance]", r.instance_id.as_str()),
            ("metadata[plan]", r.plan),
            (
                "subscription_data[metadata][instance]",
                r.instance_id.as_str(),
            ),
            ("subscription_data[metadata][plan]", r.plan),
        ];
        if let Some(t) = &expires {
            form.push(("expires_at", t.as_str()));
        }
        let v = self.ok(self.call("POST", "/v1/checkout/sessions", &form, Some(&key))?)?;
        let (id, url) = (s(&v["id"]), s(&v["url"]));
        if !id.starts_with("cs_") || !url.starts_with("https://") {
            return Err("Stripe's answer was not a Checkout Session".into());
        }
        Ok(Checkout { id, url })
    }

    fn portal(&self, customer: &str, return_url: &str) -> Result<String, String> {
        let v = self.ok(self.call(
            "POST",
            "/v1/billing_portal/sessions",
            &[("customer", customer), ("return_url", return_url)],
            None,
        )?)?;
        let url = s(&v["url"]);
        if !url.starts_with("https://") {
            return Err("Stripe's answer was not a portal session".into());
        }
        Ok(url)
    }

    fn change_plan(&self, subscription: &str, plan: &str) -> Result<(), String> {
        let price = self.price(plan).ok_or("no Stripe price for this plan")?;
        let target = crate::plans::plan(plan).ok_or("no such plan")?;
        let path = format!("/v1/subscriptions/{subscription}");
        let cur = self.ok(self.call("GET", &path, &[], None)?)?;
        let item = s(&cur["items"]["data"][0]["id"]);
        if item.is_empty() {
            return Err("the subscription has no item to change".into());
        }
        // A dearer plan (or one the subscription is not on yet as far as we can tell) is invoiced
        // at once and must be paid at once: `error_if_incomplete` makes Stripe refuse the whole
        // change when the payment does not go through, so the allowance is never raised ahead of
        // the money (audit BIL4, PRX8). A cheaper plan is credited at the next invoice.
        let dearer = self
            .plan_of_price(&s(&cur["items"]["data"][0]["price"]["id"]))
            .and_then(|p| crate::plans::plan(&p))
            .is_none_or(|now| target.price_eur > now.price_eur);
        let mut form = vec![
            ("items[0][id]", item.as_str()),
            ("items[0][price]", price),
            ("metadata[plan]", plan),
        ];
        if dearer {
            form.push(("proration_behavior", "always_invoice"));
            form.push(("payment_behavior", "error_if_incomplete"));
        } else {
            form.push(("proration_behavior", "create_prorations"));
        }
        let done = self.ok(self.call("POST", &path, &form, None)?)?;
        // The answer is the updated subscription: only a change it shows is a change made.
        let confirmed = done["items"]["data"].as_array().is_some_and(|items| {
            items
                .iter()
                .any(|i| s(&i["id"]) == item && s(&i["price"]["id"]) == price)
        });
        if !confirmed {
            return Err("Stripe did not confirm the new price".into());
        }
        Ok(())
    }

    fn cancel(&self, subscription: &str) -> Result<(), String> {
        match self.call(
            "DELETE",
            &format!("/v1/subscriptions/{subscription}"),
            &[],
            None,
        )? {
            (404, _) => Ok(()),
            r => self.ok(r).map(|_| ()),
        }
    }

    fn verify(
        &self,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
        now: u64,
    ) -> Result<Event, HookError> {
        if let Err(e) = webhook::verify(Scheme::Stripe, &self.webhook_secret, header, body, now) {
            return Err(match e {
                VerifyError::Storage => HookError::Unavailable("the database is busy".into()),
                e => {
                    alerts::alert(&format!("stripe webhook refused ({})", refusal(e)));
                    HookError::Unauthorized
                }
            });
        }
        self.read(body).inspect_err(|e| {
            if *e == HookError::Malformed {
                alerts::alert("stripe webhook refused (malformed event)");
            }
        })
    }

    fn public_url(&self) -> String {
        self.public_url.clone()
    }
}

impl Stripe {
    /// The event a body that passed the signature check carries, reduced to what we act on.
    fn read(&self, body: &[u8]) -> Result<Event, HookError> {
        let v: J = serde_json::from_slice(body).map_err(|_| HookError::Malformed)?;
        let id = v["id"]
            .as_str()
            .filter(|i| !i.is_empty() && i.len() <= 100)
            .ok_or(HookError::Malformed)?
            .to_string();
        let created = v["created"].as_u64();
        // An event of the other Stripe (a test event reaching a live key, or the reverse) is
        // someone's mix-up of keys, not ours to act on: answer it, change nothing, say so.
        if let (Some(live), Some(mode)) = (v["livemode"].as_bool(), self.mode())
            && live != (mode == Mode::Live)
        {
            alerts::alert("stripe webhook refused (livemode does not match the Stripe key)");
            return Ok(Event {
                id,
                kind: Kind::WrongMode,
                created,
            });
        }
        let o = &v["data"]["object"];
        let ty = v["type"].as_str().unwrap_or("");
        let kind = match ty {
            "checkout.session.completed"
            | "checkout.session.async_payment_succeeded"
            | "checkout.session.async_payment_failed" => {
                let (instance, customer, subscription) = (
                    s(&o["client_reference_id"]),
                    s(&o["customer"]),
                    s(&o["subscription"]),
                );
                if o["mode"].as_str().is_some_and(|m| m != "subscription") {
                    // A one-off payment is not a hosted plan.
                    Kind::Ignored
                } else if instance.is_empty() {
                    // A Payment Link or another Checkout flow on the same Stripe account. It is
                    // signed and well formed, just not ours: answer it, or Stripe sends it again
                    // for days and the endpoint that carries our billing looks broken.
                    alerts::info(
                        "ignored a Checkout Session that is not ours (no instance reference)",
                    );
                    Kind::Ignored
                } else if ty == "checkout.session.async_payment_failed" {
                    Kind::CheckoutPaymentFailed {
                        instance,
                        subscription,
                    }
                } else if subscription.is_empty() {
                    return Err(HookError::Malformed);
                } else {
                    Kind::CheckoutCompleted {
                        instance,
                        customer,
                        subscription,
                        // A bank debit completes the session as `unpaid`; the money follows in
                        // `async_payment_succeeded` (or the first `invoice.paid`).
                        paid: ty == "checkout.session.async_payment_succeeded"
                            || matches!(
                                o["payment_status"].as_str(),
                                Some("paid" | "no_payment_required")
                            ),
                        plan: o["metadata"]["plan"]
                            .as_str()
                            .and_then(crate::plans::plan)
                            .map(|p| p.id.to_string()),
                    }
                }
            }
            "invoice.paid" => match subscription_of_invoice(o) {
                sub if sub.is_empty() => Kind::Ignored,
                subscription => Kind::InvoicePaid {
                    subscription,
                    period_end: period_end_of_invoice(o),
                },
            },
            "invoice.payment_failed" => match subscription_of_invoice(o) {
                sub if sub.is_empty() => Kind::Ignored,
                subscription => Kind::PaymentFailed { subscription },
            },
            "customer.subscription.deleted" => match s(&o["id"]) {
                sub if sub.is_empty() => return Err(HookError::Malformed),
                subscription => Kind::SubscriptionDeleted { subscription },
            },
            "customer.subscription.updated" => match s(&o["id"]) {
                sub if sub.is_empty() => return Err(HookError::Malformed),
                subscription => Kind::SubscriptionUpdated {
                    subscription,
                    plan: self.plan_of_price(&s(&o["items"]["data"][0]["price"]["id"])),
                    period_end: o["current_period_end"]
                        .as_u64()
                        .or_else(|| o["items"]["data"][0]["current_period_end"].as_u64()),
                },
            },
            _ => Kind::Ignored,
        };
        Ok(Event { id, kind, created })
    }
}

/// What the fake Stripe was asked, for tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    Checkout(CheckoutRequest),
    Portal(String, String),
    ChangePlan(String, String),
    Cancel(String),
}

/// A Stripe that records calls and checks signatures like the real one (same scheme, a known
/// secret). For tests.
pub struct FakeStripe {
    pub calls: Mutex<Vec<Call>>,
    pub fail: Mutex<Option<String>>,
    inner: Stripe,
}

/// The fake's signing secret has the shape of a real one (`whsec_` and 64 hexadecimal
/// characters, which is also valid base64): a verifier that decoded it would not hold, and every
/// test of the control plane would say so. `FakeStripe::signed` is pinned to a value computed
/// outside Rust in `the_fake_signs_like_stripe_so_every_platform_test_goes_through_the_real_key_path`.
pub const FAKE_WEBHOOK_SECRET: &str =
    "whsec_9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c5b4a39281706f5e4d3c2b1a0";

/// HMAC-SHA256 as RFC 2104 writes it, over `sha2` only: the test double signs with this and not
/// with anything the verifier uses, so a wrong key derivation cannot sign and verify the same
/// (audit BIL9).
fn hmac_sha256(key: &[u8], message: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let mut block = [0u8; 64];
    if key.len() > block.len() {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let inner = Sha256::new()
        .chain_update(block.map(|b| b ^ 0x36))
        .chain_update(message)
        .finalize();
    Sha256::new()
        .chain_update(block.map(|b| b ^ 0x5c))
        .chain_update(inner)
        .finalize()
        .to_vec()
}

impl FakeStripe {
    pub fn new() -> FakeStripe {
        Self::with_key("sk_test_fake")
    }

    /// A fake whose secret key is `secret_key` (the mode of the key is what a webhook's
    /// `livemode` is compared with).
    pub fn with_key(secret_key: &str) -> FakeStripe {
        let prices = crate::plans::PLANS
            .iter()
            .map(|p| (p.id.to_string(), format!("price_{}", p.id)))
            .collect();
        FakeStripe {
            calls: Mutex::default(),
            fail: Mutex::default(),
            inner: Stripe::new(
                Client::new(Default::default()),
                "https://api.stripe.com",
                secret_key,
                FAKE_WEBHOOK_SECRET,
                prices,
                "https://obop.test",
            )
            .unwrap(),
        }
    }

    fn rec(&self, c: Call) -> Result<(), String> {
        if let Some(e) = self.fail.lock().unwrap().clone() {
            return Err(e);
        }
        self.calls.lock().unwrap().push(c);
        Ok(())
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    /// A signed webhook body and its `Stripe-Signature` header value: HMAC-SHA256 of
    /// `timestamp.body` with the whole secret string as the key, computed here and not by the
    /// verifier's helpers.
    pub fn signed(body: &str, ts: u64) -> String {
        let mac = hmac_sha256(
            FAKE_WEBHOOK_SECRET.as_bytes(),
            format!("{ts}.{body}").as_bytes(),
        );
        format!("t={ts},v1={}", obop_keys::hex(&mac))
    }
}

impl Default for FakeStripe {
    fn default() -> Self {
        Self::new()
    }
}

impl Billing for FakeStripe {
    fn checkout(&self, r: &CheckoutRequest) -> Result<Checkout, String> {
        self.rec(Call::Checkout(r.clone()))?;
        Ok(Checkout {
            id: format!("cs_test_{}", r.instance_id.len()),
            url: format!("https://checkout.stripe.test/c/{}", r.instance_id),
        })
    }
    fn portal(&self, customer: &str, return_url: &str) -> Result<String, String> {
        self.rec(Call::Portal(customer.into(), return_url.into()))?;
        Ok(format!("https://billing.stripe.test/p/{customer}"))
    }
    fn change_plan(&self, sub: &str, plan: &str) -> Result<(), String> {
        self.rec(Call::ChangePlan(sub.into(), plan.into()))
    }
    fn cancel(&self, sub: &str) -> Result<(), String> {
        self.rec(Call::Cancel(sub.into()))
    }
    fn verify(
        &self,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
        now: u64,
    ) -> Result<Event, HookError> {
        self.inner.verify(header, body, now)
    }
    fn public_url(&self) -> String {
        self.inner.public_url()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testhttp::serve;
    use obop_connectors::net::ClientConfig;
    use serde_json::json;

    fn real(port: u16) -> Stripe {
        let prices = crate::plans::PLANS
            .iter()
            .map(|p| (p.id.to_string(), format!("price_{}", p.id)))
            .collect();
        Stripe::new(
            Client::new(ClientConfig {
                allow_loopback: true,
                ..ClientConfig::default()
            }),
            &format!("http://127.0.0.1:{port}"),
            "sk_test_abc",
            "whsec_x",
            prices,
            "https://obop.test/",
        )
        .unwrap()
    }

    fn ev(kind: &str, object: J) -> String {
        json!({"id": format!("evt_{kind}"), "type": kind, "data": {"object": object}}).to_string()
    }

    fn check(f: &FakeStripe, body: &str, ts: u64, now: u64) -> Result<Event, HookError> {
        let sig = FakeStripe::signed(body, ts);
        f.verify(
            &|n| (n == "stripe-signature").then(|| sig.clone()),
            body.as_bytes(),
            now,
        )
    }

    #[test]
    fn checkout_is_a_subscription_for_the_plans_price_with_no_personal_data() {
        let (port, seen) = serve(|_| {
            (
                200,
                r#"{"id":"cs_test_1","url":"https://checkout.stripe.com/c/pay/cs_test_1"}"#.into(),
            )
        });
        let st = real(port);
        let c = st
            .checkout(&CheckoutRequest {
                instance_id: "inst-1".into(),
                plan: "team",
                success_url: "https://obop.test/app/?paid=1".into(),
                cancel_url: "https://obop.test/app/".into(),
                page: 0,
                expires_at: None,
            })
            .unwrap();
        assert_eq!(c.id, "cs_test_1");
        let req = seen.lock().unwrap()[0].clone();
        assert!(req.starts_with("POST /v1/checkout/sessions"));
        assert!(
            req.to_lowercase()
                .contains("authorization: bearer sk_test_abc")
        );
        assert!(
            req.to_lowercase()
                .contains("idempotency-key: obop-checkout-inst-1")
        );
        let body = req.split("\r\n\r\n").nth(1).unwrap();
        for want in [
            "mode=subscription",
            "line_items%5B0%5D%5Bprice%5D=price_team",
            "client_reference_id=inst-1",
            "metadata%5Bplan%5D=team",
        ] {
            assert!(body.contains(want), "{want} in {body}");
        }
        assert!(!body.contains("email") && !body.contains('@'));
        assert!(!body.contains("expires_at"), "Stripe's own 24 hours");
    }

    #[test]
    fn each_page_of_a_trial_is_a_call_of_its_own_and_says_when_it_closes() {
        let (port, seen) = serve(|_| {
            (
                200,
                r#"{"id":"cs_test_1","url":"https://checkout.stripe.com/c/pay/cs_test_1"}"#.into(),
            )
        });
        let st = real(port);
        for page in [1, 2] {
            st.checkout(&CheckoutRequest {
                instance_id: "inst-1".into(),
                plan: "solo",
                success_url: "https://obop.test/app/".into(),
                cancel_url: "https://obop.test/app/".into(),
                page,
                expires_at: Some(1_800_003_600),
            })
            .unwrap();
        }
        let seen = seen.lock().unwrap().clone();
        // With one key for both, Stripe would answer the second with the first page (or refuse it,
        // when the plan is another one).
        for (n, req) in seen.iter().enumerate() {
            let head = req.to_lowercase();
            let key = format!("idempotency-key: obop-checkout-inst-1-{}\r\n", n + 1);
            assert!(head.contains(&key), "{head}");
            assert!(req.contains("expires_at=1800003600"), "{req}");
        }
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn portal_change_plan_and_cancel_speak_the_stripe_shapes() {
        let (port, seen) = serve(|req| {
            if req.starts_with("POST /v1/billing_portal/sessions") {
                (200, r#"{"url":"https://billing.stripe.com/p/x"}"#.into())
            } else if req.starts_with("GET /v1/subscriptions/sub_1") {
                (
                    200,
                    r#"{"items":{"data":[{"id":"si_9","price":{"id":"price_team"}}]}}"#.into(),
                )
            } else if req.starts_with("POST /v1/subscriptions/sub_1") {
                // The updated subscription, on the price that was asked for.
                let price = req
                    .split("items%5B0%5D%5Bprice%5D=")
                    .nth(1)
                    .and_then(|r| r.split('&').next())
                    .unwrap_or("");
                (
                    200,
                    format!(
                        r#"{{"items":{{"data":[{{"id":"si_9","price":{{"id":"{price}"}}}}]}}}}"#
                    ),
                )
            } else if req.starts_with("DELETE") {
                (
                    404,
                    r#"{"error":{"message":"No such subscription"}}"#.into(),
                )
            } else {
                (200, "{}".into())
            }
        });
        let st = real(port);
        assert_eq!(
            st.portal("cus_1", "https://obop.test/app/").unwrap(),
            "https://billing.stripe.com/p/x"
        );
        st.change_plan("sub_1", "business").unwrap();
        st.cancel("sub_1").unwrap();
        let all = seen.lock().unwrap().join("\n");
        assert!(all.contains("items%5B0%5D%5Bid%5D=si_9"));
        assert!(all.contains("items%5B0%5D%5Bprice%5D=price_business"));
        assert!(all.contains("DELETE /v1/subscriptions/sub_1"));
        assert!(real(port).change_plan("sub_1", "nope").is_err());
    }

    /// The form body of the `n`th request the stand-in saw.
    fn body_of(seen: &std::sync::Mutex<Vec<String>>, n: usize) -> String {
        seen.lock().unwrap()[n]
            .split("\r\n\r\n")
            .nth(1)
            .unwrap_or("")
            .to_string()
    }

    #[test]
    fn a_dearer_plan_is_invoiced_and_paid_at_once_or_not_at_all_and_a_cheaper_one_is_credited() {
        // Audit BIL4, PRX8. The answer of the update is the subscription: it carries the price.
        let reply = |price: &'static str| {
            move |req: &str| {
                if req.starts_with("GET /v1/subscriptions/sub_1") {
                    (
                        200,
                        r#"{"items":{"data":[{"id":"si_9","price":{"id":"price_team"}}]}}"#
                            .to_string(),
                    )
                } else {
                    (
                        200,
                        format!(
                            r#"{{"items":{{"data":[{{"id":"si_9","price":{{"id":"{price}"}}}}]}}}}"#
                        ),
                    )
                }
            }
        };
        // Team to Business: invoiced now, and the change fails when the payment does.
        let (port, seen) = serve(reply("price_business"));
        real(port).change_plan("sub_1", "business").unwrap();
        let up = body_of(&seen, 1);
        assert!(up.contains("proration_behavior=always_invoice"), "{up}");
        assert!(up.contains("payment_behavior=error_if_incomplete"), "{up}");
        // Team to Solo: a credit at the next invoice, no immediate charge to fail.
        let (port, seen) = serve(reply("price_solo"));
        real(port).change_plan("sub_1", "solo").unwrap();
        let down = body_of(&seen, 1);
        assert!(
            down.contains("proration_behavior=create_prorations"),
            "{down}"
        );
        assert!(!down.contains("payment_behavior"), "{down}");
        // A subscription on a price that is none of ours counts as a dearer move.
        let (port, seen) = serve(|req| {
            if req.starts_with("GET") {
                (
                    200,
                    r#"{"items":{"data":[{"id":"si_9","price":{"id":"price_old"}}]}}"#.to_string(),
                )
            } else {
                (
                    200,
                    r#"{"items":{"data":[{"id":"si_9","price":{"id":"price_solo"}}]}}"#.to_string(),
                )
            }
        });
        real(port).change_plan("sub_1", "solo").unwrap();
        assert!(body_of(&seen, 1).contains("payment_behavior=error_if_incomplete"));
        // Stripe refuses (402: the card did not pay): the change did not happen.
        let (port, _) = serve(|req| {
            if req.starts_with("GET") {
                (
                    200,
                    r#"{"items":{"data":[{"id":"si_9","price":{"id":"price_team"}}]}}"#.to_string(),
                )
            } else {
                (
                    402,
                    r#"{"error":{"message":"Your card was declined."}}"#.to_string(),
                )
            }
        });
        assert!(real(port).change_plan("sub_1", "business").is_err());
        // An answer that does not show the new price is no confirmation.
        let (port, _) = serve(reply("price_team"));
        assert_eq!(
            real(port).change_plan("sub_1", "business").unwrap_err(),
            "Stripe did not confirm the new price"
        );
    }

    #[test]
    fn a_stripe_error_text_keeps_no_key_in_it_and_is_one_short_line() {
        // Audit BIL12: Stripe's own messages echo the tail of a key.
        let (port, _) = serve(|_| {
            (
                401,
                r#"{"error":{"message":"Invalid API Key provided: sk_test_********abcd\nsee the dashboard"}}"#.to_string(),
            )
        });
        let e = real(port)
            .portal("cus_1", "https://obop.test/app/")
            .unwrap_err();
        assert!(e.starts_with("Stripe answered 401"), "{e}");
        assert!(
            !e.contains("sk_") && !e.contains("abcd") && !e.contains('\n'),
            "{e}"
        );
        assert!(clip(&"x".repeat(500)).len() <= 200);
        assert_eq!(clip("whsec_abc and rk_live_x"), "<key> and <key>");
    }

    #[test]
    fn price_ids_must_be_three_different_stripe_prices() {
        // Audit BIL10, SGN7: a swapped or repeated id sells one plan at another's price.
        let make = |ids: [&str; 3]| {
            let prices = crate::plans::PLANS
                .iter()
                .zip(ids)
                .map(|(p, v)| (p.id.to_string(), v.to_string()))
                .collect();
            Stripe::new(
                Client::new(Default::default()),
                "https://api.stripe.com",
                "sk_test_abc",
                "whsec_x",
                prices,
                "https://obop.test",
            )
            .map(|_| ())
        };
        assert!(make(["price_1Abc", "price_2Def", "price_3Ghi"]).is_ok());
        assert!(make(["price_a_b", "price_c_d", "price_e_f"]).is_ok());
        for bad in [
            ["price_1Abc", "price_1Abc", "price_3Ghi"], // two the same
            ["price_1Abc", "price_2Def", "price_1Abc"],
            ["price_1Abc", "price_2Def", "price_2Def"],
            ["price_same", "price_same", "price_same"],
            ["prod_1Abc", "price_2Def", "price_3Ghi"], // a product id, not a price
            ["1Abc", "price_2Def", "price_3Ghi"],
            ["price_", "price_2Def", "price_3Ghi"],
            ["price_1 Abc", "price_2Def", "price_3Ghi"],
            ["price_1Abc", "price_2Def", "price_3Ghi\n"],
            ["price_1Abc", "price_2Def", ""],
        ] {
            let e = make(bad).unwrap_err();
            assert!(
                e.contains("OBOP_STRIPE_PRICE_SOLO")
                    && e.contains("OBOP_STRIPE_PRICE_TEAM")
                    && e.contains("OBOP_STRIPE_PRICE_BUSINESS")
                    || e.contains("is not set"),
                "{bad:?}: {e}"
            );
            // The message names the variables and never what they hold.
            for v in bad.iter().filter(|v| v.len() > 6) {
                assert!(!e.contains(v.trim()), "{bad:?}: {e}");
            }
        }
    }

    // Python's hmac for these (`hmac.new(secret.encode(), f"{t}.{body}".encode(),
    // hashlib.sha256).hexdigest()`), cross-checked with `openssl dgst -sha256 -hmac`: nothing
    // in this repository made them. Secrets: what `stripe listen` prints (`whsec_` and 64 hex)
    // and what the dashboard shows (`whsec_` and 32 letters and digits), both valid base64.
    const GOLDEN_TS: u64 = 1_800_000_000;
    const GOLDEN_BODY: &str = r#"{"id":"evt_golden_0002","type":"customer.subscription.deleted","data":{"object":{"id":"sub_golden"}}}"#;
    const GOLDEN_LISTEN: (&str, &str) = (
        "whsec_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "9a08b4ccea693fdc02727affb9852b6170deaf133fae3e2de0ad0ebb106d197f",
    );
    const GOLDEN_DASHBOARD: (&str, &str) = (
        "whsec_Ab3dEf6hIj9lMn2pQr5tUv8xYz1B4c7D",
        "34a2264dc32024b5f44e7d4894b0ad763288382e8c71d47c2dd43b69421336b1",
    );

    #[test]
    fn a_delivery_signed_the_way_stripe_signs_is_read_for_both_real_secret_shapes() {
        // Audit BIL1: the key is the whole `whsec_...` string, never its base64 decoding.
        for (secret, v1) in [GOLDEN_LISTEN, GOLDEN_DASHBOARD] {
            let st = Stripe::new(
                Client::new(Default::default()),
                "https://api.stripe.com",
                "sk_test_abc",
                secret,
                crate::plans::PLANS
                    .iter()
                    .map(|p| (p.id.to_string(), format!("price_{}", p.id)))
                    .collect(),
                "https://obop.test",
            )
            .unwrap();
            let sig = format!("t={GOLDEN_TS},v1={v1}");
            let h = |n: &str| (n == "stripe-signature").then(|| sig.clone());
            let ev = st.verify(&h, GOLDEN_BODY.as_bytes(), GOLDEN_TS).unwrap();
            assert_eq!(
                ev.kind,
                Kind::SubscriptionDeleted {
                    subscription: "sub_golden".into()
                },
                "{secret}"
            );
            // One character of the body, or of the secret, and it is refused.
            assert_eq!(
                st.verify(
                    &h,
                    GOLDEN_BODY.replace("sub_golden", "sub_golder").as_bytes(),
                    GOLDEN_TS
                )
                .unwrap_err(),
                HookError::Unauthorized
            );
            let mut other = secret.to_string();
            other.pop();
            other.push(if secret.ends_with('A') { 'B' } else { 'A' });
            let st2 = Stripe::new(
                Client::new(Default::default()),
                "https://api.stripe.com",
                "sk_test_abc",
                &other,
                crate::plans::PLANS
                    .iter()
                    .map(|p| (p.id.to_string(), format!("price_{}", p.id)))
                    .collect(),
                "https://obop.test",
            )
            .unwrap();
            assert_eq!(
                st2.verify(&h, GOLDEN_BODY.as_bytes(), GOLDEN_TS)
                    .unwrap_err(),
                HookError::Unauthorized
            );
        }
    }

    #[test]
    fn the_fake_signs_like_stripe_so_every_platform_test_goes_through_the_real_key_path() {
        // `FakeStripe::signed` is pinned to a value Python computed for the fake's own secret
        // (a valid-base64 shape): it does not share the verifier's key derivation.
        assert_eq!(
            FakeStripe::signed(GOLDEN_BODY, GOLDEN_TS),
            "t=1800000000,v1=0bc06f56fe0e097ac38bfbe371c5de7c03777f76e39b2f0c0b4cd8ed5b4bc9d6"
        );
        let f = FakeStripe::new();
        let sig = FakeStripe::signed(GOLDEN_BODY, GOLDEN_TS);
        assert!(
            f.verify(
                &|n| (n == "stripe-signature").then(|| sig.clone()),
                GOLDEN_BODY.as_bytes(),
                GOLDEN_TS
            )
            .is_ok()
        );
        // The shape `stripe listen` prints: `whsec_` and 64 hexadecimal characters, which is
        // also valid base64 (what a verifier that decodes the secret would trip over).
        let body = FAKE_WEBHOOK_SECRET.strip_prefix("whsec_").unwrap();
        assert!(body.len() == 64 && body.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn the_mode_of_a_key_is_its_prefix() {
        assert_eq!(Mode::of_key("sk_live_abc"), Some(Mode::Live));
        assert_eq!(Mode::of_key(" rk_live_abc "), Some(Mode::Live));
        assert_eq!(Mode::of_key("sk_test_abc"), Some(Mode::Test));
        assert_eq!(Mode::of_key("rk_test_abc"), Some(Mode::Test));
        assert_eq!(Mode::of_key("pk_live_abc"), None);
        assert_eq!(Mode::of_key("whsec_abc"), None);
        assert_eq!(Mode::of_key(""), None);
        assert_eq!(real(1).mode(), Some(Mode::Test));
    }

    #[test]
    fn a_webhook_is_only_read_after_its_signature_holds() {
        let f = FakeStripe::new();
        let body = ev("customer.subscription.deleted", json!({"id": "sub_1"}));
        let now = 1_800_000_000;
        assert_eq!(
            check(&f, &body, now, now).unwrap().kind,
            Kind::SubscriptionDeleted {
                subscription: "sub_1".into()
            }
        );
        // Wrong signature, tampered body, stale timestamp, no header.
        let sig = FakeStripe::signed(&body, now);
        assert_eq!(
            f.verify(&|_| Some(sig.replace("v1=", "v1=00")), body.as_bytes(), now)
                .unwrap_err(),
            HookError::Unauthorized
        );
        assert_eq!(
            f.verify(&|_| Some(sig.clone()), format!("{body} ").as_bytes(), now)
                .unwrap_err(),
            HookError::Unauthorized
        );
        assert_eq!(
            check(&f, &body, now - 3600, now).unwrap_err(),
            HookError::Unauthorized
        );
        assert_eq!(
            f.verify(&|_| None, body.as_bytes(), now).unwrap_err(),
            HookError::Unauthorized
        );
        // Signed with another secret.
        let other = format!(
            "t={now},v1={}",
            webhook::stripe_signature("whsec_other", now, body.as_bytes())
        );
        assert_eq!(
            f.verify(&|_| Some(other.clone()), body.as_bytes(), now)
                .unwrap_err(),
            HookError::Unauthorized
        );
    }

    #[test]
    fn events_are_read_in_both_invoice_shapes() {
        let f = FakeStripe::new();
        let now = 1_800_000_000;
        let old = ev(
            "invoice.paid",
            json!({"subscription": "sub_1", "lines": {"data": [{"period": {"end": 1_802_000_000u64}}]}}),
        );
        assert_eq!(
            check(&f, &old, now, now).unwrap().kind,
            Kind::InvoicePaid {
                subscription: "sub_1".into(),
                period_end: Some(1_802_000_000)
            }
        );
        let new = ev(
            "invoice.payment_failed",
            json!({"parent": {"subscription_details": {"subscription": "sub_2"}}}),
        );
        assert_eq!(
            check(&f, &new, now, now).unwrap().kind,
            Kind::PaymentFailed {
                subscription: "sub_2".into()
            }
        );
        let done = ev(
            "checkout.session.completed",
            json!({"client_reference_id": "inst-1", "customer": "cus_1", "subscription": "sub_1", "mode": "subscription", "payment_status": "paid", "metadata": {"instance": "inst-1", "plan": "team"}}),
        );
        assert_eq!(
            check(&f, &done, now, now).unwrap().kind,
            Kind::CheckoutCompleted {
                instance: "inst-1".into(),
                customer: "cus_1".into(),
                subscription: "sub_1".into(),
                paid: true,
                plan: Some("team".into()),
            }
        );
        // A plan that is none of ours (and the trial, which is never bought) is not believed.
        for other in ["gold", "trial", ""] {
            let odd = ev(
                "checkout.session.completed",
                json!({"client_reference_id": "inst-1", "customer": "cus_1", "subscription": "sub_1", "mode": "subscription", "payment_status": "paid", "metadata": {"plan": other}}),
            );
            let Kind::CheckoutCompleted { plan, .. } = check(&f, &odd, now, now).unwrap().kind
            else {
                panic!("{other}")
            };
            assert_eq!(plan, None, "{other}");
        }
        let upd = ev(
            "customer.subscription.updated",
            json!({"id": "sub_1", "items": {"data": [{"price": {"id": "price_business"}}]}, "current_period_end": 5}),
        );
        assert_eq!(
            check(&f, &upd, now, now).unwrap().kind,
            Kind::SubscriptionUpdated {
                subscription: "sub_1".into(),
                plan: Some("business".into()),
                period_end: Some(5)
            }
        );
        assert_eq!(
            check(&f, &ev("charge.refunded", json!({})), now, now)
                .unwrap()
                .kind,
            Kind::Ignored
        );
    }

    #[test]
    fn what_the_stripe_cli_triggers_belongs_to_no_subscription_and_is_ignored() {
        // Audit BIL13: `stripe trigger invoice.payment_failed` makes its own customer and a
        // standalone invoice, no subscription of any instance. It is signed and well formed
        // and not one of ours: nothing changes, so it cannot stand in for a drill of `past_due`.
        let f = FakeStripe::new();
        let now = 1_800_000_000;
        for ty in ["invoice.payment_failed", "invoice.paid"] {
            let body = ev(
                ty,
                json!({"id": "in_cli", "customer": "cus_cli", "subscription": null, "lines": {"data": [{"period": {"end": 1_802_000_000u64}}]}}),
            );
            assert_eq!(
                check(&f, &body, now, now).unwrap().kind,
                Kind::Ignored,
                "{ty}"
            );
        }
    }

    #[test]
    fn a_checkout_session_that_is_not_ours_is_read_as_ignored_not_as_malformed() {
        // Audit BIL14: a Payment Link or another integration on the same Stripe account.
        let f = FakeStripe::new();
        let now = 1_800_000_000;
        for object in [
            json!({"customer": "cus_x", "subscription": "sub_x", "mode": "subscription", "payment_status": "paid"}),
            json!({"client_reference_id": "", "customer": "cus_x", "subscription": "sub_x", "mode": "subscription"}),
            json!({"client_reference_id": "inst-1", "mode": "payment", "payment_status": "paid"}),
        ] {
            let body = ev("checkout.session.completed", object);
            assert_eq!(check(&f, &body, now, now).unwrap().kind, Kind::Ignored);
        }
        // Ours, without the subscription it must carry, is still malformed.
        let body = ev(
            "checkout.session.completed",
            json!({"client_reference_id": "inst-1", "mode": "subscription", "payment_status": "paid"}),
        );
        assert_eq!(
            check(&f, &body, now, now).unwrap_err(),
            HookError::Malformed
        );
    }

    #[test]
    fn the_payment_status_of_a_session_says_whether_it_is_paid() {
        let f = FakeStripe::new();
        let now = 1_800_000_000;
        let read = |ty: &str, status: Option<&str>| {
            let mut o = json!({"client_reference_id": "inst-1", "customer": "cus_1", "subscription": "sub_1", "mode": "subscription"});
            if let Some(s) = status {
                o["payment_status"] = json!(s);
            }
            check(&f, &ev(ty, o), now, now).unwrap().kind
        };
        let completed = |paid| Kind::CheckoutCompleted {
            instance: "inst-1".into(),
            customer: "cus_1".into(),
            subscription: "sub_1".into(),
            paid,
            plan: None,
        };
        let ty = "checkout.session.completed";
        assert_eq!(read(ty, Some("paid")), completed(true));
        assert_eq!(read(ty, Some("no_payment_required")), completed(true));
        assert_eq!(read(ty, Some("unpaid")), completed(false));
        assert_eq!(read(ty, Some("something_new")), completed(false));
        assert_eq!(read(ty, None), completed(false));
        // A bank debit that came through later is paid whatever else the object says.
        assert_eq!(
            read("checkout.session.async_payment_succeeded", Some("paid")),
            completed(true)
        );
        assert_eq!(
            read("checkout.session.async_payment_failed", Some("unpaid")),
            Kind::CheckoutPaymentFailed {
                instance: "inst-1".into(),
                subscription: "sub_1".into(),
            }
        );
    }

    #[test]
    fn an_event_carries_the_time_stripe_made_it() {
        let f = FakeStripe::new();
        let now = 1_800_000_000;
        let with = json!({"id": "evt_t", "type": "charge.refunded", "created": 1_799_999_000u64, "data": {"object": {}}}).to_string();
        let without =
            json!({"id": "evt_t", "type": "charge.refunded", "data": {"object": {}}}).to_string();
        assert_eq!(
            check(&f, &with, now, now).unwrap().created,
            Some(1_799_999_000)
        );
        assert_eq!(check(&f, &without, now, now).unwrap().created, None);
    }
}
