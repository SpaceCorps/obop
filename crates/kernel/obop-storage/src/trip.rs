//! One round trip per statement.
//!
//! The driver's `query(sql, params)` first prepares the text (a Parse, Describe and Sync, and a
//! wait for the answer) and only then binds and runs it: two round trips for every statement that
//! is asked once. (A round trip here is a message the client cannot go on without the answer to.
//! The Close and Sync that the driver sends when it drops the prepared statement are not one:
//! nobody waits for their answer.) On a database in the same room that is a fraction of a millisecond; on a managed
//! database a few milliseconds away it is what a start waits for, because a start asks for its
//! facts one statement at a time (D108). `query_typed` sends Parse, Bind, Describe, Execute and
//! Sync in one write on the unnamed statement and reads one answer, so the statement costs one
//! round trip. The price is that the caller names the type of each parameter, which the server
//! would otherwise infer; the statements of the start-up checks cast their parameters already
//! (`$1::text`), so the types are written once more here and a mismatch is an error of the
//! statement, never a different answer.
//!
//! A statement sent this way names nothing on the server, so it is also safe behind a pooler in
//! transaction mode (nothing is prepared on one server connection and run on another).

use postgres::types::{ToSql, Type};

/// A parameter with its type: what `query_typed` takes.
pub(crate) type Arg<'a> = (&'a (dyn ToSql + Sync), Type);

/// A `text` parameter.
pub(crate) fn text(v: &(dyn ToSql + Sync)) -> Arg<'_> {
    (v, Type::TEXT)
}

/// A `text[]` parameter.
pub(crate) fn texts(v: &(dyn ToSql + Sync)) -> Arg<'_> {
    (v, Type::TEXT_ARRAY)
}

/// A `bigint` parameter.
pub(crate) fn big(v: &(dyn ToSql + Sync)) -> Arg<'_> {
    (v, Type::INT8)
}

/// A `bigint[]` parameter.
pub(crate) fn bigs(v: &(dyn ToSql + Sync)) -> Arg<'_> {
    (v, Type::INT8_ARRAY)
}
