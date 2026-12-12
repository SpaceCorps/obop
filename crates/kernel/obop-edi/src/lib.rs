//! E-invoices (EN 16931): read an XRechnung file into one record, [`EInvoice`].
//!
//! [`read`] takes the bytes of an XML file and returns the business terms obop uses (number,
//! dates, seller, buyer, lines, VAT breakdown and totals) or a [`ReadError`] that says what is
//! wrong. Supported: XRechnung, Peppol BIS Billing 3.0 and plain EN 16931, in the UN/CEFACT
//! CII D16B syntax and in the OASIS UBL 2.1 syntax (`Invoice` and `CreditNote`). Both syntaxes
//! fill the same record.
//!
//! The reader only reads. It does not add up the totals, apply the business rules of
//! EN 16931 (BR-*) or XRechnung (BR-DE-*), or look for duplicates: those are separate steps,
//! so that a file with a wrong total can still be shown to the person who has to reject it.
//!
//! Safety: DTDs are refused (no entity expansion, nothing is fetched), at most [`NODES_LIMIT`]
//! XML nodes are parsed, an element may have at most [`ATTRIBUTES_LIMIT`] attributes and at
//! most [`NAMESPACES_LIMIT`] namespace declarations in scope, and elements may be nested at
//! most [`DEPTH_LIMIT`] deep (the last three counted in one pass before parsing, because the
//! parser's time grows with the square of an element's attributes, faster still with nested
//! namespace declarations, and its memory with the namespaces in scope at each element that
//! declares one).
//!
//! Only UTF-8 is accepted (a byte order mark is allowed): an invoice in ISO-8859-1 or UTF-16 is
//! refused with [`ReadError::NotXml`], whatever its XML declaration says.
//!
//! ```
//! let xml = std::fs::read(concat!(
//!     env!("CARGO_MANIFEST_DIR"),
//!     "/../../../testdata/e-invoices/own/01-valid-cii-one-line.xml"
//! ))
//! .unwrap();
//! let invoice = obop_edi::read(&xml).unwrap();
//! assert_eq!(invoice.number, "RE-2026-4711");
//! assert_eq!(invoice.totals.due_payable.to_string(), "1190.00");
//! ```

mod cii;
mod error;
mod model;
mod prescan;
mod ubl;
mod xml;

pub use error::ReadError;
pub use model::{Date, EInvoice, Format, Line, Party, Totals, VatGroup};
pub use prescan::{ATTRIBUTES_LIMIT, DEPTH_LIMIT, NAMESPACES_LIMIT};

/// The most XML nodes (elements, text, comments, ...) a file may have. An XRechnung with a
/// few thousand lines stays far below it; it bounds memory on hostile input.
pub const NODES_LIMIT: u32 = 1_000_000;

/// Read an e-invoice from the bytes of its XML file.
///
/// The syntax is chosen by the namespace URI and local name of the root element, never by its
/// prefix. Errors: [`ReadError::NotXml`] (not UTF-8, a DTD, too many nodes,
/// attributes or namespace declarations, nested too deep, or not well-formed),
/// [`ReadError::UnknownFormat`] (another kind of XML), [`ReadError::Missing`] and
/// [`ReadError::Invalid`] (a business term is absent or cannot be read).
pub fn read(bytes: &[u8]) -> Result<EInvoice, ReadError> {
    let text = std::str::from_utf8(bytes).map_err(|e| {
        ReadError::NotXml(match e.error_len() {
            Some(_) => format!("not UTF-8 (invalid byte at offset {})", e.valid_up_to()),
            None => "not UTF-8 (the file ends inside a character)".to_owned(),
        })
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    prescan::check(text)?;

    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: NODES_LIMIT,
        entity_resolver: None,
    };
    let doc = roxmltree::Document::parse_with_options(text, options).map_err(|e| {
        ReadError::NotXml(match e {
            roxmltree::Error::DtdDetected => DTD_REFUSED.to_owned(),
            other => other.to_string(),
        })
    })?;
    let root = doc.root_element();
    // roxmltree accepts an empty `<!DOCTYPE x>`; a DOCTYPE can only stand before the root.
    if text[..root.range().start].contains("<!DOCTYPE") {
        return Err(ReadError::NotXml(DTD_REFUSED.to_owned()));
    }

    let (ns, name) = (
        root.tag_name().namespace().unwrap_or(""),
        root.tag_name().name(),
    );
    if (ns, name) == (cii::RSM, cii::ROOT) {
        return cii::read(root);
    }
    match ubl::Kind::of_root(ns, name) {
        Some(kind) => ubl::read(root, kind),
        None => Err(ReadError::UnknownFormat),
    }
}

const DTD_REFUSED: &str = "a DTD (<!DOCTYPE ...>) is not allowed";

#[cfg(test)]
mod tests;
#[cfg(test)]
mod ubl_tests;
