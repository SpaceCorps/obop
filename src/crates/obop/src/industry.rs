//! One-time installation before the new instance accepts traffic.
use super::App;
use obop_pkg::{Bundled, Marketplace};
use obop_platform::trial::industry_apps;

/// PostgreSQL opens advisory-lock connections on a helper thread. With
/// OBOP_DB_MAX_WAITERS=0 the first lease can report Busy while that first
/// connection opens. Only retry acquisition, never the writes it guards.
fn startup_lock(store: &dyn obop_storage::Backend) -> Result<obop_storage::LockGuard, String> {
    use obop_storage::fault::Fault;
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match store.lock("obop.industry") {
            Err(e) if Fault::of_message(&e) == Some(Fault::Busy) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

/// A separate marker lets an existing business gain Equipment once without
/// reapplying its original industry or touching any stock records.
pub(super) fn defaults(app: &App) -> Result<(), String> {
    let store = app.store.backend();
    let _lock = startup_lock(&*store)?;
    let table = obop_migrate::META_MODEL;
    let key = "default_equipment";
    if store.get(table, key)?.is_some() {
        return Ok(());
    }
    // Use the packaged catalogue including its translated labels. A configured
    // external marketplace must not choose the defaults of a new business.
    for id in ["hr", "equipment"] {
        if !app.installer.installed_manifests().contains_key(id) {
            app.installer
                .install(&Bundled.fetch(id)?, "marketplace", "defaults")?;
        }
    }
    store.insert(
        table,
        key,
        &[("installed".into(), true.into())].into_iter().collect(),
    )
}

#[test]
fn equipment_is_standard_and_stock_is_opt_in() {
    let app = App::new();
    defaults(&app).unwrap();
    let ids = || {
        app.installer
            .installed_manifests()
            .into_keys()
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(), ["equipment", "hr"]);
    for manifest in app.installer.installed_manifests().values() {
        assert!(!manifest.labels.is_empty());
    }
    start(&app, "book-store").unwrap();
    defaults(&app).unwrap();
    assert_eq!(ids(), ["equipment", "hr", "inventory", "pos", "purchase"]);
    app.installer.uninstall("equipment").unwrap();
    defaults(&app).unwrap();
    assert!(!ids().iter().any(|id| id == "equipment"));
}

pub(super) fn start(app: &App, slug: &str) -> Result<(), String> {
    let store = app.store.backend();
    let _lock = startup_lock(&*store)?;
    let table = obop_migrate::META_MODEL;
    // The provider retains the environment across restarts. Never undo an
    // administrator's later uninstalls or apply a revised preset to an existing trial.
    if store.get(table, "industry")?.is_some() {
        return Ok(());
    }
    for id in industry_apps(slug)? {
        // Dependencies and packages installed before an interrupted start are already present.
        if !app.installer.installed_manifests().contains_key(&id) {
            app.installer.install_from_marketplace(&id, "industry")?;
        }
    }
    store.insert(
        table,
        "industry",
        &[("slug".into(), serde_json::Value::from(slug))]
            .into_iter()
            .collect(),
    )
}

#[test]
fn industry_installs_only_its_packages_and_respects_later_changes() {
    let app = App::new();
    assert!(start(&app, "unknown").is_err());
    app.installer
        .install_from_marketplace("inventory", "test")
        .unwrap();
    start(&app, "book-store").unwrap();
    let ids = || {
        app.installer
            .installed_manifests()
            .into_keys()
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(), ["inventory", "pos", "purchase"]);
    app.installer.uninstall("purchase").unwrap();
    start(&app, "book-store").unwrap();
    assert_eq!(ids(), ["inventory", "pos"]);
}

#[test]
fn industry_catalog_installs_exactly_the_advertised_apps() {
    let catalog: serde_json::Value =
        serde_json::from_str(include_str!("../../../packages/industries.json")).unwrap();
    let mut tested = std::collections::BTreeSet::new();
    for slug in catalog.as_object().unwrap().keys() {
        let mut expected = industry_apps(slug).unwrap();
        expected.sort();
        if tested.insert(expected.clone()) {
            let app = App::new();
            start(&app, slug).unwrap_or_else(|e| panic!("{slug}: {e}"));
            assert_eq!(
                app.installer
                    .installed_manifests()
                    .into_keys()
                    .collect::<Vec<_>>(),
                expected,
                "{slug}"
            );
        }
    }
}
