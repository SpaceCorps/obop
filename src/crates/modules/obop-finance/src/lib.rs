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
pub mod sie;
mod stock_count;
mod time_billing;
mod vat;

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
}

#[cfg(test)]
mod tests;
