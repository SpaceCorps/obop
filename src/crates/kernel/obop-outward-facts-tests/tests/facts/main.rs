//! Facts of the kernel that the design of declared outward operations (D130 in
//! `docs/DECISIONS.md`) rests on, each proved through the public API of a whole app before any of
//! that design is built on it. Where a fact is not what the design first assumed, the test says
//! what is true and D130 says what follows from it.
//!
//! The stores tried are the memory store, and SQLite in `durability`. Nothing here runs on
//! PostgreSQL, which deployments use: D130 says what that leaves unproved.

mod durability;
mod guards;
mod person_only;
mod support;
mod waits_outside;
