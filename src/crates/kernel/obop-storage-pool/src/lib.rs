//! Connection management shared by the PostgreSQL record, blob and module stores.
//! All three use the same TLS connector and report failures through the same thread-local state.

pub mod fault;
pub mod pgpool;
pub mod pool;
#[cfg(test)]
mod pool_tests;
pub mod refusal;
pub mod tls;
pub mod trip;
