//! A draft invoice: its body, the look for one that is already there, and what to make of an
//! invoice read back.

use obop_operation::{decimal_number, is_date};
use serde_json::{Map, Value, json};

use crate::facts::{Code, Facts};
use crate::operations::draft_create;
use crate::read::{Customer, Invoice};
use crate::stop::Stop;

/// One row of a local invoice.
#[derive(Debug, Clone)]
pub struct Row {
    pub description: String,
    /// In ten-thousandths.
    pub quantity: i64,
    /// In hundredths.
    pub unit_price: i64,
}

/// A posted invoice as the local books have it. The caller takes it from a record that is
/// posted; the dates are that record's, and no clock is read.
#[derive(Debug, Clone)]
pub struct Source {
    /// The local record, sent as the external reference.
    pub reference: String,
    pub credit_note: bool,
    /// The currency as the local books name it.
    pub currency: String,
    /// `YYYY-MM-DD`, used as the posting and the delivery date.
    pub issue_date: String,
    pub due_date: String,
    pub notes: Option<String>,
    pub customer_reference: Option<String>,
    /// In hundredths of a percent, for every row.
    pub vat_percent: i64,
    pub rows: Vec<Row>,
    /// Without and with VAT, in hundredths.
    pub net: i64,
    pub total: i64,
}

/// What a connection says that a local invoice does not.
#[derive(Debug, Clone)]
pub struct Settings {
    pub article_id: u64,
    pub unit_id: u64,
    pub unit_name: String,
    pub language: Code,
    /// The local name of a currency with Wint's value for it.
    pub currencies: Vec<(String, Code)>,
}

/// The request to make the draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftRequest {
    pub target: String,
    pub body: Vec<u8>,
}

/// What a look at Wint found after a call whose outcome is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// This invoice is the one.
    Invoice(u64),
    /// Nothing there is it.
    Nothing,
    /// These may be it. A person decides.
    Unclear(Vec<u64>),
}

/// The body for `source`, unless Wint may already have the invoice or it cannot be mapped.
pub fn draft(
    source: &Source,
    settings: &Settings,
    customer: &Customer,
    existing: &[Invoice],
    facts: &Facts,
) -> Result<DraftRequest, Stop> {
    if source.credit_note {
        return Err(Stop::Unmapped("a credit note"));
    }
    if source.net <= 0 || source.total <= 0 {
        return Err(Stop::Unmapped("a total that is not above zero"));
    }
    if source.reference.is_empty() {
        return Err(Stop::Unmapped("no reference"));
    }
    if !is_date(&source.issue_date) || !is_date(&source.due_date) {
        return Err(Stop::Unmapped("a date"));
    }
    let Some((_, currency)) = settings
        .currencies
        .iter()
        .find(|(local, _)| *local == source.currency)
    else {
        return Err(Stop::Unmapped("the currency"));
    };
    if let Some(id) = duplicate(
        existing,
        &source.reference,
        customer.id,
        &source.issue_date,
        source.net,
        facts,
    ) {
        return Err(Stop::Duplicate(id));
    }

    let number = |units, decimals| {
        decimal_number(units, decimals)
            .map(Value::Number)
            .ok_or(Stop::Unmapped("a number out of range"))
    };
    let vat = number(source.vat_percent, 2)?;
    let mut rows = Vec::new();
    for row in &source.rows {
        rows.push(json!({
            "ArticleId": settings.article_id,
            "Unit": {"Id": settings.unit_id, "Name": settings.unit_name},
            "Quantity": number(row.quantity, 4)?,
            "Description": row.description,
            "UnitPrice": number(row.unit_price, 2)?,
            "Vat": vat,
        }));
    }
    let mut body = Map::new();
    let mut put = |name: &str, value: Value| body.insert(name.to_owned(), value);
    put("CustomerId", customer.id.into());
    put("Currency", currency.value());
    put("Language", settings.language.value());
    put("PostingDate", source.issue_date.clone().into());
    put("DeliveryDate", source.issue_date.clone().into());
    put("DueDate", source.due_date.clone().into());
    for (name, text) in [
        ("Notes", &source.notes),
        ("CustomerReference", &source.customer_reference),
    ] {
        if let Some(text) = text.as_deref().filter(|text| !text.is_empty()) {
            put(name, text.into());
        }
    }
    put(
        "ExternalInvoiceReferences",
        json!([source.reference.clone()]),
    );
    put("UseStrictValidation", true.into());
    put("Rows", rows.into());

    let operation = draft_create()?;
    let body = serde_json::to_vec(&body).map_err(|_| Stop::Unmapped("the body"))?;
    operation.check_body(&body)?;
    Ok(DraftRequest {
        target: operation.declaration().call.target(&[], &[])?,
        body,
    })
}

/// The first invoice that has this reference, or is not cancelled and is for the same
/// customer, date and amount without VAT.
pub fn duplicate(
    existing: &[Invoice],
    reference: &str,
    customer_id: u64,
    date: &str,
    net: i64,
    facts: &Facts,
) -> Option<u64> {
    existing
        .iter()
        .find(|invoice| refers(invoice, reference) || like(invoice, customer_id, date, net, facts))
        .map(|invoice| invoice.id)
}

/// Whether the draft of an unknown call is in the list. Only an invoice that carries the
/// reference, with no other one like it, is taken for it.
///
/// [`Found::Nothing`] lets a person release the claim, so it is said only when nothing there can
/// be the invoice. When none carries the reference, an invoice of the customer that comes with no
/// reference at all (blank ones are none) may be it, however its date or amount is written:
/// nothing has shown that Wint's list carries them.
pub fn reconcile_draft(
    existing: &[Invoice],
    reference: &str,
    customer_id: u64,
    date: &str,
    net: i64,
    facts: &Facts,
) -> Found {
    let referring = existing.iter().filter(|i| refers(i, reference)).count();
    let candidates: Vec<u64> = existing
        .iter()
        .filter(|invoice| {
            refers(invoice, reference)
                || like(invoice, customer_id, date, net, facts)
                || (referring == 0 && unmarked(invoice, customer_id, facts))
        })
        .map(|invoice| invoice.id)
        .collect();
    match (candidates.as_slice(), referring) {
        ([], _) => Found::Nothing,
        ([id], 1) => Found::Invoice(*id),
        _ => Found::Unclear(candidates),
    }
}

/// Whether the invoice read back after a create is the one that was meant. The create has
/// happened whatever this says; a difference stops the invoice from being sent.
pub fn verify_created(invoice: &Invoice, source: &Source, customer_id: u64) -> Result<(), Stop> {
    if invoice.customer_id != customer_id {
        return Err(Stop::Differs("customer"));
    }
    if invoice.net != source.net || invoice.total != source.total {
        return Err(Stop::Differs("total"));
    }
    if invoice.references.is_some() && !refers(invoice, &source.reference) {
        return Err(Stop::Differs("reference"));
    }
    Ok(())
}

fn refers(invoice: &Invoice, reference: &str) -> bool {
    invoice
        .references
        .as_ref()
        .is_some_and(|references| references.iter().any(|r| r == reference))
}

/// An invoice of the customer, not known to be cancelled.
fn of_customer(invoice: &Invoice, customer_id: u64, facts: &Facts) -> bool {
    invoice.customer_id == customer_id && facts.cancelled.as_ref() != Some(&invoice.status)
}

fn like(invoice: &Invoice, customer_id: u64, date: &str, net: i64, facts: &Facts) -> bool {
    of_customer(invoice, customer_id, facts) && invoice.posting_date == date && invoice.net == net
}

/// One of the customer's that says nothing of what it refers to: no list, or one with nothing
/// but blank references, if any.
fn unmarked(invoice: &Invoice, customer_id: u64, facts: &Facts) -> bool {
    of_customer(invoice, customer_id, facts)
        && invoice
            .references
            .as_ref()
            .is_none_or(|references| references.iter().all(|r| r.trim().is_empty()))
}
