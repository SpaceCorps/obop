//! A declared operation: one call that changes something at an outside system, written down
//! before it is ever made (D130, PROPOSED).
//!
//! A pure value: no network, no store, no credential and no clock. Whoever sends the call hands
//! the built bytes to [`Operation::check_body`], which refuses every key the operation does not
//! declare, renders the path with [`Call::target`], from values that cannot leave their segment,
//! and reads what came back with [`Operation::classify`], which releases nothing it cannot be
//! sure of.

mod body;
mod declare;
mod hash;
mod number;
mod outcome;
mod path;
mod refusal;

pub use body::{Constant, Field, Kind, Shape, is_date};
pub use declare::{
    AmountRule, DEFAULT_MAX_REQUEST, Declaration, Operation, Proof, REQUEST_CEILING,
};
pub use hash::set_hash;
pub use number::{decimal_number, read_decimal};
pub use outcome::{Answer, Failure, Outcome, Reason};
pub use path::{Call, MAX_VALUE, Method};
pub use refusal::{Refusal, Why};
