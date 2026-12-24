//! Paying for an instance (`pay`): the page it has, paying again, the page that closes with its
//! instance, and money that comes for something that is gone (D114; ISSUES Z25, Z31, Z45, Z47),
//! with a fake Stripe and a fake llmproxy: nothing here touches a network.

use super::*;
use billing::{Call as StripeCall, FakeStripe};
use llmproxy::{Call as ProxyCall, FakeProxy};
use obop_http::platform_billing::HookError;
use obop_storage::testing::{Flaky, Mode};
use obop_stripe_read::Bill;
use provision::Fake;

const T0: u64 = 1_900_000_000;
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

struct Rig {
    p: Arc<Platform>,
    fake: Arc<Fake>,
    stripe: Arc<FakeStripe>,
    proxy: Arc<FakeProxy>,
    tok: String,
}

fn rig_on(backend: Arc<dyn Backend>) -> Rig {
    let fake = Arc::new(Fake::default());
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    let stripe = Arc::new(FakeStripe::new());
    let proxy = Arc::new(FakeProxy::default());
    p.set_retry_policy(recovery::RetryPolicy::instant());
    p.set_billing(Some(stripe.clone()));
    p.set_llmproxy(Some(proxy.clone()));
    p.set_clock(T0);
    let tok = p
        .signup("ada@example.test", "correct horse battery")
        .unwrap();
    Rig {
        p,
        fake,
        stripe,
        proxy,
        tok,
    }
}

fn rig() -> Rig {
    rig_on(obop_storage::open("memory:").unwrap())
}

impl Rig {
    fn new_instance(&self, name: &str) -> (Instance, String) {
        let (i, url) = self
            .p
            .create_instance_with(&self.tok, name, "solo", 2, true)
            .unwrap();
        (i, url.unwrap())
    }

    fn record(&self, id: &str) -> Fields {
        self.p.backend.get(TABLE, id).unwrap().unwrap()
    }

    fn text(&self, id: &str, k: &str) -> String {
        self.record(id)
            .get(k)
            .and_then(J::as_str)
            .unwrap_or("")
            .to_string()
    }

    fn refund_due(&self, id: &str) -> bool {
        self.record(id)
            .get("refund_due")
            .and_then(J::as_bool)
            .unwrap_or(false)
    }

    fn page(&self, id: &str) -> String {
        self.stripe.page_of(id).unwrap().id
    }

    fn pay(&self, id: &str) -> Result<(Instance, Option<String>), String> {
        self.p.pay(&self.tok, id)
    }

    fn status(&self, id: &str) -> String {
        self.text(id, "status")
    }

    fn wait(&self, id: &str, status: &str) {
        for _ in 0..3000 {
            if self.status(id) == status && !self.p.is_active(id) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never reached {status}: {}", self.status(id));
    }

    /// Delete the instance and wait until the thread that does it is done.
    fn delete(&self, id: &str) {
        self.p.delete_instance(&self.tok, id).unwrap();
        self.wait(id, "deleted");
    }

    fn deliver(&self, id: &str, ty: &str, object: J) -> Result<(), HookError> {
        let body =
            json!({"id": id, "type": ty, "created": self.p.clock(), "data": {"object": object}})
                .to_string();
        let sig = FakeStripe::signed(&body, now());
        self.p.stripe_webhook(
            &|n| (n == "stripe-signature").then(|| sig.clone()),
            body.as_bytes(),
        )
    }

    /// The event of a finished page, as Stripe sends it.
    fn finished(&self, event: &str, instance: &str, page: &str, sub: &str) {
        self.deliver(
            event,
            "checkout.session.completed",
            json!({"id": page, "client_reference_id": instance, "customer": format!("cus_{sub}"), "subscription": sub, "mode": "subscription", "payment_status": "paid"}),
        )
        .unwrap();
    }

    fn invoice_paid(&self, event: &str, sub: &str, at: u64) {
        self.deliver(
            event,
            "invoice.paid",
            json!({"subscription": sub, "status_transitions": {"paid_at": at}}),
        )
        .unwrap();
    }

    /// An instance that was paid for on its page and runs, and its subscription.
    fn running(&self, name: &str) -> (Instance, String) {
        let (i, _) = self.new_instance(name);
        let (page, sub) = (self.page(&i.id), format!("sub_{name}"));
        assert!(self.stripe.finish(&page, &sub, true));
        self.finished(&format!("evt_{name}"), &i.id, &page, &sub);
        self.wait(&i.id, "running");
        (i, sub)
    }

    fn count(&self, f: impl Fn(&StripeCall) -> bool) -> usize {
        self.stripe.calls().iter().filter(|c| f(c)).count()
    }

    fn pages_made(&self) -> usize {
        self.count(|c| matches!(c, StripeCall::Checkout(_)))
    }

    fn cancels(&self, sub: &str) -> usize {
        self.count(|c| matches!(c, StripeCall::Cancel(s) if s == sub))
    }

    fn alerts_with(&self, what: &str) -> usize {
        self.p.alerts().iter().filter(|a| a.contains(what)).count()
    }

    /// The same time here and at Stripe.
    fn clock(&self, secs: u64) {
        self.p.set_clock(secs);
        self.stripe.set_clock(secs);
    }

    fn down(&self, yes: bool) {
        *self.stripe.fail.lock().unwrap() = yes.then(|| "stripe down".to_string());
    }
}

// ---- Z31: paying again ------------------------------------------------------------------------

#[test]
fn paying_again_gives_the_open_page_and_a_new_one_only_when_that_one_is_over() {
    let r = rig();
    let (i, first) = r.new_instance("acme-shop");
    assert_eq!(i.to_json()["payment"], "due");
    // The page is still open: the very same address, and nothing new is made at Stripe.
    let (again, url) = r.pay(&i.id).unwrap();
    assert_eq!(again.status, "awaiting_payment");
    assert_eq!(url.as_deref(), Some(first.as_str()));
    assert_eq!(r.pages_made(), 1);
    // It ran out: another page, asked for with another key, and the record names it.
    let old = r.page(&i.id);
    r.stripe.page_ran_out(&old);
    let (_, url) = r.pay(&i.id).unwrap();
    let second = url.unwrap();
    assert_ne!(second, first);
    assert_eq!(r.pages_made(), 2);
    assert_eq!(r.text(&i.id, "stripe_checkout"), r.page(&i.id));
    let keys: Vec<String> = r
        .stripe
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            StripeCall::Checkout(c) => {
                assert_eq!((c.plan, c.instance_id.as_str()), ("solo", i.id.as_str()));
                Some(c.key)
            }
            _ => None,
        })
        .collect();
    assert_ne!(
        keys[0], keys[1],
        "the first key gives the page that is over for a day"
    );
    // Paid there, the instance starts, and nothing is left to pay.
    r.stripe.finish(&r.page(&i.id), "sub_1", true);
    r.finished("evt_1", &i.id, &r.page(&i.id), "sub_1");
    r.wait(&i.id, "running");
    let (now, url) = r.pay(&i.id).unwrap();
    assert_eq!((now.status.as_str(), url), ("running", None));
    assert_eq!(now.to_json()["payment"], "");
    assert_eq!(r.fake.created.lock().unwrap().len(), 1);
}

#[test]
fn a_paid_page_whose_event_never_came_is_found_by_the_click_and_by_the_timer() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    r.stripe.finish(&r.page(&i.id), "sub_1", true);
    // The person comes back, sees "awaiting payment" and presses the button: it was paid.
    let (now, url) = r.pay(&i.id).unwrap();
    assert_ne!(now.status, "awaiting_payment");
    assert_eq!(url, None);
    r.wait(&i.id, "running");
    assert_eq!(r.pages_made(), 1);
    // Nobody presses anything: the comparison finds it a quarter of an hour later.
    let other =
        r.p.signup("bo@example.test", "another long password")
            .unwrap();
    let (j, _) =
        r.p.create_instance_with(&other, "beta-shop", "team", 2, true)
            .unwrap();
    r.stripe.finish(&r.page(&j.id), "sub_2", true);
    r.p.reconcile();
    assert_eq!(r.status(&j.id), "awaiting_payment", "not at every pass");
    r.clock(T0 + 15 * 60);
    r.p.reconcile();
    r.wait(&j.id, "running");
}

#[test]
fn a_debit_on_its_way_is_not_paid_twice_and_one_that_failed_can_be_paid_again() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    let page = r.page(&i.id);
    r.stripe.finish(&page, "sub_1", false);
    r.finished("evt_1", &i.id, &page, "sub_1");
    let shown = r.p.get(&r.tok, &i.id).unwrap();
    assert_eq!(
        (shown.status.as_str(), shown.payment),
        ("awaiting_payment", "on_its_way")
    );
    assert_eq!(r.pay(&i.id).unwrap_err(), pay::PAYMENT_ON_ITS_WAY);
    assert_eq!(
        r.pages_made(),
        1,
        "no second page while money is on its way"
    );
    assert!(r.proxy.calls().is_empty(), "and no key before it is there");
    // The bank says no. Whoever presses the button first ends the old subscription and gets a
    // page, so the one of the new page is the only one that can take money.
    r.stripe.tell("sub_1", |s| s.status = "past_due".into());
    let (_, url) = r.pay(&i.id).unwrap();
    assert!(url.is_some());
    assert_eq!(r.cancels("sub_1"), 1);
    assert_eq!(r.p.get(&r.tok, &i.id).unwrap().payment, "due");
    // The late news of the old subscription changes nothing for the new page.
    r.deliver(
        "evt_2",
        "checkout.session.async_payment_failed",
        json!({"id": page, "client_reference_id": i.id, "customer": "cus_1", "subscription": "sub_1", "mode": "subscription"}),
    )
    .unwrap();
    r.deliver(
        "evt_3",
        "customer.subscription.deleted",
        json!({"id": "sub_1"}),
    )
    .unwrap();
    let new = r.page(&i.id);
    assert_eq!(r.text(&i.id, "stripe_checkout"), new);
    assert_eq!(r.stripe.open_pages(&i.id), 1);
    r.stripe.finish(&new, "sub_2", true);
    r.finished("evt_4", &i.id, &new, "sub_2");
    r.wait(&i.id, "running");
    assert_eq!(r.cancels("sub_2"), 0);
    assert!(!r.refund_due(&i.id));
}

#[test]
fn clicks_at_the_same_time_leave_one_page_that_can_be_paid() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    r.stripe.page_ran_out(&r.page(&i.id));
    let gate = std::sync::Barrier::new(8);
    let urls: Vec<String> = std::thread::scope(|s| {
        let clicks: Vec<_> = (0..8)
            .map(|n| {
                let (r, i, gate) = (&r, &i, &gate);
                s.spawn(move || {
                    gate.wait();
                    // Two of them in the next minute: Stripe is asked with another key then.
                    if n == 3 {
                        r.clock(T0 + 61);
                    }
                    r.pay(&i.id).unwrap().1.unwrap()
                })
            })
            .collect();
        clicks.into_iter().map(|c| c.join().unwrap()).collect()
    });
    assert_eq!(r.stripe.open_pages(&i.id), 1);
    let kept = r.stripe.page_of(&i.id);
    let open = r.text(&i.id, "stripe_checkout");
    assert!(
        urls.iter().all(|u| u.ends_with(&open)),
        "{urls:?} and {kept:?}"
    );
}

#[test]
fn only_the_owner_can_pay_and_a_refusal_says_nothing_of_stripes_own_words() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    let other =
        r.p.signup("bo@example.test", "another long password")
            .unwrap();
    assert_eq!(r.p.pay(&other, &i.id).unwrap_err(), "no such instance");
    assert_eq!(r.p.pay("nobody", &i.id).unwrap_err(), "not signed in");
    assert_eq!(r.p.pay(&r.tok, "none").unwrap_err(), "no such instance");
    *r.stripe.fail.lock().unwrap() = Some("No such customer: cus_1".into());
    assert_eq!(r.pay(&i.id).unwrap_err(), BILLING_UNAVAILABLE);
    r.down(false);
    // Stripe's stand-in answers again, but will make no page.
    r.stripe.page_ran_out(&r.page(&i.id));
    let stripe = r.stripe.clone();
    r.stripe.after_the_next("page", move || {
        *stripe.fail.lock().unwrap() = Some("no more pages".into());
    });
    assert_eq!(r.pay(&i.id).unwrap_err(), pay::PAYMENT_NOT_STARTED);
    r.down(false);
    assert!(r.pay(&i.id).unwrap().1.is_some());
}

#[test]
fn a_record_from_before_its_page_was_kept_gets_that_very_page_back() {
    let r = rig();
    let (i, url) = r.new_instance("acme-shop");
    r.p.patch(
        &i.id,
        &[
            ("stripe_checkout", J::from("")),
            ("checkout_at", J::from(0u64)),
        ],
    )
    .unwrap();
    // Its page is still open somewhere in a tab: no second one is made beside it.
    assert_eq!(r.pay(&i.id).unwrap().1.as_deref(), Some(url.as_str()));
    assert_eq!(r.stripe.open_pages(&i.id), 1);
    assert_eq!(r.text(&i.id, "stripe_checkout"), r.page(&i.id));
    // And when that one was paid meanwhile, the instance starts.
    r.p.patch(&i.id, &[("stripe_checkout", J::from(""))])
        .unwrap();
    r.stripe.finish(&r.page(&i.id), "sub_1", true);
    assert_eq!(r.pay(&i.id).unwrap().1, None);
    r.wait(&i.id, "running");
}

#[test]
fn a_page_that_cannot_be_written_down_is_given_to_nobody() {
    let (flaky, backend) = Flaky::memory();
    let r = rig_on(backend);
    // The store fails right after Stripe made the page.
    let store = flaky.clone();
    r.stripe
        .after_the_next("checkout", move || store.refuse_applies(1));
    let e =
        r.p.create_instance_with(&r.tok, "acme-shop", "solo", 2, true)
            .unwrap_err();
    assert_eq!(e, pay::PAYMENT_NOT_STARTED);
    let (id, _) = r.p.backend.list(TABLE).unwrap().remove(0);
    assert_eq!(r.stripe.open_pages(&id), 0, "nobody can pay on it");
    assert_eq!(r.status(&id), "deleted", "and the name is free again");
    let (i, _) = r.new_instance("acme-shop");
    assert_eq!(r.stripe.open_pages(&i.id), 1);
    flaky.set(Mode::Healthy);
}

// ---- Z25: the page ends with its instance ------------------------------------------------------

#[test]
fn deleting_an_unpaid_instance_closes_its_page() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    let page = r.page(&i.id);
    r.delete(&i.id);
    assert_eq!(r.count(|c| *c == StripeCall::Expire(page.clone())), 1);
    assert!(
        !r.stripe.finish(&page, "sub_1", true),
        "a tab that is still open takes no money any more"
    );
    let f = r.record(&i.id);
    assert_eq!(
        (f["stripe_checkout"].clone(), f["checkout_sync"].clone()),
        (json!(""), json!(""))
    );
    // The page of an instance that was paid for is over by itself: nothing to close.
    let (j, _) = r.running("beta-shop");
    r.delete(&j.id);
    assert_eq!(r.count(|c| matches!(c, StripeCall::Expire(_))), 1);
}

#[test]
fn a_page_that_could_not_be_closed_is_closed_later_and_said_out_loud_after_an_hour() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    r.down(true);
    r.delete(&i.id);
    assert_eq!(r.text(&i.id, "checkout_sync"), "expire");
    assert_eq!(r.stripe.open_pages(&i.id), 1);
    r.p.reconcile();
    assert_eq!(r.alerts_with("payment page waiting to be closed"), 0);
    r.clock(T0 + HOUR);
    r.p.reconcile();
    r.p.reconcile();
    assert_eq!(
        r.alerts_with("payment page waiting to be closed"),
        1,
        "{:?}",
        r.p.alerts()
    );
    r.down(false);
    r.p.reconcile();
    assert_eq!(r.stripe.open_pages(&i.id), 0);
    assert_eq!(r.text(&i.id, "checkout_sync"), "");
    let calls = r.stripe.calls().len();
    r.p.reconcile();
    assert_eq!(
        r.stripe.calls().len(),
        calls,
        "a paid debt is not paid again"
    );
}

#[test]
fn a_page_paid_in_the_moment_of_the_deletion_is_flagged_once_and_starts_nothing() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    let page = r.page(&i.id);
    // Paid, and the event has not arrived when the person deletes the instance in another tab.
    assert!(r.stripe.finish(&page, "sub_9", true));
    r.delete(&i.id);
    assert_eq!(r.cancels("sub_9"), 1);
    assert!(r.refund_due(&i.id));
    let late = "late payment for deleted instance, subscription cancelled, refund due (subscription sub_9)";
    assert_eq!(r.alerts_with(late), 1, "{:?}", r.p.alerts());
    // Both events of that payment arrive, one of them twice: it is known.
    r.finished("evt_1", &i.id, &page, "sub_9");
    r.invoice_paid("evt_2", "sub_9", T0);
    r.finished("evt_3", &i.id, &page, "sub_9");
    assert_eq!(r.cancels("sub_9"), 1);
    assert_eq!(r.alerts_with("refund due"), 1, "{:?}", r.p.alerts());
    assert!(r.fake.created.lock().unwrap().is_empty());
    assert!(r.proxy.calls().is_empty());
}

#[test]
fn an_instance_deleted_while_its_new_page_is_made_leaves_no_page_behind() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    r.stripe.page_ran_out(&r.page(&i.id));
    let (p, tok, id) = (r.p.clone(), r.tok.clone(), i.id.clone());
    r.stripe.after_the_next("checkout", move || {
        p.delete_instance(&tok, &id).unwrap();
        for _ in 0..3000 {
            if p.get(&tok, &id).is_err() && !p.is_active(&id) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never deleted");
    });
    assert_eq!(r.pay(&i.id).unwrap_err(), "no such instance");
    assert_eq!(r.stripe.open_pages(&i.id), 0);
}

#[test]
fn a_new_page_gives_the_instance_two_more_days_and_never_more_than_21_in_all() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    r.clock(T0 + 47 * HOUR);
    r.stripe.page_ran_out(&r.page(&i.id));
    r.pay(&i.id).unwrap();
    r.clock(T0 + 49 * HOUR);
    r.p.reconcile();
    assert_eq!(r.status(&i.id), "awaiting_payment");
    r.clock(T0 + (47 + 48) * HOUR);
    r.p.reconcile();
    assert_eq!(r.status(&i.id), "deleted");
    assert_eq!(r.stripe.open_pages(&i.id), 0, "its page ends with it");
    // Page after page: 21 days are the end all the same.
    let (j, _) = r.new_instance("beta-shop");
    let made = r.p.clock();
    for day in 1..=21 {
        r.clock(made + day * DAY - 1);
        r.p.reconcile();
        assert_eq!(r.status(&j.id), "awaiting_payment", "day {day}");
        r.stripe.page_ran_out(&r.page(&j.id));
        r.pay(&j.id).unwrap();
    }
    r.clock(made + 21 * DAY);
    r.p.reconcile();
    assert_eq!(r.status(&j.id), "deleted");
    assert_eq!(r.stripe.open_pages(&j.id), 0);
}

#[test]
fn stripe_is_asked_before_an_unpaid_instance_is_ended() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    r.stripe.finish(&r.page(&i.id), "sub_1", true);
    // No event came, and Stripe cannot be asked when the 48 hours are up: it is not ended.
    r.clock(T0 + 48 * HOUR);
    r.down(true);
    r.p.reconcile();
    assert_eq!(r.status(&i.id), "awaiting_payment");
    r.down(false);
    r.p.recover();
    r.wait(&i.id, "running");
    assert_eq!(r.cancels("sub_1"), 0);
    // One that was never paid for does not wait for ever for a Stripe that never answers.
    let other =
        r.p.signup("bo@example.test", "another long password")
            .unwrap();
    let (j, _) =
        r.p.create_instance_with(&other, "beta-shop", "solo", 2, true)
            .unwrap();
    let made = r.p.clock();
    r.down(true);
    r.clock(made + 21 * DAY - 1);
    r.p.recover();
    assert_eq!(r.status(&j.id), "awaiting_payment");
    r.clock(made + 21 * DAY);
    r.p.recover();
    assert_eq!(r.status(&j.id), "deleted");
    assert_eq!(r.text(&j.id, "checkout_sync"), "expire");
    // Its page is closed when Stripe is back.
    r.down(false);
    r.p.reconcile();
    assert_eq!(r.stripe.open_pages(&j.id), 0);
}

// ---- one instance, one subscription ------------------------------------------------------------

#[test]
fn a_second_subscription_for_an_instance_is_ended_and_its_money_is_flagged() {
    let r = rig();
    let (i, sub) = r.running("acme-shop");
    // A Payment Link somebody made with the reference of the instance, for example.
    r.finished("evt_x", &i.id, "cs_other", "sub_other");
    assert_eq!((r.cancels("sub_other"), r.cancels(&sub)), (1, 0));
    assert_eq!(r.status(&i.id), "running");
    assert_eq!(r.text(&i.id, "stripe_subscription"), sub);
    assert_eq!(r.text(&i.id, "refund_for"), "sub_other");
    assert_eq!(r.alerts_with("was paid for a second time"), 1);
    // Its other events change nothing for the instance: neither its end nor its invoice.
    r.deliver(
        "evt_y",
        "customer.subscription.deleted",
        json!({"id": "sub_other"}),
    )
    .unwrap();
    r.invoice_paid("evt_z", "sub_other", T0);
    assert_eq!(r.status(&i.id), "running");
    assert_eq!(r.alerts_with("refund due"), 1, "{:?}", r.p.alerts());
}

#[test]
fn money_that_comes_while_a_second_subscription_is_being_ended_is_flagged() {
    let r = rig();
    let (i, _) = r.running("acme-shop");
    // Its payment is on its way when it is looked at, and there before it is ended.
    let stripe = r.stripe.clone();
    r.stripe
        .after_the_next("subscription", move || stripe.bill("sub_other", Bill::Paid));
    let page = |event: &str| {
        r.deliver(
            event,
            "checkout.session.completed",
            json!({"id": "cs_other", "client_reference_id": i.id, "customer": "cus_other", "subscription": "sub_other", "mode": "subscription", "payment_status": "unpaid"}),
        )
        .unwrap()
    };
    page("evt_x");
    assert_eq!(r.cancels("sub_other"), 1);
    assert_eq!(r.text(&i.id, "refund_for"), "sub_other");
    assert_eq!(r.alerts_with("was paid for a second time"), 1);
    page("evt_y");
    r.invoice_paid("evt_z", "sub_other", T0);
    assert_eq!(r.alerts_with("refund due"), 1, "said once");
    assert_eq!(r.status(&i.id), "running");
}

#[test]
fn a_second_subscription_that_was_paid_and_is_over_by_now_is_flagged_too() {
    let r = rig();
    let (i, _) = r.running("acme-shop");
    // The event comes late: somebody ended that subscription in the Dashboard meanwhile.
    r.stripe.tell("sub_other", |_| {});
    r.stripe.bill("sub_other", Bill::Paid);
    r.stripe.tell("sub_other", |s| {
        s.status = "canceled".into();
        s.ended_at = Some(T0);
    });
    r.finished("evt_x", &i.id, "cs_other", "sub_other");
    r.finished("evt_y", &i.id, "cs_other", "sub_other");
    assert_eq!(r.text(&i.id, "refund_for"), "sub_other");
    assert_eq!(r.alerts_with("refund due"), 1, "{:?}", r.p.alerts());
    assert_eq!(r.cancels("sub_other"), 0, "there is nothing to end");
}

#[test]
fn money_for_an_instance_that_is_paid_at_no_price_of_ours_starts_nothing() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    let page = r.page(&i.id);
    r.stripe.finish(&page, "sub_1", true);
    r.stripe.tell("sub_1", |s| {
        s.price.id = "price_sticker".into();
        s.price.amount = Some(100);
    });
    r.finished("evt_1", &i.id, &page, "sub_1");
    assert_eq!(r.status(&i.id), "awaiting_payment");
    assert!(r.proxy.calls().is_empty(), "no key for a sticker");
    assert_eq!(r.alerts_with("at a price that is none of the plans'"), 1);
}

// ---- Z47: money that was for something, and money that was not ---------------------------------

#[test]
fn late_and_repeated_events_of_an_instance_the_person_had_flag_nothing() {
    let r = rig();
    let (i, sub) = r.running("acme-shop");
    let page = r.page(&i.id);
    r.clock(T0 + 40 * DAY);
    r.delete(&i.id);
    assert_eq!(r.cancels(&sub), 1);
    r.clock(T0 + 41 * DAY);
    // The completion once more, and the invoice of the first and of the second month.
    r.finished("evt_1", &i.id, &page, &sub);
    r.invoice_paid("evt_2", &sub, T0 + 5);
    r.invoice_paid("evt_3", &sub, T0 + 31 * DAY);
    assert!(!r.refund_due(&i.id));
    assert_eq!(r.p.alerts(), Vec::<String>::new());
    assert_eq!(r.cancels(&sub), 1, "it is over: nothing to end again");
    // An open invoice of the ended subscription is paid by hand, two days after the end.
    r.clock(T0 + 42 * DAY);
    r.invoice_paid("evt_4", &sub, T0 + 42 * DAY);
    assert!(r.refund_due(&i.id));
    assert_eq!(
        r.alerts_with("money came for a subscription that was over"),
        1
    );
    r.invoice_paid("evt_5", &sub, T0 + 42 * DAY);
    assert_eq!(r.alerts_with("refund due"), 1, "said once");
    // And another one after that is new money.
    r.clock(T0 + 43 * DAY);
    r.invoice_paid("evt_6", &sub, T0 + 43 * DAY);
    assert_eq!(r.alerts_with("refund due"), 2);
}

#[test]
fn a_debit_that_arrives_after_the_deletion_is_flagged_when_its_money_comes() {
    let r = rig();
    let (i, _) = r.new_instance("acme-shop");
    let page = r.page(&i.id);
    r.stripe.finish(&page, "sub_1", false);
    r.finished("evt_1", &i.id, &page, "sub_1");
    r.delete(&i.id);
    assert_eq!(r.cancels("sub_1"), 1);
    assert!(!r.refund_due(&i.id), "nothing was paid yet");
    // The bank had sent the money already.
    r.clock(T0 + 3 * DAY);
    r.invoice_paid("evt_2", "sub_1", T0 + 3 * DAY);
    assert!(r.refund_due(&i.id));
    assert_eq!(r.alerts_with("refund due"), 1);
    assert!(r.fake.created.lock().unwrap().is_empty());
    assert!(r.proxy.calls().is_empty());
}

#[test]
fn a_renewal_between_the_deletion_and_the_end_of_the_subscription_is_flagged() {
    let r = rig();
    let (i, sub) = r.running("acme-shop");
    r.down(true);
    r.delete(&i.id);
    assert_eq!(r.text(&i.id, "billing_sync"), "cancel");
    // Stripe took another month before it could be told.
    r.clock(T0 + 2 * DAY);
    r.down(false);
    r.invoice_paid("evt_9", &sub, T0 + 2 * DAY);
    assert!(r.refund_due(&i.id));
    r.p.reconcile();
    assert_eq!(r.text(&i.id, "billing_sync"), "");
    assert_eq!(r.cancels(&sub), 1);
}

// ---- Z45: debts that grow old -------------------------------------------------------------------

#[test]
fn a_subscription_that_cannot_be_ended_is_said_out_loud_after_an_hour_and_once_for_each_debt() {
    let r = rig();
    let (i, _) = r.running("acme-shop");
    r.down(true);
    r.delete(&i.id);
    let said = || r.alerts_with("subscription waiting to be cancelled");
    r.clock(T0 + HOUR - 1);
    r.p.reconcile();
    assert_eq!(said(), 0);
    r.clock(T0 + HOUR);
    r.p.reconcile();
    r.clock(T0 + 5 * HOUR);
    r.p.reconcile();
    assert_eq!(said(), 1, "{:?}", r.p.alerts());
    r.down(false);
    r.p.reconcile();
    let f = r.record(&i.id);
    assert_eq!(
        (f["billing_sync"].clone(), f["billing_sync_since"].clone()),
        (json!(""), json!(0))
    );
    // Another instance, another debt.
    let (j, _) = r.running("beta-shop");
    r.down(true);
    r.delete(&j.id);
    r.clock(T0 + 7 * HOUR);
    r.p.reconcile();
    assert_eq!(said(), 2);
}

#[test]
fn debts_from_before_their_time_was_kept_start_to_count_when_they_are_seen() {
    let r = rig();
    let (i, _) = r.running("acme-shop");
    *r.proxy.fail.lock().unwrap() = vec![("update".into(), "proxy down".into())];
    r.down(true);
    r.p.patch(
        &i.id,
        &[
            ("ai_sync", J::from("update")),
            ("ai_sync_since", J::from(0u64)),
            ("billing_sync", J::from("cancel")),
        ],
    )
    .unwrap();
    r.p.reconcile_keys();
    let f = r.record(&i.id);
    assert_eq!(
        (f["ai_sync_since"].clone(), f["billing_sync_since"].clone()),
        (json!(T0), json!(T0))
    );
    assert_eq!(r.p.alerts(), Vec::<String>::new());
    r.clock(T0 + HOUR);
    r.p.reconcile_keys();
    r.p.reconcile_keys();
    assert_eq!(r.alerts_with("AI key of instance"), 1);
    assert_eq!(r.alerts_with("subscription waiting to be cancelled"), 1);
    assert!(
        !r.proxy
            .calls()
            .iter()
            .any(|c| matches!(c, ProxyCall::Delete(_)))
    );
}

// ---- a set-up that was cut off, and one that was given up ----------------------------------------

#[test]
fn an_instance_whose_payments_stopped_before_it_was_made_is_set_up_when_they_go_on() {
    let r = rig();
    let mut gate = r.fake.fail_with.lock().unwrap();
    let (i, _) = r.new_instance("acme-shop");
    let page = r.page(&i.id);
    r.stripe.finish(&page, "sub_1", true);
    r.finished("evt_1", &i.id, &page, "sub_1");
    while *r.fake.create_calls.lock().unwrap() == 0 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // The subscription is paused while the first attempt is on its way, and that attempt fails.
    let says = |event: &str, status: &str| {
        r.stripe.tell("sub_1", |s| s.status = status.into());
        r.deliver(
            event,
            "customer.subscription.updated",
            json!({"id": "sub_1"}),
        )
        .unwrap();
    };
    says("evt_2", "paused");
    *gate = Some("no capacity".into());
    drop(gate);
    r.wait(&i.id, "suspended");
    assert_eq!(r.text(&i.id, "url"), "");
    // It goes on and is paid: there is nothing to bring back, so the instance is made.
    r.fake.fail_with.lock().unwrap().take();
    says("evt_3", "active");
    r.wait(&i.id, "running");
    assert_eq!(r.text(&i.id, "url"), "https://acme-shop.fake.test");
    assert_eq!(r.proxy.live_keys().len(), 1);
    assert_eq!(r.p.alerts(), Vec::<String>::new());
    assert!(!r.refund_due(&i.id));
}

#[test]
fn a_set_up_that_is_still_under_way_when_the_payments_go_on_ends_with_an_open_key() {
    let r = rig();
    let gate = r.fake.fail_with.lock().unwrap();
    let (i, _) = r.new_instance("acme-shop");
    let page = r.page(&i.id);
    r.stripe.finish(&page, "sub_1", true);
    r.finished("evt_1", &i.id, &page, "sub_1");
    while *r.fake.create_calls.lock().unwrap() == 0 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // Paused and paid again, all while the first attempt is on its way.
    for (event, status) in [("evt_2", "paused"), ("evt_3", "active")] {
        r.stripe.tell("sub_1", |s| s.status = status.into());
        r.deliver(
            event,
            "customer.subscription.updated",
            json!({"id": "sub_1"}),
        )
        .unwrap();
    }
    drop(gate);
    r.wait(&i.id, "running");
    let last = r.proxy.calls().into_iter().rev().find(|c| {
        matches!(
            c,
            ProxyCall::Generate(_) | ProxyCall::Block(_) | ProxyCall::Unblock(_)
        )
    });
    assert!(
        matches!(last, Some(ProxyCall::Generate(_) | ProxyCall::Unblock(_))),
        "the key of a paid instance is open: {last:?}"
    );
    assert_eq!(r.proxy.live_keys().len(), 1);
}

#[test]
fn the_end_of_the_subscription_of_a_set_up_that_was_given_up_does_not_hide_the_refund() {
    let r = rig();
    *r.fake.fail_with.lock().unwrap() = Some("no capacity".into());
    let (i, _) = r.new_instance("acme-shop");
    let page = r.page(&i.id);
    r.stripe.finish(&page, "sub_1", true);
    r.finished("evt_1", &i.id, &page, "sub_1");
    r.wait(&i.id, "failed");
    // Stripe reports the end that the control plane asked for, and the payment, late.
    r.deliver(
        "evt_2",
        "customer.subscription.deleted",
        json!({"id": "sub_1"}),
    )
    .unwrap();
    r.invoice_paid("evt_3", "sub_1", T0);
    assert_eq!(r.status(&i.id), "failed");
    assert!(r.refund_due(&i.id));
    assert_eq!(r.text(&i.id, "error"), recovery::SETUP_FAILED_REFUNDED);
    assert_eq!(r.alerts_with("refund due"), 1, "{:?}", r.p.alerts());
}
