use std::fmt;

use obop_operation::Refusal;

/// Why the adapter will not go on. It names a place, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// An answer of Wint did not hold this as expected.
    Unreadable(&'static str),
    /// The record cannot be made into a Wint invoice.
    Unmapped(&'static str),
    /// Wint, the record and the binding do not agree.
    Differs(&'static str),
    /// Wint already has an invoice that is, or may be, this one.
    Duplicate(u64),
    /// A value of Wint's that nobody has confirmed.
    Unconfirmed(&'static str),
    /// The built request does not pass its own declaration.
    Refused(Refusal),
}

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(what) => write!(f, "Wint's answer could not be read: {what}"),
            Self::Unmapped(what) => write!(f, "this cannot be made into a Wint invoice: {what}"),
            Self::Differs(what) => write!(f, "Wint and the record do not agree: {what}"),
            Self::Duplicate(id) => write!(f, "Wint invoice {id} may already be this one"),
            Self::Unconfirmed(what) => write!(f, "not confirmed for Wint yet: {what}"),
            Self::Refused(refusal) => write!(f, "{refusal}"),
        }
    }
}

impl std::error::Error for Stop {}

impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}
