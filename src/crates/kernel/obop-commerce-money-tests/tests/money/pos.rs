//! What the point of sale accepts as a sale: only sales, in the currency the prices are in.

use obop_commands::{CallError, Dispatcher, Principal, Store, Surface, Value, Vault};
use obop_pkg::{Bundled, Installer, Marketplace};
use obop_storage::Fields;
use serde_json::{Value as J, json};
use std::sync::Arc;

struct Till {
    store: Store,
    d: Arc<Dispatcher>,
    config: String,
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

    fn read(&self, model: &str, id: &str) -> J {
        self.call(&cashier(), &format!("{model}.get"), json!({"id": id}))
            .unwrap_or_else(|e| panic!("{model}.get: {e}"))
    }

    /// A paid cash sale of `quantity` hammers in the session.
    fn sold(&self, quantity: i64) -> String {
        let order = self.sale();
        self.line(&order, json!({"quantity": quantity})).unwrap();
        self.make(
            &cashier(),
            "pos_payment",
            json!({"order_id": order, "method": "cash", "amount": 2500 * quantity}),
        );
        self.call(&cashier(), "pos_order.pay", json!({"id": order}))
            .unwrap();
        order
    }

    fn open(&self, config: &str) -> Result<J, String> {
        self.call(
            &cashier(),
            "pos_session.create",
            json!({"config_id": config}),
        )
    }

    /// Close `session` with the drawer counted as expected, so no note is needed.
    fn close(&self, session: &str) -> Result<J, String> {
        let expected = self.read("pos_session", session)["expected_cash"]
            .as_i64()
            .unwrap();
        self.call(
            &manager(),
            "pos_session.update",
            json!({"id": session, "closing_cash": expected, "state": "closed"}),
        )
    }

    fn proposal(&self) -> J {
        self.call(
            &cashier(),
            "pos_opening.propose",
            json!({"config": self.config}),
        )
        .unwrap()
    }
}

fn admin() -> Principal {
    Principal::user("root", &[obop_commands::ADMIN_GROUP])
}

fn cashier() -> Principal {
    Principal::user("carl", &["pos.user", "product.user", "inventory.user"])
}

fn manager() -> Principal {
    Principal::user(
        "mia",
        &["pos.user", "pos.manager", "product.user", "inventory.user"],
    )
}

/// A till with an open session and a hammer of 25.00.
fn till() -> Till {
    till_of(&Bundled.fetch("pos").unwrap(), "marketplace").0
}

/// The same with the point of sale package `pos`.
fn till_of(pos: &str, source: &str) -> (Till, Arc<Installer>) {
    let store = Store::new();
    let d = Arc::new(Dispatcher::new());
    base::register(&d, &store);
    product::register(&d, &store);
    obop_finance::register(&d, &store);
    let inst = Installer::new(
        store.clone(),
        &d,
        vec![base::module(), product::module()],
        Arc::new(Bundled),
    );
    inst.install(&Bundled.fetch("inventory").unwrap(), "marketplace", "test")
        .unwrap_or_else(|e| panic!("inventory: {e}"));
    inst.install(pos, source, "test")
        .unwrap_or_else(|e| panic!("pos: {e}"));
    let mut t = Till {
        store,
        d,
        config: String::new(),
        session: String::new(),
        hammer: String::new(),
    };
    t.config = t.make(
        &admin(),
        "pos_config",
        json!({"name": "Counter", "default_opening_cash": 10_000}),
    );
    t.hammer = t.make(
        &admin(),
        "product",
        json!({"name": "Hammer", "list_price_minor": 2500}),
    );
    t.session = t.make(&cashier(), "pos_session", json!({"config_id": t.config}));
    (t, inst)
}

/// Tax typed by hand before the point of sale computed it stays on its sale.
#[test]
fn an_upgraded_till_keeps_the_tax_typed_on_its_old_sales() {
    let (t, inst) = till_of(include_str!("fixtures/pos-0.7.3.toml"), "upload");
    let order = t.make(
        &cashier(),
        "pos_order",
        json!({"session_id": t.session, "tax_total": 500}),
    );
    t.line(&order, json!({"quantity": 1})).unwrap();
    inst.update_outcome("pos", "test")
        .unwrap_or_else(|e| panic!("upgrade: {e}"));
    let old = t.read("pos_order", &order);
    assert_eq!(
        (&old["tax_total"], &old["entered_tax_total"]),
        (&json!(500), &json!(500))
    );
}

/// The upgrade writes no currency into sales made before. A till of then may hold euros that only
/// the server gave it, while its prices were typed and shown in the currency chosen under
/// Customize, and nobody can correct the field on a sale. A session opened afterwards takes the
/// currency of its till.
#[test]
fn an_upgrade_writes_no_currency_into_sales_made_before() {
    let (t, inst) = till_of(include_str!("fixtures/pos-0.7.3.toml"), "upload");
    let order = t.sale();
    t.line(&order, json!({"quantity": 1})).unwrap();
    let payment = t.make(
        &cashier(),
        "pos_payment",
        json!({"order_id": order, "method": "cash", "amount": 2500}),
    );
    t.call(&cashier(), "pos_order.pay", json!({"id": order}))
        .unwrap();
    assert_eq!(t.record("pos_config", &t.config)["currency"], "EUR");
    inst.update_outcome("pos", "test")
        .unwrap_or_else(|e| panic!("upgrade: {e}"));
    for (model, id) in [
        ("pos_session", t.session.as_str()),
        ("pos_order", order.as_str()),
        ("pos_payment", payment.as_str()),
    ] {
        assert_eq!(t.record(model, id).get("currency"), None, "{model}");
    }
    t.close(&t.session)
        .unwrap_or_else(|e| panic!("close: {e}"));
    let next = t.open(&t.config).unwrap_or_else(|e| panic!("open: {e}"));
    assert_eq!(next["currency"], "EUR");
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
fn a_till_has_one_open_session_at_a_time() {
    let t = till();
    let refused = t.open(&t.config);
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.contains("already has an open session")),
        "{refused:?}"
    );
    let other = t.make(
        &admin(),
        "pos_config",
        json!({"name": "Bar", "default_opening_cash": 0}),
    );
    t.open(&other).unwrap();

    // A bulk create holds to the same rule: the till of the open session, and two rows of one
    // till.
    for rows in [
        json!({"rows": [{"config_id": t.config}]}),
        json!({"csv": format!("config_id\n{}\n", other)}),
    ] {
        let refused = t.call(&cashier(), "pos_session.bulk_create", rows);
        assert!(
            refused
                .as_ref()
                .is_err_and(|e| e.contains("already has an open session")),
            "{refused:?}"
        );
    }
    let third = t.make(
        &admin(),
        "pos_config",
        json!({"name": "Kiosk", "default_opening_cash": 0}),
    );
    let twice = t.call(
        &cashier(),
        "pos_session.bulk_create",
        json!({"rows": [{"config_id": third}, {"config_id": third}]}),
    );
    assert!(
        twice.as_ref().is_err_and(|e| e.contains("in one row only")),
        "{twice:?}"
    );
    // A retried call with the same key gets its first answer back.
    let once = json!({"rows": [{"config_id": third}], "idempotency_key": "shift-1"});
    let first = t
        .call(&cashier(), "pos_session.bulk_create", once.clone())
        .unwrap();
    let again = t.call(&cashier(), "pos_session.bulk_create", once).unwrap();
    assert_eq!(first["ids"], again["ids"]);

    // Once it is closed the till opens again.
    t.close(&t.session).unwrap();
    t.open(&t.config).unwrap();
}

#[test]
fn the_opening_cash_is_never_taken_from_an_older_count() {
    let t = till();
    t.sold(2);
    t.close(&t.session).unwrap();
    assert_eq!(t.proposal()["opening_cash"], 15_000);
    assert_eq!(t.proposal()["source"], "last_close");

    // The next shift closes without a count: the drawer is not known to hold 150.00 any more.
    let second = t.open(&t.config).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    t.call(&manager(), "pos_session.close", json!({"id": second}))
        .unwrap();
    let proposal = t.proposal();
    assert_eq!(proposal["opening_cash"], 10_000, "{proposal}");
    assert_eq!(proposal["source"], "till_default");
    let third = t.open(&t.config).unwrap();
    assert_eq!(third["opening_cash"], 10_000);
}

#[test]
fn a_session_closes_only_when_its_sales_are_finished() {
    let t = till();
    let left = t.sale();
    let refused = t.close(&t.session);
    assert!(
        refused.as_ref().is_err_and(|e| e.contains("not finished")),
        "{refused:?}"
    );
    assert_eq!(t.record("pos_session", &t.session)["state"], "open");
    t.call(&cashier(), "pos_order.cancel", json!({"id": left}))
        .unwrap();
    t.close(&t.session).unwrap();
}

/// A draft left in a session that was closed before this rule is not paid: its cash would be in
/// no drawer.
#[test]
fn a_sale_of_a_closed_session_is_not_paid() {
    let t = till();
    let order = t.sale();
    t.line(&order, json!({"quantity": 1})).unwrap();
    t.make(
        &cashier(),
        "pos_payment",
        json!({"order_id": order, "method": "cash", "amount": 2500}),
    );
    let closed = Fields::from_iter(json!({"state": "closed"}).as_object().unwrap().clone());
    assert!(
        t.store
            .backend()
            .update("pos_session", &t.session, &closed)
            .unwrap()
    );
    for (command, input) in [
        ("pos_order.pay", json!({"id": order})),
        ("pos_order.update", json!({"id": order, "state": "paid"})),
    ] {
        let refused = t.call(&cashier(), command, input);
        assert!(
            refused
                .as_ref()
                .is_err_and(|e| e.contains("session of this sale is closed")),
            "{command}: {refused:?}"
        );
    }
    assert_eq!(t.record("pos_order", &order)["state"], "draft");
    t.call(&cashier(), "pos_order.cancel", json!({"id": order}))
        .unwrap();
}

#[test]
fn the_tax_of_a_sale_follows_its_lines() {
    let t = till();
    // The till of the session has no rate yet: the sale's tax is not known, not zero.
    let plain = t.sale();
    t.line(&plain, json!({"quantity": 1})).unwrap();
    assert_eq!(t.read("pos_order", &plain)["tax_total"], J::Null);
    t.call(&cashier(), "pos_order.cancel", json!({"id": plain}))
        .unwrap();

    t.call(
        &manager(),
        "pos_config.update",
        json!({"id": t.config, "tax_rate_bp": 2500}),
    )
    .unwrap();
    t.close(&t.session).unwrap();
    let session = t.open(&t.config).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let order = t.make(&cashier(), "pos_order", json!({"session_id": session}));
    let line = t.line(&order, json!({"quantity": 1})).unwrap();
    let line = t.read("pos_order_line", line["id"].as_str().unwrap());
    assert_eq!(
        (&line["tax_rate_bp"], &line["tax"]),
        (&json!(2500), &json!(500))
    );
    assert_eq!(t.read("pos_order", &order)["tax_total"], 500);
    // Another line at its own rate; the total follows.
    t.line(&order, json!({"quantity": 2, "tax_rate_bp": 600}))
        .unwrap();
    assert_eq!(t.read("pos_order", &order)["tax_total"], 500 + 283);
    let typed = t.call(
        &cashier(),
        "pos_order.update",
        json!({"id": order, "tax_total": 1}),
    );
    assert!(typed.is_err(), "the tax is typed over: {typed:?}");
}

/// The stock of a refunded sale comes back as a draft receipt the warehouse decides on, and
/// every move says which sale it is of.
#[test]
fn a_refunded_sale_brings_its_goods_back() {
    let t = till();
    let warehouse = t.make(
        &admin(),
        "inventory_warehouse",
        json!({"name": "Main", "code": "MAIN"}),
    );
    let store = t.make(
        &admin(),
        "inventory_location",
        json!({"name": "Shop floor", "warehouse_id": warehouse, "kind": "internal"}),
    );
    t.call(
        &manager(),
        "pos_config.update",
        json!({"id": t.config, "stock_location_id": store}),
    )
    .unwrap();
    t.close(&t.session).unwrap();
    let session = t.open(&t.config).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let order = t.make(&cashier(), "pos_order", json!({"session_id": session}));
    t.line(&order, json!({"quantity": 3})).unwrap();
    t.make(
        &cashier(),
        "pos_payment",
        json!({"order_id": order, "method": "card", "amount": 7500}),
    );
    t.call(&cashier(), "pos_order.pay", json!({"id": order}))
        .unwrap();
    t.call(&manager(), "pos_order.refund", json!({"id": order}))
        .unwrap();
    let number = t.record("pos_order", &order)["receipt_number"].clone();
    let mut moves: Vec<(String, J, J, J)> = t
        .store
        .backend()
        .list("inventory_move")
        .unwrap()
        .into_iter()
        .map(|(_, m)| {
            let at = |k: &str| m.get(k).cloned().unwrap_or(J::Null);
            (
                at("kind").as_str().unwrap_or_default().to_string(),
                at("from_location_id"),
                at("to_location_id"),
                json!([at("quantity"), at("origin"), at("state")]),
            )
        })
        .collect();
    moves.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        moves,
        vec![
            (
                "delivery".to_string(),
                json!(store),
                J::Null,
                json!([3, number, "draft"])
            ),
            (
                "receipt".to_string(),
                J::Null,
                json!(store),
                json!([3, number, "draft"])
            ),
        ]
    );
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
