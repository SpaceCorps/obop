//! Stock financial commands, registered together before the package installer runs.
//! The host owns authentication, CLI arguments and output. Both SIE entry points
//! use the same dispatcher and store as the other commands.

mod bank_matching;
mod company_settings;
pub mod e_document;
mod expense_policy;
mod invoice_credit;
mod invoice_posting;
mod pos_cash;
mod purchase_currency;
pub mod sie;
mod stock_count;
mod time_billing;
mod vat;
mod vat_text;

use obop_commands::{Dispatcher, Store};
use std::sync::Arc;

/// Install the stock commands and their posting and approval hooks in order.
pub fn register(d: &Arc<Dispatcher>, store: &Store) {
    sie::command::register(d, store);
    vat::register(d, store);
    invoice_posting::register(d, store);
    invoice_credit::register(d, store);
    time_billing::register(d, store);
    bank_matching::register(d, store);
    stock_count::register(d, store);
    expense_policy::register(d, store);
    pos_cash::register(d, store);
    periods::register(d, store);
    purchase_currency::register(d, store);
}

/// Closing a period or a fiscal year, and where a period lies. A closed month or year freezes its
/// entries (the `lock_date` of `accounting_move`), so nothing that is not posted may be left in it.
mod periods {
    use crate::vat_text::{listed, say};
    use obop_commands::{Dispatcher, Store, Value};
    use obop_storage::Fields;
    use serde_json::Value as J;
    use std::sync::Arc;

    /// The unposted entries named in one refusal.
    const NAMED: usize = 10;

    pub(crate) fn register(d: &Arc<Dispatcher>, store: &Store) {
        for (command, model) in [
            ("accounting_period.close", "accounting_period"),
            ("accounting_fiscal_year.close", "accounting_fiscal_year"),
        ] {
            let (st, dw) = (store.clone(), Arc::downgrade(d));
            d.around(
                command,
                Box::new(move |_, input, run| {
                    let d = dw.upgrade().ok_or("the dispatcher is gone")?;
                    d.serialized(|| {
                        if let Some(id) = argument(input, "id") {
                            no_unposted_entry(&st, model, &id)?;
                        }
                        run(input)
                    })?
                }),
            );
        }
        for command in ["accounting_period.create", "accounting_period.update"] {
            let st = store.clone();
            d.screen(
                command,
                Box::new(move |_, input| {
                    within_its_year(&st, input)?;
                    Ok(None)
                }),
            );
        }
    }

    fn argument(input: &Value, name: &str) -> Option<String> {
        let Value::Map(m) = input else {
            return None;
        };
        match m.get(name) {
            Some(Value::Text(t)) if !t.is_empty() => Some(t.clone()),
            _ => None,
        }
    }

    fn text(f: &Fields, k: &str) -> String {
        f.get(k).and_then(J::as_str).unwrap_or_default().to_string()
    }

    fn row(store: &Store, model: &str, id: &str) -> Result<Option<Fields>, String> {
        store.backend().get(model, id).map_err(|e| e.to_string())
    }

    /// Refuse to close while a draft entry is dated in the days: once closed it could be neither
    /// posted, moved nor cancelled.
    fn no_unposted_entry(store: &Store, model: &str, id: &str) -> Result<(), String> {
        let Some(closing) = row(store, model, id)? else {
            return Ok(());
        };
        let (from, to) = (text(&closing, "start_on"), text(&closing, "end_on"));
        let backend = store.backend();
        let journals: std::collections::HashMap<String, String> = backend
            .list("accounting_journal")
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|(id, f)| (id, text(&f, "code")))
            .collect();
        let mut left: Vec<String> = backend
            .find("accounting_move", "state", &J::from("draft"))
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|(_, m)| {
                let date = text(m, "date");
                from <= date && date <= to
            })
            .map(|(_, m)| {
                let reference = text(&m, "reference");
                let label = if reference.is_empty() {
                    journals.get(&text(&m, "journal_id")).cloned()
                } else {
                    Some(reference)
                };
                format!("{} {}", text(&m, "date"), label.unwrap_or_default())
            })
            .collect();
        if left.is_empty() {
            return Ok(());
        }
        left.sort();
        Err(say(
            [
                "Entries dated in {name} are not posted: {list}. Post them, cancel them or change their date, then close it.",
                "Buchungen mit Datum in {name} sind nicht gebucht: {list}. Buchen Sie sie, stornieren Sie sie oder ändern Sie ihr Datum, und schließen Sie dann ab.",
                "Des écritures datées dans {name} ne sont pas comptabilisées : {list}. Comptabilisez-les, annulez-les ou changez leur date, puis clôturez.",
                "Zapisy z datą w okresie {name} nie są zaksięgowane: {list}. Zaksięguj je, anuluj albo zmień ich datę, a potem zamknij.",
                "Kaudelle {name} päivättyjä tositteita ei ole kirjattu: {list}. Kirjaa tai peruuta ne tai muuta niiden päivämäärää ja sulje sitten.",
                "Verifikationer daterade i {name} är inte bokförda: {list}. Bokför dem, makulera dem eller ändra deras datum och stäng sedan.",
                "Hay asientos con fecha en {name} sin contabilizar: {list}. Contabilícelos, anúlelos o cambie su fecha y ciérrelo después.",
            ],
            &[
                ("name", &text(&closing, "name")),
                ("list", &listed(left.iter(), NAMED)),
            ],
        ))
    }

    /// A period lies inside the days of the fiscal year it belongs to.
    fn within_its_year(store: &Store, input: &Value) -> Result<(), String> {
        let stored = match argument(input, "id") {
            Some(id) => row(store, "accounting_period", &id)?.unwrap_or_default(),
            None => Fields::new(),
        };
        let given = |k: &str| argument(input, k);
        if ["fiscal_year_id", "start_on", "end_on"]
            .iter()
            .all(|k| given(k).is_none())
        {
            return Ok(());
        }
        let value = |k: &str| given(k).unwrap_or_else(|| text(&stored, k));
        let Some(year) = row(store, "accounting_fiscal_year", &value("fiscal_year_id"))? else {
            return Ok(());
        };
        let (from, to) = (value("start_on"), value("end_on"));
        let (first, last) = (text(&year, "start_on"), text(&year, "end_on"));
        if from.is_empty() || to.is_empty() || (first <= from && to <= last) {
            return Ok(());
        }
        Err(say(
            [
                "The period must lie inside its fiscal year {name} ({first} to {last}).",
                "Der Zeitraum muss innerhalb seines Geschäftsjahres {name} liegen ({first} bis {last}).",
                "La période doit se situer dans son exercice {name} (du {first} au {last}).",
                "Okres musi mieścić się w swoim roku obrotowym {name} ({first} – {last}).",
                "Kauden on oltava tilikautensa {name} sisällä ({first} – {last}).",
                "Perioden måste ligga inom sitt räkenskapsår {name} ({first} till {last}).",
                "El periodo debe estar dentro de su ejercicio {name} (del {first} al {last}).",
            ],
            &[
                ("name", &text(&year, "name")),
                ("first", &first),
                ("last", &last),
            ],
        ))
    }
}

#[cfg(test)]
mod tests;
