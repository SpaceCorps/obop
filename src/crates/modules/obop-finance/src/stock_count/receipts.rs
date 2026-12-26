//! The receipts of purchase orders, kept true between the order and the stock:
//!
//! - receiving an order (`purchase_order.receive`) books only what no receipt with its number
//!   books yet, so a delivery that the warehouse already booked by hand is not booked twice; and
//!   it is refused while drafts wait to book more of a product than arrived;
//! - once no receipt of a product still waits, the units booked in for a received order are
//!   written to its lines (`received_quantity`), so a correction by the warehouse is what the
//!   order says.
//!
//! A receipt is a stock move of kind receipt whose source document (`origin`) is the order's
//! number. Both rules run under the dispatcher's transaction lock, so no move comes between their
//! steps.

use obop_commands::{Dispatcher, Store, Value};
use obop_storage::{Backend, Fields, Op};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};

const MOVE: &str = "inventory_move";
const ORDER: &str = "purchase_order";
const LINE: &str = "purchase_order_line";

fn text(f: &Fields, k: &str) -> String {
    f.get(k).and_then(J::as_str).unwrap_or_default().to_string()
}

fn units(f: &Fields, k: &str) -> i64 {
    f.get(k).and_then(J::as_i64).unwrap_or(0)
}

fn record_id(v: &Value) -> String {
    match v {
        Value::Map(m) => match m.get("id") {
            Some(Value::Text(t)) => t.clone(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Whether a move brings goods in from a supplier: of kind receipt, or with no kind and no place it
/// leaves (made before moves had a kind).
fn is_receipt(m: &Fields) -> bool {
    match text(m, "kind").as_str() {
        "receipt" => true,
        "" => text(m, "from_location_id").is_empty() && !text(m, "to_location_id").is_empty(),
        _ => false,
    }
}

/// The receipts that carry `number` and are not cancelled, oldest first.
fn receipts(b: &dyn Backend, number: &str) -> Result<Vec<(String, Fields)>, String> {
    if number.is_empty() {
        return Ok(Vec::new());
    }
    let mut rows: Vec<(String, Fields)> = b
        .find(MOVE, "origin", &J::from(number))
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|(_, m)| text(m, "state") != "cancelled" && is_receipt(m))
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(rows)
}

/// The lines of an order, oldest first.
fn lines(b: &dyn Backend, order: &str) -> Result<Vec<(String, Fields)>, String> {
    let mut rows = b
        .find(LINE, "order_id", &J::from(order))
        .map_err(|e| e.to_string())?;
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(rows)
}

/// Units per product: the receipt quantity of the lines, as `receive` books it.
fn arrived_per_product(lines: &[(String, Fields)]) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    for (_, l) in lines {
        let n = l
            .get("received_quantity")
            .and_then(J::as_i64)
            .unwrap_or_else(|| units(l, "quantity"));
        *out.entry(text(l, "product_id")).or_insert(0) += n;
    }
    out
}

/// Write the units booked in for `product` to the lines of the received order `number`, once no
/// receipt of that product still waits. An order with the product on several lines is filled in
/// their order; the last one takes what is left.
fn settle_lines(b: &dyn Backend, number: &str, product: &str) -> Result<(), String> {
    let Some((order, o)) = b
        .find(ORDER, "number", &J::from(number))
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
    else {
        return Ok(());
    };
    if text(&o, "state") != "received" {
        return Ok(());
    }
    let booked: Vec<(String, Fields)> = receipts(b, number)?
        .into_iter()
        .filter(|(_, m)| text(m, "product_id") == product)
        .collect();
    if booked.iter().any(|(_, m)| text(m, "state") == "draft") {
        return Ok(());
    }
    let mut left: i64 = booked.iter().map(|(_, m)| units(m, "quantity")).sum();
    let of_product: Vec<(String, Fields)> = lines(b, &order)?
        .into_iter()
        .filter(|(_, l)| text(l, "product_id") == product)
        .collect();
    let last = of_product.len().saturating_sub(1);
    let mut ops = Vec::new();
    for (i, (id, l)) in of_product.into_iter().enumerate() {
        let ordered = units(&l, "quantity");
        let take = if i == last {
            left.max(0)
        } else {
            left.clamp(0, ordered.max(0))
        };
        left -= take;
        // Empty means the quantity ordered arrived, as on a line that was never short.
        let want = if take == ordered {
            J::Null
        } else {
            json!(take)
        };
        if l.get("received_quantity").cloned().unwrap_or(J::Null) != want {
            let mut patch = Fields::new();
            patch.insert("received_quantity".into(), want);
            ops.push(Op::Patch {
                model: LINE.into(),
                id,
                patch,
                expect: Vec::new(),
            });
        }
    }
    if !ops.is_empty() {
        b.apply_checked(&ops).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// `purchase_order.receive` with receipts under the order's number already there.
fn receive(
    b: &dyn Backend,
    input: &Value,
    inner: &dyn Fn(&Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let id = record_id(input);
    let order = b.get(ORDER, &id).map_err(|e| e.to_string())?;
    let number = order.map(|o| text(&o, "number")).unwrap_or_default();
    let before = receipts(b, &number)?;
    if before.is_empty() {
        return inner(input);
    }
    let arrived = arrived_per_product(&lines(b, &id)?);
    let mut booked: BTreeMap<String, i64> = BTreeMap::new();
    let mut waiting: BTreeMap<String, String> = BTreeMap::new();
    for (_, m) in &before {
        let product = text(m, "product_id");
        *booked.entry(product.clone()).or_insert(0) += units(m, "quantity").max(0);
        if text(m, "state") == "draft" {
            waiting
                .entry(product)
                .or_insert_with(|| text(m, "reference"));
        }
    }
    for (product, reference) in &waiting {
        let came = arrived.get(product).copied().unwrap_or(0);
        if booked.get(product).copied().unwrap_or(0) > came {
            return Err(format!(
                "stock move {reference} waits to book more of this product for order {number} than arrived ({came} units); correct or cancel it first"
            ));
        }
    }
    let out = inner(input)?;
    // What the earlier receipts book comes off the new drafts.
    let old: Vec<&String> = before.iter().map(|(id, _)| id).collect();
    let mut left = booked.clone();
    let mut ops = Vec::new();
    for (mid, m) in receipts(b, &number)? {
        if old.contains(&&mid) || text(&m, "state") != "draft" {
            continue;
        }
        let Some(rest) = left.get_mut(&text(&m, "product_id")) else {
            continue;
        };
        let q = units(&m, "quantity");
        let cut = q.min(*rest).max(0);
        if cut == 0 {
            continue;
        }
        *rest -= cut;
        let mut patch = Fields::new();
        if cut == q {
            patch.insert("state".into(), json!("cancelled"));
        } else {
            patch.insert("quantity".into(), json!(q - cut));
        }
        ops.push(Op::Patch {
            model: MOVE.into(),
            id: mid,
            patch,
            expect: vec![("state".into(), json!("draft"))],
        });
    }
    let failed = |e: String| {
        format!(
            "order {number} is received, but its earlier receipts could not be taken into account: {e}"
        )
    };
    if !ops.is_empty() {
        b.apply_checked(&ops).map_err(|e| failed(e.to_string()))?;
    }
    for product in booked.keys() {
        settle_lines(b, &number, product).map_err(failed)?;
    }
    Ok(out)
}

/// The order number and product of a receipt that quotes a number, after it was validated or
/// cancelled; other moves have nothing to write.
fn quoting(b: &dyn Backend, id: &str) -> Result<Option<(String, String)>, String> {
    let Some(m) = b.get(MOVE, id).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let number = text(&m, "origin");
    if number.is_empty() || !is_receipt(&m) {
        return Ok(None);
    }
    Ok(Some((number, text(&m, "product_id"))))
}

pub(super) fn register(d: &Arc<Dispatcher>, store: &Store) {
    let weak: Weak<Dispatcher> = Arc::downgrade(d);
    let b = store.backend();
    d.around(
        "purchase_order.receive",
        Box::new(move |_, input, inner| {
            let d = weak.upgrade().ok_or("the dispatcher is gone")?;
            d.serialized(|| receive(&*b, input, inner))?
        }),
    );
    for command in ["inventory_move.validate", "inventory_move.cancel"] {
        let weak: Weak<Dispatcher> = Arc::downgrade(d);
        let b = store.backend();
        d.around(
            command,
            Box::new(move |_, input, inner| {
                let out = inner(input)?;
                let d = weak.upgrade().ok_or("the dispatcher is gone")?;
                // The move is done either way: a line that could not be written is only said.
                // Each call reads the moves as they are after its own, so the last one wins.
                let written = quoting(&*b, &record_id(input)).and_then(|found| match found {
                    Some((number, product)) => {
                        d.serialized(|| settle_lines(&*b, &number, &product))?
                    }
                    None => Ok(()),
                });
                if let Err(e) = written {
                    eprintln!("purchase receipt: {e}");
                }
                Ok(out)
            }),
        );
    }
}
