//! Brand reader installation belongs to the dispatcher. Store access lives in
//! the shared brand service.

use crate::Dispatcher;
pub use obop_command_brand::brand::*;
use obop_storage::Backend;
use std::sync::Arc;

impl Dispatcher {
    /// The reader of the instance brand. Every composition that runs `register_admin` has one; a
    /// dispatcher that never did (some test rigs) gives an inert reader: the default brand, no
    /// store, and no cost.
    pub fn brand(&self) -> Arc<Reader> {
        self.brand
            .get()
            .cloned()
            .unwrap_or_else(|| Arc::new(Reader::inert()))
    }

    /// Create the reader against the store. Called once by `register_admin`; a second call keeps
    /// the first reader and returns it.
    pub fn install_brand(&self, backend: Arc<dyn Backend>) -> Arc<Reader> {
        self.brand
            .get_or_init(|| Arc::new(Reader::new(backend)))
            .clone()
    }
}

#[cfg(test)]
mod describe_tests;

#[cfg(test)]
#[test]
fn the_dispatcher_gives_an_inert_reader_until_register_admin_installs_one() {
    use tests::{Spy, put_row, s};
    let d = Dispatcher::new();
    let inert = d.brand();
    assert!(inert.is_inert());
    assert_eq!(inert.current().brand().name(), "obop");
    assert_eq!(inert.strict().unwrap().name(), "obop");

    let spy = Spy::memory();
    put_row(&*spy, &[("name", s("MOHV"))]);
    let installed = d.install_brand(spy.clone());
    assert!(!installed.is_inert());
    assert!(
        Arc::ptr_eq(&installed, &d.brand()),
        "one reader for the life of the dispatcher"
    );
    assert_eq!(d.brand().current().brand().name(), "MOHV");
    // A second call keeps the first reader.
    let other = d.install_brand(Spy::memory());
    assert!(Arc::ptr_eq(&installed, &other));
}
