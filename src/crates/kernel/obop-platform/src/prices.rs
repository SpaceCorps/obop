//! Whether each plan can be sold: its price at Stripe, compared with the plan table (D114; audit
//! BIL10, Z29).
//!
//! The table says what a plan costs, and that is what people read before they pay. What they pay
//! is the price the operator made at Stripe and named in `OBOP_STRIPE_PRICE_SOLO`, `_TEAM` and
//! `_BUSINESS`: a slip there charges another amount, another currency or once a year. So every
//! price is read from Stripe and compared (amount, currency, interval, active) in the first pass
//! of the timer, right after the start, and every few hours after that, since a price can be
//! archived later.
//!
//! A plan whose price does not match is not offered: the plans reply says so, and nobody can be
//! sent to pay for it. The server runs on, the other plans are sold, and one `ALERT` line names
//! the setting and what differs. While Stripe has not answered for a price, nothing is known: the
//! plan is shown, and Stripe is asked once more before anybody is sent to a payment page.

use crate::alerts::told;
use crate::plans::{self, Plan};
use crate::{Platform, alerts, recovery};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// How often a price that was right is compared again. One that was not, or that Stripe has not
/// answered for, is asked about at every pass of the timer.
pub(crate) const PRICE_CHECK_SECS: u64 = 6 * 3600;

/// What a person reads who asks for a plan that is not offered.
pub const PLAN_NOT_OFFERED: &str =
    "this plan cannot be bought right now, choose another or try again later";

/// What Stripe said last about the price of a plan.
struct Seen {
    /// How it differs from the plan table; empty when it does not.
    wrong: Vec<String>,
    at: u64,
}

/// The prices as they were read, by plan. A plan that is not in it was not answered for yet.
#[derive(Default)]
pub(crate) struct Prices(Mutex<BTreeMap<&'static str, Seen>>);

impl Prices {
    fn seen(&self) -> MutexGuard<'_, BTreeMap<&'static str, Seen>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Another Stripe account: nothing is known of its prices.
    pub(crate) fn forget(&self) {
        self.seen().clear();
    }
}

/// The setting that names the price of a plan.
fn setting(plan: &Plan) -> String {
    format!("OBOP_STRIPE_PRICE_{}", plan.id.to_uppercase())
}

impl Platform {
    /// Whether `plan` is offered: with Stripe set up, unless its price is known to be wrong.
    pub fn offers(&self, plan: &str) -> bool {
        self.billing().is_none()
            || self
                .prices
                .seen()
                .get(plan)
                .is_none_or(|s| s.wrong.is_empty())
    }

    /// Read the price of `plan` from Stripe and keep what it says. True when it is right.
    fn check_price(&self, plan: &'static Plan) -> Result<bool, String> {
        let b = self.billing().ok_or("billing is not set up")?;
        let wrong = match b.price(plan.id)? {
            Some(p) => p.unlike(plan.cents(), plans::CURRENCY),
            None => vec!["Stripe does not know it".into()],
        };
        let right = wrong.is_empty();
        let new = Seen {
            wrong: wrong.clone(),
            at: self.clock(),
        };
        let before = self.prices.seen().insert(plan.id, new).map(|s| s.wrong);
        let (name, setting) = (plan.name, setting(plan));
        if !right && before.as_ref() != Some(&wrong) {
            self.alert(told::PRICE_DIFFERS, format!(
                "the price of the {name} plan at Stripe ({setting}) is not the one of the plan table: {}; the plan is not offered until it is",
                wrong.join(", ")
            ));
        } else if right && before.is_some_and(|w| !w.is_empty()) {
            alerts::info(&format!(
                "the price of the {name} plan at Stripe ({setting}) is right again: the plan is offered"
            ));
        }
        Ok(right)
    }

    /// The timer's share: compare the prices whose turn it is.
    pub(crate) fn check_prices(&self) {
        if self.billing().is_none() {
            return;
        }
        for plan in &plans::PLANS {
            let due = self.prices.seen().get(plan.id).is_none_or(|s| {
                !s.wrong.is_empty() || self.clock() >= s.at.saturating_add(PRICE_CHECK_SECS)
            });
            if !due {
                continue;
            }
            if let Err(e) = self.check_price(plan) {
                eprintln!(
                    "platform: the price of the {} plan could not be read from Stripe: {}",
                    plan.name,
                    recovery::redact(&e)
                );
                // The others would get the same silence; the next pass asks again.
                return;
            }
        }
    }

    /// Whether somebody may be sent to pay for `plan` now. A price nothing is known of is asked
    /// for first, and a Stripe that does not answer sells nothing: the person reads `silent`.
    pub(crate) fn may_sell(&self, plan: &'static Plan, silent: &str) -> Result<(), String> {
        if self.billing().is_none() {
            return Ok(());
        }
        let known = self.prices.seen().get(plan.id).map(|s| s.wrong.is_empty());
        let right = match known {
            Some(right) => right,
            None => self.check_price(plan).map_err(|e| {
                eprintln!(
                    "platform: the price of the {} plan could not be read from Stripe: {}",
                    plan.name,
                    recovery::redact(&e)
                );
                silent.to_string()
            })?,
        };
        right.then_some(()).ok_or_else(|| PLAN_NOT_OFFERED.into())
    }
}
