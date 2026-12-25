//! What the point of sale accepts as a sale: only sales, in the currency the prices are in.

use obop_commands::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_pkg::{Bundled, Installer, Marketplace};
use obop_storage::Fields;
use serde_json::{Value as J, json};
use std::sync::Arc;

struct Till {
    store: Store,
    d: Arc<Dispatcher>,
    session: String,
    hammer: String,
}

impl Till {
    fn call(&self, who: &Principal, cmd: &str, input: J) -> Result<J, String> {
        match self.d.call(
            Surface::Rest,
            who,
            &mut Vault::new(),
            cmd,
            &Value::from_json(&input),
        ) {
            Ok(r) => Ok(r.value.to_json()),
            Err(CallError::Handler(m)) => Err(m),
            Err(e) => Err(format!("{e:?}")),
        }
    }

    fn make(&self, who: &Principal, model: &str, input: J) -> String {
        let made = self
            .call(who, &format!("{model}.create"), input)
            .unwrap_or_else(|e| panic!("{model}: {e}"));
        made["id"].as_str().unwrap().to_string()
    }

    fn sale(&self) -> String {
        self.make(&cashier(), "pos_order", json!({"session_id": self.session}))
    }

    fn line(&self, order: &str, mut extra: J) -> Result<J, String> {
        extra["order_id"] = json!(order);
        extra["product_id"] = json!(self.hammer);
        self.call(&cashier(), "pos_order_line.create", extra)
    }

    fn record(&self, model: &str, id: &str) -> Fields {
        self.store.backend().get(model, id).unwrap().unwrap()
    }
}

fn admin() -> Principal {
    Principal::user("root", &[obop_commands::ADMIN_GROUP])
}

fn cashier() -> Principal {
    Principal::user("carl", &["pos.user", "product.user", "inventory.user"])
}

/// A till with an open session and a hammer of 25.00.
fn till() -> Till {
    let store = Store::new();
    let d = Arc::new(Dispatcher::new());
    base::register(&d, &store);
    product::register(&d, &store);
    let inst = Installer::new(
        store.clone(),
        &d,
        vec![base::module(), product::module()],
        Arc::new(Bundled),
    );
    for id in ["inventory", "pos"] {
        inst.install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    let mut t = Till {
        store,
        d,
        session: String::new(),
        hammer: String::new(),
    };
    let config = t.make(
        &admin(),
        "pos_config",
        json!({"name": "Counter", "default_opening_cash": 10_000}),
    );
    t.hammer = t.make(
        &admin(),
        "product",
        json!({"name": "Hammer", "list_price_minor": 2500}),
    );
    t.session = t.make(&cashier(), "pos_session", json!({"config_id": config}));
    t
}

#[test]
fn a_cashier_cannot_pay_money_out_as_a_sale_backwards() {
    let t = till();
    let order = t.sale();
    for (what, line) in [
        ("a negative quantity", json!({"quantity": -1})),
        ("a quantity of nothing", json!({"quantity": 0})),
        (
            "more than everything off",
            json!({"quantity": 1, "discount_bp": 20_000}),
        ),
        (
            "less than nothing off",
            json!({"quantity": 1, "discount_bp": -100}),
        ),
        (
            "a negative price",
            json!({"quantity": 1, "unit_price": -2500}),
        ),
    ] {
        let refused = t.line(&order, line);
        assert!(refused.is_err(), "{what} is taken: {refused:?}");
    }
    for amount in [-2500, 0] {
        let refused = t.call(
            &cashier(),
            "pos_payment.create",
            json!({"order_id": order, "method": "cash", "amount": amount}),
        );
        assert!(
            refused.is_err(),
            "a payment of {amount} is taken: {refused:?}"
        );
    }
    // A sale given away and a sale with a tenth off are still sales.
    let gift = t.sale();
    t.line(&gift, json!({"quantity": 1, "discount_bp": 10_000}))
        .unwrap();
    t.call(&cashier(), "pos_order.pay", json!({"id": gift}))
        .unwrap();
    let cheaper = t.sale();
    t.line(&cheaper, json!({"quantity": 1, "discount_bp": 1_000}))
        .unwrap();
    t.make(
        &cashier(),
        "pos_payment",
        json!({"order_id": cheaper, "method": "cash", "amount": 2250}),
    );
    t.call(&cashier(), "pos_order.pay", json!({"id": cheaper}))
        .unwrap();
    let sold = t.call(&cashier(), "pos_order.get", json!({"id": cheaper}));
    assert_eq!(sold.unwrap()["total"], 2250);
}

/// A draft made before the limits keeps its values; it is not paid.
#[test]
fn an_old_draft_that_sells_backwards_is_not_paid() {
    let t = till();
    let order = t.sale();
    let line = t.line(&order, json!({"quantity": 1})).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let old = |model: &str, id: &str, fields: J| {
        let fields = Fields::from_iter(fields.as_object().unwrap().clone());
        assert!(t.store.backend().update(model, id, &fields).unwrap());
    };
    old("pos_order_line", &line, json!({"quantity": -1}));
    let refused = t.call(&cashier(), "pos_order.pay", json!({"id": order}));
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.contains("cannot pay money out")),
        "{refused:?}"
    );
    assert_eq!(t.record("pos_order", &order)["state"], "draft");
}

#[test]
fn a_till_sells_in_the_currency_the_prices_are_in() {
    let t = till();
    let sek = t.call(
        &admin(),
        "pos_config.create",
        json!({"name": "Swedish counter", "currency": "SEK"}),
    );
    assert!(sek.is_err(), "a till in another currency is made: {sek:?}");
    let order = t.sale();
    t.line(&order, json!({"quantity": 1})).unwrap();
    let paid = t.make(
        &cashier(),
        "pos_payment",
        json!({"order_id": order, "method": "cash", "amount": 2500}),
    );
    for (model, id) in [
        ("pos_session", t.session.as_str()),
        ("pos_order", order.as_str()),
        ("pos_payment", paid.as_str()),
    ] {
        assert_eq!(t.record(model, id)["currency"], "EUR", "{model}");
    }
}
