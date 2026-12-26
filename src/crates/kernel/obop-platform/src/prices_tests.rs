//! A plan is only sold at the price the plan table says (`prices`, D114; ISSUES Z29).

use super::*;
use billing::{Call as StripeCall, FakeStripe};
use obop_stripe_read::Price;
use prices::{PLAN_NOT_OFFERED, PRICE_CHECK_SECS};
use provision::Fake;

const T0: u64 = 1_900_000_000;

struct Rig {
    p: Arc<Platform>,
    stripe: Arc<FakeStripe>,
    tok: String,
}

fn rig() -> Rig {
    let backend = obop_storage::open("memory:").unwrap();
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        Arc::new(Fake::default()),
    );
    let stripe = Arc::new(FakeStripe::new());
    p.set_retry_policy(recovery::RetryPolicy::instant());
    p.set_billing(Some(stripe.clone()));
    p.set_clock(T0);
    let tok = p
        .signup("ada@example.test", "correct horse battery")
        .unwrap();
    Rig { p, stripe, tok }
}

impl Rig {
    fn wrong(&self, plan: &str, f: impl FnOnce(&mut Price)) {
        let mut p = FakeStripe::right_price(plan);
        f(&mut p);
        self.stripe.set_price(plan, Some(p));
    }

    /// What the plans reply says of each plan.
    fn offered(&self) -> Vec<(String, bool)> {
        use obop_http::PlatformApi;
        let j = Api(self.p.clone()).plans().unwrap();
        j["plans"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["id"].as_str().unwrap().to_string(),
                    p["offered"].as_bool().unwrap(),
                )
            })
            .collect()
    }

    fn asked(&self, plan: &str) -> usize {
        let what = format!("price {plan}");
        self.stripe.reads().iter().filter(|r| **r == what).count()
    }

    fn pages(&self) -> usize {
        let calls = self.stripe.calls();
        calls
            .iter()
            .filter(|c| matches!(c, StripeCall::Checkout(_)))
            .count()
    }
}

fn all_but(plan: &str) -> Vec<(String, bool)> {
    ["solo", "team", "business"]
        .map(|p| (p.to_string(), p != plan))
        .to_vec()
}

#[test]
fn a_plan_whose_price_does_not_match_is_not_offered_and_the_operator_is_told_what_differs() {
    type Slip = fn(&mut Price);
    let slips: [(Slip, &str); 6] = [
        (|p| p.amount = Some(1900), "it costs 19.00 and not 49.00"),
        (
            |p| p.currency = "usd".into(),
            "its currency is USD and not EUR",
        ),
        (
            |p| p.interval = "year".into(),
            "it is charged every 1 year and not every month",
        ),
        (
            |p| p.interval_count = 3,
            "it is charged every 3 month and not every month",
        ),
        (|p| p.active = false, "it is not active"),
        (|p| p.amount = None, "it has no single amount"),
    ];
    for (slip, says) in slips {
        let r = rig();
        r.wrong("team", slip);
        // The server is up and the timer makes its first pass.
        r.p.reconcile();
        assert_eq!(r.offered(), all_but("team"), "{says}");
        let said = r.p.alerts();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].starts_with("ALERT obop-platform: the price of the Team plan at Stripe (OBOP_STRIPE_PRICE_TEAM) is not the one of the plan table: ")
                && said[0].contains(says),
            "{}",
            said[0]
        );
        // Nobody is sent to pay for it, by any door, and the others are sold.
        let e =
            r.p.create_instance_with(&r.tok, "acme-shop", "team", 2, true)
                .unwrap_err();
        assert_eq!(e, PLAN_NOT_OFFERED);
        assert_eq!(r.pages(), 0);
        assert!(r.p.list(&r.tok).unwrap().is_empty(), "no name is held");
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
        // It is said once and not at every pass.
        r.p.reconcile();
        assert_eq!(r.p.alerts().len(), 1);
    }
    // One that Stripe does not know at all.
    let r = rig();
    r.stripe.set_price("business", None);
    r.p.reconcile();
    assert_eq!(r.offered(), all_but("business"));
    assert!(r.p.alerts()[0].contains("Stripe does not know it"));
}

#[test]
fn a_price_that_is_archived_later_is_noticed_and_one_that_is_put_right_is_offered_again() {
    let r = rig();
    r.p.reconcile();
    assert_eq!(r.offered(), all_but(""));
    assert_eq!(r.asked("solo"), 1);
    // Not asked at every pass while it is right.
    r.p.set_clock(T0 + PRICE_CHECK_SECS - 1);
    r.p.reconcile();
    assert_eq!(r.asked("solo"), 1);
    r.wrong("solo", |p| p.active = false);
    r.p.set_clock(T0 + PRICE_CHECK_SECS);
    r.p.reconcile();
    assert_eq!(r.offered(), all_but("solo"));
    assert_eq!(r.p.alerts().len(), 1);
    // The operator puts it right: the next pass sees it.
    r.stripe
        .set_price("solo", Some(FakeStripe::right_price("solo")));
    r.p.set_clock(T0 + PRICE_CHECK_SECS + 300);
    r.p.reconcile();
    assert_eq!(r.offered(), all_but(""));
    r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
        .unwrap();
    // Wrong again in another way is news again.
    r.wrong("solo", |p| p.amount = Some(1));
    r.p.set_clock(T0 + 3 * PRICE_CHECK_SECS);
    r.p.reconcile();
    assert_eq!(r.p.alerts().len(), 2);
}

#[test]
fn an_order_before_the_first_answer_asks_stripe_first() {
    // The timer has not come to it yet, or Stripe was silent then.
    let r = rig();
    r.wrong("team", |p| p.amount = Some(100));
    assert_eq!(r.offered(), all_but(""), "nothing is known yet");
    let e =
        r.p.create_instance_with(&r.tok, "acme-shop", "team", 2, true)
            .unwrap_err();
    assert_eq!(e, PLAN_NOT_OFFERED);
    assert_eq!(r.pages(), 0);
    assert_eq!(r.offered(), all_but("team"));
    // Stripe is down: nothing is known, nothing is sold, and nothing is held against the plan.
    let r = rig();
    *r.stripe.fail.lock().unwrap() = Some("stripe down".into());
    r.p.reconcile();
    assert!(r.p.alerts().is_empty(), "{:?}", r.p.alerts());
    assert_eq!(r.offered(), all_but(""));
    let e =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap_err();
    assert_eq!(e, pay::PAYMENT_NOT_STARTED);
    r.stripe.fail.lock().unwrap().take();
    // A Stripe that goes silent later takes no plan away that was right.
    r.p.reconcile();
    *r.stripe.fail.lock().unwrap() = Some("stripe down".into());
    r.p.set_clock(T0 + 2 * PRICE_CHECK_SECS);
    r.p.reconcile();
    assert_eq!(r.offered(), all_but(""));
}

#[test]
fn an_instance_is_neither_moved_to_a_wrong_price_nor_paid_again_at_one() {
    let r = rig();
    let (paid, _) =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap();
    let page = r.stripe.page_of(&paid.id).unwrap().id;
    assert!(r.stripe.finish(&page, "sub_1", true));
    r.p.pay(&r.tok, &paid.id).unwrap();
    for _ in 0..3000 {
        if r.p.get(&r.tok, &paid.id).unwrap().status == "running" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    r.wrong("business", |p| p.amount = Some(1900));
    let e =
        r.p.change_plan_paying(&r.tok, &paid.id, "business")
            .unwrap_err();
    assert_eq!(e, PLAN_NOT_OFFERED);
    let calls = r.stripe.calls();
    assert!(
        !calls
            .iter()
            .any(|c| matches!(c, StripeCall::ChangePlan(..))),
        "{calls:?}"
    );
    // Its own price is archived: it stays what it is, and keeps running on what was paid.
    r.wrong("solo", |p| p.active = false);
    r.p.set_clock(T0 + PRICE_CHECK_SECS);
    r.p.reconcile();
    let now = r.p.get(&r.tok, &paid.id).unwrap();
    assert_eq!(
        (now.status.as_str(), now.plan.as_str()),
        ("running", "solo")
    );

    // An open page can still be paid on (its price is fixed on it); a new one is not made.
    let r = rig();
    let (i, url) =
        r.p.create_instance_with(&r.tok, "acme-shop", "team", 2, true)
            .unwrap();
    r.wrong("team", |p| p.amount = Some(100));
    r.p.set_clock(T0 + PRICE_CHECK_SECS);
    r.p.reconcile();
    assert_eq!(r.p.pay(&r.tok, &i.id).unwrap().1, url);
    r.stripe.page_ran_out(&r.stripe.page_of(&i.id).unwrap().id);
    assert_eq!(r.p.pay(&r.tok, &i.id).unwrap_err(), PLAN_NOT_OFFERED);
    assert_eq!(r.pages(), 1);
}

#[test]
fn a_control_plane_without_stripe_offers_every_plan_and_asks_nobody() {
    let r = rig();
    r.wrong("team", |p| p.amount = Some(1));
    r.p.reconcile();
    assert_eq!(r.offered(), all_but("team"));
    r.p.set_billing(None);
    r.p.reconcile();
    assert_eq!(r.offered(), all_but(""));
    r.p.create_instance_with(&r.tok, "acme-shop", "team", 2, true)
        .unwrap();
}
