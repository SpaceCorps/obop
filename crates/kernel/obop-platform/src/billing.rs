//! Stripe subscriptions for the hosted plans (D110, `docs/spec/hosted-ai.md` section 2).
//!
//! - Calls go through the connectors' one hardened egress client, to Stripe's host only. The
//!   secret key is sent as a bearer header and never logged or put into an error.
//! - Checkout is mode `subscription`. The only things sent are the price of the plan, the
//!   instance id as `client_reference_id`, the plan name and the return addresses: no email, no
//!   name. The person types those into Stripe's page.
//! - Webhooks are verified on the raw body (`Stripe-Signature`, HMAC-SHA256 over
//!   `timestamp.body`, five minutes either way, constant time) before the body is read as JSON.
//!   Replays are the caller's to ignore by event id.
//!
//! Not run against Stripe itself: the encodings, the signature and the event handling are tested
//! against a local stand-in that speaks the same shapes. Stripe test mode only, until the owner
//! says otherwise.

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub id: String,
    pub url: String,
}

/// What a verified webhook says, reduced to what the platform acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    CheckoutCompleted {
        instance: String,
        customer: String,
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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub kind: Kind,
}

pub trait Billing: Send + Sync {
    fn checkout(&self, r: &CheckoutRequest) -> Result<Checkout, String>;
    fn portal(&self, customer: &str, return_url: &str) -> Result<String, String>;
    /// Put the subscription on the price of `plan` (prorated).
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

fn clip(s: &str) -> String {
    s.chars()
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
        let key = format!("obop-checkout-{}", r.instance_id);
        let v = self.ok(self.call(
            "POST",
            "/v1/checkout/sessions",
            &[
                ("mode", "subscription"),
                ("line_items[0][price]", price),
                ("line_items[0][quantity]", "1"),
                ("success_url", &r.success_url),
                ("cancel_url", &r.cancel_url),
                ("client_reference_id", &r.instance_id),
                ("metadata[instance]", &r.instance_id),
                ("metadata[plan]", r.plan),
                ("subscription_data[metadata][instance]", &r.instance_id),
                ("subscription_data[metadata][plan]", r.plan),
            ],
            Some(&key),
        )?)?;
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
        let path = format!("/v1/subscriptions/{subscription}");
        let cur = self.ok(self.call("GET", &path, &[], None)?)?;
        let item = s(&cur["items"]["data"][0]["id"]);
        if item.is_empty() {
            return Err("the subscription has no item to change".into());
        }
        self.ok(self.call(
            "POST",
            &path,
            &[
                ("items[0][id]", &item),
                ("items[0][price]", price),
                ("proration_behavior", "create_prorations"),
                ("metadata[plan]", plan),
            ],
            None,
        )?)
        .map(|_| ())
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
        webhook::verify(Scheme::Stripe, &self.webhook_secret, header, body, now).map_err(|e| {
            match e {
                VerifyError::Storage => HookError::Unavailable("the database is busy".into()),
                _ => HookError::Unauthorized,
            }
        })?;
        let v: J = serde_json::from_slice(body).map_err(|_| HookError::Malformed)?;
        let id = v["id"]
            .as_str()
            .filter(|i| !i.is_empty() && i.len() <= 100)
            .ok_or(HookError::Malformed)?
            .to_string();
        let o = &v["data"]["object"];
        let kind = match v["type"].as_str().unwrap_or("") {
            "checkout.session.completed" => {
                let (instance, customer, subscription) = (
                    s(&o["client_reference_id"]),
                    s(&o["customer"]),
                    s(&o["subscription"]),
                );
                if o["mode"].as_str().is_some_and(|m| m != "subscription") {
                    Kind::Ignored
                } else if instance.is_empty() || subscription.is_empty() {
                    return Err(HookError::Malformed);
                } else {
                    Kind::CheckoutCompleted {
                        instance,
                        customer,
                        subscription,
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
        Ok(Event { id, kind })
    }

    fn public_url(&self) -> String {
        self.public_url.clone()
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

pub const FAKE_WEBHOOK_SECRET: &str = "whsec_test_secret";

impl FakeStripe {
    pub fn new() -> FakeStripe {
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
                "sk_test_fake",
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

    /// A signed webhook body and its `Stripe-Signature` header value.
    pub fn signed(body: &str, ts: u64) -> String {
        format!(
            "t={ts},v1={}",
            webhook::stripe_signature(FAKE_WEBHOOK_SECRET, ts, body.as_bytes())
        )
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
    }

    #[test]
    fn portal_change_plan_and_cancel_speak_the_stripe_shapes() {
        let (port, seen) = serve(|req| {
            if req.starts_with("POST /v1/billing_portal/sessions") {
                (200, r#"{"url":"https://billing.stripe.com/p/x"}"#.into())
            } else if req.starts_with("GET /v1/subscriptions/sub_1") {
                (200, r#"{"items":{"data":[{"id":"si_9"}]}}"#.into())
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
            json!({"client_reference_id": "inst-1", "customer": "cus_1", "subscription": "sub_1", "mode": "subscription"}),
        );
        assert_eq!(
            check(&f, &done, now, now).unwrap().kind,
            Kind::CheckoutCompleted {
                instance: "inst-1".into(),
                customer: "cus_1".into(),
                subscription: "sub_1".into()
            }
        );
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
}
