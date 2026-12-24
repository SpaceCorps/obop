//! Services at the provider that belong to no instance (D116, PROPOSED; `docs/ISSUES.md` Z26).
//!
//! An attempt that is stopped while the provider makes its service leaves one whose id no record
//! has: no clean-up finds it, it costs money, and it holds its name. Once an hour the services
//! that are named like an instance are compared with the records, and one that belongs to none
//! raises an alert.
//!
//! Nothing is deleted here, whatever the comparison finds. The service can hold somebody's data,
//! and the list or the records can be wrong: a person looks and decides.

use crate::alerts::{self, told};
use crate::provision::Service;
use crate::watch::Comparison;
use crate::{Platform, TABLE, status_of};
use obop_storage::Fields;
use serde_json::Value as J;
use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

const HOUR_MS: u64 = 3600 * 1000;
/// The counter that lives for the hour after a comparison was started, for all processes.
const STARTED: &str = "platform.compare:services";
/// A service that was reported and is still there is reported once more after this long.
const REMIND_MS: u64 = 30 * 24 * HOUR_MS;

/// Whether the record `f` accounts for the service `s`: the service is the instance's own, or the
/// instance is being set up under that name, so its service may have been made a moment ago and
/// its id not be written down yet.
fn accounts_for(f: &Fields, s: &Service) -> bool {
    let is = |k: &str, v: &str| f.get(k).and_then(J::as_str) == Some(v);
    match status_of(f) {
        "deleted" => false,
        "provisioning" if is("slug", &s.slug) => true,
        _ => is("external_id", &s.id),
    }
}

impl Platform {
    /// The services at the provider that are named like an instance and belong to none, by the
    /// provider's own ids. The records are read before and after the list, so an instance whose
    /// service was made or removed while the list was on its way is in one of the two readings.
    pub fn compare_services(&self) -> Result<Vec<String>, String> {
        self.comparison_tried(Comparison::Services);
        let mut records = self.backend.list(TABLE)?;
        let services = self.provisioner.services()?;
        records.extend(self.backend.list(TABLE)?);
        let strays: Vec<String> = services
            .into_iter()
            .filter(|s| !records.iter().any(|(_, f)| accounts_for(f, s)))
            .map(|s| s.id)
            .collect();
        for id in &strays {
            // Said once for each service, over all processes and restarts.
            let key = format!("platform.stray:{id}");
            if let Ok(true) = self.backend.kv_put_new(&key, "1", Some(REMIND_MS)) {
                self.alert(
                    told::SERVICE_WITHOUT_INSTANCE,
                    format!(
                        "service {id} at the provider is named like an instance and belongs to none (an attempt that was stopped while its service was being made leaves one). It is left alone: look at it there, and delete it if nobody needs it"
                    ),
                );
            }
        }
        self.comparison_done(Comparison::Services, strays.len() as u64);
        Ok(strays)
    }

    /// Start `compare_services` when it is due, which is once an hour over all processes. It runs
    /// on a thread of its own: nothing limits how long the provider's command line tool takes,
    /// and the reconciler has other work to do. One that has not come back when the next is due
    /// is said in the log, once an hour: nothing else would name the reason.
    pub(crate) fn compare_services_when_due(self: &Arc<Self>) {
        use obop_storage::limit::allow;
        if !self.provisioner.lists_services() {
            return;
        }
        if self.comparing.swap(true, SeqCst) {
            if self.backend.counter_get(STARTED) == Ok(0)
                && allow(&*self.backend, "platform.compare:hangs", 1, HOUR_MS)
            {
                alerts::info(
                    "the comparison of the services at the provider with the instances has not come back for an hour: the provider's command line tool hangs, and nothing is compared until the control plane is restarted",
                );
            }
            return;
        }
        if !allow(&*self.backend, STARTED, 1, HOUR_MS) {
            self.comparing.store(false, SeqCst);
            return;
        }
        let me = self.clone();
        let started = std::thread::Builder::new()
            .name("obop-compare".into())
            .spawn(move || {
                let run = std::panic::AssertUnwindSafe(|| me.compare_services());
                if let Ok(Err(e)) = std::panic::catch_unwind(run) {
                    alerts::info(&format!(
                        "the services at the provider could not be compared with the instances: {e}"
                    ));
                }
                me.comparing.store(false, SeqCst);
            });
        if let Err(e) = started {
            // No thread to be had: the next pass tries again.
            self.comparing.store(false, SeqCst);
            let _ = self.backend.counter_reset(STARTED);
            alerts::info(&format!(
                "the comparison of the services at the provider could not be started: {e}"
            ));
        }
    }
}
