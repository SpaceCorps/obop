//! `invoicing`: customer invoices. Posting is irreversible, so agents may only propose it.
//!
//! An invoice has lines; its total is their sum. Posting needs a positive total and gives the
//! invoice the next number of a gapless yearly series (D56, D57). A sale order is billed once
//! (D122): the rules that hold an order to that are here, since this module depends on sales.

use obop_commands::{Dispatcher, Principal, Store, Value, Verdict};
use obop_registry::{
    CommandDef, Effect, FieldDef as F, FieldKind, Guard, ModelDef, ModelUi, Module, ModuleMeta,
    Reset,
};
use obop_types::DataClass;
use obop_types::DataClass::None as NoClass;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

pub fn module() -> Module {
    let m = Module {
        id: "invoicing".into(),
        name: "Invoicing".into(),
        models: vec![
            ModelDef {
                name: "invoice",
                description: "A customer invoice; no action takes a posted invoice back to draft or cancels it",
                read_group: "invoicing.user",
                write_group: "invoicing.user",
                access: Some(obop_registry::Access {
                    own: Some("owner"),
                    see_all: vec!["invoicing.manager"],
                    ..Default::default()
                }),
                fields: vec![
                    F::new(
                        "owner",
                        "Login of the person responsible. Defaults to the creator. Managers can reassign it.",
                        obop_types::DataClass::Internal,
                        true,
                        "invoicing.user",
                    )
                    .default_value("$user"),
                    F::new(
                        "sale_order_id",
                        "Source sale order id",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .reference("sale_order"),
                    F::new(
                        "credit_of",
                        "On a credit invoice: the invoice it credits, set when the credit is made",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .reference("invoice")
                    .readonly(),
                    F::new(
                        "party_id",
                        "Customer party id",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .reference("party"),
                    F::new(
                        "currency",
                        "ISO 4217 currency code",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .default_value("$instance.currency"),
                    F::new(
                        "state",
                        "Lifecycle: draft, posted or cancelled",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .select(&["draft", "posted", "cancelled"])
                    .tones(&[("posted", "ok"), ("cancelled", "bad")]),
                    F::new(
                        "total_minor",
                        "Invoice total in minor units, the sum of the lines",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .kind(FieldKind::Money)
                    .computed("sum(lines.amount_minor)"),
                    F::new(
                        "number",
                        "Number from a gapless yearly series, such as INV-2026-00042, assigned when posted",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .sequence("INV-{year}-{seq:05}", true, Reset::Year)
                    .assign_on("post"),
                    F::new(
                        "issue_date",
                        "Date the invoice is issued (YYYY-MM-DD); posting sets today when it is empty",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .kind(FieldKind::Date),
                    F::new(
                        "due_date",
                        "Date the payment is due (YYYY-MM-DD); not before the issue date",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .kind(FieldKind::Date),
                    F::new(
                        "our_reference",
                        "Our reference printed on the invoice (Var referens), free text",
                        NoClass,
                        false,
                        "invoicing.user",
                    ),
                    F::new(
                        "their_reference",
                        "The customer's reference printed on the invoice (Er referens), free text",
                        NoClass,
                        false,
                        "invoicing.user",
                    ),
                    F::new(
                        "vat_percent",
                        "VAT rate in percent added on top of the lines, such as 25; empty prints no VAT. The total is without VAT",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .kind(FieldKind::Decimal {
                        precision: 5,
                        scale: 2,
                        round: None,
                    }),
                    F::new(
                        "customer_address",
                        "The postal address of the customer, printed on the invoice",
                        DataClass::PublicDirectory,
                        true,
                        "invoicing.user",
                    ),
                    F::new(
                        "payment_info",
                        "How to pay, printed on the invoice: bank account, IBAN or Bankgiro",
                        NoClass,
                        false,
                        "invoicing.user",
                    ),
                    // The content of an issued invoice stays as issued, whatever becomes of the
                    // contact: posting keeps a copy of these.
                    F::new(
                        "customer_name",
                        "The customer's name as it was when the invoice was posted; a posted invoice prints it",
                        DataClass::PublicDirectory,
                        true,
                        "invoicing.user",
                    )
                    .readonly(),
                    F::new(
                        "customer_tax_id",
                        "The customer's VAT number as it was when the invoice was posted; a posted invoice prints it",
                        DataClass::Financial,
                        true,
                        "invoicing.user",
                    )
                    .readonly(),
                ],
                commands: vec![
                    CommandDef::new(
                        "post",
                        "Post a draft invoice and give it the next number of the series",
                        "invoicing.manager",
                    )
                    .transition("state", Some("draft"), "posted")
                    // A credit note keeps the customer of the invoice it credits and may not
                    // change it, so one that credits an invoice without a customer still posts.
                    .assertion_keyed(
                        "is_set(party_id) || is_set(credit_of)",
                        "Choose a customer before posting the invoice.",
                        "has_customer",
                    )
                    .assertion_keyed(
                        "total_minor != 0",
                        "Add at least one line with an amount before posting the invoice (a credit invoice has a negative total).",
                        "has_amount",
                    )
                    // An invoice without an issue date gets the day it is posted (below), so a
                    // due date is not before that day either.
                    .assertion_keyed(
                        "!is_set(due_date) || if(is_set(issue_date), due_date >= issue_date, due_date >= now())",
                        "Set a due date on or after the issue date before posting the invoice.",
                        "due_date",
                    )
                    // The date of issue is part of an invoice, and a posted one is frozen: it is
                    // set now or never.
                    .effect(
                        Effect::set_self("invoice", &[("issue_date", "$today")])
                            .when("!is_set(issue_date)"),
                    )
                    .approval()
                    .primary()
                    .confirm("Post this invoice? It gets its number and can no longer be changed.")
                    .done("Invoice posted"),
                    CommandDef::new("cancel", "Cancel a draft invoice", "invoicing.user")
                        .transition("state", Some("draft"), "cancelled")
                        .danger()
                        .confirm("Cancel this draft invoice?")
                        .done("Invoice cancelled"),
                ],
                ext: Default::default(),
            }
            .with_ui(ModelUi {
                title: Some("{number} | {state} · {party_id.name} | {state}".into()),
                subtitle: Some("{party_id.name}".into()),
                list: vec![
                    "number".into(),
                    "party_id".into(),
                    "issue_date".into(),
                    "due_date".into(),
                    "total_minor".into(),
                    "sale_order_id".into(),
                    "state".into(),
                ],
                card: vec!["number".into(), "party_id".into(), "total_minor".into()],
                card_sum: Some("total_minor".into()),
                quick_create: vec!["party_id".into()],
                // One open group of every field: with the references the form has more than seven
                // fields, and the generated grouping would hide the number in a closed group.
                sections: vec![obop_registry::ui::UiSection {
                    label: "Invoice".into(),
                    fields: [
                        "party_id",
                        "number",
                        "state",
                        "issue_date",
                        "due_date",
                        "currency",
                        "total_minor",
                        "vat_percent",
                        "customer_address",
                        "payment_info",
                        "our_reference",
                        "their_reference",
                        "sale_order_id",
                        "credit_of",
                        "customer_name",
                        "customer_tax_id",
                    ]
                    .map(String::from)
                    .to_vec(),
                    collapsed: false,
                    show_in: vec![],
                }],
                order: Some("number desc".into()),
                default_view: Some("list".into()),
                ..Default::default()
            })
            // A posted invoice is final (no action takes it back), and so is a cancelled one.
            .with_guard(
                Guard::frozen_in("state", &["posted", "cancelled"])
                    .message("A posted or cancelled invoice cannot be changed."),
            ),
            ModelDef {
                name: "invoice_line",
                description: "One product or service on an invoice",
                read_group: "invoicing.user",
                write_group: "invoicing.user",
                access: Some(obop_registry::Access {
                    via: Some("invoice_id"),
                    ..Default::default()
                }),
                fields: vec![
                    F::new(
                        "invoice_id",
                        "The invoice the line belongs to",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .reference("invoice")
                    .required(),
                    F::new(
                        "product_id",
                        "The product invoiced",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .reference("product"),
                    F::new(
                        "description",
                        "What is invoiced",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .fill_from("product_id.name"),
                    F::new(
                        "quantity",
                        "Quantity invoiced",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .kind(FieldKind::Number)
                    .required()
                    .default_int(1),
                    F::new(
                        "unit",
                        "Unit of the quantity as printed, such as h or st",
                        NoClass,
                        false,
                        "invoicing.user",
                    ),
                    F::new(
                        "unit_price_minor",
                        "Price of one unit in minor currency units",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .kind(FieldKind::Money)
                    .required()
                    .fill_from("product_id.list_price_minor")
                    .currency_from("invoice_id.currency")
                    .aggregate("none"),
                    F::new(
                        "amount_minor",
                        "Line amount in minor units: quantity times unit price",
                        NoClass,
                        false,
                        "invoicing.user",
                    )
                    .kind(FieldKind::Money)
                    .computed("quantity * unit_price_minor")
                    .currency_from("invoice_id.currency"),
                ],
                commands: vec![],
                ext: Default::default(),
            }
            .with_ui(ModelUi {
                title: Some("{description} | {product_id.name}".into()),
                list: vec![
                    "product_id".into(),
                    "description".into(),
                    "quantity".into(),
                    "unit".into(),
                    "unit_price_minor".into(),
                    "amount_minor".into(),
                ],
                menu: Some("hidden".into()),
                ..Default::default()
            })
            .with_guard(Guard::child_of("invoice_id")),
        ],
        network_destinations: vec![],
        description: String::new(),
        translations: Default::default(),
        meta: ModuleMeta::first_party(
            "Customer invoices with a draft, posted and cancelled life cycle.",
            &["finance"],
            &["invoices", "billing"],
            "invoicing",
            &["base", "sales"],
        )
        .home("invoice"),
    };
    m.translated(&[
        include_str!("../../../../packages/labels/en/invoicing.toml"),
        include_str!("../../../../packages/labels/de/invoicing.toml"),
        include_str!("../../../../packages/labels/fr/invoicing.toml"),
        include_str!("../../../../packages/labels/pl/invoicing.toml"),
        include_str!("../../../../packages/labels/fi/invoicing.toml"),
        include_str!("../../../../packages/labels/sv/invoicing.toml"),
        include_str!("../../../../packages/labels/es/invoicing.toml"),
    ])
}

pub fn register(d: &Dispatcher, store: &Store) {
    let m = module();
    d.register_crud(&m, store);
    for command in ["post", "cancel"] {
        d.register_transition(&m, "invoice", command, store);
    }
    tie_orders(d, &m.id, store);
    keep_customer(d, &m.id, store);
    let st = store.clone();
    d.add_guard(
        &m.id,
        "invoice.update",
        true,
        Box::new(move |_, input| {
            keep_currency(&st, input)?;
            Ok(Verdict::default())
        }),
    );
}

/// The lines of an invoice are priced in its currency (D122): the currency of a draft with
/// lines is not changed. (A posted or cancelled invoice is frozen anyway.)
fn keep_currency(store: &Store, input: &Value) -> Result<(), String> {
    let Value::Map(m) = input else { return Ok(()) };
    let Some(Value::Text(id)) = m.get("id") else {
        return Ok(());
    };
    let new = match m.get("currency") {
        Some(Value::Text(t)) => t.as_str(),
        Some(Value::Null) => "",
        // Left out, or a value the write refuses anyway.
        _ => return Ok(()),
    };
    let Some(invoice) = row(store, "invoice", id)? else {
        return Ok(());
    };
    let old = word(&invoice, "currency");
    // A credit note keeps the currency of the invoice it credits: its own rule says so.
    if word(&invoice, "state") != "draft"
        || !word(&invoice, "credit_of").is_empty()
        || old.is_empty()
        || new == old
    {
        return Ok(());
    }
    if !rows_where(store, "invoice_line", "invoice_id", id)?.is_empty() {
        return Err(
            "the currency of an invoice with lines cannot be changed, since its prices are in it; delete the lines first (nothing was written)"
                .into(),
        );
    }
    Ok(())
}

/// A record of the store, its values as commands see them.
type Row = BTreeMap<String, Value>;

fn row(store: &Store, model: &str, id: &str) -> Result<Option<Row>, String> {
    let found = store.backend().get(model, id).map_err(|e| e.to_string())?;
    Ok(found.map(|f| {
        f.iter()
            .map(|(k, v)| (k.clone(), Value::from_json(v)))
            .collect()
    }))
}

/// The records of `model` whose `field` is `value`.
fn rows_where(
    store: &Store,
    model: &str,
    field: &str,
    value: &str,
) -> Result<Vec<(String, Row)>, String> {
    let found = store
        .backend()
        .find(model, field, &Value::text(value).to_json())
        .map_err(|e| e.to_string())?;
    Ok(found
        .into_iter()
        .map(|(id, f)| {
            let row = f.iter().map(|(k, v)| (k.clone(), Value::from_json(v)));
            (id, row.collect())
        })
        .collect())
}

fn word<'a>(row: &'a Row, field: &str) -> &'a str {
    match row.get(field) {
        Some(Value::Text(t)) => t,
        _ => "",
    }
}

fn amount(row: &Row, field: &str) -> i64 {
    match row.get(field) {
        Some(Value::Int(n)) => *n,
        _ => 0,
    }
}

/// The sum of the lines of the invoice `id`.
fn total(store: &Store, id: &str) -> Result<i64, String> {
    rows_where(store, "invoice_line", "invoice_id", id)?
        .iter()
        .try_fold(0i64, |sum, (_, l)| {
            amount(l, "quantity")
                .checked_mul(amount(l, "unit_price_minor"))
                .and_then(|a| sum.checked_add(a))
        })
        .ok_or_else(|| "the invoice total overflows".into())
}

/// What the invoices of a sale order bill.
struct OrderInvoices {
    /// Draft invoices of the order, credit notes left out.
    drafts: Vec<String>,
    /// The numbers of the posted invoices that are still billed; empty when the posted invoices
    /// and credit notes add up to nothing in every currency.
    billed: Vec<String>,
}

/// The invoices that name the order, and the credit notes of those that were made before a
/// credit note kept the order (found by the credit link).
fn order_invoices(store: &Store, p: &Principal, order: &str) -> Result<OrderInvoices, String> {
    let mut all = rows_where(store, "invoice", "sale_order_id", order)?;
    let mut credited = BTreeSet::new();
    let mut unnamed = Vec::new();
    for (id, _) in &all {
        for (_, link) in rows_where(store, "invoice_credit", "original_id", id)? {
            let note = word(&link, "credit_invoice_id");
            let Some(n) = row(store, "invoice", note)? else {
                continue;
            };
            if word(&n, "state") == "posted" {
                credited.insert(id.clone());
            }
            if word(&n, "sale_order_id").is_empty() {
                unnamed.push((note.to_string(), n));
            }
        }
    }
    all.extend(unnamed);
    let mut drafts = Vec::new();
    let mut sums: BTreeMap<String, i64> = BTreeMap::new();
    let mut open = Vec::new();
    let mut posted = Vec::new();
    for (id, f) in &all {
        // The invoice is an independent record, even when its order is visible.
        // Count all invoices for the billing invariant. Never identify an unseen
        // invoice, or cancel another person's draft as a side effect.
        let visible = p.allows("invoicing.user")
            && (p.allows("invoicing.manager")
                || word(f, "owner") == obop_commands::account_of(&p.id));
        match word(f, "state") {
            "draft"
                if word(f, "credit_of").is_empty()
                    && rows_where(store, "invoice_credit", "credit_invoice_id", id)?.is_empty() =>
            {
                if !visible && p.allows("invoicing.user") {
                    return Err("an invoicing manager must resolve the billing of this order first (nothing was written)".into());
                }
                drafts.push(id.clone())
            }
            "posted" => {
                let sum = total(store, id)?;
                let of = sums.entry(word(f, "currency").to_string()).or_default();
                *of = of.checked_add(sum).ok_or("the order total overflows")?;
                let number = match word(f, "number") {
                    _ if !visible => "[restricted]".to_string(),
                    "" => id.clone(),
                    n => n.to_string(),
                };
                if sum > 0 && !credited.contains(id) {
                    open.push(number.clone());
                }
                posted.push(number);
            }
            _ => {}
        }
    }
    let billed = match sums.values().all(|s| *s == 0) {
        true => Vec::new(),
        false if open.is_empty() => posted,
        false => open,
    };
    Ok(OrderInvoices { drafts, billed })
}

/// Why an order is not confirmed (again): it is billed already, or a draft invoice waits.
fn confirmable(store: &Store, p: &Principal, order: &str) -> Result<(), String> {
    let found = order_invoices(store, p, order)?;
    if !found.billed.is_empty() {
        return Err(format!(
            "the order is still billed by invoice {}; credit it before confirming the order again (nothing was written)",
            found.billed.join(", ")
        ));
    }
    if !found.drafts.is_empty() {
        return Err(
            "the order still has a draft invoice; cancel it before confirming the order again (nothing was written)"
                .into(),
        );
    }
    Ok(())
}

/// Why an order is not cancelled, else what cancelling it also needs: its drafts go with it.
fn cancellable(store: &Store, p: &Principal, order: &str) -> Result<Verdict, String> {
    let found = order_invoices(store, p, order)?;
    if !found.billed.is_empty() {
        return Err(format!(
            "the order is still billed by invoice {}; credit it before cancelling the order (nothing was written)",
            found.billed.join(", ")
        ));
    }
    let mut verdict = Verdict::default();
    if !found.drafts.is_empty() {
        if !p.allows("invoicing.user") {
            return Err(
                "cancelling this order cancels its draft invoice, which needs the invoicing.user group (nothing was written)"
                    .into(),
            );
        }
        verdict.requires.push("invoicing.user");
    }
    Ok(verdict)
}

/// Why the invoice a call posts is not posted: its sale order is cancelled.
fn postable(store: &Store, input: &Value) -> Result<(), String> {
    let Value::Map(m) = input else { return Ok(()) };
    let Some(Value::Text(id)) = m.get("id") else {
        return Ok(());
    };
    let Some(invoice) = row(store, "invoice", id)? else {
        return Ok(());
    };
    if word(&invoice, "state") != "draft" {
        return Ok(());
    }
    let order = match m.get("sale_order_id") {
        Some(Value::Text(t)) => t.as_str(),
        Some(_) => "",
        None => word(&invoice, "sale_order_id"),
    };
    let Some(order) = row(store, "sale_order", order)? else {
        return Ok(());
    };
    if word(&order, "state") == "cancelled" && total(store, id)? > 0 {
        return Err(
            "the order of this invoice is cancelled, so it is not posted; cancel the invoice (nothing was written)"
                .into(),
        );
    }
    Ok(())
}

/// The id a call names when it moves the record's state to `to`: the action, or an `update`
/// that sets the state on a record that is not there yet.
fn moves_to<'a>(
    store: &Store,
    model: &str,
    update: bool,
    to: &str,
    input: &'a Value,
) -> Result<Option<&'a str>, String> {
    let Value::Map(m) = input else {
        return Ok(None);
    };
    let Some(Value::Text(id)) = m.get("id") else {
        return Ok(None);
    };
    if update {
        if !matches!(m.get("state"), Some(Value::Text(s)) if s == to) {
            return Ok(None);
        }
        if row(store, model, id)?.is_some_and(|r| word(&r, "state") == to) {
            return Ok(None);
        }
    }
    Ok(Some(id))
}

/// An order is billed once (D122): it is not confirmed again or cancelled while it is billed,
/// cancelling it cancels its draft invoices, and a draft of a cancelled order is not posted.
fn tie_orders(d: &Dispatcher, module: &str, store: &Store) {
    // The orders a call is about to cancel, for the observer that cancels their drafts.
    let cancels: Arc<Mutex<HashSet<String>>> = Arc::default();
    for (command, update) in [("sale_order.confirm", false), ("sale_order.update", true)] {
        let st = store.clone();
        d.add_guard(
            module,
            command,
            true,
            Box::new(move |p, input| {
                if let Some(order) = moves_to(&st, "sale_order", update, "confirmed", input)? {
                    confirmable(&st, p, order)?;
                }
                Ok(Verdict::default())
            }),
        );
    }
    for (command, update) in [("sale_order.cancel", false), ("sale_order.update", true)] {
        let (st, marks) = (store.clone(), cancels.clone());
        d.add_guard(
            module,
            command,
            true,
            Box::new(move |p, input| {
                let Some(order) = moves_to(&st, "sale_order", update, "cancelled", input)? else {
                    return Ok(Verdict::default());
                };
                let verdict = cancellable(&st, p, order)?;
                marks
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(order.to_string());
                Ok(verdict)
            }),
        );
    }
    for (command, update) in [("invoice.post", false), ("invoice.update", true)] {
        let st = store.clone();
        d.add_guard(
            module,
            command,
            true,
            Box::new(move |_, input| {
                if moves_to(&st, "invoice", update, "posted", input)?.is_some() {
                    postable(&st, input)?;
                }
                Ok(Verdict::default())
            }),
        );
    }
    let st = store.clone();
    d.observe(
        module,
        Box::new(move |id, p, input, _| {
            if id != "sale_order.cancel" && id != "sale_order.update" {
                return;
            }
            let Value::Map(m) = input else { return };
            let Some(Value::Text(order)) = m.get("id") else {
                return;
            };
            if !cancels
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(order)
            {
                return;
            }
            if let Err(e) = cancel_drafts(&st, p, order) {
                eprintln!(
                    "the order was cancelled but its draft invoice could not be: {e}; cancel the draft invoice"
                );
            }
        }),
    );
}

/// A posted invoice keeps the name and the VAT number its customer had when it was posted, so that
/// renaming the contact, or erasing it, does not change an issued invoice. A guard marks the draft
/// that a call takes to posted; an observer copies the two after the post succeeded. An invoice
/// posted before keeps none, and prints the contact.
fn keep_customer(d: &Dispatcher, module: &str, store: &Store) {
    let posting: Arc<Mutex<HashSet<String>>> = Arc::default();
    for (command, update) in [("invoice.post", false), ("invoice.update", true)] {
        let (st, marks) = (store.clone(), posting.clone());
        d.add_guard(
            module,
            command,
            true,
            Box::new(move |_, input| {
                if let Some(id) = moves_to(&st, "invoice", update, "posted", input)? {
                    let mut marks = marks.lock().unwrap_or_else(|e| e.into_inner());
                    marks.insert(id.to_string());
                }
                Ok(Verdict::default())
            }),
        );
    }
    let st = store.clone();
    d.observe(
        module,
        Box::new(move |id, _, input, _| {
            if id != "invoice.post" && id != "invoice.update" {
                return;
            }
            let Value::Map(m) = input else { return };
            let Some(Value::Text(invoice)) = m.get("id") else {
                return;
            };
            let mut marks = posting.lock().unwrap_or_else(|e| e.into_inner());
            if !marks.remove(invoice) {
                return;
            }
            drop(marks);
            if let Err(e) = copy_customer(&st, invoice) {
                eprintln!(
                    "the invoice was posted but its customer's name could not be kept on it: {e}"
                );
            }
        }),
    );
}

/// Copy the customer's name and VAT number onto the posted invoice `id`.
fn copy_customer(store: &Store, id: &str) -> Result<(), String> {
    let Some(invoice) = row(store, "invoice", id)? else {
        return Ok(());
    };
    // (A mark left by a call that failed: that invoice is still a draft.)
    if word(&invoice, "state") != "posted" {
        return Ok(());
    }
    let Some(party) = row(store, "party", word(&invoice, "party_id"))? else {
        return Ok(());
    };
    let kept = [("customer_name", "name"), ("customer_tax_id", "tax_id")]
        .into_iter()
        .map(|(to, from)| {
            let v = party.get(from).cloned().unwrap_or(Value::Null);
            (to.to_string(), v)
        })
        .collect();
    store.update("invoice", id, kept)
}

/// The draft invoices of a cancelled order go with it.
fn cancel_drafts(store: &Store, p: &Principal, order: &str) -> Result<(), String> {
    if !p.allows("invoicing.user")
        || !row(store, "sale_order", order)?.is_some_and(|o| word(&o, "state") == "cancelled")
    {
        return Ok(());
    }
    for id in order_invoices(store, p, order)?.drafts {
        let cancelled = BTreeMap::from([("state".to_string(), Value::text("cancelled"))]);
        store.update("invoice", &id, cancelled)?;
    }
    Ok(())
}

/// A demo draft invoice for `order_id` with one line. Written straight into the store, as
/// seeds are, so it has no number until it is posted.
pub fn seed(store: &Store, order_id: &str) -> String {
    let mut fields: BTreeMap<String, Value> = [
        ("owner".to_string(), Value::text("dev-sales")),
        ("sale_order_id".to_string(), Value::text(order_id)),
        ("state".to_string(), Value::text("draft")),
    ]
    .into();
    // The customer of the order, as the draft of a confirmed order has it.
    if let Some(party @ Value::Text(_)) = store.field("sale_order", order_id, "party_id") {
        fields.insert("party_id".into(), party);
    }
    let invoice = store.insert("invoice", fields).expect("seed");
    store
        .insert(
            "invoice_line",
            [
                ("invoice_id".to_string(), Value::text(&invoice)),
                ("description".to_string(), Value::text("Consulting")),
                ("quantity".to_string(), Value::Int(1)),
                ("unit_price_minor".to_string(), Value::Int(120_000)),
            ]
            .into(),
        )
        .expect("seed");
    invoice
}

#[cfg(test)]
mod tests {
    use super::*;
    use obop_commands::Vault;
    use obop_commands::{CallError, Principal, Surface};

    /// The list shows when an invoice was issued and when it is due (U063).
    #[test]
    fn the_list_shows_the_dates_of_an_invoice() {
        let m = module();
        let invoice = m.models.iter().find(|x| x.name == "invoice").unwrap();
        let ui = invoice.ext.ui.as_ref().unwrap();
        let columns = [
            "number",
            "party_id",
            "issue_date",
            "due_date",
            "total_minor",
            "sale_order_id",
            "state",
        ];
        assert_eq!(ui.list, columns);
    }

    /// A seeded draft with a customer, ready to post.
    fn billed(s: &Store) -> String {
        let id = seed(s, "o1");
        let party = [("party_id".to_string(), Value::text("p1"))];
        s.update("invoice", &id, party.into()).unwrap();
        id
    }

    #[test]
    fn passes_gate() {
        assert!(obop_registry::check_module(&module()).is_empty());
    }

    #[test]
    fn agent_proposes_human_posts() {
        let (d, s) = (Dispatcher::new(), Store::new());
        d.set_clock(std::sync::Arc::new(|| 1_790_000_000)); // September 2026
        register(&d, &s);
        let id = billed(&s);
        let i = Value::map([("id", Value::text(&id))]);
        let agent = Principal::agent("a", &["invoicing.manager"], &["invoicing.manager"]);
        let mut v = Vault::new();
        let Err(CallError::ApprovalRequired { plan_id }) =
            d.call(Surface::Mcp, &agent, &mut v, "invoice.post", &i)
        else {
            panic!()
        };
        assert_eq!(s.field("invoice", &id, "state"), Some(Value::text("draft")));
        // The approver reads the invoice too (D97: a person who cannot read the record does not
        // decide it).
        let human = Principal::user("h", &["invoicing.user", "invoicing.manager"]);
        d.approve(&human, &mut v, &plan_id).unwrap();
        assert_eq!(
            s.field("invoice", &id, "state"),
            Some(Value::text("posted"))
        );
        assert_eq!(
            s.field("invoice", &id, "number"),
            Some(Value::text("INV-2026-00001"))
        );
    }

    /// The dates are optional (an invoice without them still posts, as above); when both are set,
    /// the due date may not be before the issue date.
    #[test]
    fn an_invoice_posts_only_when_its_due_date_is_not_before_its_issue_date() {
        let (d, s) = (Dispatcher::new(), Store::new());
        d.set_clock(std::sync::Arc::new(|| 1_790_000_000)); // September 2026
        register(&d, &s);
        let manager = Principal::user("m", &["invoicing.user", "invoicing.manager"]);
        let mut v = Vault::new();
        let mut call =
            |cmd: &str, input: Value| d.call(Surface::Rest, &manager, &mut v, cmd, &input);
        let dates = |id: &str, issue: &str, due: &str| {
            Value::map([
                ("id", Value::text(id)),
                ("issue_date", Value::text(issue)),
                ("due_date", Value::text(due)),
            ])
        };
        let post = |id: &str| Value::map([("id", Value::text(id))]);

        let id = billed(&s);
        call("invoice.update", dates(&id, "2026-11-13", "2026-11-01")).unwrap();
        let e = format!("{:?}", call("invoice.post", post(&id)).unwrap_err());
        assert!(
            e.contains("Set a due date on or after the issue date before posting the invoice."),
            "{e}"
        );
        assert_eq!(s.field("invoice", &id, "state"), Some(Value::text("draft")));

        call("invoice.update", dates(&id, "2026-11-13", "2026-12-13")).unwrap();
        call("invoice.post", post(&id)).unwrap();
        assert_eq!(
            s.field("invoice", &id, "state"),
            Some(Value::text("posted"))
        );
        assert_eq!(
            s.field("invoice", &id, "issue_date"),
            Some(Value::text("2026-11-13"))
        );
        assert_eq!(
            s.field("invoice", &id, "due_date"),
            Some(Value::text("2026-12-13"))
        );

        // Due on the day it is issued is allowed.
        let same_day = billed(&s);
        call(
            "invoice.update",
            dates(&same_day, "2026-11-13", "2026-11-13"),
        )
        .unwrap();
        call("invoice.post", post(&same_day)).unwrap();
        assert_eq!(
            s.field("invoice", &same_day, "state"),
            Some(Value::text("posted"))
        );
    }

    /// An approval the store refuses at any one call of its run, before anything changed: the plan
    /// is still there for the retry, however the engine worded the error (the assertion of
    /// `invoice.post` wraps what its read said). Every position of the run is tried in turn.
    #[test]
    fn an_approval_refused_before_it_changed_anything_can_be_approved_again() {
        use obop_storage::fault;
        let (flaky, backend) = obop_storage::testing::Flaky::memory();
        let (d, s) = (Dispatcher::new(), Store::over(backend));
        d.set_clock(std::sync::Arc::new(|| 1_790_000_000));
        register(&d, &s);
        let agent = Principal::agent("a", &["invoicing.manager"], &["invoicing.manager"]);
        // The approver reads the invoice too (D97: a person who cannot read the record does not
        // decide it).
        let human = Principal::user("h", &["invoicing.user", "invoicing.manager"]);
        let (mut refused_before_a_change, mut positions) = (0, 0);
        for skip in 0..40 {
            let id = billed(&s);
            let i = Value::map([("id", Value::text(&id))]);
            let mut v = Vault::new();
            let Err(CallError::ApprovalRequired { plan_id }) =
                d.call(Surface::Mcp, &agent, &mut v, "invoice.post", &i)
            else {
                panic!("a proposal")
            };
            positions += 1;
            fault::begin_request(Default::default());
            flaky.refuse_call_after(skip);
            let first = d.approve(&human, &mut v, &plan_id);
            let out = fault::end_request();
            flaky.allow_models();
            match first {
                Ok(_) => continue,               // the refusal came after the work, or never
                Err(_) if out.wrote => continue, // it ran: the plan is rightly gone
                Err(e) => {
                    refused_before_a_change += 1;
                    // Nothing was changed, so the retry finds the plan and posts the invoice.
                    d.approve(&human, &mut v, &plan_id)
                        .unwrap_or_else(|r| panic!("skip {skip}: {e:?}, then the retry: {r:?}"));
                    assert_eq!(
                        s.field("invoice", &id, "state"),
                        Some(Value::text("posted")),
                        "skip {skip}"
                    );
                }
            }
        }
        assert!(
            refused_before_a_change >= 3,
            "the sweep reached the run: {refused_before_a_change} of {positions}"
        );
    }

    fn msg(r: Result<obop_commands::Response, CallError>) -> String {
        match r {
            Err(CallError::Handler(m)) => m,
            other => panic!("{other:?}"),
        }
    }

    /// A plain `invoicing.user` can edit invoices but cannot post one by setting `state`; the
    /// manager can, and the update runs the real post action, so the number is assigned.
    #[test]
    fn posting_by_update_needs_the_manager_and_still_numbers_the_invoice() {
        let (d, s) = (Dispatcher::new(), Store::new());
        d.set_clock(std::sync::Arc::new(|| 1_790_000_000)); // September 2026
        register(&d, &s);
        let user = Principal::user("dev-sales", &["invoicing.user"]);
        let manager = Principal::user("m", &["invoicing.user", "invoicing.manager"]);
        let bot = Principal::agent(
            "a",
            &["invoicing.user", "invoicing.manager"],
            &["invoicing.user", "invoicing.manager"],
        );
        let id = billed(&s);
        let set = |p: &Principal, st: &str| {
            d.call(
                Surface::Rest,
                p,
                &mut Vault::new(),
                "invoice.update",
                &Value::map([("id", Value::text(&id)), ("state", Value::text(st))]),
            )
        };
        let e = msg(set(&user, "posted"));
        assert!(
            e.contains("post action") && e.contains("invoicing.manager"),
            "{e}"
        );
        assert_eq!(s.field("invoice", &id, "state"), Some(Value::text("draft")));
        // Creating a posted invoice is refused outright.
        let e = msg(d.call(
            Surface::Rest,
            &manager,
            &mut Vault::new(),
            "invoice.create",
            &Value::map([("state", Value::text("posted"))]),
        ));
        assert!(e.contains("starts as \"draft\""), "{e}");
        // An agent only proposes; the manager approves; the number is assigned.
        let Err(CallError::ApprovalRequired { plan_id }) = set(&bot, "posted") else {
            panic!("agent must only propose")
        };
        assert_eq!(s.field("invoice", &id, "state"), Some(Value::text("draft")));
        d.approve(&manager, &mut Vault::new(), &plan_id).unwrap();
        assert_eq!(
            s.field("invoice", &id, "state"),
            Some(Value::text("posted"))
        );
        assert_eq!(
            s.field("invoice", &id, "number"),
            Some(Value::text("INV-2026-00001"))
        );
        // A posted invoice does not go back.
        let e = msg(set(&manager, "draft"));
        assert!(e.contains("no transition leaves \"posted\""), "{e}");
        // Cancelling a draft is open to the user.
        let id2 = seed(&s, "o2");
        d.call(
            Surface::Rest,
            &user,
            &mut Vault::new(),
            "invoice.update",
            &Value::map([
                ("id", Value::text(&id2)),
                ("state", Value::text("cancelled")),
            ]),
        )
        .unwrap();
        assert_eq!(
            s.field("invoice", &id2, "state"),
            Some(Value::text("cancelled"))
        );
    }

    /// B22 for the built-in invoice: a posted invoice and its lines are fixed (D77), and a new
    /// draft takes the instance currency (D95).
    #[test]
    fn a_posted_invoice_and_its_lines_cannot_be_changed() {
        let (d, s) = (Dispatcher::new(), Store::new());
        d.set_clock(std::sync::Arc::new(|| 1_790_000_000));
        register(&d, &s);
        let id = billed(&s);
        let line = s
            .insert(
                "invoice_line",
                [
                    ("invoice_id".to_string(), Value::text(&id)),
                    ("quantity".to_string(), Value::Int(1)),
                    ("unit_price_minor".to_string(), Value::Int(500)),
                ]
                .into(),
            )
            .unwrap();
        let m = Principal::user("m", &["invoicing.user", "invoicing.manager"]);
        let call = |cmd: &str, i: Value| d.call(Surface::Rest, &m, &mut Vault::new(), cmd, &i);
        let code = |r: Result<obop_commands::Response, CallError>| match r {
            Err(e) => obop_commands::errors::classify(&e).code,
            Ok(v) => panic!("expected a refusal, got {:?}", v.value),
        };
        let by_id = |i: &str| Value::map([("id", Value::text(i))]);
        call("invoice.post", by_id(&id)).unwrap();
        let set = |model: &str, i: &str, k: &str, v: Value| {
            call(
                &format!("{model}.update"),
                Value::map([("id", Value::text(i)), (k, v)]),
            )
        };
        assert_eq!(
            code(set("invoice", &id, "currency", Value::text("USD"))),
            "immutable_record"
        );
        assert_eq!(
            code(set("invoice_line", &line, "quantity", Value::Int(9))),
            "immutable_record"
        );
        assert_eq!(
            code(call("invoice_line.delete", by_id(&line))),
            "immutable_record"
        );
        assert_eq!(code(call("invoice.delete", by_id(&id))), "immutable_record");
        let fresh = call("invoice.create", Value::map([])).unwrap().value;
        let Value::Map(fresh) = fresh else { panic!() };
        assert_eq!(fresh["currency"], Value::text("EUR"));
    }
}
