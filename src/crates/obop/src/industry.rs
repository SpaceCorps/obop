//! One-time installation before the new instance accepts traffic.
use super::App;
use obop_platform::trial::industry_apps;

pub(super) fn start(app: &App, slug: &str) -> Result<(), String> {
    let store = app.store.backend();
    let _lock = store.lock("obop.industry")?;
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
