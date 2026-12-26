//! What the control plane counts (D116): each number moves when the thing it counts happens and
//! at no other time, nothing in it names anybody, and the alert rules that are shipped with it use
//! series and words it really has.

use super::*;
use billing::FakeStripe;
use llmproxy::FakeProxy;
use obop_http::plane_counts::{self, PlaneGauges};
use obop_storage::testing::Flaky;
use provision::Fake;
use recovery::RetryPolicy;
use watch::Comparison;

const T0: u64 = 1_900_000_000;
const RULES: &str = include_str!("../../../../deploy/control-plane.rules.yml");
const GUIDE: &str = include_str!("../../../../../docs/DEPLOY.md");

fn platform_on(backend: Arc<dyn Backend>) -> (Arc<Platform>, Arc<Fake>) {
    let fake = Arc::new(Fake::default());
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        fake.clone(),
    );
    p.set_retry_policy(RetryPolicy::instant());
    p.set_clock(T0);
    (p, fake)
}

fn platform() -> (Arc<Platform>, Arc<Fake>) {
    platform_on(obop_storage::open("memory:").unwrap())
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..3000 {
        if f() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("never happened: {what}");
}

/// A webhook with a signature that holds, or with none of its own.
fn send(p: &Arc<Platform>, body: &str, signed: bool) {
    let sig = if signed {
        FakeStripe::signed(body, now())
    } else {
        "t=1,v1=00".into()
    };
    let _ = p.stripe_webhook(
        &|n| (n == "stripe-signature").then(|| sig.clone()),
        body.as_bytes(),
    );
}

fn paid(event: &str, instance: &str) -> String {
    json!({"id": event, "type": "checkout.session.completed", "data": {"object": {
        "client_reference_id": instance, "customer": "cus_1", "subscription": "sub_1",
        "mode": "subscription", "payment_status": "paid"}}})
    .to_string()
}

/// The webhook results that are not 0, in the order they are served.
fn webhooks(p: &Platform) -> Vec<(&'static str, u64)> {
    p.counts()
        .webhooks
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// The gauge of one status.
fn at_status(g: &PlaneGauges, status: &str) -> u64 {
    g.instances.iter().find(|(s, _)| *s == status).unwrap().1
}

fn add(p: &Platform, id: &str, fields: &[(&str, J)]) {
    let mut f = Fields::new();
    for (k, v) in fields {
        f.insert((*k).into(), v.clone());
    }
    p.backend.insert(TABLE, id, &f).unwrap();
}

#[test]
fn every_webhook_is_counted_by_what_became_of_it() {
    let (flaky, backend) = Flaky::memory();
    let (p, _) = platform_on(backend);
    // Every word is served from the start: a series that appears with its first event has no
    // rise that an alert could see.
    let words: Vec<&str> = p.counts().webhooks.iter().map(|(w, _)| *w).collect();
    assert_eq!(
        words,
        [
            "applied",
            "ignored",
            "repeated",
            "unmatched",
            "wrong_mode",
            "bad_signature",
            "malformed",
            "unavailable",
            "failed",
            "not_set_up",
            "unsigned"
        ]
    );
    assert!(webhooks(&p).is_empty());
    send(&p, "{}", true);
    assert_eq!(webhooks(&p), [("not_set_up", 1)], "no Stripe settings");
    p.set_billing(Some(Arc::new(FakeStripe::new())));
    p.set_llmproxy(Some(Arc::new(FakeProxy::default())));
    let tok = p
        .signup("ada@example.test", "correct horse battery")
        .unwrap();
    let (i, _) = p
        .create_instance_with(&tok, "acme-shop", "solo", 2, true)
        .unwrap();
    // One event through each way out, and the number that moves is its own and no other.
    let mut seen = p.counts().webhooks;
    let mut moved = |what: &str, by: &str| {
        let now = p.counts().webhooks;
        let diff: Vec<(&str, u64)> = now
            .iter()
            .zip(&seen)
            .filter(|(a, b)| a.1 != b.1)
            .map(|(a, b)| (a.0, a.1 - b.1))
            .collect();
        assert_eq!(diff, [(by, 1)], "{what}");
        seen = now;
    };
    let event = paid("evt_paid", &i.id);
    send(&p, &event, false);
    moved("a signature that does not hold", "bad_signature");
    // Anybody can send this one, so it is told apart from what a wrong secret looks like.
    assert!(p.stripe_webhook(&|_| None, event.as_bytes()).is_err());
    moved("a request with no signature", "unsigned");
    send(&p, "not json", true);
    moved("a body that is no event", "malformed");
    flaky.fail_gets_of("connector_seen", "the store did not answer");
    send(&p, &event, true);
    moved(
        "a store that cannot say whether it was applied",
        "unavailable",
    );
    flaky.fail_gets_of(TABLE, "no such table");
    send(&p, &event, true);
    moved("a change that could not be made", "failed");
    flaky.allow_models();
    send(&p, &event, true);
    moved("the payment", "applied");
    send(&p, &event, true);
    moved("the payment again", "repeated");
    send(&p, &paid("evt_stranger", "nobody"), true);
    moved("a payment for an instance nobody knows", "unmatched");
    send(
        &p,
        &json!({"id": "evt_live", "type": "invoice.paid", "livemode": true}).to_string(),
        true,
    );
    moved("a live event for a test key", "wrong_mode");
    send(
        &p,
        &json!({"id": "evt_other", "type": "customer.created"}).to_string(),
        true,
    );
    moved("an event of a type obop does not use", "ignored");
    until("the set-up ends", || !p.is_active(&i.id));
}

#[test]
fn a_stranger_without_a_signature_is_no_sign_that_stripe_is_not_set_up() {
    let (p, _) = platform();
    assert!(p.stripe_webhook(&|_| None, b"{}").is_err());
    assert_eq!(webhooks(&p), [("unsigned", 1)]);
}

#[test]
fn a_set_up_that_is_given_up_is_counted_once_and_by_whether_it_was_paid_for() {
    let (p, fake) = platform();
    let stripe = Arc::new(FakeStripe::new());
    p.set_billing(Some(stripe));
    let tok = p
        .signup("ada@example.test", "correct horse battery")
        .unwrap();
    let failed = |p: &Platform| p.counts().setups_failed;
    let attempts = |p: &Platform| p.counts().setup_attempts_failed;
    assert_eq!(failed(&p), [("yes", 0), ("no", 0)]);
    // Two failures that a later attempt makes good are no failed set-up.
    fake.fail_next(2, "no capacity");
    let (i, _) = p
        .create_instance_with(&tok, "acme-shop", "business", 2, true)
        .unwrap();
    send(&p, &paid("evt_1", &i.id), true);
    until("running", || {
        p.get(&tok, &i.id).unwrap().status == "running"
    });
    assert_eq!(failed(&p), [("yes", 0), ("no", 0)]);
    assert_eq!(attempts(&p), [("yes", 2), ("no", 0)], "each is counted");
    // Six in a row end it: one set-up, whatever it took.
    fake.fail_next(6, "no capacity");
    let (i, _) = p
        .create_instance_with(&tok, "acme-second", "business", 2, true)
        .unwrap();
    send(&p, &paid("evt_2", &i.id), true);
    until("failed", || p.get(&tok, &i.id).unwrap().status == "failed");
    until("the count", || failed(&p)[0].1 > 0);
    assert_eq!(failed(&p), [("yes", 1), ("no", 0)]);
    assert_eq!(attempts(&p), [("yes", 8), ("no", 0)]);
    let about = |word: &str| {
        let all = p.counts().alerts;
        all.iter().find(|(w, _)| *w == word).unwrap().1
    };
    until("the alert", || about("paid_setup_failed") == 1);
    assert_eq!(p.counts().alerts.iter().map(|(_, n)| n).sum::<u64>(), 1);
    // One that nobody pays for fails at once, and is told apart.
    fake.fail_next(1, "no capacity");
    let (i, _) = p
        .create_instance_with(&tok, "acme-third", "business", 2, false)
        .unwrap();
    until("failed", || p.get(&tok, &i.id).unwrap().status == "failed");
    until("the count", || failed(&p)[1].1 > 0);
    assert_eq!(failed(&p), [("yes", 1), ("no", 1)]);
    assert_eq!(attempts(&p), [("yes", 8), ("no", 1)]);
}

#[test]
fn every_alert_line_has_a_word_it_is_counted_under() {
    // `Platform::alert` counts by the sentence it is given; one that is not in the list would be
    // counted nowhere, and no rule would see it.
    let words: std::collections::BTreeSet<&str> =
        alerts::told::COUNTED.iter().map(|(_, w)| *w).collect();
    assert_eq!(words.len(), alerts::told::COUNTED.len());
    let sources = [
        include_str!("lib.rs"),
        include_str!("recovery.rs"),
        include_str!("keys.rs"),
        include_str!("strays.rs"),
        include_str!("pay.rs"),
        include_str!("settle.rs"),
        include_str!("prices.rs"),
        include_str!("subscribe.rs"),
        include_str!("trial.rs"),
        include_str!("account_end.rs"),
    ];
    // The ones the operator's address is told without an alert line.
    let told_only = ["STARTED", "WEBHOOK_REFUSED", "WEBHOOK_NOT_APPLIED"];
    let mut calls = 0;
    for source in sources {
        for name in source.split("told::").skip(1) {
            let end = name.find(|c: char| !c.is_ascii_uppercase() && c != '_');
            let name = &name[..end.unwrap_or(name.len())];
            if name.is_empty() || told_only.contains(&name) {
                continue;
            }
            let listed = include_str!("alerts.rs").contains(&format!("({name}, \""));
            assert!(listed, "{name} is not in told::COUNTED");
            calls += 1;
        }
    }
    // Every file that writes an alert line is one of those above.
    for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
        let path = f.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if !name.ends_with(".rs") || name.ends_with("_tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("\r\n", "\n");
        let writes = text.contains("self.alert(") || text.contains(".alert_once(");
        assert!(
            !writes || sources.iter().any(|s| s.replace("\r\n", "\n") == text),
            "{name} writes alert lines and is not looked at here"
        );
    }
    assert!(calls >= 20, "{calls}");
}

#[test]
fn a_sign_up_that_the_limit_refuses_is_counted_and_no_other() {
    let (p, _) = platform();
    p.set_signup_limit(2);
    for n in 0..2 {
        assert!(p.signup_allowed("203.0.113.9").is_ok(), "sign-up {n}");
    }
    assert_eq!(p.counts().signups_refused, 0);
    assert!(p.signup_allowed("203.0.113.9").is_err());
    assert!(p.signup_allowed("203.0.113.9").is_err());
    assert_eq!(p.counts().signups_refused, 2);
    assert!(p.signup_allowed("203.0.113.10").is_ok());
    assert_eq!(p.counts().signups_refused, 2, "another address is let in");
}

#[test]
fn the_gauges_say_what_the_records_say() {
    let (p, _) = platform();
    let g = p.gauges().unwrap();
    assert!(g.instances.iter().all(|(_, n)| *n == 0));
    assert_eq!((g.key_changes_waiting, g.key_change_oldest_age), (0, 0));
    assert_eq!(g.trial_places, None, "no trial is offered");
    p.set_trial(Some(trial::TrialPolicy {
        days: 14,
        max_instances: 5,
        per_account_per_day: 5,
    }));
    let st = |s: &str| ("status", J::from(s));
    let trial = || ("plan", J::from("trial"));
    add(&p, "a", &[st("running")]);
    add(&p, "b", &[st("running"), trial()]);
    add(&p, "c", &[st("provisioning"), trial()]);
    // A trial whose set-up failed holds no place; one whose deletion failed still does.
    add(&p, "d", &[st("failed"), trial(), ("url", J::from(""))]);
    add(
        &p,
        "e",
        &[st("failed"), trial(), ("url", J::from("https://e.test"))],
    );
    add(
        &p,
        "f",
        &[
            st("suspended"),
            ("ai_sync", J::from("block")),
            ("ai_sync_since", J::from(T0 - 500)),
        ],
    );
    // A deleted instance is no instance, and the key it still owes counts.
    add(
        &p,
        "g",
        &[
            st("deleted"),
            ("ai_sync", J::from("delete")),
            ("ai_sync_since", J::from(T0 - 7300)),
        ],
    );
    // A debt from before the time was kept has no age.
    add(&p, "h", &[st("past_due"), ("ai_sync", J::from("update"))]);
    add(&p, "i", &[st("something new")]);
    // Two subscriptions still have to be ended, and one of the instances is gone already.
    p.patch("f", &[("billing_sync", J::from("cancel"))])
        .unwrap();
    p.patch("g", &[("billing_sync", J::from("cancel"))])
        .unwrap();
    p.patch("h", &[("billing_sync", J::from(""))]).unwrap();
    let g = p.gauges().unwrap();
    assert_eq!(g.subscription_ends_waiting, 2);
    for (status, n) in [
        ("awaiting_payment", 0),
        ("provisioning", 1),
        ("running", 2),
        ("past_due", 1),
        ("suspended", 1),
        ("failed", 2),
        ("deleting", 0),
        ("other", 1),
    ] {
        assert_eq!(at_status(&g, status), n, "{status}");
    }
    assert_eq!(g.instances.len(), 8);
    assert_eq!((g.key_changes_waiting, g.key_change_oldest_age), (3, 7300));
    assert_eq!(g.trial_places, Some((3, 5)));
}

#[test]
fn the_age_of_a_comparison_counts_from_its_last_success_or_else_from_its_first_try() {
    let backend = obop_storage::open("memory:").unwrap();
    let (p, _) = platform_on(backend.clone());
    let age = |p: &Platform| p.gauges().unwrap().comparisons;
    let found = |p: &Platform| p.gauges().unwrap().differences;
    assert!(age(&p).is_empty(), "nothing is compared here");
    p.comparison_tried(Comparison::Services);
    p.set_clock(T0 + 100);
    p.comparison_tried(Comparison::Services);
    assert_eq!(age(&p), [("services", 100)], "it has never succeeded");
    assert!(found(&p).is_empty(), "and so has found nothing out");
    p.comparison_done(Comparison::Services, 2);
    p.set_clock(T0 + 130);
    p.comparison_tried(Comparison::Services);
    assert_eq!(age(&p), [("services", 30)], "a try is no success");
    // Another process, or this one after a restart, knows it too.
    let (other, _) = platform_on(backend);
    other.set_clock(T0 + 160);
    assert_eq!(age(&other), [("services", 60)]);
    assert_eq!(found(&other), [("services", 2)]);
    other.comparison_done(Comparison::Services, 0);
    assert_eq!(found(&p), [("services", 0)]);
}

#[test]
fn a_store_that_does_not_answer_gives_no_gauges_and_no_wrong_ones() {
    let (flaky, backend) = Flaky::memory();
    let (p, _) = platform_on(backend);
    add(&p, "a", &[("status", J::from("running"))]);
    flaky.refuse_model(TABLE, obop_storage::testing::Mode::Reads);
    assert_eq!(p.gauges(), None);
    flaky.allow_models();
    assert_eq!(at_status(&p.gauges().unwrap(), "running"), 1);
}

/// Everything `/metrics` can say about a control plane that offers the trial, sells plans and
/// compares, with one instance on it.
fn everything() -> (Arc<Platform>, String, Instance) {
    let (p, _) = platform();
    p.set_billing(Some(Arc::new(FakeStripe::new())));
    p.set_trial(Some(trial::TrialPolicy {
        days: 14,
        max_instances: 5,
        per_account_per_day: 5,
    }));
    for c in Comparison::ALL {
        p.comparison_done(c, 0);
    }
    let tok = p
        .signup("ada.lovelace@example.test", "correct horse battery")
        .unwrap();
    let (i, _) = p
        .create_instance_with(&tok, "Acme Shop", "trial", 2, true)
        .unwrap();
    until("running", || {
        p.get(&tok, &i.id).unwrap().status == "running"
    });
    let text = plane_counts::text(Some(&p.counts()), p.gauges().as_ref());
    (p, text, i)
}

#[test]
fn no_name_no_address_and_no_id_is_in_the_numbers() {
    let (_p, text, i) = everything();
    assert!(
        text.contains("obop_platform_instances{status=\"running\"} 1"),
        "{text}"
    );
    for personal in ["ada", "lovelace", "example.test", "acme", "Acme", &i.id] {
        assert!(!text.contains(personal), "{personal} is in:\n{text}");
    }
    // Whatever the records say, a status is one of the words of the code.
    let (p, _) = platform();
    add(&p, "x", &[("status", J::from("ada@example.test"))]);
    let text = plane_counts::text(None, p.gauges().as_ref());
    assert!(!text.contains("ada"), "{text}");
    assert!(text.contains("{status=\"other\"} 1"), "{text}");
}

/// The rules of the file: the name of the alert and its text.
fn rules() -> Vec<(&'static str, &'static str)> {
    RULES
        .split("- alert: ")
        .skip(1)
        .map(|r| r.split_once('\n').unwrap())
        .map(|(name, rest)| (name.trim(), rest))
        .collect()
}

/// The words of `s` that name a series of obop, each with what follows it.
fn series_in(s: &str) -> Vec<(&str, &str)> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    s.match_indices("obop_")
        .filter(|(at, _)| !s[..*at].ends_with(word))
        .map(|(at, _)| {
            let end = s[at..].find(|c| !word(c)).map_or(s.len(), |n| at + n);
            (&s[at..end], &s[end..])
        })
        .collect()
}

#[test]
fn the_alert_rules_use_only_series_and_words_that_are_served() {
    let (_p, served, _) = everything();
    let rules = rules();
    assert!(rules.len() >= 10, "{}", rules.len());
    let mut used = std::collections::BTreeSet::new();
    for (name, rule) in &rules {
        let expr = rule
            .split_once("expr:")
            .unwrap()
            .1
            .split("labels:")
            .next()
            .unwrap();
        for (series, rest) in series_in(expr) {
            // Every selector names the job: two control planes in one monitoring system are not
            // added together, and an instance that is scraped as well is not taken for one.
            let m = rest.strip_prefix("{job=\"obop-control-plane\"");
            let m = m.unwrap_or_else(|| panic!("{name}: {series} is asked for without the job"));
            // The two series of these rules that every process has (`ops.rs`).
            if series == "obop_db_up" || series == "obop_http_requests_total" {
                continue;
            }
            assert!(
                served.contains(&format!("# TYPE {series} ")),
                "{name}: the control plane has no series {series}"
            );
            used.insert(series);
            // A word that is asked for is one that is served: a typing error would make a rule
            // that never fires.
            let Some((label, words)) = m[..m.find('}').unwrap()]
                .strip_prefix(',')
                .and_then(|l| l.split_once('='))
            else {
                continue;
            };
            for w in words.trim_start_matches('~').trim_matches('"').split('|') {
                assert!(
                    served.contains(&format!("{series}{{{label}=\"{w}\"}}")),
                    "{name}: {series} has no {label} {w}"
                );
            }
        }
        assert!(
            rule.contains("severity: critical") || rule.contains("severity: warning"),
            "{name}"
        );
        assert!(rule.contains("summary: "), "{name}");
    }
    // And the other way round: a number that no rule looks at is there for a reason.
    for l in served.lines().filter_map(|l| l.strip_prefix("# TYPE ")) {
        let series = l.split(' ').next().unwrap();
        assert!(
            used.contains(series) || series == "obop_platform_key_changes_waiting",
            "no rule uses {series}"
        );
    }
}

#[test]
fn the_guide_says_what_every_series_and_every_alert_means() {
    let guide = GUIDE.replace("\r\n", "\n");
    let part = guide
        .split("\n## Watching the control plane")
        .nth(1)
        .expect("the section of the guide")
        .split("\n## ")
        .next()
        .unwrap();
    let (_p, served, _) = everything();
    for l in served.lines().filter_map(|l| l.strip_prefix("# TYPE ")) {
        let series = l.split(' ').next().unwrap();
        assert!(part.contains(&format!("`{series}")), "{series}");
    }
    // One row for each rule, with a meaning and a thing to do, and no row for a rule that is gone.
    let rows: Vec<&str> = part
        .lines()
        .filter_map(|l| l.strip_prefix("| `ObopPlatform"))
        .collect();
    let named: Vec<String> = rows
        .iter()
        .map(|r| format!("ObopPlatform{}", r.split('`').next().unwrap()))
        .collect();
    let have: Vec<&str> = rules().iter().map(|(n, _)| *n).collect();
    assert_eq!(
        named, have,
        "the table of the guide, in the order of the file"
    );
    for r in rows {
        let cells: Vec<&str> = r.split('|').map(str::trim).collect();
        assert!(
            cells[1].len() > 30 && cells[2].len() > 30,
            "a meaning and a thing to do: {r}"
        );
    }
}
