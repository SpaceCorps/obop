//! Stripe subscriptions for the hosted plans (D110, D114, `docs/spec/hosted-ai.md` section 2).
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
//! - An event only says where to look (D114): what is read from it is which page, subscription or
//!   instance it is about, and never what state that was in. The state is asked of Stripe when the
//!   event is applied (`Billing::session`, `Billing::subscription`).
//! - A refused webhook writes one `ALERT obop-platform: stripe webhook refused (<reason>)` line
//!   to stderr: the reason class only, never the body, a header or a secret.
//! - Nothing Stripe says in an error reaches a customer: the callers log it and answer with a
//!   sentence of their own.
//!
//! Not run against Stripe itself: the encodings, the signature and the event handling are tested
//! against a local stand-in that speaks the same shapes. Stripe test mode only, until the owner
//! says otherwise.

pub mod fake;

use crate::alerts;
pub use fake::{Call, FAKE_WEBHOOK_SECRET, FakeStripe, Upgrade};
use obop_connectors::net::{Client, Request};
use obop_connectors::webhook::{self, Scheme, VerifyError};
use obop_http::platform_billing::HookError;
use obop_stripe_read::{Bill, Invoice, Page, Price, Session, Standing, Subscription};
use serde_json::Value as J;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutRequest {
    pub instance_id: String,
    pub plan: &'static str,
    pub success_url: String,
    pub cancel_url: String,
    /// What Stripe tells two requests for the same page apart from two pages by: the same text
    /// gives the same page for a day, whatever became of it. Stripe refuses it for a request that
    /// says anything else than the first one did, `expires_at` included.
    pub key: String,
    /// When the page stops taking a payment (seconds since the epoch), 30 minutes to 24 hours from
    /// now by Stripe's rule; `None` leaves it to Stripe, which means 24 hours.
    pub expires_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub id: String,
    pub url: String,
}

/// What a verified webhook is about. It carries no state on purpose: Stripe sends events late,
/// twice and in any order, so what a thing was when the event was made decides nothing (D114).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// A Checkout page of ours was finished (`checkout.session.completed`), or the delayed
    /// payment behind it came through (`async_payment_succeeded`) or did not
    /// (`async_payment_failed`, which is `failed`).
    Page {
        instance: String,
        session: String,
        customer: String,
        subscription: String,
        failed: bool,
    },
    /// Something happened to a subscription, or to an invoice of it.
    Subscription {
        subscription: String,
        /// For `invoice.paid`: when the money came. A payment stays one whatever happens after
        /// it, and one that came for a subscription that was over has to be given back.
        money_at: Option<u64>,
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

/// What the control plane asks of Stripe. `None` where Stripe does not know the thing asked for.
pub trait Billing: Send + Sync {
    /// Make a Checkout page for the plan's price.
    fn checkout(&self, r: &CheckoutRequest) -> Result<Checkout, String>;
    /// The Checkout page `id` as it is now.
    fn session(&self, id: &str) -> Result<Option<Session>, String>;
    /// End the Checkout page `id`, so that nobody can pay on it, and say what it is then: expired,
    /// or finished when somebody was faster.
    fn expire(&self, id: &str) -> Result<Option<Session>, String>;
    /// The subscription `id` as it is now, with its newest invoice and the newest one that was
    /// paid.
    fn subscription(&self, id: &str) -> Result<Option<Subscription>, String>;
    fn portal(&self, customer: &str, return_url: &str) -> Result<String, String>;
    /// Ask for the price of `plan`. A dearer plan is invoiced at once: a card that pays has the
    /// new price at once, one that needs the person to do something leaves the change waiting at
    /// Stripe with an invoice to pay, and a bank debit has the new price with its money still on
    /// the way. A cheaper plan is credited at the next invoice. What became of it is read with
    /// [`Billing::subscription`]: this answers only whether Stripe took the request.
    fn change_plan(&self, subscription: &str, plan: &str) -> Result<(), String>;
    /// End the subscription now; one that is already gone is fine.
    fn cancel(&self, subscription: &str) -> Result<(), String>;
    /// What the configured price of `plan` is set to.
    fn price(&self, plan: &str) -> Result<Option<Price>, String>;
    /// The plan whose configured price has the id `price`.
    fn plan_of(&self, price: &str) -> Option<&'static str>;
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

/// An id that may stand in an address of Stripe's API. The ids come from Stripe itself and hold
/// nothing else; a text that does is not asked for.
fn part(id: &str) -> Result<&str, String> {
    let fits = !id.is_empty()
        && id.len() <= 255
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    fits.then_some(id)
        .ok_or_else(|| "that is not an id of Stripe".to_string())
}

/// The three price ids must each look like a Stripe price (`price_` and letters, digits or
/// underscores) and must be three different ones: a repeated or swapped id sells one plan at
/// another's price and maps every renewal of one plan to the other (audit BIL10, SGN7). The
/// message names the three variables and never a value. What each price costs is asked of Stripe
/// after the start (`crate::prices`).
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

    fn price_id(&self, plan: &str) -> Option<&str> {
        self.prices
            .iter()
            .find(|(p, _)| p == plan)
            .map(|(_, v)| v.as_str())
    }

    /// A page of Stripe's that a person may be sent to: `https`, or the stand-in on this machine
    /// when that is what the control plane was pointed at.
    fn is_page(&self, url: &str) -> bool {
        const HERE: &str = "http://127.0.0.1:";
        url.starts_with("https://") || (self.base.starts_with(HERE) && url.starts_with(HERE))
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

    /// The thing at `path`, or `None` when Stripe does not know it.
    fn get(&self, path: &str) -> Result<Option<J>, String> {
        match self.call("GET", path, &[], None)? {
            (404, _) => Ok(None),
            r => self.ok(r).map(Some),
        }
    }

    /// The subscription with its newest invoice, and with its payment method when `method` asks
    /// for it (a restricted key may not be allowed to read that, and only a change of plan needs
    /// it).
    fn read_subscription(&self, id: &str, method: bool) -> Result<Option<Subscription>, String> {
        let mut path = format!(
            "/v1/subscriptions/{}?expand%5B%5D=latest_invoice",
            part(id)?
        );
        if method {
            path.push_str("&expand%5B%5D=default_payment_method");
        }
        let Some(v) = self.get(&path)? else {
            return Ok(None);
        };
        let mut sub =
            Subscription::read(&v).ok_or("Stripe's answer was not a subscription".to_string())?;
        if let Some(i) = sub.invoice.as_mut() {
            i.url = i.url.take().filter(|u| self.is_page(u));
        }
        Ok(Some(sub))
    }
}

impl Billing for Stripe {
    fn checkout(&self, r: &CheckoutRequest) -> Result<Checkout, String> {
        let price = self
            .price_id(r.plan)
            .ok_or("no Stripe price for this plan")?;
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
        let v = self.ok(self.call("POST", "/v1/checkout/sessions", &form, Some(&r.key))?)?;
        let (id, url) = (s(&v["id"]), s(&v["url"]));
        if !id.starts_with("cs_") || !self.is_page(&url) {
            return Err("Stripe's answer was not a Checkout Session".into());
        }
        Ok(Checkout { id, url })
    }

    fn session(&self, id: &str) -> Result<Option<Session>, String> {
        let Some(v) = self.get(&format!("/v1/checkout/sessions/{}", part(id)?))? else {
            return Ok(None);
        };
        let mut page =
            Session::read(&v).ok_or("Stripe's answer was not a Checkout Session".to_string())?;
        page.url = page.url.filter(|u| self.is_page(u));
        Ok(Some(page))
    }

    fn expire(&self, id: &str) -> Result<Option<Session>, String> {
        let path = format!("/v1/checkout/sessions/{}/expire", part(id)?);
        match self.call("POST", &path, &[], None)? {
            (404, _) => Ok(None),
            (200..=299, v) => Session::read(&v)
                .map(Some)
                .ok_or_else(|| "Stripe's answer was not a Checkout Session".to_string()),
            // Only an open page can be expired: Stripe refuses one that was finished or has run
            // out. What it is instead is worth knowing, because a finished page was paid.
            refused => match self.session(id)? {
                Some(page) if page.page == Page::Open => {
                    self.ok(refused)?;
                    Err("Stripe did not expire an open Checkout page".into())
                }
                other => Ok(other),
            },
        }
    }

    fn subscription(&self, id: &str) -> Result<Option<Subscription>, String> {
        let Some(mut sub) = self.read_subscription(id, false)? else {
            return Ok(None);
        };
        if sub.asks_for_the_paid_one() {
            let path = format!(
                "/v1/invoices?subscription={}&status=paid&limit=1",
                part(id)?
            );
            sub.paid = self
                .get(&path)?
                .and_then(|v| Invoice::read(&v["data"][0]))
                .filter(|i| i.bill == Bill::Paid);
        }
        Ok(Some(sub))
    }

    fn portal(&self, customer: &str, return_url: &str) -> Result<String, String> {
        let v = self.ok(self.call(
            "POST",
            "/v1/billing_portal/sessions",
            &[("customer", customer), ("return_url", return_url)],
            None,
        )?)?;
        let url = s(&v["url"]);
        if !self.is_page(&url) {
            return Err("Stripe's answer was not a portal session".into());
        }
        Ok(url)
    }

    fn change_plan(&self, subscription: &str, plan: &str) -> Result<(), String> {
        let price = self.price_id(plan).ok_or("no Stripe price for this plan")?;
        let target = crate::plans::plan(plan).ok_or("no such plan")?;
        let cur = self
            .read_subscription(subscription, true)?
            .ok_or("Stripe does not know the subscription")?;
        if cur.item.is_empty() {
            return Err("the subscription has no item to change".into());
        }
        match &cur.pending {
            // The same change waits for its payment already: it is paid on the invoice it has.
            Some(p) if p.price == price => return Ok(()),
            None if cur.price.id == price => return Ok(()),
            // Another change waits. The one asked for now takes its place: Stripe voids the
            // invoice of the change that is replaced.
            _ => {}
        }
        // A dearer plan (or one the subscription is not on yet as far as we can tell) is invoiced
        // at once (audit BIL4, PRX8). With a card the change waits at Stripe until that invoice is
        // paid (`pending_if_incomplete`), so a card that wants the person's authentication, or is
        // declined, leaves an invoice to pay on Stripe's own page and the old price in place. A
        // bank debit cannot wait like that: its price changes at once and its money comes days
        // later (`allow_incomplete`). In both cases the allowance rises only when the invoice
        // that charges for the new price is paid (`crate::settle`). A cheaper plan is credited at
        // the next invoice.
        let dearer = self
            .plan_of(&cur.price.id)
            .and_then(crate::plans::plan)
            .is_none_or(|now| target.price_eur > now.price_eur);
        let mut form = vec![
            ("items[0][id]", cur.item.as_str()),
            ("items[0][price]", price),
            ("metadata[plan]", plan),
            ("expand[]", "latest_invoice"),
        ];
        if cur.price.id == price {
            // Back to the plan it is on: the change that waited is dropped, nothing is charged.
            form.push(("proration_behavior", "none"));
        } else if dearer {
            form.push(("proration_behavior", "always_invoice"));
            form.push((
                "payment_behavior",
                if cur.by_debit() {
                    "allow_incomplete"
                } else {
                    "pending_if_incomplete"
                },
            ));
        } else {
            form.push(("proration_behavior", "create_prorations"));
        }
        let path = format!("/v1/subscriptions/{}", part(subscription)?);
        let done = self.ok(self.call("POST", &path, &form, None)?)?;
        // The answer is the updated subscription: only a change it shows, made or waiting, was
        // taken.
        let shows = Subscription::read(&done).is_some_and(|now| {
            now.price.id == price || now.pending.is_some_and(|p| p.price == price)
        });
        if !shows {
            return Err("Stripe did not confirm the new price".into());
        }
        Ok(())
    }

    fn cancel(&self, subscription: &str) -> Result<(), String> {
        let path = format!("/v1/subscriptions/{}", part(subscription)?);
        match self.call("DELETE", &path, &[], None)? {
            (404, _) | (200..=299, _) => Ok(()),
            // One that ended by itself meanwhile needs no end.
            refused => match self.read_subscription(subscription, false)? {
                Some(s) if s.standing() != Standing::Ended => self.ok(refused).map(|_| ()),
                _ => Ok(()),
            },
        }
    }

    fn price(&self, plan: &str) -> Result<Option<Price>, String> {
        let id = self.price_id(plan).ok_or("no Stripe price for this plan")?;
        let Some(v) = self.get(&format!("/v1/prices/{}", part(id)?))? else {
            return Ok(None);
        };
        Price::read(&v)
            .map(Some)
            .ok_or_else(|| "Stripe's answer was not a price".to_string())
    }

    fn plan_of(&self, price: &str) -> Option<&'static str> {
        let (plan, _) = self.prices.iter().find(|(_, v)| v == price)?;
        crate::plans::plan(plan).map(|p| p.id)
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
    /// What a body that passed the signature check is about.
    fn read(&self, body: &[u8]) -> Result<Event, HookError> {
        let v: J = serde_json::from_slice(body).map_err(|_| HookError::Malformed)?;
        let id = v["id"]
            .as_str()
            .filter(|i| !i.is_empty() && i.len() <= 100)
            .ok_or(HookError::Malformed)?
            .to_string();
        // An event of the other Stripe (a test event reaching a live key, or the reverse) is
        // someone's mix-up of keys, not ours to act on: answer it, change nothing, say so.
        if let (Some(live), Some(mode)) = (v["livemode"].as_bool(), self.mode())
            && live != (mode == Mode::Live)
        {
            alerts::alert("stripe webhook refused (livemode does not match the Stripe key)");
            return Ok(Event {
                id,
                kind: Kind::WrongMode,
            });
        }
        let o = &v["data"]["object"];
        let ty = v["type"].as_str().unwrap_or("");
        let kind = match ty {
            "checkout.session.completed"
            | "checkout.session.async_payment_succeeded"
            | "checkout.session.async_payment_failed" => {
                let instance = s(&o["client_reference_id"]);
                let subscription = s(&o["subscription"]);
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
                } else {
                    let failed = ty == "checkout.session.async_payment_failed";
                    if subscription.is_empty() && !failed {
                        return Err(HookError::Malformed);
                    }
                    Kind::Page {
                        instance,
                        session: s(&o["id"]),
                        customer: s(&o["customer"]),
                        subscription,
                        failed,
                    }
                }
            }
            "invoice.paid"
            | "invoice.payment_failed"
            | "invoice.payment_action_required"
            | "invoice.voided"
            | "invoice.marked_uncollectible" => match Invoice::subscription(o) {
                sub if sub.is_empty() => Kind::Ignored,
                subscription => Kind::Subscription {
                    subscription,
                    // The invoice says when; the event itself is made at that moment too.
                    money_at: (ty == "invoice.paid" && o["amount_paid"].as_i64() != Some(0))
                        .then(|| Invoice::paid_at(o).or(v["created"].as_u64()))
                        .flatten(),
                },
            },
            "customer.subscription.updated"
            | "customer.subscription.deleted"
            | "customer.subscription.paused"
            | "customer.subscription.resumed"
            | "customer.subscription.pending_update_applied"
            | "customer.subscription.pending_update_expired" => match s(&o["id"]) {
                sub if sub.is_empty() => return Err(HookError::Malformed),
                subscription => Kind::Subscription {
                    subscription,
                    money_at: None,
                },
            },
            _ => Kind::Ignored,
        };
        Ok(Event { id, kind })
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

    fn about(subscription: &str, money_at: Option<u64>) -> Kind {
        Kind::Subscription {
            subscription: subscription.into(),
            money_at,
        }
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
                key: "obop-checkout-inst-1".into(),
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
                key: format!("obop-checkout-inst-1-{page}"),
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
                (200, on("price_team"))
            } else if req.starts_with("POST /v1/subscriptions/sub_1") {
                // The updated subscription, on the price that was asked for.
                let price = req
                    .split("items%5B0%5D%5Bprice%5D=")
                    .nth(1)
                    .and_then(|r| r.split('&').next())
                    .unwrap_or("");
                (200, on(price))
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

    /// A subscription on `price`, as Stripe answers it.
    fn on(price: &str) -> String {
        json!({"id": "sub_1", "status": "active", "items": {"data": [{"id": "si_9", "price": {"id": price}}]}})
            .to_string()
    }

    #[test]
    fn a_subscription_that_ended_by_itself_counts_as_cancelled_and_one_that_did_not_is_an_error() {
        // Whatever Stripe answers a cancel of a subscription that is over: it is asked what the
        // subscription is, or the debt would be tried for ever (Z45).
        for (status, ok) in [
            ("canceled", true),
            ("incomplete_expired", true),
            ("active", false),
        ] {
            let (port, _) = serve(move |req| {
                if req.starts_with("DELETE") {
                    (
                        400,
                        r#"{"error":{"message":"it cannot be canceled"}}"#.into(),
                    )
                } else {
                    (200, json!({"id": "sub_1", "status": status}).to_string())
                }
            });
            assert_eq!(real(port).cancel("sub_1").is_ok(), ok, "{status}");
        }
    }

    #[test]
    fn a_page_is_read_and_expired_and_one_that_was_finished_is_told_as_it_is() {
        let page = |status: &str, url: J| {
            json!({"id": "cs_test_1", "status": status, "url": url, "customer": "cus_1", "subscription": "sub_1"}).to_string()
        };
        // Open: its address is given, and only one of Stripe's.
        for (url, given) in [
            ("https://checkout.stripe.com/c/pay/cs_test_1", true),
            ("http://evil.example/pay", false),
        ] {
            let (port, seen) = serve(move |_| (200, page("open", json!(url))));
            let s = real(port).session("cs_test_1").unwrap().unwrap();
            assert_eq!((s.page, s.url.is_some()), (Page::Open, given), "{url}");
            assert!(seen.lock().unwrap()[0].starts_with("GET /v1/checkout/sessions/cs_test_1 "));
        }
        // Expired by the call.
        let (port, seen) = serve(move |_| (200, page("expired", J::Null)));
        let s = real(port).expire("cs_test_1").unwrap().unwrap();
        assert_eq!(s.page, Page::Expired);
        assert!(
            seen.lock().unwrap()[0].starts_with("POST /v1/checkout/sessions/cs_test_1/expire ")
        );
        // Stripe refuses to expire what is not open: what it is instead is the answer, and a page
        // that was finished names the subscription it made.
        for (status, want) in [
            ("complete", Some(Page::Complete)),
            ("expired", Some(Page::Expired)),
            ("open", None),
        ] {
            let (port, _) = serve(move |req| {
                if req.starts_with("POST") {
                    (400, r#"{"error":{"message":"Only Checkout Sessions with a status in [\"open\"] can be expired."}}"#.into())
                } else {
                    (200, page(status, J::Null))
                }
            });
            let got = real(port).expire("cs_test_1");
            match want {
                Some(p) => {
                    let s = got.unwrap().unwrap();
                    assert_eq!((s.page, s.subscription.as_str()), (p, "sub_1"), "{status}");
                }
                None => assert!(got.is_err(), "still open: nothing was closed"),
            }
        }
        // One Stripe does not know is no page at all.
        let (port, _) = serve(|_| (404, r#"{"error":{"message":"No such session"}}"#.into()));
        assert_eq!(real(port).session("cs_test_1").unwrap(), None);
        assert_eq!(real(port).expire("cs_test_1").unwrap(), None);
        // A text that is no id never gets into an address.
        let (port, seen) = serve(|_| (200, "{}".into()));
        for bad in ["", "cs/../../customers", "cs_1?x=1", "cs_1 "] {
            assert!(real(port).session(bad).is_err(), "{bad:?}");
            assert!(real(port).expire(bad).is_err(), "{bad:?}");
            assert!(real(port).subscription(bad).is_err(), "{bad:?}");
            assert!(real(port).cancel(bad).is_err(), "{bad:?}");
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_subscription_is_read_with_its_newest_invoice_and_the_newest_paid_one() {
        // Its newest invoice is paid: one question.
        let (port, seen) = serve(|_| {
            (
                200,
                json!({"id": "sub_1", "status": "active", "latest_invoice": {"id": "in_1", "status": "paid"}}).to_string(),
            )
        });
        let s = real(port).subscription("sub_1").unwrap().unwrap();
        assert_eq!(s.standing(), Standing::Paid);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert!(
            seen[0].starts_with("GET /v1/subscriptions/sub_1?expand%5B%5D=latest_invoice "),
            "{}",
            seen[0]
        );
        // It is not: what was paid last is asked for too.
        let (port, seen) = serve(|req| {
            if req.starts_with("GET /v1/invoices") {
                let paid = json!({"id": "in_1", "status": "paid", "lines": {"data": [{"amount": 1900, "price": {"id": "price_solo"}}]}});
                (200, json!({"data": [paid]}).to_string())
            } else {
                (
                    200,
                    json!({"id": "sub_1", "status": "active", "latest_invoice": {"id": "in_2", "status": "open", "hosted_invoice_url": "https://invoice.stripe.com/i/2"}}).to_string(),
                )
            }
        });
        let s = real(port).subscription("sub_1").unwrap().unwrap();
        assert_eq!(s.paid.unwrap().id, "in_1");
        assert_eq!(
            s.invoice.unwrap().url.as_deref(),
            Some("https://invoice.stripe.com/i/2")
        );
        assert!(
            seen.lock().unwrap()[1]
                .starts_with("GET /v1/invoices?subscription=sub_1&status=paid&limit=1 ")
        );
        // One Stripe does not know, and an answer that is none.
        let (port, _) = serve(|_| {
            (
                404,
                r#"{"error":{"message":"No such subscription"}}"#.into(),
            )
        });
        assert_eq!(real(port).subscription("sub_1").unwrap(), None);
        let (port, _) = serve(|_| (200, "{}".into()));
        assert!(real(port).subscription("sub_1").is_err());
        let (port, _) = serve(|_| (500, "{}".into()));
        assert!(real(port).subscription("sub_1").is_err());
    }

    #[test]
    fn a_price_is_asked_for_by_the_id_of_its_plan() {
        let (port, seen) = serve(|_| {
            (
                200,
                json!({"id": "price_team", "active": true, "currency": "eur", "unit_amount": 4900, "recurring": {"interval": "month", "interval_count": 1, "usage_type": "licensed"}}).to_string(),
            )
        });
        let p = real(port).price("team").unwrap().unwrap();
        assert!(p.unlike(4900, "eur").is_empty());
        assert!(seen.lock().unwrap()[0].starts_with("GET /v1/prices/price_team "));
        assert!(real(port).price("gold").is_err());
        assert_eq!(real(port).plan_of("price_team"), Some("team"));
        assert_eq!(real(port).plan_of("price_other"), None);
        let (port, _) = serve(|_| (404, "{}".into()));
        assert_eq!(real(port).price("team").unwrap(), None);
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
    fn a_dearer_plan_is_invoiced_at_once_and_waits_for_its_payment_and_a_cheaper_one_is_credited() {
        // Audit BIL4, PRX8. The answer of the update is the subscription: it carries the price.
        fn sub(price: &str, method: &str, pending: Option<&str>) -> String {
            let mut v: J = serde_json::from_str(&on(price)).unwrap();
            v["default_payment_method"] = json!({"type": method});
            if let Some(p) = pending {
                v["pending_update"] = json!({"expires_at": 1_800_000_000u64, "subscription_items": [{"id": "si_9", "price": {"id": p}}]});
            }
            v.to_string()
        }
        let reply = |before: String, after: String| {
            move |req: &str| {
                (
                    200,
                    if req.starts_with("GET") {
                        before.clone()
                    } else {
                        after.clone()
                    },
                )
            }
        };
        let team = || sub("price_team", "card", None);
        // Team to Business by card: invoiced now, and the change waits at Stripe until that
        // invoice is paid. It was paid at once here.
        let (port, seen) = serve(reply(team(), sub("price_business", "card", None)));
        real(port).change_plan("sub_1", "business").unwrap();
        let up = body_of(&seen, 1);
        assert!(up.contains("proration_behavior=always_invoice"), "{up}");
        assert!(
            up.contains("payment_behavior=pending_if_incomplete"),
            "{up}"
        );
        // The card wants the person: the answer is on the old price and shows the change that
        // waits. Stripe took the request.
        let (port, _) = serve(reply(
            team(),
            sub("price_team", "card", Some("price_business")),
        ));
        real(port).change_plan("sub_1", "business").unwrap();
        // A bank debit cannot wait like that: the price changes and its money is on the way.
        let (port, seen) = serve(reply(
            sub("price_team", "sepa_debit", None),
            sub("price_business", "sepa_debit", None),
        ));
        real(port).change_plan("sub_1", "business").unwrap();
        let up = body_of(&seen, 1);
        assert!(up.contains("proration_behavior=always_invoice"), "{up}");
        assert!(up.contains("payment_behavior=allow_incomplete"), "{up}");
        // Team to Solo: a credit at the next invoice, no immediate charge to fail.
        let (port, seen) = serve(reply(team(), sub("price_solo", "card", None)));
        real(port).change_plan("sub_1", "solo").unwrap();
        let down = body_of(&seen, 1);
        assert!(
            down.contains("proration_behavior=create_prorations"),
            "{down}"
        );
        assert!(!down.contains("payment_behavior"), "{down}");
        // A subscription on a price that is none of ours counts as a dearer move.
        let (port, seen) = serve(reply(
            sub("price_old", "card", None),
            sub("price_solo", "card", None),
        ));
        real(port).change_plan("sub_1", "solo").unwrap();
        assert!(body_of(&seen, 1).contains("payment_behavior=pending_if_incomplete"));
        // The same change asked for twice, while it waits or after it was made, is asked of
        // Stripe once: a second one would void the invoice the person is about to pay.
        for before in [
            sub("price_team", "card", Some("price_business")),
            sub("price_business", "card", None),
        ] {
            let (port, seen) = serve(reply(before, "{}".into()));
            real(port).change_plan("sub_1", "business").unwrap();
            assert_eq!(seen.lock().unwrap().len(), 1);
        }
        // Back to the plan it is on: the change that waits is dropped and nothing is charged.
        let (port, seen) = serve(reply(
            sub("price_team", "card", Some("price_business")),
            team(),
        ));
        real(port).change_plan("sub_1", "team").unwrap();
        let back = body_of(&seen, 1);
        assert!(back.contains("proration_behavior=none"), "{back}");
        assert!(back.contains("price%5D=price_team"), "{back}");
        // Stripe refuses: the change did not happen.
        let (port, _) = serve(|req| {
            if req.starts_with("GET") {
                (200, on("price_team"))
            } else {
                (
                    402,
                    r#"{"error":{"message":"Your card was declined."}}"#.to_string(),
                )
            }
        });
        assert!(real(port).change_plan("sub_1", "business").is_err());
        // An answer that shows the new price neither made nor waiting is no confirmation.
        let (port, _) = serve(reply(team(), team()));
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
            assert_eq!(ev.kind, about("sub_golden", None), "{secret}");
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
            about("sub_1", None)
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
    fn events_say_where_to_look_in_both_invoice_shapes_and_only_a_payment_carries_its_time() {
        let f = FakeStripe::new();
        let now = 1_800_000_000;
        let read = |body: &str| check(&f, body, now, now).unwrap().kind;
        let paid = |o: J| {
            read(&json!({"id": "evt_p", "type": "invoice.paid", "created": 1_799_999_000u64, "data": {"object": o}}).to_string())
        };
        // The time of the payment is the invoice's own; an invoice that does not say it was paid
        // at the time of the event. An invoice of nothing brought no money.
        assert_eq!(
            paid(
                json!({"subscription": "sub_1", "status_transitions": {"paid_at": 1_799_998_000u64}})
            ),
            about("sub_1", Some(1_799_998_000))
        );
        assert_eq!(
            paid(json!({"parent": {"subscription_details": {"subscription": "sub_1"}}})),
            about("sub_1", Some(1_799_999_000))
        );
        assert_eq!(
            paid(json!({"subscription": "sub_1", "amount_paid": 0})),
            about("sub_1", None)
        );
        for ty in [
            "invoice.payment_failed",
            "invoice.payment_action_required",
            "invoice.voided",
            "invoice.marked_uncollectible",
        ] {
            let o = json!({"parent": {"subscription_details": {"subscription": "sub_2"}}, "status_transitions": {"paid_at": 5}});
            assert_eq!(read(&ev(ty, o)), about("sub_2", None), "{ty}");
        }
        // What a subscription event says the state was is not even read.
        for ty in [
            "customer.subscription.updated",
            "customer.subscription.deleted",
            "customer.subscription.paused",
            "customer.subscription.resumed",
            "customer.subscription.pending_update_applied",
            "customer.subscription.pending_update_expired",
        ] {
            let o = json!({"id": "sub_1", "status": "active", "items": {"data": [{"price": {"id": "price_business"}}]}, "current_period_end": 5});
            assert_eq!(read(&ev(ty, o)), about("sub_1", None), "{ty}");
        }
        assert_eq!(read(&ev("charge.refunded", json!({}))), Kind::Ignored);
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
    fn a_finished_page_names_its_instance_customer_and_subscription_and_not_whether_it_was_paid() {
        let f = FakeStripe::new();
        let now = 1_800_000_000;
        let read = |ty: &str, status: Option<&str>| {
            let mut o = json!({"id": "cs_test_1", "client_reference_id": "inst-1", "customer": "cus_1", "subscription": "sub_1", "mode": "subscription"});
            if let Some(s) = status {
                o["payment_status"] = json!(s);
            }
            check(&f, &ev(ty, o), now, now).unwrap().kind
        };
        let page = |failed| Kind::Page {
            instance: "inst-1".into(),
            session: "cs_test_1".into(),
            customer: "cus_1".into(),
            subscription: "sub_1".into(),
            failed,
        };
        // Whether the money is there is asked of Stripe and never taken from the event.
        for status in [
            Some("paid"),
            Some("no_payment_required"),
            Some("unpaid"),
            None,
        ] {
            assert_eq!(read("checkout.session.completed", status), page(false));
        }
        assert_eq!(
            read("checkout.session.async_payment_succeeded", Some("paid")),
            page(false)
        );
        assert_eq!(
            read("checkout.session.async_payment_failed", Some("unpaid")),
            page(true)
        );
    }
}
