//! The `files` module (D113): where uploaded files are kept, chosen in obop.
//!
//! `file_place` is a computed model: the server's own storage, the connected Google Drive and
//! every S3 and Microsoft 365 storage connection, with their state. `check` tries one with a small file, `use` keeps new
//! files there from then on, and `move_files` brings the older ones along, a batch at a time.
//! REST, MCP and the CLI are generated from the registry like for any other model. An agent needs
//! a person's approval for `use` and `move_files`; both are in the security log.

mod places;
#[cfg(test)]
mod tests;

pub use places::{DRIVE, FilePlaces, MICROSOFT, OWN, Place, S3_PROVIDER, SETTINGS, Settings};

use obop_blob_route::Routed;
use obop_commands::{Actor, Dispatcher, Store, Value, audit};
use obop_registry::{CommandDef, FieldDef as F, FieldKind, ModelDef, Module, ModuleMeta};
use obop_storage::Fields;
use obop_types::DataClass::{Internal, None as NoClass};
use serde_json::{Value as J, json};
use std::sync::Arc;
use std::time::Duration;

/// Who may see and choose the places. `platform.admin` holds every group.
pub const ADMIN: &str = "files.admin";
pub const PLACE: &str = "file_place";

/// How long one `move_files` works before it answers with what is left.
const MOVE_BUDGET: Duration = Duration::from_secs(15);

fn t(name: &'static str, desc: &'static str) -> F {
    F::new(name, desc, NoClass, false, ADMIN).readonly()
}

pub fn module() -> Module {
    let m = Module {
        id: "files".into(),
        name: "File storage".into(),
        description: "Where uploaded pictures and files are kept: in obop, in the connected Google Drive, on a Microsoft 365 site or in an S3 bucket.".into(),
        models: vec![ModelDef {
            name: PLACE,
            description: "A place uploaded files can be kept in: obop's own storage, the connected Google Drive, a Microsoft 365 site or an S3 bucket",
            read_group: ADMIN,
            write_group: ADMIN,
            access: None,
            fields: vec![
                t("name", "What the place is called"),
                t("kind", "What the place is").select(&["obop", "google_drive", "microsoft", "s3"]),
                t("state", "Whether files can be kept there now").select(&["ready", "not_connected", "error"]),
                F::new("detail", "The account and drive, the site, or the bucket", Internal, false, ADMIN).readonly(),
                t("in_use", "New files are kept here").kind(FieldKind::Bool),
                t("older_files", "Files from before a change may still be here").kind(FieldKind::Bool),
                t("moved", "Output of move_files: files moved by this call").kind(FieldKind::Number),
                t("left", "Output of move_files: files still to move; call it again until this is 0").kind(FieldKind::Number),
            ],
            commands: vec![
                CommandDef::new("check", "Store a small test file in the place, read it back and delete it", ADMIN).of_model(),
                CommandDef::new("use", "Keep new files in this place from now on, after checking it. Older files stay readable where they are", ADMIN)
                    .of_model()
                    .approval(),
                CommandDef::new("move_files", "Bring older files to this place, which must be the one in use. Works for some seconds and says how many are left", ADMIN)
                    .of_model()
                    .approval(),
            ],
            ext: Default::default(),
        }],
        network_destinations: vec![],
        translations: Default::default(),
        meta: ModuleMeta::first_party(
            "Choose where uploaded files are kept: obop, Google Drive, Microsoft 365 or an S3 bucket.",
            &["platform"],
            &["files", "storage", "google drive", "sharepoint", "onedrive", "s3"],
            "connectors",
            &["connectors"],
        )
        .off_launcher(),
    };
    m.translated(&[
        include_str!("../../../../packages/labels/en/files.toml"),
        include_str!("../../../../packages/labels/de/files.toml"),
        include_str!("../../../../packages/labels/fr/files.toml"),
        include_str!("../../../../packages/labels/pl/files.toml"),
        include_str!("../../../../packages/labels/fi/files.toml"),
        include_str!("../../../../packages/labels/sv/files.toml"),
        include_str!("../../../../packages/labels/es/files.toml"),
    ])
}

fn rows(p: &FilePlaces) -> Result<Vec<(String, Fields)>, String> {
    let s = p.settings()?;
    Ok(p.list()?
        .into_iter()
        .map(|x| {
            let in_use = x.id == s.active();
            let v = json!({
                "name": x.name, "kind": x.kind, "state": x.state, "detail": x.detail,
                "in_use": in_use,
                "older_files": !in_use && s.used.contains(&x.id),
            });
            let J::Object(f) = v else { unreachable!() };
            (x.id, f)
        })
        .collect())
}

fn row(p: &FilePlaces, id: &str, extra: &[(&str, J)]) -> Result<Value, String> {
    let (id, mut f) = rows(p)?
        .into_iter()
        .find(|(i, _)| i == id)
        .ok_or_else(|| obop_commands::errors::no_record(PLACE, id))?;
    f.insert("id".into(), id.into());
    f.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone())));
    Ok(Value::from_json(&J::Object(f)))
}

fn id_of(input: &Value) -> String {
    match input {
        Value::Map(m) => match m.get("id") {
            Some(Value::Text(t)) => t.trim().to_string(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Bind the commands. `routes` is the store of the uploaded files of `store`.
pub fn register(
    d: &Arc<Dispatcher>,
    store: &Store,
    places: &Arc<FilePlaces>,
    routes: &Arc<Routed>,
) {
    let m = module();
    let def = m.models[0].clone();
    let p = places.clone();
    d.register(
        &m,
        PLACE,
        "get",
        Box::new(move |input| row(&p, &id_of(input), &[])),
    );
    let (p, dd, st, w) = (
        places.clone(),
        def.clone(),
        store.clone(),
        Arc::downgrade(d),
    );
    d.register_with_actor(
        &m,
        PLACE,
        "list",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            Ok(Value::List(d.list_rows(&st, &dd, input, rows(&p)?)?))
        }),
    );
    let (p, dd, st, w) = (places.clone(), def, store.clone(), Arc::downgrade(d));
    d.register_with_actor(
        &m,
        PLACE,
        "search",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            d.search_rows(&st, &dd, input, rows(&p)?)
        }),
    );
    let p = places.clone();
    d.register(
        &m,
        PLACE,
        "check",
        Box::new(move |input| {
            let id = id_of(input);
            row(&p, &id, &[])?;
            p.check(&id)?;
            row(&p, &id, &[])
        }),
    );
    let (p, b) = (places.clone(), store.backend());
    d.register_with_actor(
        &m,
        PLACE,
        "use",
        Box::new(move |input| {
            let (id, who) = (id_of(input), Actor::from_input(input));
            row(&p, &id, &[])?;
            let before = p.settings()?.active().to_string();
            p.use_place(&id)?;
            if before != id {
                audit::record_event(
                    &*b,
                    now_secs(),
                    &id,
                    "file_place_used",
                    &who.caller,
                    &format!("new files go to {id}, before to {before}"),
                );
            }
            row(&p, &id, &[])
        }),
    );
    let (p, b, r, blobs) = (
        places.clone(),
        store.backend(),
        routes.clone(),
        store.blobs(),
    );
    d.register_with_actor(
        &m,
        PLACE,
        "move_files",
        Box::new(move |input| {
            let (id, who) = (id_of(input), Actor::from_input(input));
            row(&p, &id, &[])?;
            if p.settings()?.active() != id {
                return Err("files move to the place in use: choose this one first".into());
            }
            let about = |key: &str| {
                Ok(blobs
                    .info(key)?
                    .map(|i| (i.filename().to_string(), i.content_type)))
            };
            let done = r.move_some(&about, MOVE_BUDGET)?;
            if done.left == 0 {
                p.all_moved()?;
            }
            if done.moved > 0 {
                audit::record_event(
                    &*b,
                    now_secs(),
                    &id,
                    "files_moved",
                    &who.caller,
                    &format!("{} moved to {id}, {} left", done.moved, done.left),
                );
            }
            row(
                &p,
                &id,
                &[("moved", done.moved.into()), ("left", done.left.into())],
            )
        }),
    );
}
