//! Record store and the generated CRUD handlers. A thin layer over an `obop-storage` backend
//! (memory, SQLite or PostgreSQL); it implements the command contract, so modules do not change
//! when the backend does.

use crate::engine::{Engine, crud, seq};
use crate::{Dispatcher, Value, guards};
use obop_blob_route::Routed;
use obop_registry::{FieldDef, FieldKind, ModelDef, Module, is_valid_date};
use obop_storage::blob::{Blobs, Catalog};
use obop_storage::{Backend, Fields};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct Store {
    pub(crate) backend: Arc<dyn Backend>,
    /// Images and files held by records (D60); the metadata lives in `backend`.
    pub(crate) blobs: Arc<dyn Blobs>,
    /// Where the bytes of `blobs` go: the server's own store until places are attached (D113).
    routes: Arc<Routed>,
}

// Only constrained, unclassified business fields can be retained as values.
// In particular, never keep an extra copy of free text, files or references.
fn keeps_history_values(field: &FieldDef) -> bool {
    field.class == Some(obop_types::DataClass::None)
        && !field.personal_data
        && field.computed.is_none()
        && matches!(
            field.kind,
            FieldKind::Select(_) | FieldKind::Bool | FieldKind::Number
        )
}

/// Recheck the current definition before returning a stored change to a reader
/// or the business export. A field may have changed kind or classification.
/// The caller must first check the reader's access to the record and field.
pub fn visible_history_values(field: &FieldDef, change: &serde_json::Value) -> bool {
    let Some(sides) = change.as_object() else {
        return false;
    };
    keeps_history_values(field)
        && !sides.is_empty()
        && sides.iter().all(|(key, value)| {
            matches!(key.as_str(), "a" | "b")
                && (value.is_null()
                    || match &field.kind {
                        FieldKind::Select(options) => {
                            value.as_str().is_some_and(|s| options.contains(&s))
                        }
                        FieldKind::Number => value.is_i64(),
                        FieldKind::Bool => value.is_boolean(),
                        _ => false,
                    })
        })
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

fn to_fields(m: &BTreeMap<String, Value>) -> Fields {
    m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()
}

impl Store {
    /// A fresh in-memory store.
    pub fn new() -> Self {
        Self::open("memory:").expect("memory backend")
    }

    /// Open `memory:`, `sqlite://PATH` or `postgres://...`. Blob bytes go to `OBOP_BLOB_STORE`
    /// (`s3://<bucket>` or `gdrive://<folder id>`) or `OBOP_BLOB_DIR` when set (not both), else
    /// beside a SQLite file (`<file>.blobs`), else into the database (PostgreSQL), or memory for
    /// an in-memory database (D60).
    pub fn open(url: &str) -> Result<Self, String> {
        let backend = obop_storage::open(url)?;
        let routes = Arc::new(Routed::new(obop_blob_select::open_configured(url)?));
        Ok(Self {
            blobs: Arc::new(Catalog::new(backend.clone(), routes.clone())),
            backend,
            routes,
        })
    }

    /// A store over a backend that already exists (a wrapped or shared one), with the blob bytes
    /// held in memory. For tests and tools that supply the backend themselves.
    pub fn over(backend: Arc<dyn Backend>) -> Self {
        let bytes = obop_storage::blob::open_bytes("memory:", None).expect("memory bytes");
        let routes = Arc::new(Routed::new(bytes));
        Self {
            blobs: Arc::new(Catalog::new(backend.clone(), routes.clone())),
            backend,
            routes,
        }
    }

    /// The blob store (images and files).
    pub fn blobs(&self) -> Arc<dyn Blobs> {
        self.blobs.clone()
    }

    /// The bytes behind [`Store::blobs`], for the places an administrator connects (D113).
    pub fn routes(&self) -> Arc<Routed> {
        self.routes.clone()
    }

    /// Use another blob store (a different byte backend, a scanner).
    pub fn with_blobs(mut self, blobs: Arc<dyn Blobs>) -> Self {
        self.blobs = blobs;
        self
    }

    /// The backend, for components that keep their own records (identity).
    pub fn backend(&self) -> Arc<dyn Backend> {
        self.backend.clone()
    }

    pub fn backend_kind(&self) -> &'static str {
        self.backend.kind()
    }

    /// Insert a record under a new UUIDv7 id (D9). Returns the id.
    pub fn insert(&self, model: &str, fields: BTreeMap<String, Value>) -> Result<String, String> {
        let id = uuid::Uuid::now_v7().to_string();
        self.backend.insert(model, &id, &to_fields(&fields))?;
        Ok(id)
    }

    pub fn count(&self, model: &str) -> usize {
        self.backend.count(model).unwrap_or(0)
    }

    /// Read one field of a record.
    pub fn field(&self, model: &str, id: &str, field: &str) -> Option<Value> {
        self.backend
            .get(model, id)
            .ok()??
            .get(field)
            .map(Value::from_json)
    }

    /// Merge fields into an existing record.
    pub fn update(
        &self,
        model: &str,
        id: &str,
        fields: BTreeMap<String, Value>,
    ) -> Result<(), String> {
        if self.backend.update(model, id, &to_fields(&fields))? {
            Ok(())
        } else {
            Err(crate::errors::no_record(model, id))
        }
    }
}

pub(crate) fn id_of(input: &Value) -> Result<String, String> {
    match input {
        Value::Map(m) => match m.get("id") {
            Some(Value::Text(id)) => Ok(id.clone()),
            _ => Err("missing id".into()),
        },
        _ => Err("expected an object".into()),
    }
}

/// Reject fields the model does not declare, so nothing unclassified enters the store.
pub(crate) fn declared_fields(
    def: &ModelDef,
    input: &Value,
) -> Result<BTreeMap<String, Value>, String> {
    let Value::Map(m) = input else {
        return Err("expected an object".into());
    };
    let mut out = BTreeMap::new();
    for (k, v) in m {
        if k == "id" || k == "_caller" || k.starts_with(crate::query::ACTOR_PREFIX) {
            continue;
        }
        if !def.fields.iter().any(|f| f.name == k) {
            return Err(format!("unknown field {}.{k}", def.name));
        }
        out.insert(k.clone(), v.clone());
    }
    Ok(out)
}

/// Check one non-null value against its field kind (D47). Tokens are already restored by the
/// dispatcher, so this always sees real values.
/// The only caller is the public site's submission (D90): the visitor typed every value, so a
/// limit refusal may state its length or number (`true`); nothing here is read from a record.
fn check_value(
    store: &Store,
    pending: &[(String, String)],
    model: &str,
    wide: bool,
    f: &FieldDef,
    v: &Value,
) -> Result<(), String> {
    let (name, kind) = (f.name, &f.kind);
    match (kind, v) {
        (FieldKind::Text | FieldKind::LongText, Value::Text(s)) => {
            crate::kinds::check_text_limits(model, f, s, true)
        }
        (FieldKind::Number | FieldKind::Money, Value::Int(n)) => {
            crate::kinds::check_int_limits(model, f, *n, true)
        }
        (FieldKind::Bool, Value::Bool(_)) => Ok(()),
        (FieldKind::Image(_) | FieldKind::File(_), Value::Text(id)) => {
            crate::blobs::check_field_value(store, model, name, kind, id)
        }
        (FieldKind::Date, Value::Text(t)) if is_valid_date(t) => {
            crate::kinds::check_date_limits(model, f, t, true)
        }
        // A date of a typed model over PostgreSQL's whole range (D104, OR-47 (e)).
        (FieldKind::Date, Value::Text(t)) if wide => {
            crate::kinds::check_canonical(model, name, kind, true, t)?;
            crate::kinds::check_date_limits(model, f, t, true)
        }
        (FieldKind::Json, v) if crate::kinds::json_ok(&v.to_json()) => Ok(()),
        (FieldKind::TextList, v) if crate::kinds::text_list_ok(&v.to_json()) => Ok(()),
        (FieldKind::Decimal { .. } | FieldKind::Datetime | FieldKind::Numeric, Value::Text(t)) => {
            crate::kinds::check_canonical(model, name, kind, wide, t)?;
            if matches!(kind, FieldKind::Decimal { .. }) {
                crate::kinds::check_decimal_limits(model, f, t, true)?;
            }
            Ok(())
        }
        (FieldKind::Select(o), Value::Text(t)) if o.contains(&t.as_str()) => Ok(()),
        (FieldKind::Ref(to), Value::Text(id))
            if pending.iter().any(|(m, i)| m == to && i == id) =>
        {
            Ok(())
        }
        (FieldKind::Ref(to), Value::Text(id)) => match store.backend.get(to, id) {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(format!(
                "{model}.{name} must be {}; there is no {to} {id}",
                kind.describe()
            )),
            Err(e) => Err(e),
        },
        _ => Err(format!("{model}.{name} must be {}", kind.describe())),
    }
}

/// Validate the fields of a create (`creating`) or an update against the model's field kinds.
pub fn validate(
    def: &ModelDef,
    store: &Store,
    fields: &BTreeMap<String, Value>,
    creating: bool,
) -> Result<(), String> {
    validate_with(def, store, fields, creating, &[])
}

/// Like `validate`, but a ref may also point at a record of `pending` (model, id) pairs that a
/// batch is about to insert together with this one.
pub fn validate_with(
    def: &ModelDef,
    store: &Store,
    fields: &BTreeMap<String, Value>,
    creating: bool,
    pending: &[(String, String)],
) -> Result<(), String> {
    for f in &def.fields {
        match fields.get(f.name) {
            None if creating && f.required => {
                return Err(format!("{}.{} is required", def.name, f.name));
            }
            None => {}
            // A JSON null of a required `json` field is a value (OR-47, 2026-12-04).
            Some(Value::Null) if f.required && !f.kind.keeps_json_null() => {
                return Err(format!(
                    "{}.{} is required and cannot be null",
                    def.name, f.name
                ));
            }
            Some(Value::Null) => {}
            Some(v) => check_value(store, pending, def.name, def.ext.typed.is_some(), f, v)?,
        }
    }
    Ok(())
}

impl Dispatcher {
    /// The upload and download service for images and files (D60); available once a module has
    /// been registered against a store.
    pub fn blob_service(&self) -> Option<Arc<crate::BlobService>> {
        self.blob_service.get().cloned()
    }

    pub(crate) fn engine(&self, store: &Store) -> Engine {
        Engine {
            store: store.clone(),
            models: self.models.clone(),
            clock: self.clock.0.clone(),
            zones: self.zones.clone(),
            clock_replaced: self.clock_replaced.clone(),
            currency: self.currency.clone(),
            pushdown: self.pushdown.clone(),
        }
    }

    /// Create records of registered models with every check of their generated `create` (fills
    /// and defaults, kinds, required fields, references and their filters, limits, the guard,
    /// unique keys) and write the caller's own steps `extra` with them, in one transaction: all
    /// of it or none (docs/ISSUES.md U6). Each record is `(model, id, fields)`, made in order, so
    /// a later one may refer to an earlier one by its id. `p` must hold the write group of every
    /// model it creates. No audit row and no observer runs: the call that asked for the write is
    /// the record of it. It does not take the transaction lock of the dispatcher.
    pub fn create_checked(
        &self,
        store: &Store,
        p: &crate::Principal,
        records: &[(&str, String, Value)],
        extra: Vec<obop_storage::Op>,
    ) -> Result<(), String> {
        crud::create_all(
            &self.engine(store),
            &crate::engine::Actor::of(p),
            records,
            extra,
        )
    }

    /// `create_checked` for records that copy others, such as the credit of an invoice: a
    /// reference in `kept`, as `(model, id)`, is one the copied records have already, so its
    /// `ref_filter` (what may be picked for something new) is not asked of it again. Every other
    /// check holds.
    pub fn create_copy_checked(
        &self,
        store: &Store,
        p: &crate::Principal,
        records: &[(&str, String, Value)],
        extra: Vec<obop_storage::Op>,
        kept: &[(&str, &str)],
    ) -> Result<(), String> {
        crud::create_all_checked(
            &self.engine(store),
            &crate::engine::Actor::of(p),
            records,
            extra,
            true,
            kept,
        )
    }

    /// The checks of `create_checked` for `records` without writing anything: `Ok` when
    /// `create_checked` would accept them as the store is now (a guard that plans a later write).
    pub fn check_created(
        &self,
        store: &Store,
        p: &crate::Principal,
        records: &[(&str, String, Value)],
    ) -> Result<(), String> {
        crud::create_all_checked(
            &self.engine(store),
            &crate::engine::Actor::of(p),
            records,
            Vec::new(),
            false,
            &[],
        )
    }

    /// `search` over the rows of a computed model: a model whose module works its rows out
    /// itself instead of keeping records in `store` (D100's schedules). Every rule of the
    /// generated `search` applies, so the model pages like any other (D78): `after`, `next`,
    /// `total` and the paging switch, the cursor sealed for the model and the caller, and
    /// `aggregate` over the rows. The rows are evaluated in memory by the reference evaluator
    /// (D49), under the database's text rules when the query pushdown is on and the database has
    /// the collation (D76 Decision 5), as the generated `search` does for an answer from memory.
    /// `input` must carry the caller, so register the handler with
    /// [`Dispatcher::register_with_actor`].
    pub fn search_rows(
        &self,
        store: &Store,
        def: &ModelDef,
        input: &Value,
        rows: Vec<(String, Fields)>,
    ) -> Result<Value, String> {
        let eng = self.engine(store);
        let mut q = crate::query::Query::parse_in(def, input, &|_| true, &eng.zones())?;
        let actor = crate::engine::Actor::from_input(input);
        let db = crate::pushdown::oracle_rules(&eng);
        if let Some(r) = q.run_aggregate_rows(&rows, &|_| true, db.as_ref()) {
            let (groups, total) = r?;
            return Ok(Value::map([
                ("rows", Value::List(Vec::new())),
                ("total", Value::Int(total as i64)),
                ("groups", Value::List(groups)),
            ]));
        }
        let n = rows.len();
        let prepared =
            crate::paging::prepare_counted(&eng, def, &mut q, input, &actor, true, &|| Ok(n))?;
        let (page, total) = q.apply_rules(rows, db.as_ref())?;
        crate::paging::answer(
            &eng,
            def,
            &q,
            input,
            &actor,
            &prepared,
            crate::paging::Found {
                rows: page,
                total: Some(total as u64),
                estimate: false,
            },
        )
    }

    /// `list` over the rows of a computed model, with the rules of the generated `list`: a plain
    /// array, no `aggregate` and none of `search`'s paging arguments. See
    /// [`Dispatcher::search_rows`].
    pub fn list_rows(
        &self,
        store: &Store,
        def: &ModelDef,
        input: &Value,
        rows: Vec<(String, Fields)>,
    ) -> Result<Vec<Value>, String> {
        let eng = self.engine(store);
        let mut q = crate::query::Query::parse_in(def, input, &|_| true, &eng.zones())?;
        q.no_aggregate()?;
        let actor = crate::engine::Actor::from_input(input);
        let n = rows.len();
        crate::paging::prepare_counted(&eng, def, &mut q, input, &actor, false, &|| Ok(n))?;
        let db = crate::pushdown::oracle_rules(&eng);
        let (page, _) = q.apply_rules(rows, db.as_ref())?;
        // Computed lists can read the stored documents directly. Keep system
        // metadata private here too, without hiding an older package's own field.
        Ok(page
            .into_iter()
            .map(|(id, mut f)| {
                f.retain(|name, _| {
                    !obop_registry::is_system_name(name)
                        || def.fields.iter().any(|field| field.name == name)
                });
                crud::to_row(&id, &f)
            })
            .collect())
    }

    /// Register `get`, `list` and `search` of one model (the reads of the model engine).
    fn register_reads(&self, module: &Module, def: &ModelDef, eng: &Engine) {
        let name = def.name;
        let e = eng.clone();
        self.register_generic(
            module,
            name,
            "get",
            Box::new(move |input| {
                let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                crud::get(&e, &def, input)
            }),
        );
        let e = eng.clone();
        self.register_generic(
            module,
            name,
            "list",
            Box::new(move |input| {
                let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                let (rows, _) = crud::query(&e, &def, input)?;
                Ok(Value::List(rows))
            }),
        );
        let e = eng.clone();
        self.register_generic(
            module,
            name,
            "search",
            Box::new(move |input| {
                let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                crud::search(&e, &def, input)
            }),
        );
    }

    /// Register only `get`, `list` and `search` for one model, so records that other code writes
    /// (the security event log, D53) can be read on every surface and never changed through it.
    /// `list` and `search` get the query guard, so a field the caller cannot read in clear is
    /// neither a filter nor a group (O36).
    pub fn register_read_only(&self, module: &Module, model: &str, store: &Store) {
        assert!(
            module.models.iter().any(|m| m.name == model),
            "{}: no model {model}",
            module.id
        );
        self.register_read_only_models(module, store, &[model]);
    }

    /// Make the tables of the typed models of `module` (D104), or say why one cannot be had (a
    /// changed declaration, a model that already holds documents, a name that is taken). Nothing
    /// is registered, so a caller that can refuse an install or an update does so before it
    /// touches what is registered. `register_crud` does the same and stops the process instead.
    pub fn prepare_layouts(&self, module: &Module, store: &Store) -> Result<(), String> {
        for def in &module.models {
            seq::ensure_layout(&*store.backend, module, def)?;
        }
        Ok(())
    }

    /// Register `get`, `list`, `search`, `create`, `update` and `delete` for every model of
    /// `module` against `store`, and the guards the registry metadata implies.
    pub fn register_crud(&self, module: &Module, store: &Store) {
        let eng = self.engine(store);
        // A command namespace owns no records, indexes or generated guards.
        let mut records = module.clone();
        records.models.retain(|d| !d.ext.commands_only);
        for def in &mut records.models {
            let compatible = def.ext.typed.is_none()
                && !def
                    .fields
                    .iter()
                    .any(|f| obop_registry::RESERVED_FIELDS.contains(&f.name))
                && def.is_generated_command("history");
            def.ext.history.enabled = compatible && def.ext.history.off_reason.is_none();
            if compatible {
                // Storage redacts everything outside this allowlist by default.
                store.backend.track(
                    def.name,
                    obop_storage::Track {
                        history: def.history_on(),
                        fields: def
                            .fields
                            .iter()
                            .filter(|f| keeps_history_values(f))
                            .map(|f| (f.name.to_owned(), obop_storage::Treat::Plain))
                            .collect(),
                        preserve_nulls: true,
                        retention_days: def.ext.history.retention_days,
                        ..Default::default()
                    },
                );
            } else {
                store.backend.untrack(def.name);
            }
        }
        let module = &records;
        for def in &module.models {
            let name = def.name;
            self.register_reads(module, def, &eng);
            if def.history_on() {
                let e = eng.clone();
                self.register_generic(
                    module,
                    name,
                    "history",
                    Box::new(move |input| {
                        let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                        crud::history(&e, &def, input)
                    }),
                );
            }
            let e = eng.clone();
            self.register_generic(
                module,
                name,
                "delete",
                Box::new(move |input| {
                    let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                    crud::delete(&e, &def, input)
                }),
            );
            let e = eng.clone();
            self.register_generic(
                module,
                name,
                "create",
                Box::new(move |input| {
                    let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                    crud::create(&e, &def, input)
                }),
            );
            let e = eng.clone();
            self.register_generic(
                module,
                name,
                "bulk_create",
                Box::new(move |input| {
                    let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                    crate::engine::bulk::bulk_create(&e, &def, input)
                }),
            );
            // Writing many records by id or by key (D103). A model whose installed package has an
            // action of that name keeps its action and has no generated command of the name.
            if def.is_generated_command("bulk_upsert") {
                let e = eng.clone();
                self.register_generic(
                    module,
                    name,
                    "bulk_upsert",
                    Box::new(move |input| {
                        let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                        crate::engine::upsert::bulk_upsert(&e, &def, input)
                    }),
                );
            }
            if def.is_generated_command("bulk_delete") {
                let e = eng.clone();
                self.register_generic(
                    module,
                    name,
                    "bulk_delete",
                    Box::new(move |input| {
                        let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                        crate::engine::upsert::bulk_delete(&e, &def, input)
                    }),
                );
            }
            let e = eng.clone();
            self.register_generic(
                module,
                name,
                "update",
                Box::new(move |input| {
                    let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                    crud::update(&e, &def, input)
                }),
            );
            // The table of a typed model (D104), before the first write to it. A caller that
            // can refuse (the package installer) asked `prepare_layouts` first, so this does
            // not fail there; a module of the program with a table it cannot have stops here.
            if let Err(e) = seq::ensure_layout(&*store.backend, module, def) {
                panic!("{e}");
            }
        }
        // Database constraints for the unique fields (D57), those the database lacks; a write is
        // checked either way.
        seq::ensure_indexes(&*store.backend, &module.id, &module.models);
        self.register_guards(module, store);
        self.blob_service
            .get_or_init(|| crate::BlobService::new(self, store.clone()));
        self.sign_service
            .get_or_init(|| crate::sign::SignService::install(self, store));
        self.refresh_lock_models();
    }

    /// Register only `get`, `list` and `search` for the named models of `module` (with the query
    /// guard of `list` and `search`). For records that are written by the platform itself and
    /// must not be created, changed or deleted through a command (logs, runs, computed views).
    pub fn register_read_only_models(&self, module: &Module, store: &Store, models: &[&str]) {
        let eng = self.engine(store);
        for def in module
            .models
            .iter()
            .filter(|d| !d.ext.commands_only && models.contains(&d.name))
        {
            self.register_reads(module, def, &eng);
            for c in ["list", "search"] {
                self.register_guard(
                    &module.id,
                    &format!("{}.{c}", def.name),
                    false,
                    guards::query_guard(def, &eng, c == "list"),
                );
            }
        }
    }

    /// Bind the generic handler of a command declared as a transition (D48): it checks the
    /// declared assertions, sets the field to the declared value, numbers the record where a
    /// sequence says so, and runs the declared effects, all as one unit of work (D56). Its
    /// checks (current state, required fields) are the command's guard, registered by
    /// `register_crud`.
    pub fn register_transition(&self, module: &Module, model: &str, command: &str, store: &Store) {
        module
            .models
            .iter()
            .find(|m| m.name == model)
            .and_then(|m| m.commands.iter().find(|c| c.name == command))
            .and_then(|c| c.transition)
            .unwrap_or_else(|| panic!("{model}.{command} is not declared as a transition"));
        let (e, name, cmd) = (
            self.engine(store),
            obop_registry::intern(model),
            obop_registry::intern(command),
        );
        self.register_generic(
            module,
            model,
            command,
            Box::new(move |input| {
                let def = e.def(name).ok_or_else(|| format!("no model {name}"))?;
                crud::transition(&e, &def, cmd, input)
            }),
        );
        self.refresh_lock_models();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Principal, Surface, Vault};
    use obop_registry::{CommandDef, FieldDef, ModelDef};
    use obop_types::DataClass;

    fn f(name: &'static str) -> FieldDef {
        FieldDef::new(name, "d", DataClass::None, false, "t.user")
    }

    fn setup() -> (Dispatcher, Store, Principal) {
        setup_with_notes(f("notes"))
    }

    fn setup_with_notes(notes: FieldDef) -> (Dispatcher, Store, Principal) {
        let model = |name, fields| ModelDef {
            name,
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            access: None,
            fields,
            commands: vec![],
            ext: Default::default(),
        };
        let module = Module {
            id: "t".into(),
            name: "T".into(),
            models: vec![
                model("customer", vec![f("name").required()]),
                model(
                    "deal",
                    vec![
                        f("title").required(),
                        notes.kind(FieldKind::LongText),
                        f("qty").kind(FieldKind::Number),
                        f("price").kind(FieldKind::Money),
                        f("due").kind(FieldKind::Date),
                        f("won").kind(FieldKind::Bool),
                        f("stage").select(&["new", "won"]),
                        f("customer_id").reference("customer"),
                    ],
                ),
            ],
            network_destinations: vec![],
            description: String::new(),
            translations: Default::default(),
            meta: Default::default(),
        };
        let (d, s) = (Dispatcher::new(), Store::new());
        d.register_crud(&module, &s);
        (d, s, Principal::user("u", &["t.user"]))
    }

    fn call(
        d: &Dispatcher,
        u: &Principal,
        cmd: &str,
        pairs: Vec<(&str, Value)>,
    ) -> Result<Value, String> {
        d.call(
            Surface::Rest,
            u,
            &mut Vault::new(),
            cmd,
            &Value::Map(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect()),
        )
        .map(|r| r.value)
        .map_err(|e| match e {
            crate::CallError::Handler(m) => m,
            other => format!("{other:?}"),
        })
    }

    fn deal(d: &Dispatcher, u: &Principal, extra: Vec<(&str, Value)>) -> Result<Value, String> {
        let mut v = vec![("title", Value::text("t"))];
        v.extend(extra);
        call(d, u, "deal.create", v)
    }

    #[test]
    fn history_exposes_only_permitted_structured_business_values() {
        let (d, store, u) = setup();
        let made = deal(
            &d,
            &u,
            vec![("stage", Value::text("new")), ("qty", Value::Int(0))],
        )
        .unwrap();
        let id = id_of(&made).unwrap();
        let by_id = || vec![("id", Value::text(&id))];
        let mut edit = by_id();
        edit.extend([
            ("title", Value::text("private")),
            ("stage", Value::text("won")),
            ("qty", Value::Int(1)),
            ("won", Value::Bool(false)),
        ]);
        call(&d, &u, "deal.update", edit).unwrap();
        let history = call(&d, &u, "deal.history", by_id()).unwrap().to_json();
        assert_eq!(
            history[0]["values"],
            serde_json::json!({
                "stage": {"before":"new", "after":"won"},
                "qty": {"before":0, "after":1},
                "won": {"after":false}
            })
        );
        let agent = Principal::agent("u/agent", &["t.user"], &["t.user"]);
        let masked = call(&d, &agent, "deal.history", by_id()).unwrap().to_json();
        assert_eq!(masked[0]["values"], serde_json::json!({}));
        let rows = store
            .backend
            .history(&obop_storage::HistoryQuery::of("deal", &id, 1))
            .unwrap();
        assert_eq!(
            rows[0].changed["title"],
            serde_json::json!({"t":"redacted"})
        );
        let change = &rows[0].changed["stage"];
        let mut field = f("stage").select(&["new", "won"]);
        assert!(visible_history_values(&field, change));
        field.personal_data = true;
        assert!(!visible_history_values(&field, change));
        assert!(!visible_history_values(
            &f("stage").select(&["unknown"]),
            change
        ));
    }

    #[test]
    fn record_history_uses_the_caller_and_redacts_private_values() {
        let (d, store, u) = setup_with_notes(FieldDef::new(
            "notes",
            "Private notes",
            DataClass::ConfidentialHr,
            true,
            "t.user",
        ));
        let made = deal(&d, &u, vec![]).unwrap();
        let id = id_of(&made).unwrap();
        let by_id = || vec![("id", Value::text(&id))];
        let mut edit = by_id();
        edit.push(("notes", Value::text("private note")));
        for _ in 0..2 {
            call(&d, &u, "deal.update", edit.clone()).unwrap();
        }
        let answer = call(&d, &u, "deal.history", by_id()).unwrap().to_json();
        assert_eq!(answer.as_array().unwrap().len(), 2);
        assert_eq!(answer[0]["op"], "update");
        assert_eq!(answer[0]["actor"], "u");
        assert_eq!(answer[0]["surface"], "rest");
        assert_eq!(answer[0]["changed"], serde_json::json!(["notes"]));
        let stored = store
            .backend
            .history(&obop_storage::HistoryQuery::of("deal", &id, 20))
            .unwrap();
        assert_eq!(
            stored[0].changed["notes"],
            serde_json::json!({"t":"redacted"})
        );
        let mut next = by_id();
        next.push(("after", Value::from_json(&answer[0]["seq"])));
        let page = call(&d, &u, "deal.history", next).unwrap().to_json();
        assert_eq!(page, serde_json::json!([answer[1]]));
        let agent = Principal::agent("u/agent", &["t.user"], &["t.user"]);
        let masked = call(&d, &agent, "deal.history", by_id()).unwrap().to_json();
        assert_ne!(masked[0]["actor"], "u");
        assert_eq!(masked[0]["changed"], serde_json::json!([]));
        assert!(call(&d, &Principal::user("v", &[]), "deal.history", by_id()).is_err());
        assert!(
            call(
                &d,
                &u,
                "deal.history",
                vec![("id", Value::text(&id)), ("limit", Value::Int(201))]
            )
            .is_err()
        );
        call(&d, &u, "deal.delete", by_id()).unwrap();
        assert!(call(&d, &u, "deal.history", by_id()).is_err());
        let admin = Principal::user("root", &["platform.admin"]);
        let deleted = call(&d, &admin, "deal.history", by_id()).unwrap().to_json();
        assert_eq!(deleted[0]["op"], "delete");
    }

    fn rejects(r: Result<Value, String>, want: &str) {
        let e = r.expect_err("should be rejected");
        assert!(e.contains(want), "{e:?} should contain {want:?}");
    }

    /// An action effect writes a record the way the generated `create` and `update` do, so the
    /// engine lets it reach only a model that has them. A model with hand-registered commands
    /// (the branding, the single sign-on provider, the settings) and a model registered read-only
    /// (the logs) have none, whatever their write group says.
    #[test]
    fn an_effect_may_write_only_a_model_with_the_generated_create_and_update() {
        let (d, s, _) = setup();
        assert!(d.effects_may_write("customer"));
        assert!(d.effects_may_write("deal"));
        assert!(!d.effects_may_write("nothing"), "not registered");
        let model = |name| ModelDef {
            name,
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            access: None,
            fields: vec![f("title")],
            commands: vec![CommandDef::new("tweak", "Tweak", "t.user")],
            ext: Default::default(),
        };
        let module = Module {
            id: "h".into(),
            name: "H".into(),
            models: vec![model("hand"), model("log")],
            network_destinations: vec![],
            description: String::new(),
            translations: Default::default(),
            meta: Default::default(),
        };
        // Hand-registered: `get` and a command of its own, no generated `create` or `update`.
        d.register(&module, "hand", "get", Box::new(|_| Ok(Value::Null)));
        d.register(&module, "hand", "tweak", Box::new(|_| Ok(Value::Null)));
        d.register_read_only(&module, "log", &s);
        assert!(d.has_model("hand") && d.has_model("log"));
        assert!(!d.effects_may_write("hand"));
        assert!(!d.effects_may_write("log"));
        // A module that is taken out and put back as a generated one is judged by what is bound.
        d.unregister_module("h");
        assert!(!d.has_model("hand"));
        d.register_crud(&module, &s);
        assert!(d.effects_may_write("hand"));
        assert!(d.effects_may_write("log"));
        d.unregister_module("h");
        assert!(!d.effects_may_write("hand"));
    }

    /// The mark is set by the generated commands that write a record, each on its own: a registrar
    /// that binds `update` alone, or `create` alone, still makes a model an effect may write, and
    /// the reads and the delete do not.
    #[test]
    fn a_generated_create_or_update_alone_marks_the_model_and_a_read_or_delete_does_not() {
        let (d, _, _) = setup();
        let model = |name| ModelDef {
            name,
            description: "d",
            read_group: "t.user",
            write_group: "t.user",
            access: None,
            fields: vec![f("title")],
            commands: vec![],
            ext: Default::default(),
        };
        let names = [
            "only_update",
            "only_create",
            "only_get",
            "only_list",
            "only_search",
            "only_delete",
        ];
        let module = Module {
            id: "lone".into(),
            name: "Lone".into(),
            models: names.iter().map(|n| model(*n)).collect(),
            network_destinations: vec![],
            description: String::new(),
            translations: Default::default(),
            meta: Default::default(),
        };
        for name in names {
            let command = name.strip_prefix("only_").unwrap();
            d.register_generic(&module, name, command, Box::new(|_| Ok(Value::Null)));
            assert!(d.has_model(name), "{name} is registered");
        }
        assert!(d.effects_may_write("only_update"));
        assert!(d.effects_may_write("only_create"));
        for name in ["only_get", "only_list", "only_search", "only_delete"] {
            assert!(!d.effects_may_write(name), "{name}");
        }
    }

    /// An action that an effect starts writes its record the way the generated `update` does, so
    /// it too reaches only a model that has it. A model whose transition is hand-registered (the
    /// devices, the states of a connector) has that command's own checks and audit, which a
    /// `set_state` effect would skip. The install gate refuses such a package; this is the
    /// run-time layer for one stored before the gate.
    #[test]
    fn a_set_state_effect_cannot_start_an_action_of_a_model_with_no_generated_update() {
        use obop_registry::Effect;
        const G: &str = "t.user";
        let model = |name, fields, commands| ModelDef {
            name,
            description: "d",
            read_group: G,
            write_group: G,
            access: None,
            fields,
            commands,
            ext: Default::default(),
        };
        let module = |id: &str, models| Module {
            id: id.into(),
            name: id.into(),
            models,
            network_destinations: vec![],
            description: String::new(),
            translations: Default::default(),
            meta: Default::default(),
        };
        let lock =
            || CommandDef::new("lock", "Lock", G).transition("state", Some("open"), "locked");
        let states = || f("state").select(&["open", "locked"]);
        // A model with a transition of its own, bound by hand: no generated create or update.
        let hand = module("hand", vec![model("hand", vec![states()], vec![lock()])]);
        // Notes with an action that locks the related record, of the hand-bound model and of an
        // ordinary one.
        let notes = module(
            "notes",
            vec![
                model(
                    "note",
                    vec![
                        f("hand_id").reference("hand"),
                        f("peer_id").reference("peer"),
                        f("state").select(&["new", "done", "also"]),
                    ],
                    vec![
                        CommandDef::new("lock_hand", "Lock the hand", G)
                            .transition("state", Some("new"), "done")
                            .effect(Effect::set_state_ref("hand", "hand_id", "lock")),
                        CommandDef::new("lock_peer", "Lock the peer", G)
                            .transition("state", Some("new"), "also")
                            .effect(Effect::set_state_ref("peer", "peer_id", "lock")),
                    ],
                ),
                model("peer", vec![states()], vec![lock()]),
            ],
        );
        let (d, s) = (Dispatcher::new(), Store::new());
        d.register(&hand, "hand", "get", Box::new(|_| Ok(Value::Null)));
        d.register_transition(&hand, "hand", "lock", &s);
        d.register_crud(&notes, &s);
        d.register_transition(&notes, "note", "lock_hand", &s);
        d.register_transition(&notes, "note", "lock_peer", &s);
        d.register_transition(&notes, "peer", "lock", &s);
        assert!(!d.effects_may_write("hand") && d.effects_may_write("peer"));
        let u = Principal::user("u", &[G]);
        let open = |model: &str| {
            s.insert(model, [("state".to_string(), Value::text("open"))].into())
                .unwrap()
        };
        let state = |model: &str, id: &str| s.field(model, id, "state");
        let (hand_id, peer_id) = (open("hand"), open("peer"));
        let note = |field: &str, id: &str| {
            let v = call(&d, &u, "note.create", vec![(field, Value::text(id))]).unwrap();
            v.to_json()["id"].as_str().unwrap().to_string()
        };
        // The record of the model without the generated update stays as it was.
        let n = note("hand_id", &hand_id);
        let e = call(&d, &u, "note.lock_hand", vec![("id", Value::text(&n))])
            .expect_err("the effect starts the lock of the hand-bound model");
        assert!(
            e.contains("hand is changed by its own commands only"),
            "{e}"
        );
        assert_eq!(state("hand", &hand_id), Some(Value::text("open")));
        assert_eq!(state("note", &n), Some(Value::text("new")), "and the note");
        // Only the effect that starts the action is refused: the caller who names the action runs it
        // for the model it was registered for, with the checks of its own.
        call(&d, &u, "hand.lock", vec![("id", Value::text(&hand_id))])
            .expect("the action called directly runs");
        assert_eq!(state("hand", &hand_id), Some(Value::text("locked")));
        // The same wiring against an ordinary model does lock it.
        let n = note("peer_id", &peer_id);
        call(&d, &u, "note.lock_peer", vec![("id", Value::text(&n))]).unwrap();
        assert_eq!(state("peer", &peer_id), Some(Value::text("locked")));
    }

    #[test]
    fn valid_values_of_every_kind_are_accepted() {
        let (d, _, u) = setup();
        let c = call(
            &d,
            &u,
            "customer.create",
            vec![("name", Value::text("Acme"))],
        )
        .unwrap();
        let Value::Map(c) = c else { panic!() };
        deal(
            &d,
            &u,
            vec![
                ("notes", Value::text("a\nb")),
                ("qty", Value::Int(-3)),
                ("price", Value::Int(1999)),
                ("due", Value::text("2024-02-29")),
                ("won", Value::Bool(false)),
                ("stage", Value::text("won")),
                ("customer_id", c["id"].clone()),
            ],
        )
        .unwrap();
    }

    #[test]
    fn wrong_json_types_are_rejected_with_the_field_named() {
        let (d, _, u) = setup();
        rejects(
            deal(&d, &u, vec![("qty", Value::text("3"))]),
            "deal.qty must be an integer",
        );
        rejects(
            deal(&d, &u, vec![("won", Value::text("true"))]),
            "deal.won must be true or false",
        );
        rejects(
            deal(&d, &u, vec![("notes", Value::Int(1))]),
            "deal.notes must be a string",
        );
        rejects(
            deal(&d, &u, vec![("title", Value::Bool(true))]),
            "deal.title must be a string",
        );
    }

    #[test]
    fn money_must_be_an_integer() {
        let (d, _, u) = setup();
        // A JSON float reaches the commands as `Value::Num`, which no kind accepts (D72).
        let float: serde_json::Value = serde_json::json!(12.5);
        rejects(
            deal(&d, &u, vec![("price", Value::from_json(&float))]),
            "deal.price must be an integer in minor currency units",
        );
        rejects(
            deal(&d, &u, vec![("price", Value::text("1999"))]),
            "deal.price must be an integer",
        );
        assert!(deal(&d, &u, vec![("price", Value::Int(0))]).is_ok());
    }

    #[test]
    fn dates_must_be_real_calendar_dates() {
        let (d, _, u) = setup();
        for ok in ["2024-02-29", "2000-02-29", "1999-12-31"] {
            deal(&d, &u, vec![("due", Value::text(ok))]).unwrap();
        }
        for bad in [
            "2023-02-29",
            "1900-02-29",
            "2024-13-01",
            "2024-04-31",
            "01/02/2024",
        ] {
            rejects(
                deal(&d, &u, vec![("due", Value::text(bad))]),
                "deal.due must be a real calendar date",
            );
        }
        rejects(
            deal(&d, &u, vec![("due", Value::Int(20240101))]),
            "deal.due must be",
        );
    }

    #[test]
    fn select_must_be_one_of_the_options() {
        let (d, _, u) = setup();
        rejects(
            deal(&d, &u, vec![("stage", Value::text("lost"))]),
            "deal.stage must be one of: new, won",
        );
        rejects(
            deal(&d, &u, vec![("stage", Value::Int(1))]),
            "one of: new, won",
        );
    }

    #[test]
    fn ref_must_point_at_an_existing_record_of_the_target_model() {
        let (d, s, u) = setup();
        rejects(
            deal(&d, &u, vec![("customer_id", Value::text("nope"))]),
            "there is no customer nope",
        );
        // A real id of the wrong model is dangling too.
        let other = deal(&d, &u, vec![]).unwrap();
        let Value::Map(other) = other else { panic!() };
        rejects(
            deal(&d, &u, vec![("customer_id", other["id"].clone())]),
            "deal.customer_id must be the id of an existing customer",
        );
        rejects(
            deal(&d, &u, vec![("customer_id", Value::Int(1))]),
            "must be the id of",
        );
        let c = s
            .insert("customer", [("name".to_string(), Value::text("A"))].into())
            .unwrap();
        deal(&d, &u, vec![("customer_id", Value::text(&c))]).unwrap();
    }

    #[test]
    fn required_is_enforced_on_create_and_null_on_update() {
        let (d, _, u) = setup();
        rejects(
            call(&d, &u, "deal.create", vec![]),
            "deal.title is required",
        );
        rejects(
            call(&d, &u, "deal.create", vec![("title", Value::Null)]),
            "deal.title is required",
        );
        let made = deal(&d, &u, vec![]).unwrap();
        let Value::Map(made) = made else { panic!() };
        let id = made["id"].clone();
        rejects(
            call(
                &d,
                &u,
                "deal.update",
                vec![("id", id.clone()), ("title", Value::Null)],
            ),
            "cannot be null",
        );
        // Absent on update is fine, and null clears an optional field.
        call(
            &d,
            &u,
            "deal.update",
            vec![("id", id.clone()), ("qty", Value::Int(2))],
        )
        .unwrap();
        call(
            &d,
            &u,
            "deal.update",
            vec![("id", id), ("qty", Value::Null)],
        )
        .unwrap();
    }

    #[test]
    fn update_validates_like_create() {
        let (d, _, u) = setup();
        let made = deal(&d, &u, vec![]).unwrap();
        let Value::Map(made) = made else { panic!() };
        rejects(
            call(
                &d,
                &u,
                "deal.update",
                vec![("id", made["id"].clone()), ("stage", Value::text("zzz"))],
            ),
            "deal.stage must be one of",
        );
    }

    // ---- bulk create from CSV text (D70) ---------------------------------------------------

    fn bulk_csv(d: &Dispatcher, u: &Principal, csv: &str, mode: &str) -> Result<Value, String> {
        call(
            d,
            u,
            "deal.bulk_create",
            vec![("csv", Value::text(csv)), ("mode", Value::text(mode))],
        )
    }

    fn field(v: &Value, k: &str) -> Value {
        let Value::Map(m) = v else { panic!("{v:?}") };
        m.get(k).cloned().unwrap_or(Value::Null)
    }

    #[test]
    fn bulk_csv_converts_cells_by_kind_and_keeps_text_as_written() {
        let (d, s, u) = setup();
        let c = call(
            &d,
            &u,
            "customer.create",
            vec![("name", Value::text("Acme"))],
        )
        .unwrap();
        let cid = match field(&c, "id") {
            Value::Text(t) => t,
            other => panic!("{other:?}"),
        };
        // A byte order mark, semicolons, a quoted cell with a line break and a comma, a cell
        // that looks like a formula, an empty cell, true/false/yes, a date, a reference.
        let file = format!(
            "\u{feff}title;notes;qty;price;due;won;stage;customer_id\r\n\
             first;\"two\nlines, and a comma\";5;1250;2026-10-24;yes;new;{cid}\r\n\
             =1+1;;-3;0;;false;;\r\n"
        );
        let out = bulk_csv(&d, &u, &file, "all_or_nothing").unwrap();
        assert_eq!(field(&out, "created"), Value::Int(2), "{out:?}");
        let Value::List(ids) = field(&out, "ids") else {
            panic!()
        };
        let rec = |i: usize| {
            let Value::Text(id) = &ids[i] else { panic!() };
            call(&d, &u, "deal.get", vec![("id", Value::text(id))]).unwrap()
        };
        let first = rec(0);
        assert_eq!(
            field(&first, "notes"),
            Value::text("two\nlines, and a comma")
        );
        assert_eq!(field(&first, "qty"), Value::Int(5));
        assert_eq!(field(&first, "price"), Value::Int(1250));
        assert_eq!(field(&first, "won"), Value::Bool(true));
        assert_eq!(field(&first, "due"), Value::text("2026-10-24"));
        assert_eq!(field(&first, "customer_id"), Value::text(&cid));
        let second = rec(1);
        assert_eq!(
            field(&second, "title"),
            Value::text("=1+1"),
            "a cell that looks like a formula is data, kept exactly"
        );
        assert_eq!(field(&second, "qty"), Value::Int(-3));
        assert_eq!(
            field(&second, "notes"),
            Value::Null,
            "an empty cell leaves the field out"
        );
        assert_eq!(s.count("deal"), 2);
    }

    #[test]
    fn bulk_csv_row_problems_name_the_row_and_the_line() {
        let (d, s, u) = setup();
        let file = "title,qty,price,won,due\n\
                    ok,1,100,true,2026-01-31\n\
                    ,2,100,true,\n\
                    bad qty,2.5,100,true,\n\
                    bad money,1,12.50,true,\n\
                    bad bool,1,1,maybe,\n\
                    bad date,1,1,true,31/01/2026\n";
        let out = bulk_csv(&d, &u, file, "partial").unwrap();
        assert_eq!(field(&out, "created"), Value::Int(1));
        let Value::List(errs) = field(&out, "errors") else {
            panic!()
        };
        let text = format!("{errs:?}");
        for needle in [
            "title is required",
            "must be a whole number, not \\\"2.5\\\"",
            "without a decimal point",
            "must be true or false",
            "calendar date",
        ] {
            assert!(text.contains(needle), "{needle} not in {text}");
        }
        // The line of the file is given for a CSV source.
        assert_eq!(field(&errs[0], "line"), Value::Int(3));
        assert_eq!(field(&errs[0], "row"), Value::Int(2));
        assert_eq!(s.count("deal"), 1);
    }

    #[test]
    fn bulk_csv_header_and_file_problems_refuse_the_whole_file() {
        let (d, s, u) = setup();
        for (file, needle) in [
            ("title,nonsense\na,b\n", "unknown column"),
            ("id,title\n1,a\n", "\"id\" cannot be imported"),
            ("title,title\na,b\n", "appears twice"),
            ("title,qty\na\n", "1 column(s), but the header has 2"),
            ("title\n\"a\n", "never closed"),
            ("", "empty"),
        ] {
            let e = bulk_csv(&d, &u, file, "all_or_nothing").unwrap_err();
            assert!(e.contains(needle), "{e} / {needle}");
        }
        let big = format!("title\n{}\n", "x".repeat(1_048_577));
        assert!(
            bulk_csv(&d, &u, &big, "all_or_nothing")
                .unwrap_err()
                .contains("larger")
        );
        let many: String = (0..1001).map(|i| format!("t{i}\n")).collect();
        assert!(
            bulk_csv(&d, &u, &format!("title\n{many}"), "all_or_nothing")
                .unwrap_err()
                .contains("more than 1000")
        );
        assert_eq!(s.count("deal"), 0);
    }
}
