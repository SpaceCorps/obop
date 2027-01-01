//! The finance and supply packages (accounting, accounting_se, expenses, inventory, purchase,
//! manufacturing) with their D95 hints and D77 guards, end to end on the bundled manifests: what a
//! final record refuses, what stays editable, the defaults, `fill_from`, the read-only fields, the
//! assertions with their messages and the actions that stamp their own date.

use crate::app::App;
use obop_commands::{ADMIN_GROUP, CallError, Principal, Surface, Value, Vault};
use obop_pkg::{Bundled, Marketplace};
use obop_storage::Fields;
use serde_json::{Value as J, json};

/// 2026-09-14 (UTC), so `today` is 2026-09-14 and numbers carry 2026.
const SEPTEMBER_2026: i64 = 1_789_400_000;
const TODAY: &str = "2026-09-14";

fn app_with(ids: &[&str]) -> App {
    let app = App::new();
    app.dispatcher
        .set_clock(std::sync::Arc::new(|| SEPTEMBER_2026));
    for id in ids {
        app.installer
            .install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    app
}

fn user(name: &str, groups: &[&str]) -> Principal {
    Principal::user(name, groups)
}

fn admin() -> Principal {
    user("root", &[ADMIN_GROUP])
}

fn run(app: &App, p: &Principal, cmd: &str, input: J) -> Result<J, String> {
    match app.dispatcher.call(
        Surface::Rest,
        p,
        &mut Vault::new(),
        cmd,
        &Value::from_json(&input),
    ) {
        Ok(r) => Ok(r.value.to_json()),
        Err(CallError::Handler(m)) => Err(m),
        Err(e) => Err(format!("{e:?}")),
    }
}

fn ok(app: &App, p: &Principal, cmd: &str, input: J) -> J {
    run(app, p, cmd, input).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// The refusal of `cmd`, which must start with `code` (`immutable_record: ...`).
fn refused(app: &App, p: &Principal, cmd: &str, input: J, code: &str) -> String {
    match run(app, p, cmd, input) {
        Ok(v) => panic!("{cmd} was accepted: {v}"),
        Err(e) => {
            assert!(e.starts_with(code), "{cmd}: {e}");
            e
        }
    }
}

fn id(v: &J) -> String {
    v["id"].as_str().unwrap().to_string()
}

fn get(app: &App, p: &Principal, model: &str, id: &str) -> J {
    ok(app, p, &format!("{model}.get"), json!({ "id": id }))
}

const ACCOUNTANT: &[&str] = &[
    "accounting.user",
    "accounting.manager",
    "accounting.approver",
];

#[test]
fn a_posted_entry_its_lines_and_a_closed_period_are_frozen() {
    let app = app_with(&["accounting"]);
    let ann = user("ann", ACCOUNTANT);
    // A new journal starts active; an inactive one is not offered for an entry.
    let journal = id(&ok(
        &app,
        &ann,
        "accounting_journal.create",
        json!({"name": "Miscellaneous", "code": "MISC", "kind": "general"}),
    ));
    assert_eq!(
        get(&app, &ann, "accounting_journal", &journal)["active"],
        true
    );
    let old = id(&ok(
        &app,
        &ann,
        "accounting_journal.create",
        json!({"name": "Old", "code": "OLD", "kind": "general", "active": false}),
    ));
    refused(
        &app,
        &ann,
        "accounting_move.create",
        json!({ "journal_id": old }),
        "ref_not_allowed",
    );
    let bank = id(&ok(
        &app,
        &ann,
        "accounting_account.create",
        json!({"code": "1200", "name": "Bank", "account_type": "asset_cash"}),
    ));
    let fees = id(&ok(
        &app,
        &ann,
        "accounting_account.create",
        json!({"code": "6800", "name": "Bank charges", "account_type": "expense"}),
    ));

    // An entry is dated today; with no lines it is not posted, and the refusal is the sentence.
    let mv = ok(
        &app,
        &ann,
        "accounting_move.create",
        json!({ "journal_id": journal }),
    );
    assert_eq!(mv["date"], TODAY);
    let mv = id(&mv);
    let e = run(&app, &ann, "accounting_move.post", json!({ "id": mv })).unwrap_err();
    assert!(
        e.starts_with("The entry has no amount")
            && e.contains("(assertion total_debit > 0 failed)"),
        "{e}"
    );
    // A line is a debit or a credit: the other side defaults to 0.
    let debit = ok(
        &app,
        &ann,
        "accounting_move_line.create",
        json!({"move_id": mv, "account_id": fees, "debit": 2380}),
    );
    assert_eq!(debit["credit"], 0);
    let debit = id(&debit);
    ok(
        &app,
        &ann,
        "accounting_move_line.create",
        json!({"move_id": mv, "account_id": bank, "credit": 2380}),
    );
    ok(&app, &ann, "accounting_move.post", json!({ "id": mv }));
    let posted = get(&app, &ann, "accounting_move", &mv);
    assert_eq!(posted["state"], "posted");
    assert_eq!(posted["number"], "JE/2026/00001");

    // Posted: frozen except its notes; its lines are frozen with it; never deleted.
    refused(
        &app,
        &ann,
        "accounting_move.update",
        json!({"id": mv, "date": "2026-09-01"}),
        "immutable_record",
    );
    ok(
        &app,
        &ann,
        "accounting_move.update",
        json!({"id": mv, "narration": "Checked"}),
    );
    refused(
        &app,
        &ann,
        "accounting_move_line.update",
        json!({"id": debit, "debit": 1}),
        "immutable_record",
    );
    refused(
        &app,
        &ann,
        "accounting_move_line.create",
        json!({"move_id": mv, "account_id": bank, "debit": 5}),
        "immutable_record",
    );
    refused(
        &app,
        &ann,
        "accounting_move_line.delete",
        json!({ "id": debit }),
        "immutable_record",
    );
    refused(
        &app,
        &ann,
        "accounting_move.delete",
        json!({ "id": mv }),
        "immutable_record",
    );
    // Reversing is the exit.
    ok(&app, &ann, "accounting_move.reverse", json!({ "id": mv }));
    assert_eq!(get(&app, &ann, "accounting_move", &mv)["state"], "reversed");

    // A closed period freezes the entries dated in it, and itself until it is reopened.
    let fy = id(&ok(
        &app,
        &ann,
        "accounting_fiscal_year.create",
        json!({"name": "FY2026", "start_on": "2026-01-01", "end_on": "2026-12-31"}),
    ));
    let march = id(&ok(
        &app,
        &ann,
        "accounting_period.create",
        json!({"fiscal_year_id": fy, "name": "2026-03", "start_on": "2026-03-01", "end_on": "2026-03-31"}),
    ));
    ok(
        &app,
        &ann,
        "accounting_period.close",
        json!({ "id": march }),
    );
    refused(
        &app,
        &ann,
        "accounting_move.create",
        json!({"journal_id": journal, "date": "2026-03-15"}),
        "immutable_record",
    );
    let draft = id(&ok(
        &app,
        &ann,
        "accounting_move.create",
        json!({ "journal_id": journal }),
    ));
    refused(
        &app,
        &ann,
        "accounting_move.update",
        json!({"id": draft, "date": "2026-03-15"}),
        "immutable_record",
    );
    refused(
        &app,
        &ann,
        "accounting_period.update",
        json!({"id": march, "end_on": "2026-03-30"}),
        "immutable_record",
    );
    ok(
        &app,
        &ann,
        "accounting_period.reopen",
        json!({ "id": march }),
    );
    ok(
        &app,
        &ann,
        "accounting_move.update",
        json!({"id": draft, "date": "2026-03-15"}),
    );

    // A bank transaction is matched to a journal item named in the same call: the bank side of an
    // entry that stands, of the same amount.
    ok(
        &app,
        &ann,
        "accounting_move_line.create",
        json!({"move_id": draft, "account_id": fees, "debit": 2380}),
    );
    let paid = id(&ok(
        &app,
        &ann,
        "accounting_move_line.create",
        json!({"move_id": draft, "account_id": bank, "credit": 2380}),
    ));
    let bank_journal = id(&ok(
        &app,
        &ann,
        "accounting_journal.create",
        json!({"name": "Bank", "code": "BNK", "kind": "bank"}),
    ));
    let tx = ok(
        &app,
        &ann,
        "accounting_bank_statement_line.create",
        json!({"journal_id": bank_journal, "label": "Fee", "amount": -2380}),
    );
    assert_eq!(tx["date"], TODAY);
    let tx = id(&tx);
    let e = run(
        &app,
        &ann,
        "accounting_bank_statement_line.match",
        json!({ "id": tx }),
    )
    .unwrap_err();
    assert!(e.contains("move_line_id"), "{e}");
    ok(
        &app,
        &ann,
        "accounting_bank_statement_line.match",
        json!({"id": tx, "move_line_id": paid}),
    );
    let matched = get(&app, &ann, "accounting_bank_statement_line", &tx);
    assert_eq!(matched["state"], "matched");
    assert_eq!(matched["move_line_id"], paid.as_str());
}

#[test]
fn fiscal_years_and_periods_never_cover_the_same_day() {
    let app = app_with(&["accounting"]);
    let ann = user("ann", ACCOUNTANT);
    let year = |name: &str, from: &str, to: &str| {
        run(
            &app,
            &ann,
            "accounting_fiscal_year.create",
            json!({"name": name, "start_on": from, "end_on": to}),
        )
    };
    let fy = id(&year("FY2026", "2026-01-01", "2026-12-31").unwrap());
    // The last day belongs to the year (U9): a year that starts on it overlaps.
    for (from, to) in [
        ("2026-12-31", "2027-12-30"),
        ("2025-01-01", "2026-01-01"),
        ("2026-03-01", "2026-03-31"),
    ] {
        let e = year("Other", from, to).unwrap_err();
        assert!(
            e.contains("rule no_overlapping_years failed"),
            "{from}: {e}"
        );
    }
    let next = id(&year("FY2027", "2027-01-01", "2027-12-31").unwrap());
    let e = run(
        &app,
        &ann,
        "accounting_fiscal_year.update",
        json!({"id": next, "start_on": "2026-12-01"}),
    )
    .unwrap_err();
    assert!(e.contains("Another fiscal year already covers"), "{e}");
    let period = |name: &str, from: &str, to: &str| {
        run(
            &app,
            &ann,
            "accounting_period.create",
            json!({"fiscal_year_id": fy, "name": name, "start_on": from, "end_on": to}),
        )
    };
    period("2026-03", "2026-03-01", "2026-03-31").unwrap();
    period("2026-04", "2026-04-01", "2026-04-30").unwrap();
    let e = period("2026-03b", "2026-03-31", "2026-04-01").unwrap_err();
    assert!(e.contains("rule no_overlapping_periods failed"), "{e}");
}

#[test]
fn bank_accounts_and_the_swedish_vat_number_must_have_their_format() {
    // U4: the vendor's and the employee's IBAN, the company's VAT number.
    let app = app_with(&["accounting", "accounting_se", "inventory", "purchase", "hr"]);
    let root = admin();
    let party = id(&ok(
        &app,
        &root,
        "party.create",
        json!({"name": "Bosch Werkzeug AG"}),
    ));
    for (cmd, body, field) in [
        ("purchase_vendor.create", json!({"party_id": party}), "iban"),
        (
            "hr_employee.create",
            json!({"name": "Ann Example"}),
            "bank_iban",
        ),
        (
            "accounting_se_company.create",
            json!({"name": "Nordlicht Sverige AB", "vat_period": "quarterly"}),
            "vat_number",
        ),
    ] {
        let mut bad = body.clone();
        bad[field] = json!("123123");
        let e = refused(&app, &root, cmd, bad, "");
        assert!(e.contains(&format!(".{field} must be a")), "{cmd}: {e}");
        let good = if field == "vat_number" {
            "SE559412783801"
        } else {
            "SE45 5000 0000 0583 9825 7466"
        };
        let mut b = body;
        b[field] = json!(good);
        ok(&app, &root, cmd, b);
    }
}

#[test]
fn an_expense_claim_defaults_to_me_today_and_freezes_once_approved() {
    let app = app_with(&["expenses"]);
    let ann = user("ann", &["expenses.user"]);
    let boss = user("mia", &["expenses.user", "expenses.manager"]);
    let finance = user("fin", &["expenses.user", "expenses.finance"]);
    let claim = ok(
        &app,
        &ann,
        "expenses_expense.create",
        json!({"description": "Taxi", "category": "travel", "amount": 2350}),
    );
    assert_eq!(claim["employee"], "ann");
    assert_eq!(claim["spent_on"], TODAY);
    assert_eq!(claim["currency"], "EUR");
    let c = id(&claim);
    ok(&app, &ann, "expenses_expense.submit", json!({ "id": c }));
    ok(&app, &boss, "expenses_expense.approve", json!({ "id": c }));
    // Approved: the amount is fixed, the receipt note and the payment details are not.
    refused(
        &app,
        &ann,
        "expenses_expense.update",
        json!({"id": c, "amount": 9999}),
        "immutable_record",
    );
    ok(
        &app,
        &ann,
        "expenses_expense.update",
        json!({"id": c, "receipt_note": "Paper receipt in the drawer"}),
    );
    ok(
        &app,
        &finance,
        "expenses_expense.update",
        json!({"id": c, "payment_reference": "TR-0042"}),
    );
    // Paying stamps today as the paid date when none was given.
    ok(&app, &finance, "expenses_expense.pay", json!({ "id": c }));
    let paid = get(&app, &finance, "expenses_expense", &c);
    assert_eq!(paid["state"], "paid");
    assert_eq!(paid["paid_on"], TODAY);
    refused(
        &app,
        &ann,
        "expenses_expense.delete",
        json!({ "id": c }),
        "immutable_record",
    );
}

#[test]
fn stock_changes_only_through_moves_and_a_done_move_is_frozen() {
    let app = app_with(&["inventory"]);
    let root = admin();
    let keeper = user("kim", &["inventory.user", "inventory.manager"]);
    let product = id(&ok(
        &app,
        &root,
        "product.create",
        json!({"name": "Rapid charger"}),
    ));
    let wh = ok(
        &app,
        &keeper,
        "inventory_warehouse.create",
        json!({"name": "Hamburg", "code": "HH1"}),
    );
    assert_eq!(wh["active"], true);
    let shelf = id(&ok(
        &app,
        &keeper,
        "inventory_location.create",
        json!({"name": "Shelf A", "warehouse_id": id(&wh), "kind": "internal"}),
    ));
    // The quantity is the moves' to write, not a person's.
    refused(
        &app,
        &keeper,
        "inventory_item.create",
        json!({"product_id": product, "location_id": shelf, "quantity": 50}),
        "readonly_field",
    );
    let item = ok(
        &app,
        &keeper,
        "inventory_item.create",
        json!({"product_id": product, "location_id": shelf, "reorder_level": 5}),
    );
    assert_eq!(item["quantity"], 0);
    assert_eq!(item["below_reorder"], true);
    let item = id(&item);

    let mv = ok(
        &app,
        &keeper,
        "inventory_move.create",
        json!({"product_id": product, "to_location_id": shelf, "quantity": 8}),
    );
    assert_eq!(mv["scheduled_on"], TODAY);
    let mv = id(&mv);
    ok(
        &app,
        &keeper,
        "inventory_move.validate",
        json!({ "id": mv }),
    );
    let now = get(&app, &keeper, "inventory_item", &item);
    assert_eq!(now["quantity"], 8);
    assert_eq!(now["below_reorder"], false);
    refused(
        &app,
        &keeper,
        "inventory_item.update",
        json!({"id": item, "quantity": 80}),
        "readonly_field",
    );
    ok(
        &app,
        &keeper,
        "inventory_item.update",
        json!({"id": item, "reorder_level": 10}),
    );
    assert_eq!(
        get(&app, &keeper, "inventory_item", &item)["below_reorder"],
        true
    );
    refused(
        &app,
        &keeper,
        "inventory_move.update",
        json!({"id": mv, "quantity": 1}),
        "immutable_record",
    );
}

#[test]
fn a_purchase_line_takes_the_cost_and_a_received_order_is_frozen() {
    let app = app_with(&["inventory", "purchase"]);
    let root = admin();
    let buyer = user(
        "bea",
        &[
            "purchase.user",
            "purchase.manager",
            "inventory.user",
            "product.user",
            "product.cost_viewer",
        ],
    );
    let product = id(&ok(
        &app,
        &root,
        "product.create",
        json!({"name": "Drill", "cost_minor": 4200}),
    ));
    let party = id(&ok(
        &app,
        &root,
        "party.create",
        json!({"name": "Bosch Werkzeug AG"}),
    ));
    let vendor = ok(
        &app,
        &buyer,
        "purchase_vendor.create",
        json!({ "party_id": party }),
    );
    assert_eq!(vendor["active"], true);
    // No vendor reference is needed; the order is dated today in the instance currency.
    let po = ok(
        &app,
        &buyer,
        "purchase_order.create",
        json!({ "vendor_id": id(&vendor) }),
    );
    assert_eq!(po["ordered_on"], TODAY);
    assert_eq!(po["currency"], "EUR");
    let po = id(&po);
    let line = ok(
        &app,
        &buyer,
        "purchase_order_line.create",
        json!({"order_id": po, "product_id": product, "quantity": 3}),
    );
    assert_eq!(line["unit_price"], 4200);
    assert_eq!(line["amount"], 12600);
    let line = id(&line);
    for action in ["send", "confirm", "receive"] {
        ok(
            &app,
            &buyer,
            &format!("purchase_order.{action}"),
            json!({ "id": po }),
        );
    }
    refused(
        &app,
        &buyer,
        "purchase_order.update",
        json!({"id": po, "currency": "SEK"}),
        "immutable_record",
    );
    ok(
        &app,
        &buyer,
        "purchase_order.update",
        json!({"id": po, "notes": "Delivered to the back door"}),
    );
    refused(
        &app,
        &buyer,
        "purchase_order_line.update",
        json!({"id": line, "quantity": 30}),
        "immutable_record",
    );
}

/// The lines of a purchase order are priced in its currency (D122): it is not changed while the
/// order has lines, as for a sale order and an invoice (M050). A sent order is still edited, and
/// keeps its currency too.
#[test]
fn the_currency_of_a_purchase_order_with_lines_is_not_changed() {
    let app = app_with(&["inventory", "purchase"]);
    let root = admin();
    let made = |model: &str, input: J| id(&ok(&app, &root, &format!("{model}.create"), input));
    let product = made("product", json!({"name": "Bolt", "cost_minor": 10}));
    let party = made("party", json!({"name": "Stahl AG"}));
    let vendor = made("purchase_vendor", json!({ "party_id": party }));
    let po = made("purchase_order", json!({ "vendor_id": vendor }));
    let currency = |c: J| json!({"id": po, "currency": c});
    let update = "purchase_order.update";
    // Without lines it may change.
    ok(&app, &root, update, currency(json!("USD")));
    let line = made(
        "purchase_order_line",
        json!({"order_id": po, "product_id": product, "quantity": 5, "unit_price": 12}),
    );
    let why = "the currency of an order with lines cannot be changed";
    for c in [json!("SEK"), J::Null] {
        refused(&app, &root, update, currency(c), why);
    }
    // Saying the currency it has is no change.
    ok(&app, &root, update, currency(json!("USD")));
    ok(&app, &root, "purchase_order.send", json!({ "id": po }));
    refused(&app, &root, update, currency(json!("SEK")), why);
    assert_eq!(get(&app, &root, "purchase_order", &po)["currency"], "USD");
    ok(
        &app,
        &root,
        "purchase_order_line.delete",
        json!({ "id": line }),
    );
    ok(&app, &root, update, currency(json!("SEK")));
}

/// A purchase order buys: a line has at least one unit, when it is made and when it is changed.
#[test]
fn a_purchase_order_line_has_at_least_one_unit() {
    let app = app_with(&["inventory", "purchase"]);
    let root = admin();
    let made = |model: &str, input: J| id(&ok(&app, &root, &format!("{model}.create"), input));
    let product = made("product", json!({"name": "Desk", "cost_minor": 70_000}));
    let party = made("party", json!({"name": "Tisch GmbH"}));
    let vendor = made("purchase_vendor", json!({ "party_id": party }));
    let po = made("purchase_order", json!({ "vendor_id": vendor }));
    let of = |quantity: i64| json!({"order_id": po, "product_id": product, "quantity": quantity});
    for quantity in [-1, 0] {
        let why = refused(
            &app,
            &root,
            "purchase_order_line.create",
            of(quantity),
            "limit_violated",
        );
        assert!(
            why.contains("purchase_order_line.quantity must be at least 1"),
            "{why}"
        );
    }
    let line = made("purchase_order_line", of(1));
    for quantity in [-1, 0] {
        let why = refused(
            &app,
            &root,
            "purchase_order_line.update",
            json!({"id": line, "quantity": quantity}),
            "limit_violated",
        );
        assert!(
            why.contains("purchase_order_line.quantity must be at least 1"),
            "{why}"
        );
    }
    assert_eq!(
        get(&app, &root, "purchase_order_line", &line)["quantity"],
        1
    );
    assert_eq!(get(&app, &root, "purchase_order", &po)["total"], 70_000);
}

/// A line stored before that limit keeps its quantity while its other fields change, and is put
/// right by writing a quantity that fits.
#[test]
fn an_old_purchase_order_line_below_one_unit_is_kept_until_its_quantity_changes() {
    let app = app_with(&["inventory", "purchase"]);
    let root = admin();
    let made = |model: &str, input: J| id(&ok(&app, &root, &format!("{model}.create"), input));
    let product = made("product", json!({"name": "Desk", "cost_minor": 70_000}));
    let party = made("party", json!({"name": "Tisch GmbH"}));
    let vendor = made("purchase_vendor", json!({ "party_id": party }));
    let po = made("purchase_order", json!({ "vendor_id": vendor }));
    let line = made(
        "purchase_order_line",
        json!({"order_id": po, "product_id": product, "quantity": 2}),
    );
    let old = Fields::from_iter([("quantity".to_string(), json!(-2))]);
    assert!(
        app.store
            .backend()
            .update("purchase_order_line", &line, &old)
            .unwrap()
    );
    let update = "purchase_order_line.update";
    // Another field, alone and beside the stored quantity, as a form may send it.
    ok(
        &app,
        &root,
        update,
        json!({"id": line, "description": "Oak desk"}),
    );
    ok(
        &app,
        &root,
        update,
        json!({"id": line, "unit_price": 65_000, "quantity": -2}),
    );
    let kept = get(&app, &root, "purchase_order_line", &line);
    assert_eq!(kept["description"], "Oak desk");
    assert_eq!(kept["quantity"], -2);
    assert_eq!(kept["amount"], -130_000);
    // Another quantity that does not fit is refused, one that fits puts the line right.
    refused(
        &app,
        &root,
        update,
        json!({"id": line, "quantity": -1}),
        "limit_violated",
    );
    ok(&app, &root, update, json!({"id": line, "quantity": 2}));
    assert_eq!(get(&app, &root, "purchase_order", &po)["total"], 130_000);
}

/// A confirmed order is what was approved: nothing that changes what is owed can be edited, and
/// only a purchase manager cancels it (an agent proposes). The expected day, the receiving place
/// and the units that arrived stay open.
#[test]
fn a_confirmed_purchase_order_is_fixed_and_an_order_can_be_cancelled_before_it_is_received() {
    let app = app_with(&["inventory", "purchase"]);
    let root = admin();
    let product = id(&ok(
        &app,
        &root,
        "product.create",
        json!({"name": "Rope", "cost_minor": 100}),
    ));
    let party = id(&ok(
        &app,
        &root,
        "party.create",
        json!({"name": "Seil GmbH"}),
    ));
    let vendor = id(&ok(
        &app,
        &root,
        "purchase_vendor.create",
        json!({ "party_id": party }),
    ));
    // An order of 100 ropes, taken as far as the actions say.
    let order = |actions: &[&str]| {
        let po = id(&ok(
            &app,
            &root,
            "purchase_order.create",
            json!({ "vendor_id": vendor, "owner":"bea" }),
        ));
        let line = id(&ok(
            &app,
            &root,
            "purchase_order_line.create",
            json!({"order_id": po, "product_id": product, "quantity": 100}),
        ));
        for action in actions {
            ok(
                &app,
                &root,
                &format!("purchase_order.{action}"),
                json!({ "id": po }),
            );
        }
        (po, line)
    };

    let (po, line) = order(&["send", "confirm"]);
    for (cmd, input) in [
        (
            "purchase_order_line.update",
            json!({"id": line, "quantity": 200}),
        ),
        (
            "purchase_order_line.update",
            json!({"id": line, "unit_price": 200}),
        ),
        (
            "purchase_order_line.create",
            json!({"order_id": po, "product_id": product, "quantity": 50}),
        ),
        ("purchase_order_line.delete", json!({ "id": line })),
        (
            "purchase_order.update",
            json!({"id": po, "currency": "USD"}),
        ),
    ] {
        refused(&app, &root, cmd, input, "immutable_record");
    }
    assert!(run(&app, &root, "purchase_order.delete", json!({ "id": po })).is_err());
    let dock = location(&app, "receiving");
    ok(
        &app,
        &root,
        "purchase_order.update",
        json!({"id": po, "expected_on": "2026-10-01", "receive_location_id": dock}),
    );
    ok(
        &app,
        &root,
        "purchase_order_line.update",
        json!({"id": line, "received_quantity": 90}),
    );
    assert_eq!(get(&app, &root, "purchase_order", &po)["total"], 10_000);

    // Cancelling a confirmed order is a manager's step, and an agent only proposes it.
    let groups: &[&str] = &["purchase.user", "purchase.manager"];
    let bot = Principal::agent("bot", groups, groups);
    refused(
        &app,
        &bot,
        "purchase_order.cancel_confirmed",
        json!({ "id": po }),
        "ApprovalRequired",
    );
    let buyer = user("bea", &["purchase.user"]);
    assert!(
        run(
            &app,
            &buyer,
            "purchase_order.cancel_confirmed",
            json!({ "id": po })
        )
        .is_err()
    );
    let done = ok(
        &app,
        &root,
        "purchase_order.cancel_confirmed",
        json!({ "id": po }),
    );
    assert_eq!(done["state"], "cancelled");
    assert_eq!(get(&app, &root, "purchase_order", &po)["received_total"], 0);

    // A sent order is cancelled too, and an update of the state takes the action of its state.
    let (sent, _) = order(&["send"]);
    let done = ok(
        &app,
        &buyer,
        "purchase_order.cancel_sent",
        json!({ "id": sent }),
    );
    assert_eq!(done["state"], "cancelled");
    let (confirmed, _) = order(&["send", "confirm"]);
    let done = ok(
        &app,
        &root,
        "purchase_order.update",
        json!({"id": confirmed, "state": "cancelled"}),
    );
    assert_eq!(done["state"], "cancelled");
}

#[test]
fn a_manufacturing_order_makes_one_run_and_a_done_order_is_frozen() {
    let app = app_with(&["inventory", "manufacturing"]);
    let root = admin();
    // Finishing makes stock moves, so production staff hold the inventory.user group.
    let lead = user(
        "leo",
        &[
            "manufacturing.user",
            "manufacturing.manager",
            "inventory.user",
        ],
    );
    let product = id(&ok(
        &app,
        &root,
        "product.create",
        json!({"name": "Tool case"}),
    ));
    let bom = ok(
        &app,
        &lead,
        "manufacturing_bom.create",
        json!({"product_id": product, "name": "Standard", "quantity": 4}),
    );
    assert_eq!(bom["active"], true);
    let retired = id(&ok(
        &app,
        &lead,
        "manufacturing_bom.create",
        json!({"product_id": product, "name": "Old", "quantity": 1, "active": false}),
    ));
    refused(
        &app,
        &lead,
        "manufacturing_order.create",
        json!({"bom_id": retired}),
        "ref_not_allowed",
    );
    let mo = ok(
        &app,
        &lead,
        "manufacturing_order.create",
        json!({"bom_id": id(&bom)}),
    );
    assert_eq!(mo["number"], "MO-00001");
    assert_eq!(mo["product_id"], product.as_str());
    assert_eq!(mo["quantity"], 4);
    assert_eq!(mo["planned_on"], TODAY);
    let mo = id(&mo);
    // An order without a production location or components would finish without moving any
    // stock, so it is not confirmed.
    let e = refused(
        &app,
        &lead,
        "manufacturing_order.confirm",
        json!({ "id": mo }),
        "Choose the production location first",
    );
    assert!(e.contains("is_set(location_id)"), "{e}");
    let wh = id(&ok(
        &app,
        &root,
        "inventory_warehouse.create",
        json!({"name": "Plant", "code": "PL1"}),
    ));
    let floor = id(&ok(
        &app,
        &root,
        "inventory_location.create",
        json!({"name": "Floor", "warehouse_id": wh, "kind": "internal"}),
    ));
    ok(
        &app,
        &lead,
        "manufacturing_order.update",
        json!({"id": mo, "location_id": floor}),
    );
    refused(
        &app,
        &lead,
        "manufacturing_order.confirm",
        json!({ "id": mo }),
        "Add the components first",
    );
    ok(
        &app,
        &lead,
        "manufacturing_order_line.create",
        json!({"order_id": mo, "component_id": product, "quantity": 1}),
    );
    // The bill of materials is one of the order's product, so the product cannot be emptied
    // under it: finishing always has a product to put into stock.
    refused(
        &app,
        &lead,
        "manufacturing_order.update",
        json!({"id": mo, "product_id": null}),
        "ref_not_allowed",
    );
    for action in ["confirm", "start", "finish"] {
        ok(
            &app,
            &lead,
            &format!("manufacturing_order.{action}"),
            json!({ "id": mo }),
        );
    }
    refused(
        &app,
        &lead,
        "manufacturing_order.update",
        json!({"id": mo, "quantity": 40}),
        "immutable_record",
    );
}

#[test]
fn verifying_records_who_and_when_and_an_approved_vat_report_is_frozen() {
    let app = app_with(&["accounting", "accounting_se"]);
    let ann = user("ann", ACCOUNTANT);
    let company = ok(
        &app,
        &ann,
        "accounting_se_company.create",
        json!({"name": "Nordlicht Sverige AB", "vat_period": "quarterly"}),
    );
    assert_eq!(company["currency"], "SEK");
    assert_eq!(company["fiscal_year_start_month"], 1);
    refused(
        &app,
        &ann,
        "accounting_se_vat_box.create",
        json!({"box": "05", "label": "Momspliktig försäljning", "kind": "base", "verified_by": "ann"}),
        "readonly_field",
    );
    let bx = id(&ok(
        &app,
        &ann,
        "accounting_se_vat_box.create",
        json!({"box": "05", "label": "Momspliktig försäljning", "kind": "base"}),
    ));
    ok(
        &app,
        &ann,
        "accounting_se_vat_box.verify",
        json!({ "id": bx }),
    );
    let verified = get(&app, &ann, "accounting_se_vat_box", &bx);
    assert_eq!(verified["verified_by"], "ann");
    assert_eq!(verified["verified_on"], TODAY);

    let report = id(&ok(
        &app,
        &ann,
        "accounting_se_vat_report.create",
        json!({"name": "2026-Q3", "period_kind": "quarter", "start_on": "2026-07-01", "end_on": "2026-09-30", "company_id": id(&company)}),
    ));
    ok(
        &app,
        &ann,
        "accounting_se_vat_report.propose",
        json!({ "id": report }),
    );
    assert!(
        run(
            &app,
            &ann,
            "accounting_se_vat_report.approve",
            json!({ "id": report })
        )
        .is_err()
    );
    // The confirmation comes with the approval, in one call.
    ok(
        &app,
        &ann,
        "accounting_se_vat_report.approve",
        json!({"id": report, "boxes_confirmed": true}),
    );
    let approved = get(&app, &ann, "accounting_se_vat_report", &report);
    assert_eq!(approved["state"], "approved");
    assert_eq!(approved["boxes_confirmed"], true);
    refused(
        &app,
        &ann,
        "accounting_se_vat_report.update",
        json!({"id": report, "end_on": "2026-10-31"}),
        "immutable_record",
    );
    refused(
        &app,
        &ann,
        "accounting_se_vat_report_line.create",
        json!({"report_id": report, "box_id": bx, "kind": "base", "amount": 100}),
        "immutable_record",
    );
    ok(
        &app,
        &ann,
        "accounting_se_vat_report.update",
        json!({"id": report, "notes": "Filed on paper"}),
    );
    ok(
        &app,
        &ann,
        "accounting_se_vat_report.record_filed",
        json!({ "id": report }),
    );
}

#[test]
fn cancelling_a_confirmed_order_takes_no_correction_in_the_same_update() {
    // D48 with D77: the other fields of an update are edits of the record as it was, and a
    // confirmed order is frozen. The update that cancels it cannot also change a field that is
    // fixed there. Until 2026-11-15 the cancel ran first, in a transaction of its own, and the
    // edit landed on the cancelled order. Two calls do it: cancel, then correct.
    let app = app_with(&[]);
    let sam = user(
        "sam",
        &["base.user", "sales.user", "invoicing.user", "product.user"],
    );
    let party = id(&ok(&app, &sam, "party.create", json!({"name": "Acme"})));
    let order = id(&ok(
        &app,
        &sam,
        "sale_order.create",
        json!({"party_id": party, "currency": "EUR"}),
    ));
    ok(
        &app,
        &sam,
        "sale_order_line.create",
        json!({"order_id": order, "description": "Work", "quantity": 1, "unit_price_minor": 5000}),
    );
    ok(&app, &sam, "sale_order.confirm", json!({ "id": order }));
    let state_and_currency = || {
        let o = get(&app, &sam, "sale_order", &order);
        (
            o["state"].as_str().unwrap_or_default().to_string(),
            o["currency"].as_str().unwrap_or_default().to_string(),
        )
    };
    let e = refused(
        &app,
        &sam,
        "sale_order.update",
        json!({"id": order, "state": "cancelled", "currency": "SEK"}),
        "immutable_record",
    );
    assert!(e.contains("currency"), "{e}");
    assert_eq!(state_and_currency(), ("confirmed".into(), "EUR".into()));
    ok(
        &app,
        &sam,
        "sale_order.update",
        json!({"id": order, "state": "cancelled"}),
    );
    // Its lines are priced in EUR, so its currency changes only once they are gone (D122).
    let lines = ok(
        &app,
        &sam,
        "sale_order_line.search",
        json!({"filter": [{"field": "order_id", "op": "eq", "value": order}]}),
    );
    for l in lines["rows"].as_array().unwrap() {
        ok(&app, &sam, "sale_order_line.delete", json!({"id": l["id"]}));
    }
    ok(
        &app,
        &sam,
        "sale_order.update",
        json!({"id": order, "currency": "SEK"}),
    );
    assert_eq!(state_and_currency(), ("cancelled".into(), "SEK".into()));
}

/// The stock of `product` at `location`, 0 when there is no stock item.
fn on_hand(app: &App, product: &str, location: &str) -> i64 {
    let r = ok(
        app,
        &admin(),
        "inventory_item.search",
        json!({"filter": [
            {"field": "product_id", "op": "eq", "value": product},
            {"field": "location_id", "op": "eq", "value": location}
        ]}),
    );
    r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["quantity"].as_i64().unwrap_or(0))
        .sum()
}

fn location(app: &App, kind: &str) -> String {
    let wh = id(&ok(
        app,
        &admin(),
        "inventory_warehouse.create",
        json!({"name": "Hamburg", "code": format!("H{kind}")}),
    ));
    id(&ok(
        app,
        &admin(),
        "inventory_location.create",
        json!({"name": format!("HH/{kind}"), "warehouse_id": wh, "kind": kind}),
    ))
}

#[test]
fn a_short_delivery_receives_what_arrived_and_the_moves_name_the_order() {
    let app = app_with(&["inventory", "purchase"]);
    let root = admin();
    let product = id(&ok(
        &app,
        &root,
        "product.create",
        json!({"name": "Gloves", "cost_minor": 300}),
    ));
    let other = id(&ok(
        &app,
        &root,
        "product.create",
        json!({"name": "Goggles", "cost_minor": 900}),
    ));
    let party = id(&ok(
        &app,
        &root,
        "party.create",
        json!({"name": "PSA GmbH"}),
    ));
    let vendor = id(&ok(
        &app,
        &root,
        "purchase_vendor.create",
        json!({ "party_id": party }),
    ));
    let dock = location(&app, "receiving");
    let po = ok(
        &app,
        &root,
        "purchase_order.create",
        json!({"vendor_id": vendor, "receive_location_id": dock}),
    );
    let number = po["number"].as_str().unwrap().to_string();
    let po = id(&po);
    let short = id(&ok(
        &app,
        &root,
        "purchase_order_line.create",
        json!({"order_id": po, "product_id": product, "quantity": 10}),
    ));
    ok(
        &app,
        &root,
        "purchase_order_line.create",
        json!({"order_id": po, "product_id": other, "quantity": 4}),
    );
    for action in ["send", "confirm"] {
        ok(
            &app,
            &root,
            &format!("purchase_order.{action}"),
            json!({ "id": po }),
        );
    }
    // Seven of the ten gloves came: the line says so before the order is received.
    let line = ok(
        &app,
        &root,
        "purchase_order_line.update",
        json!({"id": short, "received_quantity": 7}),
    );
    assert_eq!(line["receipt_quantity"], 7);
    assert_eq!(get(&app, &root, "purchase_order", &po)["received_total"], 0);
    ok(&app, &root, "purchase_order.receive", json!({ "id": po }));
    // The order shows what was ordered and, beside it, what the goods that came are worth.
    let received = get(&app, &root, "purchase_order", &po);
    assert_eq!(received["total"], 6600);
    assert_eq!(received["received_total"], 5700);
    let moves = ok(
        &app,
        &root,
        "inventory_move.search",
        json!({"filter": [{"field": "origin", "op": "eq", "value": number}]}),
    );
    let rows = moves["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for m in rows {
        assert_eq!(m["kind"], "receipt");
        assert_eq!(m["state"], "draft");
        assert_eq!(m["to_location_id"], dock.as_str());
        let want = if m["product_id"] == product.as_str() {
            7
        } else {
            4
        };
        assert_eq!(m["quantity"], want);
        ok(
            &app,
            &root,
            "inventory_move.validate",
            json!({"id": m["id"]}),
        );
    }
    assert_eq!(on_hand(&app, &product, &dock), 7);
    assert_eq!(on_hand(&app, &other, &dock), 4);
}

/// A purchasing fixture: the product, its vendor and a receiving location.
struct Supply {
    app: App,
    product: String,
    vendor: String,
    dock: String,
}

fn supply() -> Supply {
    let app = app_with(&["inventory", "purchase"]);
    let root = admin();
    let product = id(&ok(
        &app,
        &root,
        "product.create",
        json!({"name": "Gloves", "cost_minor": 200}),
    ));
    let party = id(&ok(
        &app,
        &root,
        "party.create",
        json!({"name": "PSA GmbH"}),
    ));
    let vendor = id(&ok(
        &app,
        &root,
        "purchase_vendor.create",
        json!({ "party_id": party }),
    ));
    let dock = location(&app, "receiving");
    Supply {
        app,
        product,
        vendor,
        dock,
    }
}

impl Supply {
    fn ok(&self, cmd: &str, input: J) -> J {
        ok(&self.app, &admin(), cmd, input)
    }

    /// A confirmed order with a line per quantity: its id and number.
    fn order(&self, quantities: &[i64]) -> (String, String, Vec<String>) {
        let po = self.ok(
            "purchase_order.create",
            json!({"vendor_id": self.vendor, "receive_location_id": self.dock}),
        );
        let number = po["number"].as_str().unwrap().to_string();
        let po = id(&po);
        let lines = quantities
            .iter()
            .map(|q| {
                id(&self.ok(
                    "purchase_order_line.create",
                    json!({"order_id": po, "product_id": self.product, "quantity": q}),
                ))
            })
            .collect();
        for action in ["send", "confirm"] {
            self.ok(&format!("purchase_order.{action}"), json!({ "id": po }));
        }
        (po, number, lines)
    }

    /// A draft receipt made by hand, with the order's number as its source document.
    fn receipt(&self, number: &str, quantity: i64) -> String {
        id(&self.ok(
            "inventory_move.create",
            json!({"product_id": self.product, "quantity": quantity, "kind": "receipt",
                "to_location_id": self.dock, "origin": number}),
        ))
    }

    /// The draft moves of the number: (id, kind, quantity).
    fn drafts(&self, number: &str) -> Vec<(String, String, i64)> {
        let found = self.ok(
            "inventory_move.search",
            json!({"filter": [{"field": "origin", "op": "eq", "value": number},
                {"field": "state", "op": "eq", "value": "draft"}]}),
        );
        found["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                (
                    id(m),
                    m["kind"].as_str().unwrap_or_default().to_string(),
                    m["quantity"].as_i64().unwrap(),
                )
            })
            .collect()
    }

    fn validate_receipts(&self, number: &str) {
        for (mv, kind, _) in self.drafts(number) {
            if kind == "receipt" {
                self.ok("inventory_move.validate", json!({ "id": mv }));
            }
        }
    }

    fn on_hand(&self) -> i64 {
        on_hand(&self.app, &self.product, &self.dock)
    }

    fn line(&self, line: &str) -> J {
        get(&self.app, &admin(), "purchase_order_line", line)["received_quantity"].clone()
    }
}

/// A delivery the warehouse already booked under the order's number is not booked again when the
/// order is received, and a draft that waits to book more than arrived stops the receipt.
#[test]
fn receiving_books_only_what_no_receipt_of_the_order_books_yet() {
    let s = supply();
    // 4 came earlier and were booked by hand; a write-off that quotes the number is no receipt.
    let (po, number, _) = s.order(&[10]);
    let early = s.receipt(&number, 4);
    s.ok("inventory_move.validate", json!({ "id": early }));
    let scrap = id(&s.ok(
        "inventory_move.create",
        json!({"product_id": s.product, "quantity": 1, "kind": "scrap",
            "from_location_id": s.dock, "origin": number}),
    ));
    s.ok("purchase_order.receive", json!({ "id": po }));
    let waiting = s.drafts(&number);
    assert!(
        waiting.contains(&(scrap.clone(), "scrap".to_string(), 1)),
        "{waiting:?}"
    );
    let receipts: Vec<i64> = waiting
        .iter()
        .filter(|(_, kind, _)| kind == "receipt")
        .map(|(_, _, q)| *q)
        .collect();
    assert_eq!(receipts, [6]);
    s.validate_receipts(&number);
    assert_eq!(s.on_hand(), 10);

    // A draft for the whole delivery: nothing new is booked.
    let (po, number, _) = s.order(&[10]);
    let draft = s.receipt(&number, 10);
    s.ok("purchase_order.receive", json!({ "id": po }));
    assert_eq!(s.drafts(&number), [(draft, "receipt".to_string(), 10)]);
    s.validate_receipts(&number);
    assert_eq!(s.on_hand(), 20);

    // More waiting than arrived: refused, and nothing changes.
    let (po, number, _) = s.order(&[10]);
    s.receipt(&number, 12);
    let e = run(
        &s.app,
        &admin(),
        "purchase_order.receive",
        json!({ "id": po }),
    )
    .unwrap_err();
    assert!(e.contains("waits to book more"), "{e}");
    assert_eq!(
        get(&s.app, &admin(), "purchase_order", &po)["state"],
        "confirmed"
    );
}

/// What the warehouse books in is what the received order says, and what it is worth.
#[test]
fn a_warehouse_correction_of_a_receipt_is_written_to_the_order_lines() {
    let s = supply();
    let (po, number, lines) = s.order(&[6, 4]);
    s.ok("purchase_order.receive", json!({ "id": po }));
    // Of the four, one came: the warehouse corrects that draft before validating.
    let mut drafts = s.drafts(&number);
    drafts.sort_by_key(|(_, _, q)| *q);
    s.ok(
        "inventory_move.update",
        json!({"id": drafts[0].0, "quantity": 1}),
    );
    s.validate_receipts(&number);
    assert_eq!(s.on_hand(), 7);
    assert_eq!(s.line(&lines[0]), J::Null);
    assert_eq!(s.line(&lines[1]), json!(1));
    let order = get(&s.app, &admin(), "purchase_order", &po);
    assert_eq!(order["received_total"], 1400);
    assert_eq!(order["total"], 2000);

    // A receipt that is cancelled brought nothing.
    let (po, number, lines) = s.order(&[5]);
    s.ok("purchase_order.receive", json!({ "id": po }));
    let drafts = s.drafts(&number);
    s.ok("inventory_move.cancel", json!({ "id": drafts[0].0 }));
    assert_eq!(s.line(&lines[0]), json!(0));
    assert_eq!(
        get(&s.app, &admin(), "purchase_order", &po)["received_total"],
        0
    );
}

/// A done move says on which day the goods moved: the day it was validated unless another day was
/// given before, never a day to come. The planned day stays the plan.
#[test]
fn a_done_move_says_the_day_the_goods_moved() {
    let s = supply();
    let mv = |done_on: Option<&str>| {
        let mut body = json!({"product_id": s.product, "quantity": 10, "kind": "receipt",
            "to_location_id": s.dock, "scheduled_on": "2026-12-01"});
        if let Some(day) = done_on {
            body["done_on"] = json!(day);
        }
        id(&s.ok("inventory_move.create", body))
    };
    let done_on = |id: &str| {
        let m = get(&s.app, &admin(), "inventory_move", id);
        assert_eq!(m["scheduled_on"], "2026-12-01");
        m["done_on"].clone()
    };
    let stamped = mv(None);
    s.ok("inventory_move.validate", json!({ "id": stamped }));
    assert_eq!(done_on(&stamped), json!(TODAY));
    let given = mv(Some("2026-09-10"));
    s.ok("inventory_move.validate", json!({ "id": given }));
    assert_eq!(done_on(&given), json!("2026-09-10"));
    let ahead = mv(Some("2026-09-15"));
    let e = run(
        &s.app,
        &admin(),
        "inventory_move.validate",
        json!({ "id": ahead }),
    )
    .unwrap_err();
    assert!(e.contains("cannot be in the future"), "{e}");
    assert_eq!(s.on_hand(), 20);
}

#[test]
fn finishing_a_manufacturing_order_uses_its_components_and_adds_the_product() {
    let app = app_with(&["inventory", "manufacturing"]);
    let root = admin();
    let kit = id(&ok(
        &app,
        &root,
        "product.create",
        json!({"name": "Tool kit"}),
    ));
    let case = id(&ok(&app, &root, "product.create", json!({"name": "Case"})));
    let bits = id(&ok(
        &app,
        &root,
        "product.create",
        json!({"name": "Bit set"}),
    ));
    let floor = location(&app, "internal");
    // 20 cases on the floor, from a receipt.
    let m = id(&ok(
        &app,
        &root,
        "inventory_move.create",
        json!({"product_id": case, "to_location_id": floor, "quantity": 20, "kind": "receipt"}),
    ));
    ok(&app, &root, "inventory_move.validate", json!({ "id": m }));
    let bom = id(&ok(
        &app,
        &root,
        "manufacturing_bom.create",
        json!({"product_id": kit, "name": "Standard", "quantity": 1}),
    ));
    let mo = ok(
        &app,
        &root,
        "manufacturing_order.create",
        json!({"bom_id": bom, "quantity": 5, "location_id": floor}),
    );
    assert_eq!(mo["product_id"], kit.as_str());
    let mo = id(&mo);
    ok(
        &app,
        &root,
        "manufacturing_order_line.bulk_create",
        json!({"rows": [
            {"order_id": mo, "component_id": case, "quantity": 5},
            {"order_id": mo, "component_id": bits, "quantity": 10}
        ]}),
    );
    for action in ["confirm", "start", "finish"] {
        ok(
            &app,
            &root,
            &format!("manufacturing_order.{action}"),
            json!({ "id": mo }),
        );
    }
    // Finishing made a draft move per component and one for the product, named after the order;
    // the stock changes when the warehouse validates them.
    let number = get(&app, &root, "manufacturing_order", &mo)["number"]
        .as_str()
        .unwrap()
        .to_string();
    let moves = ok(
        &app,
        &root,
        "inventory_move.search",
        json!({"filter": [{"field": "origin", "op": "eq", "value": number}]}),
    );
    let moves = moves["rows"].as_array().unwrap();
    assert_eq!(moves.len(), 3);
    assert_eq!(on_hand(&app, &kit, &floor), 0);
    for m in moves {
        assert_eq!(m["kind"], "production");
        assert_eq!(m["state"], "draft");
        ok(
            &app,
            &root,
            "inventory_move.validate",
            json!({"id": m["id"]}),
        );
    }
    assert_eq!(on_hand(&app, &kit, &floor), 5);
    assert_eq!(on_hand(&app, &case, &floor), 15);
    // Bits were not in stock: the floor now owes ten (negative stock is allowed, as in moves).
    assert_eq!(on_hand(&app, &bits, &floor), -10);
    // The components of a done order are frozen with it.
    let line = ok(
        &app,
        &root,
        "manufacturing_order_line.search",
        json!({"filter": [{"field": "order_id", "op": "eq", "value": mo}]}),
    )["rows"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    refused(
        &app,
        &root,
        "manufacturing_order_line.update",
        json!({"id": line, "quantity": 1}),
        "immutable_record",
    );
}
