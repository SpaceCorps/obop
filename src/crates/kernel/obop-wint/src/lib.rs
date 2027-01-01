//! What obop knows about the accounting service Wint, for declared operations (D130,
//! PROPOSED): the reads a session may make, the two writes, how their bodies are built and how
//! Wint's answers are read. Pure: no network, no store, no credential and no clock.
//!
//! **Nothing here was checked against Wint.** The request names are the ones D130 lists. The
//! names in Wint's answers are assumed to follow them. Every reader refuses what it does not
//! find, so a wrong assumption stops a call instead of sending something else, and the values
//! of Wint's own lists that nobody has confirmed are [`Facts`] that start out unknown.

mod draft;
mod facts;
mod operations;
mod read;
mod send;
mod stop;

pub use draft::{
    DraftRequest, Found, Row, Settings, Source, draft, duplicate, reconcile_draft, verify_created,
};
pub use facts::{Code, Facts, HOST};
pub use operations::{ReadPurpose, draft_create, invoice_send, read_purposes, reads};
pub use read::{
    Company, Customer, Invoice, MailOptions, accounting_done_until, company, customer, invoice,
    invoice_list, mail_options,
};
pub use send::{Expected, SendRequest, reconcile_send, send};
pub use stop::Stop;
