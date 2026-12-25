//! What Stripe's answers say about a payment, read into plain types (D114, `docs/DEPLOY.md`
//! "Hosted plans, Stripe and the llmproxy").
//!
//! Only reading and judging: no network, no store, no clock. The control plane asks Stripe, hands
//! the JSON to a function here and acts on what comes back. Both shapes Stripe has used are read:
//! the older one with `subscription` and `current_period_end` on top, and the newer one with
//! `parent.subscription_details` and the period on the subscription's item.
//!
//! What Stripe documents about the states, and what is made of them here ([`Standing`]):
//!
//! * `active` does not mean that every invoice is paid. A bank debit makes a subscription
//!   `active` while the money is still on its way, so `active` counts as paid up only together
//!   with an invoice that is paid.
//! * `past_due` means that a payment failed and that Stripe tries again.
//! * `unpaid` and `paused` give no service, and a payment brings them back.
//! * `canceled` and `incomplete_expired` are the end: nothing brings such a subscription back,
//!   although an open invoice of it can still be paid by hand.

use serde_json::Value as J;

fn text(v: &J) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// An id where Stripe gives either the id or, when it was asked to expand it, the object.
fn id_of(v: &J) -> String {
    v.as_str()
        .or_else(|| v["id"].as_str())
        .unwrap_or("")
        .to_string()
}

fn address(v: &J) -> Option<String> {
    v.as_str().filter(|u| !u.is_empty()).map(String::from)
}

// ---- a Checkout page ----------------------------------------------------------------------

/// Where a Checkout page stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// It can still be paid.
    Open,
    /// It was finished: there is a subscription, paid or with its payment on the way.
    Complete,
    /// It ran out, or it was expired. Nobody can pay on it any more.
    Expired,
    /// A word this code does not know. Nothing is concluded from it.
    Unknown,
}

/// A Checkout Session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub page: Page,
    /// The address of the page, while it is open.
    pub url: Option<String>,
    pub customer: String,
    pub subscription: String,
}

impl Session {
    /// Read a Checkout Session; `None` when the answer is not one.
    pub fn read(v: &J) -> Option<Session> {
        let id = text(&v["id"]);
        if !id.starts_with("cs_") {
            return None;
        }
        Some(Session {
            id,
            page: match v["status"].as_str() {
                Some("open") => Page::Open,
                Some("complete") => Page::Complete,
                Some("expired") => Page::Expired,
                _ => Page::Unknown,
            },
            url: address(&v["url"]),
            customer: id_of(&v["customer"]),
            subscription: id_of(&v["subscription"]),
        })
    }
}

// ---- a price ------------------------------------------------------------------------------

/// What a price is set to at Stripe.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Price {
    pub id: String,
    pub active: bool,
    /// In lower case, as Stripe writes it (`eur`).
    pub currency: String,
    /// In cents. `None` for a price that has no single amount (tiers, or a fraction of a cent).
    pub amount: Option<i64>,
    /// `month`, `year`, ...; empty for a price that is paid once.
    pub interval: String,
    pub interval_count: u64,
    /// Every unit costs the same and the number of units is not measured. False for tiers, for
    /// metered use and for a price that divides the quantity.
    pub flat: bool,
}

impl Price {
    /// Read a price; `None` when the answer is not one.
    pub fn read(v: &J) -> Option<Price> {
        let id = id_of(v);
        if id.is_empty() {
            return None;
        }
        let r = &v["recurring"];
        Some(Price {
            id,
            active: v["active"].as_bool().unwrap_or(false),
            currency: text(&v["currency"]).to_ascii_lowercase(),
            amount: v["unit_amount"].as_i64(),
            interval: text(&r["interval"]),
            interval_count: r["interval_count"].as_u64().unwrap_or(0),
            flat: v["billing_scheme"].as_str().unwrap_or("per_unit") == "per_unit"
                && r["usage_type"].as_str().unwrap_or("licensed") == "licensed"
                && v["transform_quantity"].is_null(),
        })
    }

    /// What of this price is not one flat amount of `cents` in `currency` every month, in words
    /// for the operator's log: nothing when it is just that. The price's own numbers are named
    /// (they are on a public price list) and its id is not. Whether the price is active is asked
    /// apart ([`Price::unlike`]): an archived price goes on for the subscriptions that have it.
    pub fn unlike_monthly(&self, cents: i64, currency: &str) -> Vec<String> {
        let mut wrong = Vec::new();
        if !self.currency.eq_ignore_ascii_case(currency) {
            wrong.push(format!(
                "its currency is {} and not {}",
                match self.currency.as_str() {
                    "" => "missing".to_string(),
                    c => c.to_ascii_uppercase(),
                },
                currency.to_ascii_uppercase()
            ));
        }
        match self.amount {
            Some(a) if a == cents => {}
            Some(a) => wrong.push(format!("it costs {} and not {}", money(a), money(cents))),
            None => wrong.push(format!("it has no single amount, not {}", money(cents))),
        }
        if self.interval.is_empty() {
            wrong.push("it is paid once and not every month".into());
        } else if self.interval != "month" || self.interval_count != 1 {
            wrong.push(format!(
                "it is charged every {} {} and not every month",
                self.interval_count, self.interval
            ));
        }
        if !self.flat {
            wrong.push("it is measured or tiered and not one flat amount".into());
        }
        wrong
    }

    /// Everything that keeps this price from being the one a plan is sold at: what
    /// [`Price::unlike_monthly`] finds, and that it is archived.
    pub fn unlike(&self, cents: i64, currency: &str) -> Vec<String> {
        let mut wrong = self.unlike_monthly(cents, currency);
        if !self.active {
            wrong.push("it is not active".to_string());
        }
        wrong
    }
}

fn money(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    format!("{sign}{}.{:02}", cents.abs() / 100, cents.abs() % 100)
}

// ---- an invoice ---------------------------------------------------------------------------

/// Where an invoice stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bill {
    /// Not sent yet: Stripe finalizes the invoice of a renewal about an hour after it made it.
    Draft,
    /// Waiting for its money.
    Open,
    Paid,
    /// Void, written off, or a word this code does not know.
    Closed,
}

/// An invoice of a subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invoice {
    pub id: String,
    pub bill: Bill,
    /// Stripe's own page on which the invoice can be paid, once it is finalized.
    pub url: Option<String>,
    /// The price and the amount in cents of each line. A change of plan bills the unused time of
    /// the old price as a negative line and the new price as a positive one.
    pub lines: Vec<(String, i64)>,
}

impl Invoice {
    /// Read an invoice; `None` when the answer is not one (or only its id).
    pub fn read(v: &J) -> Option<Invoice> {
        let id = text(&v["id"]);
        if id.is_empty() {
            return None;
        }
        let line = |l: &J| {
            let price = match id_of(&l["pricing"]["price_details"]["price"]) {
                p if p.is_empty() => id_of(&l["price"]),
                p => p,
            };
            (price, l["amount"].as_i64().unwrap_or(0))
        };
        Some(Invoice {
            id,
            bill: match v["status"].as_str() {
                Some("draft") => Bill::Draft,
                Some("open") => Bill::Open,
                Some("paid") => Bill::Paid,
                _ => Bill::Closed,
            },
            url: address(&v["hosted_invoice_url"]),
            lines: v["lines"]["data"]
                .as_array()
                .map(|lines| lines.iter().map(line).collect())
                .unwrap_or_default(),
        })
    }

    /// The subscription an invoice belongs to; empty when it belongs to none.
    pub fn subscription(v: &J) -> String {
        match id_of(&v["subscription"]) {
            old if !old.is_empty() => old,
            _ => id_of(&v["parent"]["subscription_details"]["subscription"]),
        }
    }

    /// When the invoice was paid (seconds since the epoch), when it says so.
    pub fn paid_at(v: &J) -> Option<u64> {
        v["status_transitions"]["paid_at"].as_u64()
    }

    /// Whether this invoice was paid and charged for `price`: a line of that price that is not a
    /// credit. A plan that costs more is given only on such an invoice.
    pub fn paid_for(&self, price: &str) -> bool {
        self.bill == Bill::Paid
            && !price.is_empty()
            && self
                .lines
                .iter()
                .any(|(p, cents)| p == price && *cents >= 0)
    }
}

// ---- a subscription -----------------------------------------------------------------------

/// What a subscription says about the money, in the words the control plane acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// It is live and what it asked for is paid.
    Paid,
    /// It is live, or being started, and the money of its newest invoice has not come yet: a bank
    /// debit on its way, or a renewal that Stripe is about to charge. What is there stays; nothing
    /// new is given for it.
    Waiting,
    /// A payment failed and Stripe tries again.
    Late,
    /// Stopped for want of payment, or paused. A payment brings it back.
    Stopped,
    /// The end. Nothing brings it back.
    Ended,
    /// A word this code does not know. Nothing is concluded from it.
    Unknown,
}

/// A change of price that waits for its payment (`pending_if_incomplete`): the subscription stays
/// on the old price until the invoice of the change is paid, and Stripe drops the change by itself
/// when it is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub price: String,
    pub expires_at: u64,
}

/// A subscription, as Stripe tells it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subscription {
    pub id: String,
    pub customer: String,
    /// Stripe's own word.
    pub status: String,
    /// The item that carries the price of the plan (every subscription of ours has one item).
    pub item: String,
    pub price: Price,
    pub period_end: Option<u64>,
    /// When it ended for good; a subscription that is to end later has none yet.
    pub ended_at: Option<u64>,
    pub pending: Option<Pending>,
    /// The newest invoice, when Stripe was asked to expand it.
    pub invoice: Option<Invoice>,
    /// The newest invoice that was paid. It is the newest invoice itself when that one is paid;
    /// otherwise the caller asks Stripe for it ([`Subscription::asks_for_the_paid_one`]).
    pub paid: Option<Invoice>,
    /// The kind of its payment method (`card`, `sepa_debit`, ...), when Stripe was asked to
    /// expand it; empty when it is not known.
    pub pays_by: String,
}

/// The payment methods whose money arrives days after the charge.
const DEBITS: [&str; 6] = [
    "sepa_debit",
    "bacs_debit",
    "au_becs_debit",
    "acss_debit",
    "nz_bank_account",
    "us_bank_account",
];

impl Subscription {
    /// Read a subscription; `None` when the answer is not one.
    pub fn read(v: &J) -> Option<Subscription> {
        let id = text(&v["id"]);
        if !id.starts_with("sub_") {
            return None;
        }
        let item = &v["items"]["data"][0];
        let pending = &v["pending_update"];
        let invoice = Invoice::read(&v["latest_invoice"]);
        Some(Subscription {
            id,
            customer: id_of(&v["customer"]),
            status: text(&v["status"]),
            item: text(&item["id"]),
            price: Price::read(&item["price"]).unwrap_or_default(),
            period_end: v["current_period_end"]
                .as_u64()
                .or_else(|| item["current_period_end"].as_u64()),
            ended_at: v["ended_at"].as_u64(),
            pending: pending["subscription_items"]
                .as_array()
                .and_then(|items| items.first())
                .map(|i| Pending {
                    price: id_of(&i["price"]),
                    expires_at: pending["expires_at"].as_u64().unwrap_or(0),
                }),
            paid: invoice.clone().filter(|i| i.bill == Bill::Paid),
            invoice,
            pays_by: text(&v["default_payment_method"]["type"]),
        })
    }

    fn live(&self) -> bool {
        matches!(self.status.as_str(), "active" | "trialing")
    }

    /// Whether it takes another question to say what was paid: the subscription is live and its
    /// newest invoice is not a paid one (a renewal that is being charged, a change of plan that
    /// was not paid and left a void invoice). The answer goes into [`Subscription::paid`].
    pub fn asks_for_the_paid_one(&self) -> bool {
        self.live() && self.paid.is_none() && self.invoice.is_some()
    }

    /// What it says about the money (see [`Standing`]).
    pub fn standing(&self) -> Standing {
        match self.status.as_str() {
            "active" | "trialing" => match self.invoice.as_ref().map(|i| i.bill) {
                Some(Bill::Paid) => Standing::Paid,
                // The open invoice of a change that waits for its payment is no debt: the change
                // is dropped when it is not paid. A void or written-off invoice asks for nothing
                // either. What counts then is that something was paid before.
                Some(Bill::Open) if self.pending.is_none() => Standing::Waiting,
                Some(Bill::Draft) => Standing::Waiting,
                Some(Bill::Open | Bill::Closed) if self.paid.is_some() => Standing::Paid,
                Some(Bill::Open | Bill::Closed) => Standing::Waiting,
                // A trial for which Stripe made no invoice owes nothing. A live subscription
                // whose invoice was not told is not taken for a paid one.
                None if self.status == "trialing" => Standing::Paid,
                None => Standing::Waiting,
            },
            // The first payment is on its way, or needs the person to do something. Stripe ends
            // it by itself after 23 hours.
            "incomplete" => Standing::Waiting,
            "past_due" => Standing::Late,
            "unpaid" | "paused" => Standing::Stopped,
            "canceled" | "incomplete_expired" => Standing::Ended,
            _ => Standing::Unknown,
        }
    }

    /// Whether what it costs now was charged and paid: a dearer plan counts from then on.
    pub fn price_is_paid(&self) -> bool {
        self.paid
            .as_ref()
            .is_some_and(|i| i.paid_for(&self.price.id))
    }

    /// Its money arrives days after the charge (a bank debit).
    pub fn by_debit(&self) -> bool {
        DEBITS.contains(&self.pays_by.as_str())
    }
}
