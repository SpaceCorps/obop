//! Parse and evaluate command queries and compile their filters, groupings and
//! visibility rules into storage specifications. The dispatcher executes them
//! and checks every returned row against its access rules.

use obop_command_api::Value;
pub mod aggregate;
pub mod collate;
mod pgnum;
pub mod pushdown;
pub mod query;
