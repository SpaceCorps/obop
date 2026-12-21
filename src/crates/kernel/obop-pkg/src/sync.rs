//! Installed packages across server processes (B1, D59).
//!
//! The packages are records, but each process registers their commands in its own dispatcher.
//! So that a module installed, upgraded or removed through one process appears on the others
//! without a restart, every change bumps a shared version number, and each process compares it
//! with the one it last reconciled at (at most once a second, from the dispatcher's entry points)
//! and then registers what is new, replaces what changed and unregisters what is gone.

use crate::installer::Installer;
use obop_storage::Fields;
use serde_json::Value as J;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

/// The shared counter that moves whenever the set of installed packages changes.
const VERSION: &str = "modules.version";

/// A package as it is stored: changes with every install or upgrade.
fn fingerprint(f: &Fields) -> String {
    format!(
        "{}@{}",
        f.get("version").and_then(J::as_str).unwrap_or(""),
        f.get("installed_at").and_then(J::as_u64).unwrap_or(0)
    )
}

/// Where the throttle's clock starts: an hour, so that a stored 0 ("look at the next call") is
/// always more than a second ago, and a test can set a look a second back from the start.
const CLOCK_START_MS: u64 = 3_600_000;

impl Installer {
    /// The clock of the once-a-second look: milliseconds on a monotonic clock since this installer
    /// was made (plus [`CLOCK_START_MS`]). Never the wall clock, so a clock that is stepped back
    /// or forward does not delay the next look or let one through early (O41).
    pub(crate) fn clock_ms(&self) -> u64 {
        CLOCK_START_MS + self.made.elapsed().as_millis() as u64
    }

    fn fingerprints(&self) -> BTreeMap<String, String> {
        self.stored()
            .into_iter()
            .map(|(id, f)| (id.clone(), fingerprint(&f)))
            .collect()
    }

    /// This process has just registered every stored package (start-up).
    pub(crate) fn note_loaded(&self) {
        *self.registered.lock().unwrap_or_else(|e| e.into_inner()) = self.fingerprints();
        self.seen_version.store(
            self.backend.counter_get(VERSION).unwrap_or(0),
            Ordering::Release,
        );
    }

    /// This process has just installed, upgraded or removed `ids` itself: tell the others, and
    /// remember that it is already up to date for them.
    pub(crate) fn note_local_change(&self, ids: &[String]) {
        let now = self.stored();
        {
            let mut reg = self.registered.lock().unwrap_or_else(|e| e.into_inner());
            for id in ids {
                match now.iter().find(|(i, _)| i == id) {
                    Some((_, f)) => reg.insert(id.clone(), fingerprint(f)),
                    None => reg.remove(id),
                };
            }
        }
        if let Ok(v) = self.backend.counter_add(VERSION, 0, false) {
            // Nobody else changed anything since this process last looked: it is current.
            // Otherwise the next `sync_modules` reconciles the other process's change too.
            if self
                .seen_version
                .compare_exchange(v - 1, v, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                self.last_check_ms.store(0, Ordering::Release);
            }
        }
        // A package that needs one of `ids` may now load, or may have to stay away (D98 C3).
        if let Ok(d) = self.d() {
            self.settle_switched_off(&d);
        }
    }

    /// Bring this process's registered modules in line with the stored packages, if another
    /// process changed them. Cheap when nothing changed: one counter read, at most once a second.
    pub fn sync_modules(&self) {
        let now = self.clock_ms();
        let last = self.last_check_ms.load(Ordering::Acquire);
        if now.saturating_sub(last) < 1000 {
            return;
        }
        self.last_check_ms.store(now, Ordering::Release);
        let Ok(v) = self.backend.counter_get(VERSION) else {
            return;
        };
        if v == self.seen_version.load(Ordering::Acquire) {
            return;
        }
        let Ok(d) = self.d() else { return };
        let _one_at_a_time = self.apply.lock().unwrap_or_else(|e| e.into_inner());
        let stored = self.stored();
        let mut reg = self.registered.lock().unwrap_or_else(|e| e.into_inner());
        // A record that carries the id of a module of the program is not a package: `register`
        // refuses it, and `unregister` removes only what this installer registered, so neither
        // the removal of such a record nor a change to it touches the commands of the module.
        // Removed elsewhere.
        for id in reg.keys().cloned().collect::<Vec<_>>() {
            if !stored.iter().any(|(i, _)| *i == id) {
                self.unregister(&d, &id);
                reg.remove(&id);
            }
        }
        // Installed or upgraded elsewhere.
        for (id, f) in &stored {
            let fp = fingerprint(f);
            if reg.get(id) == Some(&fp) {
                continue;
            }
            if reg.contains_key(id) {
                self.unregister(&d, id);
            }
            self.load_changed(id, f);
            reg.insert(id.clone(), fp);
        }
        // A package that needs a package that changed was not looked at above (D98 C3).
        self.settle_switched_off(&d);
        self.seen_version.store(v, Ordering::Release);
    }
}
