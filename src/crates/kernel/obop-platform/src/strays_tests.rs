//! A service at the provider that belongs to no instance is found, reported once and left alone
//! (D116; `docs/ISSUES.md` Z26).

use super::*;
use provision::{Fake, OnService, Progress, Provisioned, Service};
use recovery::RetryPolicy;
use std::sync::Mutex;

const T0: u64 = 1_800_000_000;

/// A provider that says which services it has.
#[derive(Default)]
struct Provider {
    made: Fake,
    services: Mutex<Vec<Service>>,
    fail: Mutex<Option<String>>,
    /// Runs once while the list is on its way.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    asked: Mutex<u32>,
}

impl Provisioner for Provider {
    fn create(&self, spec: &InstanceSpec, progress: Progress) -> Result<Provisioned, String> {
        self.made.create(spec, progress)
    }
    fn create_noting(
        &self,
        spec: &InstanceSpec,
        progress: Progress,
        on_service: OnService,
    ) -> Result<Provisioned, String> {
        self.made.create_noting(spec, progress, on_service)
    }
    fn delete(&self, id: &str, slug: &str, ext: &str, progress: Progress) -> Result<(), String> {
        self.made.delete(id, slug, ext, progress)
    }
    fn lists_services(&self) -> bool {
        true
    }
    fn services(&self) -> Result<Vec<Service>, String> {
        *self.asked.lock().unwrap() += 1;
        if let Some(f) = self.meanwhile.lock().unwrap().take() {
            f();
        }
        match self.fail.lock().unwrap().clone() {
            Some(e) => Err(e),
            None => Ok(self.services.lock().unwrap().clone()),
        }
    }
}

fn platform_on(backend: Arc<dyn Backend>, provider: Arc<Provider>) -> Arc<Platform> {
    let p = Platform::new(
        Arc::new(Auth::with_test_params(backend.clone())),
        backend,
        provider,
    );
    p.set_retry_policy(RetryPolicy::instant());
    p.set_clock(T0);
    p
}

fn platform() -> (Arc<Platform>, Arc<Provider>) {
    let provider = Arc::new(Provider::default());
    let backend = obop_storage::open("memory:").unwrap();
    (platform_on(backend, provider.clone()), provider)
}

fn service(id: &str, slug: &str) -> Service {
    Service {
        id: id.into(),
        slug: slug.into(),
    }
}

/// A record of an instance as an attempt leaves it.
fn add(p: &Platform, id: &str, slug: &str, status: &str, external_id: &str) {
    let mut f = Fields::new();
    for (k, v) in [
        ("slug", slug),
        ("status", status),
        ("external_id", external_id),
    ] {
        f.insert(k.into(), J::from(v));
    }
    p.backend.insert(TABLE, id, &f).unwrap();
}

fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..1000 {
        if f() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("not in time: {what}");
}

#[test]
fn the_service_a_stopped_attempt_left_is_reported_once_and_never_deleted() {
    let (p, provider) = platform();
    // Two services of one name: the attempt that was stopped left the first, whose id nobody
    // wrote down, and the next attempt made the second.
    add(&p, "i-1", "acme-shop", "running", "service_2");
    *provider.services.lock().unwrap() = vec![
        service("service_1", "acme-shop"),
        service("service_2", "acme-shop"),
    ];
    alerts::keep();
    assert_eq!(p.compare_services().unwrap(), ["service_1"]);
    let said = alerts::take();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("ALERT obop-platform: service service_1 "));
    assert!(!said[0].contains("acme"), "no customer's name: {said:?}");
    let g = p.gauges().unwrap();
    assert_eq!(g.comparisons, [("services", 0)]);
    assert_eq!(g.differences, [("services", 1)]);
    // Still there an hour later: counted, not said again, by another process neither.
    let other = platform_on(p.backend.clone(), provider.clone());
    for p in [&p, &other] {
        assert_eq!(p.compare_services().unwrap(), ["service_1"]);
    }
    assert!(alerts::take().is_empty());
    assert!(provider.made.deleted.lock().unwrap().is_empty());
    // The operator deleted it.
    provider.services.lock().unwrap().remove(0);
    assert!(p.compare_services().unwrap().is_empty());
    assert_eq!(p.gauges().unwrap().differences, [("services", 0)]);
}

#[test]
fn a_service_that_is_accounted_for_is_not_reported() {
    let (p, provider) = platform();
    // Whatever the status, a record that knows the service has it; a deleted one has none.
    for (n, status) in [
        "running",
        "past_due",
        "suspended",
        "failed",
        "deleting",
        "deleted",
    ]
    .iter()
    .enumerate()
    {
        let (id, slug) = (format!("service_{n}"), format!("shop-{n}"));
        add(&p, &format!("i-{n}"), &slug, status, &id);
        provider.services.lock().unwrap().push(service(&id, &slug));
    }
    // An instance that is being set up may have a service whose id is not written down yet. The
    // same service is a stray when nothing is being set up under its name.
    add(&p, "i-new", "new-shop", "provisioning", "");
    add(&p, "i-gave-up", "old-shop", "failed", "");
    provider.services.lock().unwrap().extend([
        service("service_new", "new-shop"),
        service("service_old", "old-shop"),
    ]);
    assert_eq!(p.compare_services().unwrap(), ["service_5", "service_old"]);
}

#[test]
fn an_instance_that_is_made_or_deleted_while_the_list_is_on_its_way_is_no_stray() {
    let (p, provider) = platform();
    add(&p, "i-old", "old-shop", "running", "service_old");
    *provider.services.lock().unwrap() = vec![
        service("service_old", "old-shop"),
        service("service_new", "new-shop"),
    ];
    let q = p.clone();
    *provider.meanwhile.lock().unwrap() = Some(Box::new(move || {
        add(&q, "i-new", "new-shop", "running", "service_new");
        q.patch("i-old", &[("status", J::from("deleted"))]).unwrap();
    }));
    alerts::keep();
    assert!(p.compare_services().unwrap().is_empty());
    assert!(alerts::take().is_empty());
}

#[test]
fn a_list_that_cannot_be_had_reports_nothing_and_ages() {
    let (p, provider) = platform();
    *provider.services.lock().unwrap() = vec![service("service_1", "acme-shop")];
    *provider.fail.lock().unwrap() = Some("unauthorized: the key was refused".into());
    alerts::keep();
    assert!(p.compare_services().is_err());
    assert!(alerts::take().is_empty());
    p.set_clock(T0 + 7 * 3600);
    let g = p.gauges().unwrap();
    assert_eq!(g.comparisons, [("services", 7 * 3600)]);
    assert!(g.differences.is_empty(), "nothing is known");
}

#[test]
fn the_services_are_compared_once_an_hour_over_all_processes() {
    let (p, provider) = platform();
    let other = platform_on(p.backend.clone(), provider.clone());
    *provider.services.lock().unwrap() = vec![service("service_1", "acme-shop")];
    // What the reconciler does on each round, in two processes.
    for _ in 0..3 {
        p.compare_services_when_due();
        other.compare_services_when_due();
    }
    until("the comparison", || {
        !p.gauges().unwrap().differences.is_empty()
    });
    until("its thread", || {
        !p.comparing.load(std::sync::atomic::Ordering::SeqCst)
    });
    p.compare_services_when_due();
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(*provider.asked.lock().unwrap(), 1);
    // The reconciler is what starts it.
    let provider = Arc::new(Provider::default());
    let p = platform_on(obop_storage::open("memory:").unwrap(), provider.clone());
    p.spawn_reconciler(std::time::Duration::from_secs(3600));
    until("the first round", || *provider.asked.lock().unwrap() == 1);
    // One that cannot list has nothing to compare, and no number says it has.
    let p = Platform::new(
        Arc::new(Auth::with_test_params(p.backend.clone())),
        obop_storage::open("memory:").unwrap(),
        Arc::new(Fake::default()),
    );
    p.compare_services_when_due();
    assert!(p.gauges().unwrap().comparisons.is_empty());
    assert!(!p.comparing.load(std::sync::atomic::Ordering::SeqCst));
}
