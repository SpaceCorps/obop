//! A subscription's amount is per billing period of its plan, so what the board adds up is the
//! amount brought to one month (M178, U074).

use obop_commands::{Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_pkg::{Bundled, Installer, Marketplace};
use serde_json::{Value as J, json};
use std::sync::Arc;

struct Subs {
    d: Arc<Dispatcher>,
}

impl Subs {
    fn call(&self, cmd: &str, input: J) -> J {
        let who = Principal::user(
            "sam",
            &["subscriptions.user", "subscriptions.manager", "base.user"],
        );
        self.d
            .call(
                Surface::Rest,
                &who,
                &mut Vault::new(),
                cmd,
                &Value::from_json(&input),
            )
            .unwrap_or_else(|e| panic!("{cmd}: {e:?}"))
            .value
            .to_json()
    }

    fn make(&self, model: &str, input: J) -> String {
        self.call(&format!("{model}.create"), input)["id"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

fn subs() -> Subs {
    let store = Store::new();
    let d = Arc::new(Dispatcher::new());
    base::register(&d, &store);
    let inst = Installer::new(store.clone(), &d, vec![base::module()], Arc::new(Bundled));
    inst.install(
        &Bundled.fetch("subscriptions").unwrap(),
        "marketplace",
        "test",
    )
    .unwrap();
    Subs { d }
}

#[test]
fn the_board_adds_up_what_each_subscription_comes_to_in_a_month() {
    let s = subs();
    let customer = s.make("party", json!({"name": "Klara Brandt"}));
    let mut monthly_total = 0;
    for (interval, price, monthly) in [
        ("monthly", 10_000, 10_000),
        ("quarterly", 30_000, 10_000),
        ("yearly", 120_000, 10_000),
    ] {
        let plan = s.make(
            "subscriptions_plan",
            json!({"name": interval, "interval": interval, "price": price}),
        );
        let id = s.make(
            "subscriptions_subscription",
            json!({"customer_id": customer, "plan_id": plan}),
        );
        let got = s.call("subscriptions_subscription.get", json!({"id": id}));
        assert_eq!(got["interval"], interval, "{got}");
        assert_eq!(got["recurring_amount"], price, "{got}");
        assert_eq!(got["monthly_amount"], monthly, "{got}");
        monthly_total += got["monthly_amount"].as_i64().unwrap();
    }
    assert_eq!(monthly_total, 30_000);

    let who = Principal::user("sam", &["subscriptions.user"]);
    let model =
        s.d.meta(Surface::Rest, &who)
            .into_iter()
            .flat_map(|m| m.models)
            .find(|m| m.name == "subscriptions_subscription")
            .unwrap();
    let ui = model.ui.expect("a board");
    assert_eq!(ui.card_sum.as_deref(), Some("monthly_amount"));
    assert_eq!(
        ui.report.as_ref().and_then(|r| r.measure.as_deref()),
        Some("monthly_amount")
    );
}
