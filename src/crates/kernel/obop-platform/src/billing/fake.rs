//! A Stripe for tests: it keeps pages, subscriptions and prices like the real one, answers what
//! they are *now*, and signs webhooks with a known secret.
//!
//! Most tests only deliver events, and say with each what happened at Stripe. So the fake moves
//! with the events it checks: the newest one (by its `created`; one without a time is newest when
//! it arrives) is what Stripe says from then on, and an older one that arrives late changes
//! nothing here, exactly because it is old news. A test that wants Stripe to say something else
//! than the events do sets the subscription with [`FakeStripe::tell`], and from then on events do
//! not move it.

use super::{Billing, Checkout, CheckoutRequest, Event, Kind, Stripe};
use crate::plans;
use obop_connectors::net::Client;
use obop_http::platform_billing::HookError;
use obop_stripe_read::{Bill, Invoice, Page, Pending, Price, Session, Subscription};
use serde_json::Value as J;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

/// What the fake Stripe was asked to do. What it was only asked about is in
/// [`FakeStripe::reads`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Call {
    Checkout(CheckoutRequest),
    /// The page with this id was expired (or found finished).
    Expire(String),
    Portal(String, String),
    ChangePlan(String, String),
    Cancel(String),
}

/// What the card of the fake does with the invoice of a dearer plan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Upgrade {
    /// It pays at once.
    #[default]
    Pays,
    /// It wants the person's authentication, or was declined: the change waits for its invoice.
    WantsThePerson,
    /// A bank debit: the price changes and the money is on its way.
    Debit,
}

struct Known {
    sub: Subscription,
    /// Set by a test: events do not move it any more.
    told: bool,
    /// The time of the newest event about the money, and of the newest one about the price.
    money_at: u64,
    price_at: u64,
}

struct Paper {
    session: Session,
    instance: String,
    plan: &'static str,
}

#[derive(Default)]
struct State {
    /// The pages, in the order they were made.
    pages: Vec<Paper>,
    /// The page each idempotency key made.
    keys: HashMap<String, String>,
    subs: BTreeMap<String, Known>,
    prices: HashMap<String, Option<Price>>,
    upgrade: Upgrade,
    invoices: u64,
    /// The newest time it heard of (an event's, or the one a test set).
    at: u64,
}

type Hook = Box<dyn FnOnce() + Send>;

/// A Stripe that records calls and checks signatures like the real one (same scheme, a known
/// secret). For tests.
pub struct FakeStripe {
    pub calls: Mutex<Vec<Call>>,
    /// While it is set, every call and every question is answered with this error.
    pub fail: Mutex<Option<String>>,
    reads: Mutex<Vec<String>>,
    state: Mutex<State>,
    /// Run once each, after the answer to a question of that kind was fixed and before it is
    /// given.
    after: Mutex<Vec<(&'static str, Hook)>>,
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

fn address_of(page: &str) -> String {
    format!("https://checkout.stripe.test/c/{page}")
}

/// The price of a plan as the plan table has it.
fn price_of(plan: &str) -> Price {
    Price {
        id: format!("price_{plan}"),
        active: true,
        currency: "eur".into(),
        amount: plans::plan(plan).map(|p| i64::from(p.price_eur) * 100),
        interval: "month".into(),
        interval_count: 1,
        flat: true,
    }
}

fn with_id(id: &str) -> Price {
    match id
        .strip_prefix("price_")
        .filter(|p| plans::plan(p).is_some())
    {
        Some(plan) => price_of(plan),
        None => Price {
            id: id.into(),
            active: true,
            ..Price::default()
        },
    }
}

impl State {
    fn time(&self) -> u64 {
        self.at.max(crate::now())
    }

    fn invoice(&mut self, bill: Bill, lines: Vec<(String, i64)>) -> Invoice {
        self.invoices += 1;
        let id = format!("in_{}", self.invoices);
        Invoice {
            url: (bill == Bill::Open).then(|| format!("https://invoice.stripe.test/i/{id}")),
            id,
            bill,
            lines,
        }
    }

    /// Put an invoice for the price the subscription has now on it: paid, or waiting.
    fn bill(&mut self, id: &str, bill: Bill) {
        let Some(price) = self.subs.get(id).map(|k| k.sub.price.clone()) else {
            return;
        };
        let i = self.invoice(bill, vec![(price.id, price.amount.unwrap_or(0))]);
        if let Some(k) = self.subs.get_mut(id) {
            if bill == Bill::Paid {
                k.sub.paid = Some(i.clone());
            }
            k.sub.invoice = Some(i);
        }
    }

    /// The subscription is moved to the price of `plan`, and a dearer one is charged for.
    fn change(&mut self, sub: &str, plan: &str) {
        let (how, time) = (self.upgrade, self.time());
        let now = self.known(sub, "cus_1", "solo").sub.price.clone();
        let next = price_of(plan);
        let dearer = next.amount > now.amount;
        let lines = vec![
            (now.id, -now.amount.unwrap_or(0) / 2),
            (next.id.clone(), next.amount.unwrap_or(0) / 2),
        ];
        let invoice = dearer.then(|| match how {
            Upgrade::Pays => self.invoice(Bill::Paid, lines),
            _ => self.invoice(Bill::Open, lines),
        });
        let k = self.known(sub, "cus_1", "solo");
        if k.sub.pending.take().is_some()
            && let Some(i) = k.sub.invoice.as_mut()
        {
            // The change that waited is replaced: Stripe voids its invoice.
            i.bill = Bill::Closed;
            i.url = None;
        }
        match (invoice, how) {
            (Some(i), Upgrade::WantsThePerson) => {
                k.sub.pending = Some(Pending {
                    price: next.id,
                    expires_at: time + 23 * 3600,
                });
                k.sub.invoice = Some(i);
            }
            (invoice, _) => {
                k.sub.price = next;
                if let Some(i) = invoice {
                    if i.bill == Bill::Paid {
                        k.sub.paid = Some(i.clone());
                    }
                    k.sub.invoice = Some(i);
                }
            }
        }
    }

    fn known(&mut self, id: &str, customer: &str, plan: &str) -> &mut Known {
        self.subs.entry(id.to_string()).or_insert_with(|| Known {
            sub: Subscription {
                id: id.into(),
                customer: customer.into(),
                status: "active".into(),
                item: format!("si_{id}"),
                price: price_of(plan),
                period_end: None,
                ended_at: None,
                pending: None,
                invoice: None,
                paid: None,
                pays_by: "card".into(),
            },
            told: false,
            money_at: 0,
            price_at: 0,
        })
    }

    /// Move with an event of Stripe (see the module text).
    fn follow(&mut self, ty: &str, o: &J, created: Option<u64>) {
        self.at = self.at.max(created.unwrap_or(0));
        let time = self.time();
        let text = |v: &J| v.as_str().unwrap_or("").to_string();
        let page = ty.strip_prefix("checkout.session.");
        let id = match ty {
            _ if page.is_some() => text(&o["subscription"]),
            _ if ty.starts_with("invoice.") => Invoice::subscription(o),
            _ => text(&o["id"]),
        };
        // The page the event is about: the one it names, or the last one of its instance.
        let (instance, named) = (text(&o["client_reference_id"]), text(&o["id"]));
        let about = |p: &Paper| {
            page.is_some() && p.instance == instance && (named.is_empty() || p.session.id == named)
        };
        let id = match self.pages.iter().rev().find(|p| about(p)) {
            Some(p) if id.is_empty() => p.session.subscription.clone(),
            _ => id,
        };
        if id.is_empty() {
            return;
        }
        let mut plan = "solo";
        if let Some(p) = self.pages.iter_mut().rev().find(|p| about(p)) {
            plan = p.plan;
            if p.session.page == Page::Open {
                p.session.page = Page::Complete;
                p.session.url = None;
                p.session.customer = text(&o["customer"]);
                p.session.subscription = id.clone();
            }
        }
        let k = self.known(&id, &text(&o["customer"]), plan);
        if k.told || k.sub.status == "canceled" {
            // Nothing brings a cancelled subscription back.
            return;
        }
        if page.is_some() && k.price_at == 0 {
            k.sub.price = price_of(plan);
        }
        if ty == "customer.subscription.updated" {
            if let Some(s) = o["status"].as_str()
                && created.is_none_or(|t| t >= k.money_at)
            {
                k.money_at = created.unwrap_or(k.money_at);
                k.sub.status = s.into();
            }
            if created.is_some_and(|t| t < k.price_at) {
                return;
            }
            k.price_at = created.unwrap_or(k.price_at);
            if let Some(p) = o["items"]["data"][0]["price"]["id"].as_str() {
                k.sub.price = with_id(p);
            }
            if let Some(t) = o["current_period_end"].as_u64() {
                k.sub.period_end = Some(t);
            }
            if let Some(i) = Invoice::read(&o["latest_invoice"]) {
                if i.bill == Bill::Paid {
                    k.sub.paid = Some(i.clone());
                }
                k.sub.invoice = Some(i);
            }
            return;
        }
        if created.is_some_and(|t| t < k.money_at) {
            return;
        }
        k.money_at = created.unwrap_or(k.money_at);
        let paid = match (ty, page) {
            (_, Some("async_payment_succeeded")) | ("invoice.paid", _) => true,
            (_, Some("completed")) => matches!(
                o["payment_status"].as_str(),
                Some("paid" | "no_payment_required")
            ),
            (_, Some("async_payment_failed")) | ("invoice.payment_failed", _) => {
                k.sub.status = "past_due".into();
                false
            }
            ("customer.subscription.deleted", _) => {
                k.sub.status = "canceled".into();
                k.sub.ended_at = Some(created.unwrap_or(time));
                return;
            }
            _ => return,
        };
        if paid {
            k.sub.status = "active".into();
        }
        if let Some(t) = o["lines"]["data"][0]["period"]["end"].as_u64() {
            k.sub.period_end = Some(t);
        }
        self.bill(&id, if paid { Bill::Paid } else { Bill::Open });
    }
}

impl FakeStripe {
    pub fn new() -> FakeStripe {
        Self::with_key("sk_test_fake")
    }

    /// A fake whose secret key is `secret_key` (the mode of the key is what a webhook's
    /// `livemode` is compared with).
    pub fn with_key(secret_key: &str) -> FakeStripe {
        let prices = plans::PLANS
            .iter()
            .map(|p| (p.id.to_string(), format!("price_{}", p.id)))
            .collect();
        FakeStripe {
            calls: Mutex::default(),
            fail: Mutex::default(),
            reads: Mutex::default(),
            state: Mutex::default(),
            after: Mutex::default(),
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

    fn up(&self) -> Result<(), String> {
        match self.fail.lock().unwrap().clone() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn rec(&self, c: Call) -> Result<(), String> {
        self.up()?;
        self.calls.lock().unwrap().push(c);
        Ok(())
    }

    fn asked(&self, what: String) -> Result<(), String> {
        self.up()?;
        self.reads.lock().unwrap().push(what);
        Ok(())
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    /// What it was asked about: `page <id>`, `subscription <id>`, `price <plan>`.
    pub fn reads(&self) -> Vec<String> {
        self.reads.lock().unwrap().clone()
    }

    /// The page made last for an instance.
    pub fn page_of(&self, instance: &str) -> Option<Session> {
        let st = self.state.lock().unwrap();
        let found = st.pages.iter().rev().find(|p| p.instance == instance)?;
        Some(found.session.clone())
    }

    /// A page ran out by itself (Stripe's live for a day).
    pub fn page_ran_out(&self, id: &str) {
        let mut st = self.state.lock().unwrap();
        for p in st.pages.iter_mut().filter(|p| p.session.id == id) {
            p.session.page = Page::Expired;
            p.session.url = None;
        }
    }

    /// The person finishes the page `id`: Stripe makes the subscription `sub`, whose first
    /// payment is through (`paid`) or on its way. Whoever finishes a page that is over gets
    /// nothing, as on Stripe: false.
    pub fn finish(&self, id: &str, sub: &str, paid: bool) -> bool {
        let mut st = self.state.lock().unwrap();
        let Some(p) = st.pages.iter_mut().find(|p| p.session.id == id) else {
            return false;
        };
        if p.session.page != Page::Open {
            return false;
        }
        let customer = format!("cus_{sub}");
        p.session.page = Page::Complete;
        p.session.url = None;
        p.session.customer = customer.clone();
        p.session.subscription = sub.into();
        let plan = p.plan;
        st.known(sub, &customer, plan).told = true;
        st.bill(sub, if paid { Bill::Paid } else { Bill::Open });
        true
    }

    /// What Stripe says of a subscription from now on; events move it no more. One it does not
    /// know yet starts out active and unpaid, on the price of Solo.
    pub fn tell(&self, sub: &str, f: impl FnOnce(&mut Subscription)) {
        let mut st = self.state.lock().unwrap();
        let k = st.known(sub, "cus_1", "solo");
        k.told = true;
        f(&mut k.sub);
    }

    /// The subscription as the fake has it.
    pub fn sub(&self, id: &str) -> Option<Subscription> {
        self.state
            .lock()
            .unwrap()
            .subs
            .get(id)
            .map(|k| k.sub.clone())
    }

    /// Stripe makes an invoice for what the subscription costs now, and it is paid or open.
    pub fn bill(&self, sub: &str, bill: Bill) {
        self.state.lock().unwrap().bill(sub, bill);
    }

    /// The invoice of a change that waited is paid: the change is made.
    pub fn pay_the_change(&self, sub: &str) {
        let mut st = self.state.lock().unwrap();
        if let Some(k) = st.subs.get_mut(sub)
            && let Some(p) = k.sub.pending.take()
        {
            k.sub.price = with_id(&p.price);
        }
        st.bill(sub, Bill::Paid);
    }

    /// The change that waited was not paid in time: it is dropped and its invoice voided.
    pub fn drop_the_change(&self, sub: &str) {
        let mut st = self.state.lock().unwrap();
        if let Some(k) = st.subs.get_mut(sub) {
            k.sub.pending = None;
            if let Some(i) = k.sub.invoice.as_mut() {
                i.bill = Bill::Closed;
                i.url = None;
            }
        }
    }

    /// The time it is at Stripe (never before the newest event it signed).
    pub fn set_clock(&self, secs: u64) {
        let mut st = self.state.lock().unwrap();
        st.at = st.at.max(secs);
    }

    /// How the next dearer plans are paid.
    pub fn upgrades_are(&self, how: Upgrade) {
        self.state.lock().unwrap().upgrade = how;
    }

    /// What the price of `plan` is set to (`None`: Stripe does not know it).
    pub fn set_price(&self, plan: &str, price: Option<Price>) {
        self.state.lock().unwrap().prices.insert(plan.into(), price);
    }

    /// The price the plan table asks for.
    pub fn right_price(plan: &str) -> Price {
        price_of(plan)
    }

    /// Run `f` once, after the next answer to `what` (`checkout`, `page`, `subscription`, `change`
    /// or `cancel`) was fixed and before it is given: what `f` changes is newer than the answer.
    pub fn after_the_next(&self, what: &'static str, f: impl FnOnce() + Send + 'static) {
        self.after.lock().unwrap().push((what, Box::new(f)));
    }

    fn then(&self, what: &str) {
        let hook = {
            let mut all = self.after.lock().unwrap();
            let at = all.iter().position(|(w, _)| *w == what);
            at.map(|i| all.remove(i).1)
        };
        if let Some(f) = hook {
            f();
        }
    }

    /// The pages of an instance that somebody could still pay on.
    pub fn open_pages(&self, instance: &str) -> usize {
        let st = self.state.lock().unwrap();
        st.pages
            .iter()
            .filter(|p| p.instance == instance && p.session.page == Page::Open)
            .count()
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
        let id = {
            let mut st = self.state.lock().unwrap();
            // The same request again gives the same page, whatever became of it.
            match st.keys.get(&r.key).cloned() {
                Some(id) => id,
                None => {
                    let id = format!("cs_test_{}_{}", st.pages.len() + 1, r.instance_id);
                    st.keys.insert(r.key.clone(), id.clone());
                    st.pages.push(Paper {
                        session: Session {
                            id: id.clone(),
                            page: Page::Open,
                            url: Some(address_of(&id)),
                            customer: String::new(),
                            subscription: String::new(),
                        },
                        instance: r.instance_id.clone(),
                        plan: r.plan,
                    });
                    id
                }
            }
        };
        self.then("checkout");
        Ok(Checkout {
            url: address_of(&id),
            id,
        })
    }

    fn session(&self, id: &str) -> Result<Option<Session>, String> {
        self.asked(format!("page {id}"))?;
        let answer = {
            let st = self.state.lock().unwrap();
            let found = st.pages.iter().find(|p| p.session.id == id);
            found.map(|p| p.session.clone())
        };
        self.then("page");
        Ok(answer)
    }

    fn expire(&self, id: &str) -> Result<Option<Session>, String> {
        self.rec(Call::Expire(id.into()))?;
        let mut st = self.state.lock().unwrap();
        let Some(p) = st.pages.iter_mut().find(|p| p.session.id == id) else {
            return Ok(None);
        };
        if p.session.page == Page::Open {
            p.session.page = Page::Expired;
            p.session.url = None;
        }
        Ok(Some(p.session.clone()))
    }

    fn subscription(&self, id: &str) -> Result<Option<Subscription>, String> {
        self.asked(format!("subscription {id}"))?;
        let answer = self.sub(id);
        self.then("subscription");
        Ok(answer)
    }

    fn portal(&self, customer: &str, return_url: &str) -> Result<String, String> {
        self.rec(Call::Portal(customer.into(), return_url.into()))?;
        Ok(format!("https://billing.stripe.test/p/{customer}"))
    }

    fn change_plan(&self, sub: &str, plan: &str) -> Result<(), String> {
        self.rec(Call::ChangePlan(sub.into(), plan.into()))?;
        self.state.lock().unwrap().change(sub, plan);
        self.then("change");
        Ok(())
    }

    fn cancel(&self, sub: &str) -> Result<(), String> {
        self.rec(Call::Cancel(sub.into()))?;
        {
            let mut st = self.state.lock().unwrap();
            let time = st.time();
            let k = st.known(sub, "cus_1", "solo");
            if k.sub.status != "canceled" {
                k.sub.status = "canceled".into();
                k.sub.ended_at = Some(time);
            }
        }
        self.then("cancel");
        Ok(())
    }

    fn price(&self, plan: &str) -> Result<Option<Price>, String> {
        self.asked(format!("price {plan}"))?;
        let st = self.state.lock().unwrap();
        Ok(match st.prices.get(plan) {
            Some(set) => set.clone(),
            None => Some(price_of(plan)),
        })
    }

    fn plan_of(&self, price: &str) -> Option<&'static str> {
        self.inner.plan_of(price)
    }

    fn verify(
        &self,
        header: &dyn Fn(&str) -> Option<String>,
        body: &[u8],
        now: u64,
    ) -> Result<Event, HookError> {
        let ev = self.inner.verify(header, body, now)?;
        if !matches!(ev.kind, Kind::Ignored | Kind::WrongMode) {
            let v: J = serde_json::from_slice(body).unwrap_or(J::Null);
            self.state.lock().unwrap().follow(
                v["type"].as_str().unwrap_or(""),
                &v["data"]["object"],
                v["created"].as_u64(),
            );
        }
        Ok(ev)
    }

    fn public_url(&self) -> String {
        self.inner.public_url()
    }
}
