use std::fmt;

/// Why something was refused. It says where and why and never holds a value: a refusal may be
/// logged, and a body may not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// A path of the body (`Rows[].UnitPrice`), or the part of a declaration or call.
    pub at: String,
    pub why: Why,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A declaration that is not well formed.
    BadDeclaration,
    /// A path or query value that is not a plain token, or is not given exactly once.
    BadValue,
    /// A body that is not the compact JSON of what it says: a repeated key, extra space.
    NotCanonical,
    Undeclared,
    Missing,
    WrongType,
    TooLong,
    OutOfRange,
    /// Another value than the one the declaration states.
    NotStated,
    TooFew,
    TooMany,
    /// The whole body is larger than the operation may send.
    TooLarge,
}

impl Refusal {
    pub(crate) fn new(at: impl Into<String>, why: Why) -> Self {
        Self { at: at.into(), why }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let why = match self.why {
            Why::BadDeclaration => "is not a well-formed declaration",
            Why::BadValue => "is not a value a call may carry",
            Why::NotCanonical => "is not compact JSON with each key once",
            Why::Undeclared => "is not declared",
            Why::Missing => "is missing",
            Why::WrongType => "has the wrong type",
            Why::TooLong => "is too long",
            Why::OutOfRange => "is out of range",
            Why::NotStated => "is not the value the operation states",
            Why::TooFew => "has too few entries",
            Why::TooMany => "has too many entries",
            Why::TooLarge => "is larger than the operation may send",
        };
        write!(f, "{} {why}", self.at)
    }
}

impl std::error::Error for Refusal {}
