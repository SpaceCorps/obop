use super::{App, Exit, ExitCode, Opts, fail, open_app};

/// `obop site seed`: an invented demo shop and blog in an empty instance.
pub(super) fn site_seed(o: &Opts) -> Exit {
    let app = open_app(o)?;
    let summary = obop_site::seed::seed(&app.store, &app.dispatcher).map_err(|e| fail(&e))?;
    for line in summary.0 {
        println!("created {line}");
    }
    println!(
        "serve it with: obop serve --public-site --static web/apps/backoffice/dist\n\
         (build the backoffice for /admin/ first: cd web/apps/backoffice && OBOP_ADMIN_BASE=/admin/ vp build)"
    );
    Ok(())
}

/// The instance settings as stored, for a command that writes them back. A read the store
/// refused, and text that is not an object, are errors: both read as "no settings" and the write
/// that followed replaced the theme, the app order and the security policy with one key.
fn instance_settings(app: &App) -> Result<serde_json::Map<String, serde_json::Value>, ExitCode> {
    let text = app.installer.try_settings().map_err(|e| fail(&e))?;
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(serde_json::Value::Object(m)) => Ok(m),
        _ => Err(fail(
            "the stored instance settings are not a JSON object; nothing was changed",
        )),
    }
}

/// The `site` object of the instance settings, as stored.
fn site_settings(app: &App) -> Result<serde_json::Map<String, serde_json::Value>, ExitCode> {
    Ok(instance_settings(app)?
        .get("site")
        .and_then(|s| s.as_object().cloned())
        .unwrap_or_default())
}

pub(super) fn site_show(o: &Opts) -> Exit {
    let app = open_app(o)?;
    let set = site_settings(&app)?;
    for (key, help) in obop_site::settings::KEYS {
        match set.get(*key) {
            Some(v) => println!("{key} = {v}"),
            None => println!("{key} (not set)  {help}"),
        }
    }
    Ok(())
}

/// `obop site set KEY VALUE`: validate and store one site setting.
pub(super) fn site_set(o: &Opts, key: &str, value: &str) -> Exit {
    let value = obop_site::settings::parse_value(key, value).map_err(|e| fail(&e))?;
    let app = open_app(o)?;
    site_set_in(&app, key, value)
}

pub(super) fn site_set_in(app: &App, key: &str, value: serde_json::Value) -> Exit {
    let mut all = instance_settings(app)?;
    let mut site = all
        .get("site")
        .and_then(|s| s.as_object().cloned())
        .unwrap_or_default();
    site.insert(key.to_string(), value);
    all.insert("site".into(), serde_json::Value::Object(site));
    app.installer
        .set_settings(&serde_json::Value::Object(all).to_string())
        .map_err(|e| fail(&e))?;
    println!("site.{key} set");
    Ok(())
}
