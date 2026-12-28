//! The lines of a purchase order are priced in its currency (D122): the currency of an order with
//! lines is not changed, since nothing converts the prices. The sale order and the invoice hold
//! the same rule. A screen, so that it stays when the `purchase` package is installed again.

use obop_commands::{Dispatcher, Store, Value};
use std::sync::Arc;

pub(crate) fn register(d: &Arc<Dispatcher>, store: &Store) {
    let st = store.clone();
    d.screen(
        "purchase_order.update",
        Box::new(move |_, input| {
            keep_currency(&st, input)?;
            Ok(None)
        }),
    );
}

/// A draft and a sent order are checked here; a confirmed, received or cancelled one is frozen
/// by the `purchase` package and refused as a whole when the update runs.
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
    let same = match store.field("purchase_order", id, "currency") {
        Some(Value::Text(old)) => old.is_empty() || old == new,
        _ => true,
    };
    let frozen = matches!(
        store.field("purchase_order", id, "state"),
        Some(Value::Text(s)) if ["confirmed", "received", "cancelled"].contains(&s.as_str())
    );
    if same || frozen {
        return Ok(());
    }
    let lines = store
        .backend()
        .find(
            "purchase_order_line",
            "order_id",
            &Value::text(id).to_json(),
        )
        .map_err(|e| e.to_string())?;
    if !lines.is_empty() {
        return Err(
            "the currency of an order with lines cannot be changed, since its prices are in it; delete the lines first (nothing was written)"
                .into(),
        );
    }
    Ok(())
}
