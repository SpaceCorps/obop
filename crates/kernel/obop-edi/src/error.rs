//! Why a file could not be read into an [`EInvoice`](crate::EInvoice).

use std::fmt;

/// The most characters of an offending value that a message repeats.
const SHOWN_VALUE_CHARS: usize = 64;

/// Why [`read`](crate::read) refused a file. `Display` is one English sentence; the fixed parts
/// ("not well-formed XML: ", "unknown format (neither CII nor UBL invoice)", "... is missing")
/// are part of the contract that `testdata/e-invoices/own/expected.json` checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// Not UTF-8, a DTD, too many nodes, attributes or namespace declarations, nested too
    /// deep, or not well-formed; the text says which.
    NotXml(String),
    /// Well-formed XML whose root is neither a CII nor a UBL invoice, by namespace and name.
    UnknownFormat,
    /// A required business term is absent or empty, for example `"BT-1 invoice number"`.
    Missing(String),
    /// A business term is present but cannot be read.
    Invalid {
        /// The business term, for example `"BT-2 issue date"`.
        field: String,
        /// The text found in the file.
        value: String,
        /// Why it was refused, for example `"no such day"`.
        reason: String,
    },
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotXml(why) => write!(f, "not well-formed XML: {why}"),
            Self::UnknownFormat => f.write_str("unknown format (neither CII nor UBL invoice)"),
            Self::Missing(field) => write!(f, "{field} is missing"),
            Self::Invalid {
                field,
                value,
                reason,
            } => write!(f, "{field} {:?} is not valid: {reason}", shown(value)),
        }
    }
}

impl std::error::Error for ReadError {}

/// At most [`SHOWN_VALUE_CHARS`] characters of `value`, with "..." when cut.
fn shown(value: &str) -> String {
    match value.char_indices().nth(SHOWN_VALUE_CHARS) {
        Some((at, _)) => format!("{}...", &value[..at]),
        None => value.to_owned(),
    }
}

impl ReadError {
    pub(crate) fn missing(field: impl Into<String>) -> Self {
        Self::Missing(field.into())
    }

    pub(crate) fn invalid(
        field: impl Into<String>,
        value: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self::Invalid {
            field: field.into(),
            value: value.into(),
            reason: reason.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_have_the_fixed_wording() {
        assert_eq!(
            ReadError::UnknownFormat.to_string(),
            "unknown format (neither CII nor UBL invoice)"
        );
        assert_eq!(
            ReadError::missing("BT-1 invoice number").to_string(),
            "BT-1 invoice number is missing"
        );
        assert_eq!(
            ReadError::NotXml("x".into()).to_string(),
            "not well-formed XML: x"
        );
        assert_eq!(
            ReadError::invalid("BT-2 issue date", "20261131", "no such day").to_string(),
            "BT-2 issue date \"20261131\" is not valid: no such day"
        );
    }

    #[test]
    fn a_long_value_is_cut_in_the_message() {
        let e = ReadError::invalid("BT-1 invoice number", "ä".repeat(100), "too long");
        let m = e.to_string();
        assert!(
            m.contains(&format!("{}...", "ä".repeat(SHOWN_VALUE_CHARS))),
            "{m}"
        );
        assert!(!m.contains(&"ä".repeat(SHOWN_VALUE_CHARS + 1)), "{m}");
    }
}
