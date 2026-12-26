//! What a placed order and a payment are made of is not typed over (M169, M170).

use crate::shop::*;
use obop_commands::{Principal, Surface, Value, Vault};
use std::collections::BTreeMap;

const LINE: &str = "ecommerce_order_line";

fn input(pairs: &[(&str, Value)]) -> Value {
    Value::Map(BTreeMap::from_iter(
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())),
    ))
}

/// An order of two teapots placed in the shop: the order and its line.
fn placed(e: &Env) -> (String, String) {
    let r = e.buy("stoneware-teapot", "2", "manual", &[]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    let (oid, _) = e.last_order();
    let line = line_of(e, &oid);
    (oid, line)
}

fn line_of(e: &Env, order: &str) -> String {
    e.list(LINE)
        .into_iter()
        .find(|(_, l)| l["order_id"] == order)
        .expect("a line")
        .0
}

#[test]
fn a_placed_order_keeps_its_lines_delivery_and_total() {
    let e = env("manual");
    let (oid, line) = placed(&e);
    let staff = e.manager();
    let order = e.record(ORDER, &oid);
    let (total, ship) = (order["total"].clone(), order["shipping_method_id"].clone());
    let new_line = input(&[
        ("order_id", Value::text(&oid)),
        ("description", Value::text("A teapot more")),
        ("quantity", Value::Int(1)),
        ("unit_price", Value::Int(100)),
    ]);
    let refused = [
        (
            "ecommerce_order_line.update",
            input(&[("id", Value::text(&line)), ("quantity", Value::Int(1))]),
        ),
        (
            "ecommerce_order_line.update",
            input(&[("id", Value::text(&line)), ("unit_price", Value::Int(100))]),
        ),
        ("ecommerce_order_line.create", new_line.clone()),
        (
            "ecommerce_order_line.bulk_create",
            input(&[("rows", Value::List(vec![new_line.clone()]))]),
        ),
        (
            "ecommerce_order_line.bulk_create",
            input(&[(
                "csv",
                Value::text(&format!(
                    "order_id,description,quantity,unit_price\n{oid},More,1,100\n"
                )),
            )]),
        ),
        // A space before the id in a file names the same order.
        (
            "ecommerce_order_line.bulk_create",
            input(&[(
                "csv",
                Value::text(&format!(
                    "description,order_id,quantity,unit_price\nMore, {oid} ,1,100\n"
                )),
            )]),
        ),
        (
            "ecommerce_order_line.delete",
            input(&[("id", Value::text(&line))]),
        ),
        (
            "ecommerce_order.update",
            input(&[("id", Value::text(&oid)), ("total", Value::Int(949))]),
        ),
        (
            "ecommerce_order.update",
            input(&[("id", Value::text(&oid)), ("currency", Value::text("JPY"))]),
        ),
        (
            "ecommerce_order.update",
            input(&[("id", Value::text(&oid)), ("country", Value::text("NO"))]),
        ),
        (
            "ecommerce_order.update",
            input(&[
                ("id", Value::text(&oid)),
                ("shipping_method_id", Value::Null),
            ]),
        ),
    ];
    for (command, what) in refused {
        let r = e.command(&staff, command, what.clone());
        let said = format!("{:?}", r.map(|_| ()).expect_err(command));
        assert!(said.contains("placed in the shop"), "{command}: {said}");
    }
    assert_eq!(e.list(LINE).len(), 1);
    assert_eq!(e.record(LINE, &line)["quantity"], 2);
    let order = e.record(ORDER, &oid);
    assert_eq!(order["total"], total);
    assert_eq!(order["shipping_method_id"], ship);

    // What is not money can still be written, and so can the same values again.
    e.command(
        &staff,
        "ecommerce_order.update",
        input(&[
            ("id", Value::text(&oid)),
            ("shipping_address", Value::text("2 Other Street")),
            ("total", Value::Int(total.as_i64().unwrap())),
        ]),
    )
    .unwrap();
    e.command(
        &staff,
        "ecommerce_order_line.update",
        input(&[
            ("id", Value::text(&line)),
            ("description", Value::text("Teapot, gift wrapped")),
            ("quantity", Value::Int(2)),
        ]),
    )
    .unwrap();
}

#[test]
fn a_payment_keeps_what_the_provider_was_asked() {
    let e = env("manual");
    let (oid, _) = placed(&e);
    let staff = e.manager();
    let pid = e.payment_of_id(&oid);
    for (field, value) in [
        ("amount", Value::Int(1)),
        ("currency", Value::text("JPY")),
        ("provider", Value::text("fake")),
    ] {
        let r = e.command(
            &staff,
            "ecommerce_payment.update",
            input(&[("id", Value::text(&pid)), (field, value)]),
        );
        let said = format!("{:?}", r.map(|_| ()).expect_err(field));
        assert!(said.contains("cannot be changed"), "{field}: {said}");
    }
    let p = e.payment_of(&oid);
    assert_eq!(p["amount"], e.record(ORDER, &oid)["total"]);
    assert_eq!(p["provider"], "manual");
}

/// An agent is shown the buyer's country of an order as a token, and is not shown a payment's
/// references at all. A value it chooses for one of them counts as a change whatever it is (D40),
/// so the stored value and another one get the same answer.
#[test]
fn an_agent_gets_the_same_answer_for_a_right_and_a_wrong_value() {
    let e = env("stripe");
    let r = e.buy("stoneware-teapot", "1", "stripe", &[("country", "DE")]);
    assert_eq!(r.status, 303, "{}", r.body_str());
    let (oid, order) = e.last_order();
    assert_eq!(order["country"], "DE");
    let pid = e.payment_of_id(&oid);
    let payment = e.record(PAYMENT, &pid);
    let stored = |k: &str| {
        let value = payment.get(k).and_then(|v| v.as_str());
        value.unwrap_or("").to_string()
    };
    assert!(!stored("external_id").is_empty() && !stored("checkout_url").is_empty());
    let groups = ["ecommerce.user", "ecommerce.manager"];
    let agent = Principal::agent("mia/agent", &groups, &groups);
    let mut vault = Vault::new();
    let mut ask = |command: &str, what: Value| {
        e.d.call(Surface::Mcp, &agent, &mut vault, command, &what)
            .map(|r| r.value)
    };

    let placed = "placed in the shop";
    let fixed = "cannot be changed";
    let order_update = "ecommerce_order.update";
    let payment_update = "ecommerce_payment.update";
    let (session, url) = (stored("external_id"), stored("checkout_url"));
    let refund = stored("refund_id");
    let mut answers = Vec::new();
    for (command, id, field, right, wrong, refusal) in [
        (order_update, &oid, "country", "DE", "NO", placed),
        (payment_update, &pid, "external_id", &session, "cs_x", fixed),
        (payment_update, &pid, "checkout_url", &url, "x:", fixed),
        (payment_update, &pid, "refund_id", &refund, "re_x", fixed),
    ] {
        let [right, wrong] = [right, wrong].map(|value| {
            let what = input(&[("id", Value::text(id)), (field, Value::text(value))]);
            match ask(command, what) {
                Ok(_) => "ok".to_string(),
                Err(e) => format!("{e:?}"),
            }
        });
        answers.push((field, right, wrong, refusal));
    }
    for (field, right, wrong, refusal) in &answers {
        assert!(
            right == wrong && right.contains(refusal),
            "{field}: {answers:#?}"
        );
    }

    // The order sent back as the agent read it is accepted: its token stands for the country.
    let get = input(&[("id", Value::text(&oid))]);
    let Ok(Value::Map(seen)) = ask("ecommerce_order.get", get) else {
        panic!("the agent cannot read the order");
    };
    assert!(
        matches!(&seen["country"], Value::Text(t) if t != "DE"),
        "{:?}",
        seen["country"]
    );
    let back = ["country", "shipping_method_id", "total", "currency"];
    let mut again = vec![("id", Value::text(&oid))];
    again.extend(back.map(|k| (k, seen[k].clone())));
    ask("ecommerce_order.update", input(&again)).unwrap();
    assert_eq!(e.record(ORDER, &oid)["country"], "DE");
}

#[test]
fn an_order_and_a_payment_written_by_hand_stay_editable() {
    let e = env("manual");
    let staff = e.manager();
    let made = |command: &str, what: Value| -> String {
        let v = e.command(&staff, command, what).unwrap();
        match v {
            Value::Map(m) => match m.get("id") {
                Some(Value::Text(t)) => t.clone(),
                other => panic!("no id: {other:?}"),
            },
            other => panic!("not a record: {other:?}"),
        }
    };
    let oid = made(
        "ecommerce_order.create",
        input(&[
            ("number", Value::text("PHONE-1")),
            ("customer_name", Value::text("On the phone")),
            ("customer_email", Value::text("caller@example.test")),
            ("total", Value::Int(500)),
        ]),
    );
    let line = made(
        "ecommerce_order_line.create",
        input(&[
            ("order_id", Value::text(&oid)),
            ("quantity", Value::Int(1)),
            ("unit_price", Value::Int(500)),
        ]),
    );
    e.command(
        &staff,
        "ecommerce_order_line.update",
        input(&[("id", Value::text(&line)), ("quantity", Value::Int(3))]),
    )
    .unwrap();
    e.command(
        &staff,
        "ecommerce_order.update",
        input(&[
            ("id", Value::text(&oid)),
            ("total", Value::Int(1500)),
            ("currency", Value::text("SEK")),
        ]),
    )
    .unwrap();
    let pid = made(
        "ecommerce_payment.create",
        input(&[
            ("order_id", Value::text(&oid)),
            ("provider", Value::text("manual")),
            ("state", Value::text("open")),
            ("amount", Value::Int(1500)),
            ("currency", Value::text("SEK")),
        ]),
    );
    // A partial refund made at the bank is written down on a payment taken by hand.
    e.command(
        &staff,
        "ecommerce_payment.update",
        input(&[
            ("id", Value::text(&pid)),
            ("refunded_amount", Value::Int(100)),
        ]),
    )
    .unwrap();
}
