use obop_types::DataClass;
use serde_json::Value;

use crate::body::{Field, Kind, Shape, check_object, paths, well_formed};
use crate::number::read_decimal;
use crate::outcome::{Answer, Outcome, Reason};
use crate::path::{Call, Method};
use crate::refusal::{Refusal, Why};

/// The largest body an operation sends unless it says otherwise: what the transport carries
/// for any caller today.
pub const DEFAULT_MAX_REQUEST: usize = 1 << 20;

/// The largest body an operation may ask for, for uploads of a few megabytes. The transport
/// takes no limit per call yet: until it does, a body over its own limit is refused there,
/// before anything leaves.
pub const REQUEST_CEILING: usize = 8 << 20;

/// How a success status proves the write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proof {
    /// The status is the proof.
    Status,
    /// The answer names what was made: a bare whole number above zero, or an object holding it
    /// under `field`. Anything else proves nothing.
    Id { field: String },
}

/// Where the money of a call is, for the caps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AmountRule {
    /// The call moves no money and names none.
    Free,
    /// Worked out from the rows of the body: quantity times price, with VAT.
    Rows {
        list: String,
        quantity: String,
        price: String,
        vat_percent: String,
    },
    /// The body carries no amount. It is the one a read before the call showed.
    Read,
}

/// What an extension writes down about one write.
#[derive(Debug, Clone)]
pub struct Declaration {
    /// `draft.create`.
    pub id: String,
    /// Shown to people. Not part of the hash, and neither is the description.
    pub label: String,
    pub description: String,
    /// The one host the call goes to.
    pub host: String,
    pub call: Call,
    /// The keys of the body. Empty: the call has no body.
    pub body: Vec<Field>,
    pub max_request: usize,
    /// The reads made before the write.
    pub reads: Vec<Call>,
    pub proof: Proof,
    /// Statuses above 401 and 403 that a test company proved to mean that nothing was done.
    pub also_released: Vec<u16>,
    /// The read that finds out afterwards whether it happened.
    pub reconcile: Call,
    pub amount: AmountRule,
}

/// A declaration that has been checked.
#[derive(Debug, Clone)]
pub struct Operation(Declaration);

impl Operation {
    pub fn declare(declaration: Declaration) -> Result<Self, Refusal> {
        let bad = |at: &str| Err(Refusal::new(at, Why::BadDeclaration));
        let d = &declaration;
        if !is_id(&d.id) {
            return bad("id");
        }
        if !is_host(&d.host) {
            return bad("host");
        }
        d.call.check()?;
        if d.call.method == Method::Get {
            return bad("call");
        }
        for read in d.reads.iter().chain([&d.reconcile]) {
            read.check()?;
            if read.method != Method::Get {
                return bad("reads");
            }
        }
        if !well_formed(&d.body, 0) {
            return bad("body");
        }
        if d.max_request == 0 || d.max_request > REQUEST_CEILING {
            return bad("max_request");
        }
        if let Proof::Id { field } = &d.proof
            && field.is_empty()
        {
            return bad("proof");
        }
        // 408 and 409 can follow work that was done, so no test can make them a refusal.
        if d.also_released
            .iter()
            .any(|status| !(400..500).contains(status) || matches!(status, 408 | 409))
        {
            return bad("also_released");
        }
        if let AmountRule::Rows {
            list,
            quantity,
            price,
            vat_percent,
        } = &d.amount
        {
            let numbers = [quantity, price, vat_percent];
            if !rows_of(&d.body, list).is_some_and(|fields| {
                numbers
                    .iter()
                    .all(|name| decimals_of(fields, name).is_some())
            }) {
                return bad("amount");
            }
        }
        Ok(Self(declaration))
    }

    pub fn declaration(&self) -> &Declaration {
        &self.0
    }

    pub fn id(&self) -> &str {
        &self.0.id
    }

    pub fn host(&self) -> &str {
        &self.0.host
    }

    /// Every place of the body with the class of what leaves in it: `Rows[].UnitPrice`. A
    /// source of records says which of its fields stand behind each.
    pub fn body_paths(&self) -> Vec<(String, DataClass)> {
        paths(&self.0.body)
    }

    /// The bytes about to be sent, checked against the declaration. They must be the compact
    /// JSON of what they say, so that the other side cannot read a second value for a key.
    pub fn check_body(&self, bytes: &[u8]) -> Result<Value, Refusal> {
        let refuse = |why| Err(Refusal::new("body", why));
        if bytes.len() > self.0.max_request {
            return refuse(Why::TooLarge);
        }
        if self.0.body.is_empty() {
            return if bytes.is_empty() {
                Ok(Value::Null)
            } else {
                refuse(Why::Undeclared)
            };
        }
        let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
            return refuse(Why::NotCanonical);
        };
        if serde_json::to_vec(&value).ok().as_deref() != Some(bytes) {
            return refuse(Why::NotCanonical);
        }
        check_object(&self.0.body, &value, "")?;
        Ok(value)
    }

    /// An upper bound of the money in a checked body, in hundredths, for the rows rule: every
    /// row counts as positive and is rounded up. None for another rule, or when it cannot be
    /// worked out. It is for the caps and is not the total the other side will state.
    pub fn amount_bound(&self, body: &Value) -> Option<i64> {
        let AmountRule::Rows {
            list,
            quantity,
            price,
            vat_percent,
        } = &self.0.amount
        else {
            return None;
        };
        let fields = rows_of(&self.0.body, list)?;
        let read = |row: &Value, name: &str| -> Option<(i128, u32)> {
            let decimals = decimals_of(fields, name)?;
            let units = read_decimal(row.get(name)?.as_number()?, decimals)?;
            Some((i128::from(units).abs(), u32::from(decimals)))
        };
        let mut total: i128 = 0;
        for row in body.get(list)?.as_array()? {
            let (quantity, q) = read(row, quantity)?;
            let (price, p) = read(row, price)?;
            let (vat, v) = read(row, vat_percent)?;
            let hundred = 100_i128.checked_mul(10_i128.checked_pow(v)?)?;
            let gross = quantity
                .checked_mul(price)?
                .checked_mul(hundred.checked_add(vat)?)?
                .checked_mul(100)?;
            let scale = 10_i128.checked_pow(q + p)?.checked_mul(hundred)?;
            total = total.checked_add(gross.checked_add(scale - 1)? / scale)?;
        }
        i64::try_from(total).ok()
    }

    /// What the answer to the write itself means. Nothing read later changes it.
    pub fn classify(&self, answer: Answer<'_>) -> Outcome {
        match answer {
            Answer::Failed(failure) if failure.before_sending() => {
                Outcome::Released(Reason::Failed(failure))
            }
            Answer::Failed(failure) => Outcome::Unknown(Reason::Failed(failure)),
            Answer::Status { status, body } if (200..300).contains(&status) => {
                match &self.0.proof {
                    Proof::Status => Outcome::Accepted { id: None },
                    Proof::Id { field } => match named_id(body, field) {
                        Some(id) => Outcome::Accepted { id: Some(id) },
                        None => Outcome::Unknown(Reason::NoProof { status }),
                    },
                }
            }
            Answer::Status { status, .. }
                if matches!(status, 401 | 403) || self.0.also_released.contains(&status) =>
            {
                Outcome::Released(Reason::Status(status))
            }
            Answer::Status { status, .. } => Outcome::Unknown(Reason::Status(status)),
        }
    }
}

fn named_id(body: &[u8], field: &str) -> Option<u64> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let id = match &value {
        Value::Object(object) => object.get(field)?,
        other => other,
    };
    id.as_u64().filter(|id| *id > 0)
}

/// The fields of one row of the list `name` at the top of the body.
fn rows_of<'a>(body: &'a [Field], name: &str) -> Option<&'a [Field]> {
    match &body.iter().find(|field| field.name == name)?.shape {
        Shape::List { item, .. } => match item.as_ref() {
            Shape::Object(fields) => Some(fields),
            _ => None,
        },
        _ => None,
    }
}

/// The decimals of a required decimal field of a row.
fn decimals_of(fields: &[Field], name: &str) -> Option<u8> {
    let field = fields.iter().find(|field| field.name == name)?;
    match &field.shape {
        Shape::Value {
            kind: Kind::Decimal { decimals, .. },
            ..
        } if field.required => Some(*decimals),
        _ => None,
    }
}

fn is_id(text: &str) -> bool {
    text.len() <= 64
        && text.split('.').all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
}

/// A DNS name in lower case with at least one dot: no scheme, port, path or wildcard, no
/// `localhost` and no address, which in every spelling ends in a label that starts with a digit.
/// This judges the writing only: what a name resolves to is for the transport to check.
fn is_host(text: &str) -> bool {
    let last = text.rsplit_once('.').map(|(_, last)| last);
    text.len() <= 253
        && last.is_some_and(|last| last.starts_with(|c: char| c.is_ascii_lowercase()))
        && text.split('.').all(|label| {
            !label.is_empty()
                && label != "localhost"
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
