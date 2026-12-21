//! The dates and instants of a typed model as PostgreSQL stores them (D104 Decision 2 and 3,
//! amended 2026-12-02, OR-47): the code is `obop_values::wide`, which the command layer reads too
//! (a filter, an order, a bucket and a computed field of a typed model use the same keys and the
//! same texts as the table), and is named here for the storage layer's callers.

pub use obop_values::wide::{
    NEG_INF, POS_INF, date_input, date_key, date_text, instant_input, instant_key, instant_text,
    max_days, max_micros, min_days, min_micros,
};
