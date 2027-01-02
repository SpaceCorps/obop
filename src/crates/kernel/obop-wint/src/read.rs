//! Reading Wint's answers. Anything missing or of another shape is refused: an answer that is
//! half understood is not acted on.

use obop_operation::{is_date, read_decimal};
use serde_json::{Map, Value};

use crate::facts::Code;
use crate::stop::Stop;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Company {
    pub id: u64,
    pub organisation_number: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Customer {
    pub id: u64,
    pub name: String,
}

/// One invoice, from the list or by itself. Amounts are in hundredths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invoice {
    pub id: u64,
    pub customer_id: u64,
    pub posting_date: String,
    pub net: i64,
    pub total: i64,
    pub status: Code,
    /// None when Wint's answer does not say it.
    pub currency: Option<Code>,
    /// None when Wint's answer does not carry them.
    pub references: Option<Vec<String>>,
}

/// The sender, recipient and words Wint proposes for an invoice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailOptions {
    pub to_type: Code,
    pub to_address: String,
    pub from_type: Code,
    pub from_name: String,
    pub from_address: String,
    pub subject: String,
    pub message: String,
    pub version: Code,
}

pub fn company(answer: &[u8]) -> Result<Company, Stop> {
    let value = json(answer)?;
    let object = object(&value, "company")?;
    Ok(Company {
        id: positive(object, "Id")?,
        organisation_number: text(object, "OrganizationNumber")?,
        name: text(object, "Name")?,
    })
}

/// The day up to which the books are closed, none when nothing is.
pub fn accounting_done_until(answer: &[u8]) -> Result<Option<String>, Stop> {
    match json(answer)? {
        Value::Null => Ok(None),
        Value::String(text) => day(&text)
            .map(Some)
            .ok_or(Stop::Unreadable("AccountingDoneUntil")),
        _ => Err(Stop::Unreadable("AccountingDoneUntil")),
    }
}

/// The customer asked for, and no other.
pub fn customer(answer: &[u8], asked: u64) -> Result<Customer, Stop> {
    let value = json(answer)?;
    let object = object(&value, "customer")?;
    let customer = Customer {
        id: positive(object, "Id")?,
        name: text(object, "Name")?,
    };
    if customer.id != asked {
        return Err(Stop::Differs("customer"));
    }
    Ok(customer)
}

/// The whole list, as a bare array. An envelope, which may be one page of several, is refused.
pub fn invoice_list(answer: &[u8]) -> Result<Vec<Invoice>, Stop> {
    let value = json(answer)?;
    let list = value.as_array().ok_or(Stop::Unreadable("invoice list"))?;
    list.iter().map(one_invoice).collect()
}

/// The invoice asked for, and no other.
pub fn invoice(answer: &[u8], asked: u64) -> Result<Invoice, Stop> {
    let invoice = one_invoice(&json(answer)?)?;
    if invoice.id != asked {
        return Err(Stop::Differs("invoice"));
    }
    Ok(invoice)
}

pub fn mail_options(answer: &[u8]) -> Result<MailOptions, Stop> {
    let value = json(answer)?;
    let options = object(&value, "mail options")?;
    let to = object(field(options, "To")?, "To")?;
    let from = object(field(options, "From")?, "From")?;
    Ok(MailOptions {
        to_type: code(to, "Type")?,
        to_address: text(to, "Address")?,
        from_type: code(from, "Type")?,
        from_name: text(from, "Name")?,
        from_address: text(from, "Address")?,
        subject: text(options, "Subject")?,
        message: text(options, "Message")?,
        version: code(options, "Version")?,
    })
}

fn one_invoice(value: &Value) -> Result<Invoice, Stop> {
    let object = object(value, "invoice")?;
    let references = match object.get("ExternalInvoiceReferences") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => Some(
            items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
                .ok_or(Stop::Unreadable("ExternalInvoiceReferences"))?,
        ),
        Some(_) => return Err(Stop::Unreadable("ExternalInvoiceReferences")),
    };
    let currency = match object.get("Currency") {
        None | Some(Value::Null) => None,
        Some(value) => Some(Code::read(value).ok_or(Stop::Unreadable("Currency"))?),
    };
    Ok(Invoice {
        id: positive(object, "Id")?,
        customer_id: positive(object, "CustomerId")?,
        posting_date: day(&text(object, "PostingDate")?).ok_or(Stop::Unreadable("PostingDate"))?,
        net: amount(object, "NetAmount")?,
        total: amount(object, "TotalAmount")?,
        status: code(object, "Status")?,
        currency,
        references,
    })
}

/// A date, with or without a time after it.
fn day(text: &str) -> Option<String> {
    let day = text.get(..10)?;
    let rest = &text[10..];
    (is_date(day) && (rest.is_empty() || rest.starts_with('T'))).then(|| day.to_owned())
}

fn json(answer: &[u8]) -> Result<Value, Stop> {
    serde_json::from_slice(answer).map_err(|_| Stop::Unreadable("not JSON"))
}

fn object<'a>(value: &'a Value, what: &'static str) -> Result<&'a Map<String, Value>, Stop> {
    value.as_object().ok_or(Stop::Unreadable(what))
}

fn field<'a>(object: &'a Map<String, Value>, name: &'static str) -> Result<&'a Value, Stop> {
    object.get(name).ok_or(Stop::Unreadable(name))
}

fn text(object: &Map<String, Value>, name: &'static str) -> Result<String, Stop> {
    field(object, name)?
        .as_str()
        .map(str::to_owned)
        .ok_or(Stop::Unreadable(name))
}

/// An id: a whole number above zero. Not named `id`, for the same reason as `Field::list_of`.
fn positive(object: &Map<String, Value>, name: &'static str) -> Result<u64, Stop> {
    field(object, name)?
        .as_u64()
        .filter(|id| *id > 0)
        .ok_or(Stop::Unreadable(name))
}

fn code(object: &Map<String, Value>, name: &'static str) -> Result<Code, Stop> {
    Code::read(field(object, name)?).ok_or(Stop::Unreadable(name))
}

fn amount(object: &Map<String, Value>, name: &'static str) -> Result<i64, Stop> {
    match field(object, name)? {
        Value::Number(number) => read_decimal(number, 2).ok_or(Stop::Unreadable(name)),
        _ => Err(Stop::Unreadable(name)),
    }
}
