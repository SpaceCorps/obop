//! Storage-specific lowering and row rule compilation.

pub mod lower;
pub mod rule;

/// How far `via` chains are followed. Shared by row access and the SQL compiler.
pub const MAX_HOPS: usize = 4;

/// Deliberate mistakes of the lowering and the rule compiler, for `pushdown_mutants_are_caught`
/// (the emitter has its own, `obop_storage::pg_sql::Mutant`). Only a test turns one on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// The own field grants whenever it is set, whoever it names.
    OwnIgnoresActor,
    /// The read group of a parent's model is not checked.
    ViaIgnoresReadGroup,
    /// Five parents instead of four.
    FiveHops,
    /// The see_all groups are ignored.
    SeeAllIgnored,
    /// A select sorts by its text instead of its option position.
    SelectOrderByText,
}

/// Whether the mistake `m` is planted: never outside tests.
#[cfg(feature = "test-support")]
fn mutant(m: Cmd) -> bool {
    mutants::is(m)
}

#[cfg(not(feature = "test-support"))]
fn mutant(_: Cmd) -> bool {
    false
}

/// The order keys as the planted mistake changes them; outside tests, as they are.
fn mutate_order(keys: &mut [obop_storage::spec::OrderKey]) {
    use obop_storage::spec::{Col, OrderCol, Slot};
    if !mutant(Cmd::SelectOrderByText) {
        return;
    }
    for k in keys {
        if let OrderCol::Col(Col::SelPos { field, .. }) = &k.col {
            k.col = OrderCol::Col(Col::Field {
                slot: Slot::Str,
                field: field.clone(),
            });
        }
    }
}

#[cfg(feature = "test-support")]
pub mod mutants {
    pub use super::Cmd;
    use std::cell::Cell;

    pub const ALL: [Cmd; 5] = [
        Cmd::OwnIgnoresActor,
        Cmd::ViaIgnoresReadGroup,
        Cmd::FiveHops,
        Cmd::SeeAllIgnored,
        Cmd::SelectOrderByText,
    ];

    thread_local! {
        static ON: Cell<Option<Cmd>> = const { Cell::new(None) };
    }

    pub fn set(m: Option<Cmd>) {
        ON.with(|c| c.set(m));
    }

    pub fn is(m: Cmd) -> bool {
        ON.with(|c| c.get()) == Some(m)
    }
}
