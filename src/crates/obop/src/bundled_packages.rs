//! Every bundled package, installed through the real installer and exercised through the one
//! dispatcher: sample records for every model, every declared action, the metadata gates, and
//! admin uninstall and reinstall.

use super::*;
use obop_commands::Vault;
use obop_commands::{ADMIN_GROUP, CallError, FieldInfo, ModelInfo};
use obop_pkg::manifest::{ActionM, ModelM};
use obop_pkg::{Bundled, Manifest, Marketplace};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Where the greedy walk over each model's actions (first action leading to a state not
/// seen yet) must end, starting from the first option of `state`.
const FINAL_STATE: &[(&str, &str)] = &[
    ("discord_connector_handoff", "approved"),
    ("telegram_connector_handoff", "approved"),
    ("whatsapp_connector_handoff", "approved"),
    ("instagram_connector_handoff", "approved"),
    ("discord_connector_outbound", "approved"),
    ("telegram_connector_outbound", "approved"),
    ("whatsapp_connector_outbound", "approved"),
    ("instagram_connector_outbound", "approved"),
    ("accounting_bank_statement_line", "reconciled"),
    ("accounting_fiscal_year", "closed"),
    ("accounting_move", "reversed"),
    ("accounting_se_vat_box", "verified"),
    ("accounting_se_vat_code", "verified"),
    ("accounting_se_vat_report", "filed"),
    ("accounting_period", "closed"),
    ("ecommerce_order", "refunded"),
    ("ecommerce_payment", "failed"),
    ("events_event", "done"),
    ("events_attendee", "checked_in"),
    ("email_marketing_campaign", "sent"),
    ("field_service_job", "done"),
    ("knowledge_article", "archived"),
    ("planning_shift", "confirmed"),
    ("pos_order", "refunded"),
    ("pos_session", "closed"),
    ("sign_request", "signed"),
    ("website_blog_post", "archived"),
    ("website_form_submission", "handled"),
    ("website_page", "archived"),
    ("appointments_appointment", "done"),
    ("documents_document", "archived"),
    ("expenses_expense", "paid"),
    ("fleet_vehicle", "in_service"),
    ("fleet_vehicle_driver", "suspended"),
    ("fleet_vehicle_service", "done"),
    ("helpdesk_ticket", "closed"),
    ("hr_employee", "offboarded"),
    ("hr_leave_request", "cancelled"),
    ("inventory_move", "done"),
    ("manufacturing_order", "done"),
    ("projects_milestone", "reached"),
    ("projects_project", "done"),
    ("projects_task", "done"),
    ("purchase_order", "received"),
    ("subscriptions_subscription", "cancelled"),
    ("timesheets_entry", "approved"),
    ("venue_bookings_booking", "played"),
];

fn call(
    app: &App,
    p: &Principal,
    id: &str,
    input: Value,
) -> Result<obop_commands::Response, CallError> {
    app.dispatcher
        .call(Surface::Rest, p, &mut Vault::new(), id, &input)
}

fn by_id(id: &str) -> Value {
    Value::map([("id", Value::text(id))])
}

/// The input that runs an action on a sample record: its id, and a value for each field the action
/// needs that only an input writes (a sample record carries no readonly field).
fn action_input(model: &ModelM, action: &ActionM, rec: &str) -> Value {
    let mut input = BTreeMap::from([("id".to_string(), Value::text(rec))]);
    for need in action.ui.iter().flat_map(|u| &u.needs) {
        if model.field.iter().any(|f| &f.name == need && f.readonly) {
            input.insert(need.clone(), Value::text("a sample reason"));
        }
    }
    Value::Map(input)
}

fn id_of(r: &obop_commands::Response) -> String {
    match &r.value {
        Value::Map(m) => match &m["id"] {
            Value::Text(t) => t.clone(),
            other => panic!("id is not text: {other:?}"),
        },
        other => panic!("no record in {other:?}"),
    }
}

fn all_manifests() -> Vec<Manifest> {
    Bundled
        .list()
        .unwrap()
        .iter()
        .map(|l| Manifest::parse(&Bundled.fetch(&l.id).unwrap()).unwrap())
        .collect()
}

/// Dependency order computed from `depends`; built-in module ids count as installed.
fn install_order(app: &App, mut left: Vec<Manifest>) -> Vec<Manifest> {
    let mut have: BTreeSet<String> = app.modules.iter().map(|m| m.id.clone()).collect();
    let mut out = Vec::new();
    while !left.is_empty() {
        let at = left
            .iter()
            .position(|m| m.dependency_ids().iter().all(|d| have.contains(d)))
            .expect("a dependency cycle or a dependency that no package provides");
        let m = left.remove(at);
        have.insert(m.module.id.clone());
        out.push(m);
    }
    out
}

fn models_of(app: &App, p: &Principal) -> HashMap<String, ModelInfo> {
    app.dispatcher
        .meta(Surface::Rest, p)
        .into_iter()
        .flat_map(|m| m.models)
        .map(|m| (m.name.clone(), m))
        .collect()
}

/// The select field the actions of `model` move: the `field` of its first action, `state`
/// for a model without actions. Most packages call it `state`; `accounting_se` also has
/// `review`.
fn state_field(model: &str) -> String {
    static FIELDS: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
    FIELDS
        .get_or_init(|| {
            all_manifests()
                .iter()
                .flat_map(|m| m.model.iter())
                .filter_map(|x| Some((x.name.clone(), x.action.first()?.field.clone())))
                .collect()
        })
        .get(model)
        .cloned()
        .unwrap_or_else(|| "state".to_string())
}

/// The models whose records hold a stretch of a day.
const TIMED: [&str; 3] = [
    "venue_bookings_booking",
    "appointments_appointment",
    "planning_shift",
];

/// The models of Equipment whose records only an action makes; `create` by hand is refused.
const MADE_BY_AN_ACTION: [&str; 3] = [
    "equipment_assignment",
    "equipment_price_change",
    "equipment_software_seat",
];

/// Packages whose actions are not walked on sample records here: an action of Equipment needs
/// what an earlier one wrote (a holder, an open handover, a seat). `equipment_catalogue_tests`
/// runs every one of them in order, and fails when the package declares one it does not run.
const WALKED_ELSEWHERE: [&str; 1] = ["equipment"];

static UNIQUE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

/// Builds sample records from field metadata, creating referenced records first.
struct Maker<'a> {
    app: &'a App,
    meta: HashMap<String, ModelInfo>,
    pkg_models: BTreeSet<String>,
    pkg_user: Principal,
    admin: Principal,
    made: HashMap<String, String>,
}

impl Maker<'_> {
    fn input(&mut self, model: &str, state: Option<&str>, open: &mut Vec<String>) -> Value {
        let fields: Vec<FieldInfo> = self.meta[model].fields.clone();
        let mut m = BTreeMap::new();
        let mut number_seq: i64 = 0;
        let mut datetime_seq: i64 = 0;
        // Give each leave request and timed record its own day. Undo can reclaim a slot.
        // Leave is requested in advance, but a completed appointment must be in the past.
        let sample_day = if model == "hr_leave_request" || TIMED.contains(&model) {
            let n = UNIQUE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            format!(
                "{}-{:02}-{:02}",
                if model == "hr_leave_request" {
                    2030 + n / 336
                } else {
                    2025 - n / 336
                },
                n / 28 % 12 + 1,
                n % 28 + 1
            )
        } else {
            String::new()
        };
        for f in fields {
            // A real native connector requires a configured provider policy, consent and signing
            // secret. The optional connection reference is exercised by the messaging native
            // HTTP fixture rather than manufacturing an unapproved fake provider here.
            if model.ends_with("_connector_channel") && f.name == "connection_id" {
                continue;
            }
            // A handoff is unique per source message and target module. Fresh synthetic messages
            // let the generic workflow test walk both approvals without violating that rule.
            if (model.ends_with("_connector_handoff")
                || model.ends_with("_connector_handoff_receipt"))
                && f.name == "source_message"
            {
                let to = f.to.expect("handoff source is a reference");
                open.push(to.to_string());
                let input = self.input(to, None, open);
                open.pop();
                m.insert(f.name.to_string(), Value::text(&self.create(to, input)));
                continue;
            }
            // Computed values, numbers and read-only fields (D95) are the system's to give.
            if f.computed || f.sequence || f.hints.as_ref().is_some_and(|h| h.readonly) {
                continue;
            }
            let v = match f.kind {
                // A field that holds an email address (D90) gets one of its own.
                "text" if f.pattern == Some("email") => {
                    let n = UNIQUE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Value::Text(format!("sample-{n}@example.test"))
                }
                // A unique field gets a value no earlier record has.
                "text" if f.unique => {
                    let n = UNIQUE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let s = format!("sample-{n}");
                    match f.max_length {
                        // A field with a short `max_length` (D90) gets the tail of the number.
                        Some(max) if (max as usize) < s.chars().count() => {
                            let d = n.to_string();
                            let skip = d.chars().count().saturating_sub(max as usize);
                            Value::Text(d.chars().skip(skip).collect())
                        }
                        _ => Value::Text(s),
                    }
                }
                // A field with a format (K45): a currency field holds a currency code and an
                // IBAN field an IBAN.
                "text" if f.pattern == Some("currency_code") => Value::text("EUR"),
                "text" if f.pattern == Some("vat_id") => Value::text("SE559412783801"),
                "text" if f.pattern == Some("iban") || f.name.ends_with("iban") => {
                    Value::text("DE89370400440532013000")
                }
                "text" => {
                    let max = f.max_length.map_or(usize::MAX, |m| m as usize);
                    Value::Text("sample".chars().take(max).collect())
                }
                "longtext" => Value::text("a longer sample text"),
                // No count of a campaign is above the number sent (email_marketing 0.4.0).
                "number" if model == "email_marketing_campaign" => Value::Int(1),
                "number" => {
                    number_seq += 1;
                    Value::Int(number_seq)
                }
                "money" => Value::Int(12_345),
                // The sample periods (2026-01-31) are closed by the walk below, and an entry
                // dated in a closed period is frozen by its lock date (D77).
                "date" if model == "accounting_move" => Value::text("2026-02-15"),
                // A VAT report covers a whole month.
                "date" if model == "accounting_se_vat_report" && f.name == "start_on" => {
                    Value::text("2026-01-01")
                }
                "date" if !sample_day.is_empty() => Value::text(&sample_day),
                "date" => Value::text("2026-01-31"),
                "datetime" => {
                    datetime_seq += 1;
                    Value::Text(format!("2026-01-31T{:02}:30:00Z", (9 + datetime_seq) % 24))
                }
                "decimal" => Value::Text(match f.scale.unwrap_or(0) {
                    0 => "1".to_string(),
                    n => format!("1.{}", "5".repeat(usize::from(n))),
                }),
                // A job that asks for a signature is completed only once the customer has signed,
                // which the sign action records; the walk below completes it without one.
                "bool" if f.name == "signature_required" => Value::Bool(false),
                // An account closed to new postings takes no journal line (its `ref_filter`).
                "bool" => Value::Bool(f.name != "deprecated"),
                "numeric" => Value::text("1.50"),
                "json" => Value::map([("sample", Value::Bool(true))]),
                "text_list" => Value::List(vec![Value::text("sample")]),
                "select" => match state {
                    Some(s) if f.name == state_field(model) => Value::text(s),
                    _ => Value::text(f.options[0]),
                },
                // An optional unique reference (a bank line's settled item) stays empty: the
                // shared sample record of its target could be named only once.
                "ref" if f.unique && !f.required => continue,
                "ref" => {
                    let to = f.to.expect("ref has a target");
                    if open.iter().any(|o| o == to) {
                        assert!(!f.required, "{model}.{} refers to itself", f.name);
                        continue;
                    }
                    // A software tool is in a subscription category; the shared sample category
                    // is the first kind, a device one.
                    if model == "equipment_software_tool" && f.name == "category_id" {
                        let category = Value::map([
                            ("name", Value::text("Design tools")),
                            ("kind", Value::text("subscription")),
                        ]);
                        let made = "subscription category".to_string();
                        if !self.made.contains_key(&made) {
                            let id = self.create(to, category);
                            self.made.insert(made.clone(), id);
                        }
                        Value::text(&self.made[&made])
                    } else {
                        Value::Text(self.record(to, open))
                    }
                }
                "image" | "file" => {
                    // A real upload through the blob service, as the package's own user.
                    let (ct, bytes) = if f.kind == "image" {
                        ("image/png", obop_media::fixtures::png(24, 16, 3))
                    } else {
                        ("application/pdf", b"%PDF-1.4 sample".to_vec())
                    };
                    let svc = self.app.dispatcher.blob_service().expect("blob service");
                    svc.set_upload_limit(1_000_000);
                    let target = format!("{model}.{}", f.name);
                    let who = if self.pkg_models.contains(model) {
                        &self.pkg_user
                    } else {
                        &self.admin
                    };
                    let info = svc
                        .upload(who, &target, ct, "sample", &bytes)
                        .unwrap_or_else(|e| panic!("{target}: upload {e:?}"));
                    Value::text(&info.id)
                }
                other => panic!("{model}.{}: unknown kind {other}", f.name),
            };
            m.insert(f.name.to_string(), v);
        }
        Value::Map(m)
    }

    /// A record of `model` in its first state, reused when already made.
    fn record(&mut self, model: &str, open: &mut Vec<String>) -> String {
        if let Some(id) = self.made.get(model) {
            return id.clone();
        }
        open.push(model.to_string());
        let input = self.input(model, None, open);
        open.pop();
        let id = self.create(model, input);
        self.made.insert(model.to_string(), id.clone());
        id
    }

    fn create(&self, model: &str, mut input: Value) -> String {
        // A signing link (and a link to the signed copy) is made by its own `create`, which mints the secret and takes only
        // the request: the sample (every field filled in) is written to the store instead.
        // The records only an action makes are written the same way.
        if model == "sign_link" || model == "sign_copy_link" || MADE_BY_AN_ACTION.contains(&model) {
            let Value::Map(mut fields) = input else {
                unreachable!()
            };
            // The store takes canonical text only (D72); `create` would have made it so.
            for f in self.meta[model]
                .fields
                .iter()
                .filter(|f| f.kind == "datetime")
            {
                if let Some(Value::Text(t)) = fields.get_mut(f.name) {
                    *t = obop_values::datetime::canonical(t).unwrap();
                }
            }
            return self.app.store.insert(model, fields).unwrap();
        }
        // The evidence fields of a signature request belong to the signer door; only an
        // administrator writes them by hand.
        // Bookings, appointments and shifts end after they start (end > start).
        if TIMED.contains(&model)
            && let Value::Map(m) = &mut input
        {
            m.insert("start_minute".to_string(), Value::Int(1));
            m.insert("end_minute".to_string(), Value::Int(2));
        }
        let p = if self.pkg_models.contains(model) && model != "sign_request" {
            &self.pkg_user
        } else {
            &self.admin
        };
        let r = call(self.app, p, &format!("{model}.create"), input)
            .unwrap_or_else(|e| panic!("{model}.create failed: {e:?}"));
        id_of(&r)
    }

    /// A fresh record of `model` whose state starts as `state`. Written to the store
    /// directly: `create` only accepts the first state (D48).
    fn fresh(&mut self, model: &str, state: &str) -> String {
        let mut open = vec![model.to_string()];
        let Value::Map(mut fields) = self.input(model, Some(state), &mut open) else {
            unreachable!()
        };
        // The action `sign` is for a request that is not about a Document (a request about
        // one is signed at the door), and the actions are walked on these records: no
        // Document and no held copy (the sample's hash is allowed: it has a template).
        if model == "sign_request" {
            fields.remove("document_id");
            fields.remove("document_file");
        }
        // Bookings, appointments and shifts end after they start (end > start).
        if TIMED.contains(&model) {
            fields.insert("start_minute".to_string(), Value::Int(1));
            fields.insert("end_minute".to_string(), Value::Int(2));
        }
        // A transaction is matched only to a line of its bank account with its amount, once, and
        // reconciled once that entry is posted (accounting 0.7.1): each sample gets its own.
        if model == "accounting_bank_statement_line" {
            let entry = self.fresh("accounting_move", "posted");
            let account = self.record("accounting_account", &mut Vec::new());
            let amount = fields.get("amount").cloned().unwrap_or(Value::Int(0));
            let line = [
                ("move_id", Value::text(&entry)),
                ("account_id", Value::text(&account)),
                ("debit", amount),
                ("credit", Value::Int(0)),
            ];
            let line = line.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            let item = self.app.store.insert("accounting_move_line", line).unwrap();
            fields.insert("move_line_id".to_string(), Value::text(&item));
        }
        // The store takes canonical text only (D72): a rule that reads a time (the last step of an
        // event waits for its start) counts any other spelling as empty.
        for f in self.meta[model]
            .fields
            .iter()
            .filter(|f| f.kind == "datetime")
        {
            if let Some(Value::Text(t)) = fields.get_mut(f.name) {
                *t = obop_values::datetime::canonical(t).unwrap();
            }
        }
        let id = self.app.store.insert(model, fields).unwrap();
        // An entry is posted only with an amount (accounting 0.3.1): one balanced line.
        if model == "accounting_move" {
            let account = self.record("accounting_account", &mut Vec::new());
            let line = [
                ("move_id", Value::text(&id)),
                ("account_id", Value::text(&account)),
                ("debit", Value::Int(100)),
                ("credit", Value::Int(100)),
            ];
            let line = line.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            self.app.store.insert("accounting_move_line", line).unwrap();
        }
        // A purchase order is sent and confirmed only with a line (purchase 0.5.1).
        if model == "purchase_order" {
            let product = self.record("product", &mut Vec::new());
            let line = [
                ("order_id", Value::text(&id)),
                ("product_id", Value::text(&product)),
                ("quantity", Value::Int(1)),
                ("receipt_quantity", Value::Int(1)),
            ];
            let line = line.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            self.app.store.insert("purchase_order_line", line).unwrap();
        }
        // A manufacturing order is confirmed only with a component (manufacturing 0.3.0).
        if model == "manufacturing_order" {
            let component = self.record("product", &mut Vec::new());
            let line = [
                ("order_id", Value::text(&id)),
                ("component_id", Value::text(&component)),
                ("quantity", Value::Int(1)),
            ];
            let line = line.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
            self.app
                .store
                .insert("manufacturing_order_line", line)
                .unwrap();
        }
        id
    }
}

fn state_of(app: &App, model: &str, id: &str) -> String {
    match app.store.field(model, id, &state_field(model)) {
        Some(Value::Text(t)) => t,
        other => panic!("{model} {id} has no state: {other:?}"),
    }
}

#[test]
fn every_bundled_package_installs_and_every_model_and_action_works() {
    let app = App::new();
    let manifests = install_order(&app, all_manifests());
    assert!(manifests.len() >= 22);
    let admin = Principal::user("root", &[ADMIN_GROUP]);
    // One person walks every workflow here, so the expense claim the tester submits is
    // approved by the tester too (U7 refuses that unless the company allows it).
    call(
        &app,
        &admin,
        "expenses_setting.update",
        Value::map([("allow_self_approval", Value::Bool(true))]),
    )
    .unwrap();
    let mut seen_special = false;
    let mut seen_financial = false;

    for m in &manifests {
        let id = &m.module.id;
        app.installer
            .install(&Bundled.fetch(id).unwrap(), "marketplace", "test")
            .unwrap_or_else(|e| panic!("{id} did not install: {e}"));

        // The groups of the package and of the packages its effects reach into (a sale that
        // creates stock moves needs the right to make them; effects never elevate).
        let mut groups = m.groups();
        for other in &manifests {
            groups.extend(other.groups());
        }
        groups.sort();
        groups.dedup();
        let group_refs: Vec<&str> = groups.iter().map(String::as_str).collect();
        let user = Principal::user("tester", &group_refs);
        let visible = models_of(&app, &user);
        let admin_meta = models_of(&app, &admin);
        let pkg_models: BTreeSet<String> = m.model.iter().map(|x| x.name.clone()).collect();

        // The metadata of every field: described, classified, never personal data as `none`.
        for model in &m.model {
            let info = visible
                .get(&model.name)
                .unwrap_or_else(|| panic!("{} is not visible to its own groups", model.name));
            assert_eq!(info.fields.len(), model.field.len(), "{}", model.name);
            assert_eq!(info.actions.len(), model.action.len(), "{}", model.name);
            assert!(
                info.can_create && (info.can_update || model.read_only),
                "{}",
                model.name
            );
            if model.read_only {
                // D103: only an explicit publisher can write, not implicit platform admin.
                assert!(!admin_meta[&model.name].can_create, "{}", model.name);
            }
            // D52: the metadata a client renders carries all six languages.
            for lang in ["de", "fr", "pl", "fi", "sv", "es"] {
                assert!(info.labels.contains_key(lang), "{} {lang}", model.name);
                assert!(
                    info.descriptions.contains_key(lang),
                    "{} {lang}",
                    model.name
                );
                for f in &info.fields {
                    let at = format!("{}.{} {lang}", model.name, f.name);
                    assert!(f.labels.contains_key(lang), "{at}");
                    assert!(f.descriptions.contains_key(lang), "{at}");
                    for o in &f.options {
                        assert!(f.option_labels[*o].contains_key(lang), "{at} {o}");
                    }
                }
                for a in &info.actions {
                    assert!(a.labels.contains_key(lang), "{} {lang}", a.id);
                    assert!(a.descriptions.contains_key(lang), "{} {lang}", a.id);
                }
            }
            for f in &info.fields {
                assert!(
                    !f.description.trim().is_empty(),
                    "{}.{}",
                    model.name,
                    f.name
                );
                assert!(
                    !(f.personal_data && f.class == "none"),
                    "{}.{} is personal data classed none",
                    model.name,
                    f.name
                );
                seen_special |= id == "hr" && f.class == "special_category";
                seen_financial |= id == "hr" && f.class == "financial";
            }
            for a in &model.action {
                let c = info
                    .actions
                    .iter()
                    .find(|c| c.id == format!("{}.{}", model.name, a.name))
                    .unwrap_or_else(|| panic!("{}.{} not exposed", model.name, a.name));
                assert_eq!(c.needs_approval, a.approval, "{}.{}", model.name, a.name);
            }
        }

        let mut mk = Maker {
            app: &app,
            meta: admin_meta,
            pkg_models,
            pkg_user: user.clone(),
            admin: admin.clone(),
            made: HashMap::new(),
        };

        for model in &m.model {
            let name = model.name.as_str();
            // A record with every field filled in is accepted and can be read back.
            let rec = mk.record(name, &mut Vec::new());
            call(&app, &user, &format!("{name}.get"), by_id(&rec)).unwrap();
            let list = call(
                &app,
                &user,
                &format!("{name}.list"),
                Value::Map(Default::default()),
            )
            .unwrap();
            assert!(
                matches!(list.value, Value::List(l) if !l.is_empty()),
                "{name}"
            );
            // A required field cannot be left out (one the server does not fill in itself:
            // no D95 `default` or `fill_from`, and not a state that starts at its first option).
            if let Some(req) = model.field.iter().find(|f| {
                f.required
                    && f.default.is_none()
                    && f.fill_from.is_none()
                    && !model.action.iter().any(|a| a.field == f.name)
            }) {
                let Value::Map(mut input) = mk.input(name, None, &mut vec![name.to_string()])
                else {
                    unreachable!()
                };
                input.remove(&req.name);
                // The sample of a signature request carries the evidence fields, which only
                // an administrator may write by hand (D92): the check is of the other rules.
                let who = if name == "sign_request" {
                    &admin
                } else {
                    &user
                };
                let e = call(&app, who, &format!("{name}.create"), Value::Map(input)).unwrap_err();
                assert!(
                    matches!(e, CallError::Handler(ref s) if s.contains("required")),
                    "{name}: {e:?}"
                );
            }
            if model.action.is_empty() || WALKED_ELSEWHERE.contains(&id.as_str()) {
                continue;
            }

            // Each action works from its `from` state and is refused out of order.
            for a in &model.action {
                let from = a.from.as_deref().unwrap();
                let cmd = format!("{name}.{}", a.name);
                // Needs a Document with a PDF behind `document_id`, which a sample record
                // here does not have; `sign_tests` runs it against real ones.
                if cmd == "sign_request.send_document" {
                    continue;
                }
                let rec = mk.fresh(name, from);
                call(&app, &user, &cmd, action_input(model, a, &rec)).unwrap();
                assert_eq!(state_of(&app, name, &rec), a.to, "{cmd}");
                let twice = call(&app, &user, &cmd, action_input(model, a, &rec));
                assert!(twice.is_err(), "{cmd} twice");
                // Agents may only propose an action that needs approval, or one that compares a
                // value they are not shown (D40 amendment).
                let bot = Principal::agent("bot", &group_refs, &group_refs);
                let again = mk.fresh(name, from);
                let r = call(&app, &bot, &cmd, action_input(model, a, &again));
                let hidden = ["hr_leave_request.request", "pos_order.pay"];
                if a.approval || hidden.contains(&cmd.as_str()) {
                    assert!(
                        matches!(r, Err(CallError::ApprovalRequired { .. })),
                        "{cmd}"
                    );
                    assert_eq!(state_of(&app, name, &again), from, "{cmd} proposed only");
                } else {
                    r.unwrap_or_else(|e| panic!("{cmd} for an agent: {e:?}"));
                }
            }

            // The workflow, walked from its first state, ends where it should.
            let sf = state_field(name);
            let states = model.field.iter().find(|f| f.name == sf).unwrap();
            let mut now = states.options[0].clone();
            let rec = mk.fresh(name, &now);
            let mut visited = BTreeSet::from([now.clone()]);
            while let Some(a) = model
                .action
                .iter()
                .find(|a| a.from.as_deref() == Some(now.as_str()) && !visited.contains(&a.to))
            {
                call(&app, &user, &format!("{name}.{}", a.name), by_id(&rec)).unwrap();
                now = a.to.clone();
                visited.insert(now.clone());
                assert_eq!(state_of(&app, name, &rec), now);
            }
            let want = FINAL_STATE
                .iter()
                .find(|(n, _)| *n == name)
                .unwrap_or_else(|| panic!("no expected final state for {name}"))
                .1;
            assert_eq!(now, want, "{name} workflow ends in {want}");

            // Governed state (D48): the same walk as a kanban drag, one `update` per step,
            // lands in the same place.
            let first = states.options[0].clone();
            let by_update = mk.fresh(name, &first);
            let mut now = first.clone();
            let mut visited = BTreeSet::from([now.clone()]);
            while let Some(a) = model
                .action
                .iter()
                .find(|a| a.from.as_deref() == Some(now.as_str()) && !visited.contains(&a.to))
            {
                call(
                    &app,
                    &user,
                    &format!("{name}.update"),
                    Value::map([
                        ("id", Value::text(&by_update)),
                        (sf.as_str(), Value::text(&a.to)),
                    ]),
                )
                .unwrap_or_else(|e| panic!("{name}: update to {} failed: {e:?}", a.to));
                now = a.to.clone();
                visited.insert(now.clone());
                assert_eq!(state_of(&app, name, &by_update), now);
            }
            assert_eq!(now, want, "{name}: the walk by update ends in {want}");

            // Bypass attempts: a late state on create, and a jump no action allows.
            let late = states.options.last().unwrap().clone();
            if late != first {
                let Value::Map(mut input) =
                    mk.input(name, Some(&late), &mut vec![name.to_string()])
                else {
                    unreachable!()
                };
                input.insert(sf.clone(), Value::text(&late));
                let who = if name == "sign_request" {
                    &admin
                } else {
                    &user
                };
                let e = call(&app, who, &format!("{name}.create"), Value::Map(input)).unwrap_err();
                assert!(
                    matches!(e, CallError::Handler(ref s) if s.contains("starts as")),
                    "{name}: {e:?}"
                );
            }
            let reachable: BTreeSet<&str> = model
                .action
                .iter()
                .filter(|a| a.from.as_deref().is_none_or(|f| f == first))
                .map(|a| a.to.as_str())
                .collect();
            if let Some(jump) = states
                .options
                .iter()
                .find(|o| **o != first && !reachable.contains(o.as_str()))
            {
                let rec = mk.fresh(name, &first);
                let e = call(
                    &app,
                    &user,
                    &format!("{name}.update"),
                    Value::map([("id", Value::text(&rec)), (sf.as_str(), Value::text(jump))]),
                )
                .unwrap_err();
                assert!(
                    matches!(e, CallError::Handler(ref s) if s.contains("cannot change from")),
                    "{name}: {e:?}"
                );
                assert_eq!(state_of(&app, name, &rec), first);
            }
        }
    }

    // hr is classified strictly, and pay is hidden from those who only read the directory.
    assert!(seen_special && seen_financial);
    let reader = Principal::user("r", &["hr.user"]);
    let employee = &models_of(&app, &reader)["hr_employee"];
    let names: Vec<_> = employee.fields.iter().map(|f| f.name).collect();
    assert!(names.contains(&"name") && names.contains(&"work_email"));
    for hidden in [
        "salary",
        "national_id",
        "bank_iban",
        "health_note",
        "union_member",
    ] {
        assert!(
            !names.contains(&hidden),
            "{hidden} must need a stricter group"
        );
    }
    let manager = Principal::user("m", &["hr.user", "hr.manager"]);
    let names: Vec<_> = models_of(&app, &manager)["hr_employee"]
        .fields
        .iter()
        .map(|f| f.name)
        .collect();
    assert!(names.contains(&"salary") && !names.contains(&"health_note"));
}

#[test]
fn platform_admin_uninstalls_and_reinstalls_every_package_without_losing_data() {
    let app = App::new();
    let admin = Principal::user("root", &[ADMIN_GROUP]);
    let manifests = install_order(&app, all_manifests());
    for m in &manifests {
        call(
            &app,
            &admin,
            "marketplace_listing.install",
            by_id(&m.module.id),
        )
        .unwrap();
    }
    // One record per model. The fixture explicitly grants publisher groups for D103 read-only
    // models; an ordinary platform administrator cannot create those records by hand.
    let mut sample_groups = vec![ADMIN_GROUP];
    sample_groups.extend(
        manifests
            .iter()
            .flat_map(|m| &m.model)
            .filter(|m| m.read_only)
            .map(|m| m.write_group.as_str()),
    );
    let publisher = Principal::user("fixture-publisher", &sample_groups);
    let mut mk = Maker {
        app: &app,
        meta: models_of(&app, &publisher),
        pkg_models: BTreeSet::new(),
        pkg_user: publisher.clone(),
        admin: publisher,
        made: HashMap::new(),
    };
    let mut counts = Vec::new();
    for m in &manifests {
        for model in &m.model {
            mk.record(&model.name, &mut Vec::new());
        }
    }
    // Counted once all are made: a later sample may add another record of an earlier model.
    for model in manifests.iter().flat_map(|m| &m.model) {
        counts.push((model.name.clone(), app.store.count(&model.name)));
    }
    assert!(counts.iter().all(|(_, n)| *n >= 1));

    // A package other packages depend on cannot be removed first.
    assert!(
        manifests
            .iter()
            .any(|m| m.dependency_ids().contains(&"projects".to_string()))
    );
    assert!(call(&app, &admin, "module.uninstall", by_id("projects")).is_err());
    assert!(app.dispatcher.has_model("projects_task"));
    // The same holds for the packages that refer to people and to other apps.
    for (dep, model) in [("hr", "hr_employee"), ("accounting", "accounting_move")] {
        if manifests
            .iter()
            .any(|m| m.dependency_ids().contains(&dep.to_string()))
        {
            assert!(
                call(&app, &admin, "module.uninstall", by_id(dep)).is_err(),
                "{dep}"
            );
            assert!(app.dispatcher.has_model(model), "{dep} still installed");
        }
    }

    for m in manifests.iter().rev() {
        call(&app, &admin, "module.uninstall", by_id(&m.module.id))
            .unwrap_or_else(|e| panic!("uninstall {}: {e:?}", m.module.id));
        for model in &m.model {
            assert!(!app.dispatcher.has_model(&model.name), "{}", model.name);
        }
    }
    for m in &manifests {
        call(
            &app,
            &admin,
            "marketplace_listing.install",
            by_id(&m.module.id),
        )
        .unwrap();
        for model in &m.model {
            let want = counts.iter().find(|(n, _)| *n == model.name).unwrap().1;
            assert_eq!(
                app.store.count(&model.name),
                want,
                "{} data kept",
                model.name
            );
            let list = call(
                &app,
                &admin,
                &format!("{}.list", model.name),
                Value::Map(Default::default()),
            )
            .unwrap();
            assert!(matches!(list.value, Value::List(l) if l.len() == want));
        }
    }
}

/// The apps the landing page promises are all in the catalogue.
#[test]
fn the_promised_apps_are_all_bundled() {
    let ids: BTreeSet<String> = all_manifests().into_iter().map(|m| m.module.id).collect();
    for id in [
        "accounting",
        "planning",
        "field_service",
        "pos",
        "ecommerce",
        "website",
        "email_marketing",
        "sign",
        "dashboards",
        "knowledge",
    ] {
        assert!(ids.contains(id), "{id} is missing from packages/");
    }
}

/// Money-moving or irreversible steps of the new apps need an approval and the stricter
/// group, so a plain user of the app cannot take them.
#[test]
fn new_apps_separate_duties_on_the_steps_that_matter() {
    let app = App::new();
    let admin = Principal::user("root", &[ADMIN_GROUP]);
    for m in install_order(&app, all_manifests()) {
        app.installer
            .install(&Bundled.fetch(&m.module.id).unwrap(), "marketplace", "test")
            .unwrap();
    }
    let mut mk = Maker {
        app: &app,
        meta: models_of(&app, &admin),
        pkg_models: BTreeSet::new(),
        pkg_user: admin.clone(),
        admin: admin.clone(),
        made: HashMap::new(),
    };
    for (model, action, from, group) in [
        ("accounting_move", "post", "draft", "accounting.approver"),
        ("accounting_period", "close", "open", "accounting.approver"),
        (
            "accounting_fiscal_year",
            "close",
            "open",
            "accounting.approver",
        ),
        ("pos_order", "refund", "paid", "pos.manager"),
        ("pos_session", "close", "open", "pos.manager"),
        ("ecommerce_order", "refund", "paid", "ecommerce.manager"),
        (
            "email_marketing_campaign",
            "send",
            "scheduled",
            "email_marketing.manager",
        ),
    ] {
        let prefix = group.split_once('.').unwrap().0;
        let user_group = format!("{prefix}.user");
        let plain = Principal::user("u", &[user_group.as_str()]);
        let rec = mk.fresh(model, from);
        let cmd = format!("{model}.{action}");
        let denied = call(&app, &plain, &cmd, by_id(&rec));
        assert!(
            matches!(denied, Err(CallError::Forbidden(_))),
            "{cmd} must need {group}: {denied:?}"
        );
        assert_eq!(
            state_of(&app, model, &rec),
            from,
            "{cmd} refused, state unchanged"
        );
        // The action's own group is enough: a D95 `set` effect that stamps the record the
        // action runs on is part of the action, not a write under the model's write group. A
        // refunded sale also writes the goods' way back, a stock move, under the stock group (as
        // paying does).
        let stock = (cmd == "pos_order.refund").then_some("inventory.user");
        let groups: Vec<&str> = [group].into_iter().chain(stock).collect();
        let allowed = Principal::user("a", &groups);
        call(&app, &allowed, &cmd, by_id(&rec)).unwrap_or_else(|e| panic!("{cmd}: {e:?}"));
    }
}

/// An `update` that moves a governed field runs the action it implies with the fields that
/// action needs (D95 `needs`) taken from the same call: one call is enough for an agent.
#[test]
fn an_update_that_moves_the_state_gives_the_action_what_it_needs() {
    let app = App::new();
    let admin = Principal::user("root", &[ADMIN_GROUP]);
    for m in install_order(&app, all_manifests()) {
        app.installer
            .install(&Bundled.fetch(&m.module.id).unwrap(), "marketplace", "test")
            .unwrap();
    }
    let mut mk = Maker {
        app: &app,
        meta: models_of(&app, &admin),
        pkg_models: BTreeSet::new(),
        pkg_user: admin.clone(),
        admin: admin.clone(),
        made: HashMap::new(),
    };
    let rec = mk.fresh("helpdesk_ticket", "in_progress");
    let mut fields = BTreeMap::new();
    fields.insert("id".to_string(), Value::text(&rec));
    fields.insert("state".to_string(), Value::text("resolved"));
    fields.insert("resolution".to_string(), Value::text("New toner"));
    call(&app, &admin, "helpdesk_ticket.update", Value::Map(fields))
        .unwrap_or_else(|e| panic!("update with the needs: {e:?}"));
    assert_eq!(state_of(&app, "helpdesk_ticket", &rec), "resolved");
    assert_eq!(
        app.store.field("helpdesk_ticket", &rec, "resolution"),
        Some(Value::text("New toner"))
    );
}

/// A dashboard and its widgets round-trip with the documented schema, and a widget kind or
/// aggregate outside the documented lists is refused.
#[test]
fn dashboard_widgets_follow_the_documented_schema() {
    let app = App::new();
    let admin = Principal::user("root", &[ADMIN_GROUP]);
    app.installer
        .install(&Bundled.fetch("dashboards").unwrap(), "marketplace", "test")
        .unwrap();
    let board = call(
        &app,
        &admin,
        "dashboards_dashboard.create",
        Value::map([
            ("title", Value::text("Sales overview")),
            ("owner", Value::text("Ada")),
        ]),
    )
    .unwrap();
    let widget = |kind: &str, aggregate: &str| {
        call(
            &app,
            &admin,
            "dashboards_widget.create",
            Value::map([
                ("dashboard_id", Value::Text(id_of(&board))),
                ("title", Value::text("Paid orders")),
                ("kind", Value::text(kind)),
                ("model_name", Value::text("sale_order")),
                ("measure_field", Value::text("total")),
                ("aggregate", Value::text(aggregate)),
                ("group_by", Value::text("state")),
                ("filter", Value::text("{\"state\":\"paid\"}")),
                ("position", Value::Int(1)),
            ]),
        )
    };
    for kind in ["kpi", "bar", "line", "pie", "table"] {
        widget(kind, "sum").unwrap_or_else(|e| panic!("{kind}: {e:?}"));
    }
    assert!(widget("kpi", "count").is_ok());
    assert!(widget("gauge", "sum").is_err());
    assert!(widget("kpi", "average").is_err());
    // dashboards 0.4.0 (K1): the period of a dated split is one of the server's buckets.
    let period = |p: &str| {
        call(
            &app,
            &admin,
            "dashboards_widget.create",
            Value::map([
                ("dashboard_id", Value::Text(id_of(&board))),
                ("title", Value::text("Orders per ISO week")),
                ("kind", Value::text("line")),
                ("model_name", Value::text("sale_order")),
                ("aggregate", Value::text("count")),
                ("group_by", Value::text("date_order")),
                ("period", Value::text(p)),
            ]),
        )
    };
    for p in ["day", "week", "iso_week", "month", "year"] {
        period(p).unwrap_or_else(|e| panic!("{p}: {e:?}"));
    }
    assert!(period("fortnight").is_err());
}

/// The tutorial module of docs/MODULES.md installs, upgrades and fails exactly as the
/// document says. Keep the error strings here in step with the table in that document.
#[test]
fn the_tutorial_module_and_its_documented_errors_are_real() {
    const ASSETS: &str = include_str!("../../../../docs/modules/assets.toml");
    let app = App::new();
    let info = app.installer.install(ASSETS, "upload", "test").unwrap();
    assert_eq!(info.models, ["assets_category", "assets_asset"]);
    assert_eq!(info.groups, ["assets.manager", "assets.user"]);
    let again = app.installer.install(ASSETS, "upload", "test").unwrap_err();
    assert!(again.contains("is already installed"), "{again}");
    let v2 = ASSETS.replace("version = \"0.1.0\"", "version = \"0.2.0\"");
    assert_eq!(
        app.installer
            .install(&v2, "upload", "test")
            .unwrap()
            .version,
        "0.2.0"
    );
    let older = ASSETS.replace("version = \"0.1.0\"", "version = \"0.1.5\"");
    assert!(app.installer.install(&older, "upload", "test").is_err());

    // The purchase price needs assets.manager; the holder is personal data.
    let staff = Principal::user("s", &["assets.user"]);
    let names: Vec<_> = models_of(&app, &staff)["assets_asset"]
        .fields
        .iter()
        .map(|f| f.name)
        .collect();
    assert!(names.contains(&"tag") && !names.contains(&"purchase_price"));

    // Parse and gate errors quoted in the manifest reference.
    let parse = |t: &str| Manifest::parse(t).and_then(|m| m.to_module().map(|_| ()));
    for (from, to, want) in [
        ("id = \"assets\"", "id = \"Assets\"", "module id"),
        (
            "version = \"0.1.0\"",
            "version = \"1.0\"",
            "version must look like 1.2.3",
        ),
        (
            "name = \"assets_category\"",
            "name = \"category\"",
            "must be \"assets\" or start with \"assets_\"",
        ),
        ("assets.manager", "managers", "must look like module.role"),
        (
            "class = \"internal\"",
            "class = \"bogus\"",
            "unknown data class",
        ),
        (
            "class = \"internal\"\n  personal_data = true",
            "class = \"none\"\n  personal_data = true",
            "personal data cannot be classed `none`",
        ),
        (
            "to = \"assets_category\"",
            "to = \"assets_ghost\"",
            "which this package does not declare",
        ),
        ("kind = \"money\"", "kind = \"float\"", "unknown kind"),
        (
            "kind = \"money\"",
            "kind = \"money\"\n  options = [\"a\"]",
            "options are only valid",
        ),
        (
            "to = \"assigned\"",
            "to = \"lost\"",
            "is not one of the options of state",
        ),
        (
            "field = \"state\"\n  from = \"in_stock\"\n  to = \"assigned\"",
            "field = \"status\"\n  from = \"in_stock\"\n  to = \"assigned\"",
            "acts on undeclared field",
        ),
        ("name = \"assign\"", "name = \"create\"", "bad action name"),
        (
            "description = \"Category name\"",
            "description = \"\"",
            "field has no description",
        ),
        (
            "author = \"Example Ltd\"",
            "author = \"x\"\nnetwork_destinations = [\"a.example\"]",
            "may not declare network destinations",
        ),
        (
            "author = \"Example Ltd\"",
            "author = \"x\"\nbogus = 1",
            "invalid obop.toml",
        ),
        (
            "name = \"tag\"",
            "name = \"id\"",
            "bad or repeated field name",
        ),
    ] {
        assert!(ASSETS.contains(from), "fixture lost {from:?}");
        let e = parse(&ASSETS.replacen(from, to, 1)).unwrap_err();
        assert!(e.contains(want), "{from:?} -> {to:?}: {e}");
    }

    // Install-time errors.
    let app = App::new();
    let e = app
        .installer
        .install(
            &ASSETS.replace("base = \"^0.2\"", "ghost = \"*\""),
            "upload",
            "t",
        )
        .unwrap_err();
    assert!(
        e.contains("needs ghost *, which is not installed and not offered by the marketplace"),
        "{e}"
    );
    let e = app
        .installer
        .install(
            &ASSETS.replace("to = \"party\"", "to = \"ghost_model\""),
            "upload",
            "t",
        )
        .unwrap_err();
    assert!(
        e.contains("refers to model ghost_model, which no dependency of assets provides"),
        "{e}"
    );
    let e = app
        .installer
        .install(
            &ASSETS.replace("id = \"assets\"", "id = \"base\""),
            "upload",
            "t",
        )
        .unwrap_err();
    assert!(!e.is_empty());
}

const LANGS: [&str; 6] = ["de", "fr", "pl", "fi", "sv", "es"];

fn labels_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/labels")
}

/// D52 completeness: every bundled package and every built-in module has every name,
/// description, field label, option and action translated in all six languages. A value
/// identical to the English source fails unless allow-listed (`packages/labels/identical.json`
/// for acronyms and international words, `packages/labels/<lang>/identical.json` per language).
#[test]
fn every_bundled_package_and_builtin_module_is_translated_in_all_six_languages() {
    let app = App::new();
    let mut modules: Vec<obop_registry::Module> = app.modules.clone();
    for m in all_manifests() {
        modules.push(m.to_module().unwrap());
    }
    assert!(modules.len() >= 29, "{}", modules.len());
    let mut problems = Vec::new();
    for module in &modules {
        for lang in LANGS {
            let allow = obop_pkg::files::allow_list(&labels_dir(), lang);
            for p in obop_registry::template::incomplete(module, &module.translations, lang, &allow)
            {
                problems.push(format!("{}: {p}", module.id));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "{} untranslated texts, first: {:#?}",
        problems.len(),
        &problems[..problems.len().min(25)]
    );
}

/// Every refusal of an action can be translated (U068): each assertion of a built-in module and
/// of a bundled package has a key. That each key has its six texts is checked by the test above.
#[test]
fn every_refusal_of_an_action_can_be_translated() {
    let mut modules = App::new().modules.clone();
    modules.extend(all_manifests().iter().map(|m| m.to_module().unwrap()));
    let mut unkeyed = Vec::new();
    for model in modules.iter().flat_map(|m| &m.models) {
        for c in &model.commands {
            for a in c.asserts.iter().filter(|a| a.key.is_none()) {
                unkeyed.push(format!("{}.{}: {}", model.name, c.name, a.source));
            }
        }
    }
    assert!(unkeyed.is_empty(), "{unkeyed:#?}");
}

/// A quick filter that picks one status is called as the status is, in every language (U095).
#[test]
fn a_filter_of_one_status_is_called_as_the_status() {
    let modules: Vec<obop_registry::Module> = all_manifests()
        .iter()
        .map(|m| m.to_module().unwrap())
        .collect();
    for (model, value, word) in [
        ("equipment_item", "assigned", "Assigned"),
        ("fleet_vehicle", "maintenance", "Maintenance"),
    ] {
        let (module, def) = modules
            .iter()
            .find_map(|m| m.models.iter().find(|d| d.name == model).map(|d| (m, d)))
            .unwrap();
        let filters = &def.ext.ui.as_ref().unwrap().filters;
        let status = format!("state = {value}");
        let filter = filters.iter().find(|f| f.filter.source == status).unwrap();
        assert_eq!(filter.label, word, "{model}");
        let Some(tr) = module.translations.models.get(model) else {
            continue;
        };
        for (lang, text) in tr.filters.values().flat_map(|t| t.iter()) {
            assert!(!text.is_empty(), "{model} {lang}");
        }
        for lang in LANGS {
            let option = tr.fields.get("state").and_then(|f| f.options.get(value));
            let option = option.and_then(|o| o.get(lang));
            let key = obop_registry::labels::filter_key(word);
            let filter = tr.filters.get(&key).and_then(|f| f.get(lang));
            assert_eq!(filter, option, "{model} {lang}");
        }
    }
    // What the button says after it assigned an item is the status too.
    let (_, item) = modules
        .iter()
        .find_map(|m| {
            m.models
                .iter()
                .find(|d| d.name == "equipment_item")
                .map(|d| (m, d))
        })
        .unwrap();
    let assign = item.commands.iter().find(|c| c.name == "assign").unwrap();
    let done = assign.ui.as_ref().and_then(|u| u.done.as_deref());
    assert_eq!(done, Some("The item is assigned"));
}

/// Every module's one-line summary and the plural of every model's name are translated (U178),
/// where the module has a summary and the back office shows the plural.
#[test]
fn every_module_summary_and_model_plural_is_translated() {
    let mut modules = App::new().modules.clone();
    modules.extend(all_manifests().iter().map(|m| m.to_module().unwrap()));
    let mut problems = Vec::new();
    for module in &modules {
        for lang in LANGS {
            let t = &module.translations;
            if !module.meta.summary.is_empty() && !t.summaries.contains_key(lang) {
                problems.push(format!("{}: {lang}: module.summary", module.id));
            }
            for model in &module.models {
                let plural = t.models.get(model.name);
                if !plural.is_some_and(|m| m.plurals.contains_key(lang)) {
                    problems.push(format!("{}: {lang}: {}.plural", module.id, model.name));
                }
            }
        }
    }
    assert!(
        problems.is_empty(),
        "{} missing: {problems:#?}",
        problems.len()
    );
}

/// A title template has no words of its own: no label table translates them, so "Draft" or "on"
/// would be English in every language (U116, U178). The words of a title come from the fields.
#[test]
fn no_record_title_has_words_of_its_own() {
    let mut modules = App::new().modules.clone();
    modules.extend(all_manifests().iter().map(|m| m.to_module().unwrap()));
    let words = |template: &str| {
        let mut inside = false;
        template.chars().any(|c| {
            inside = c == '{' || (inside && c != '}');
            !inside && c.is_alphabetic()
        })
    };
    let mut found = Vec::new();
    for model in modules.iter().flat_map(|m| &m.models) {
        let Some(ui) = model.ext.ui.as_ref() else {
            continue;
        };
        for template in ui.title.iter().chain(&ui.subtitle) {
            if words(template) {
                found.push(format!("{}: {template}", model.name));
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// The label files, status files and allow-lists form one consistent set: a file per module
/// and language, a status entry for each, no file for a module that does not exist, and a
/// bundled package that stays under the manifest size limit with all its labels.
#[test]
fn label_files_and_status_files_cover_exactly_the_shipped_modules() {
    let app = App::new();
    let mut ids: Vec<String> = app.modules.iter().map(|m| m.id.clone()).collect();
    ids.extend(all_manifests().into_iter().map(|m| m.module.id));
    ids.sort();
    for lang in LANGS {
        let dir = labels_dir().join(lang);
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.strip_suffix(".toml").map(String::from)
            })
            .collect();
        files.sort();
        assert_eq!(files, ids, "{lang}: one labels file per module");
        let status: BTreeMap<String, String> =
            serde_json::from_str(&std::fs::read_to_string(dir.join("status.json")).unwrap())
                .unwrap();
        assert_eq!(status.keys().cloned().collect::<Vec<_>>(), ids, "{lang}");
        assert!(
            status
                .values()
                .all(|v| v == "machine-drafted" || v == "reviewed"),
            "{lang}: {status:?}"
        );
        let allow: Vec<String> =
            serde_json::from_str(&std::fs::read_to_string(dir.join("identical.json")).unwrap())
                .unwrap();
        let mut sorted = allow.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(allow, sorted, "{lang}: identical.json is sorted and unique");
    }
    for l in Bundled.list().unwrap() {
        let text = Bundled.fetch(&l.id).unwrap();
        assert!(
            text.len() <= obop_pkg::manifest::MAX_BYTES,
            "{} with all its labels is {} bytes",
            l.id,
            text.len()
        );
    }
}

/// Every language file validates on its own against its package, the way a translator runs
/// `obop modules check --complete packages/labels/<lang>/<id>.toml`.
#[test]
fn every_label_file_passes_the_check_command() {
    let root = labels_dir();
    let mut files = Vec::new();
    for lang in LANGS {
        for e in std::fs::read_dir(root.join(lang)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "toml") {
                files.push(p.to_string_lossy().to_string());
            }
        }
    }
    assert_eq!(files.len(), 6 * 44);
    let refs: Vec<&str> = files.iter().map(String::as_str).collect();
    assert!(modules_check_files(&refs, true).is_ok());
}

#[test]
fn label_checks_report_missing_wrong_and_english_entries() {
    // A directory of this run's own, removed when the test ends (after the stores are closed).
    let _guard = obop_storage::testing::TempPath::dir("obop-labels");
    let dir = _guard.path().to_path_buf();
    let ldir = dir.join("labels").join("de");
    std::fs::create_dir_all(&ldir).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    std::fs::copy(root.join("packages/fleet.toml"), dir.join("fleet.toml")).unwrap();
    let file = ldir.join("fleet.toml");
    let path = file.to_string_lossy().to_string();
    let builtin = App::new().modules;
    let check = |text: &str, complete: bool| {
        std::fs::write(&file, text).unwrap();
        match obop_pkg::files::read_source(&file).unwrap() {
            obop_pkg::files::Source::Labels {
                stem,
                text,
                manifest,
                allow,
            } => obop_pkg::files::check_labels_source(
                &stem,
                &text,
                manifest.as_deref(),
                &allow,
                complete,
                &builtin,
            ),
            _ => panic!("not a labels file"),
        }
    };
    // A partial file is fine until completeness is asked for.
    let partial = "[labels.de.module]\nname = \"Fuhrpark\"\n";
    assert!(check(partial, false).is_empty());
    let incomplete = check(partial, true);
    assert!(
        incomplete
            .iter()
            .any(|e| e.contains("fleet_vehicle.plate.label (de): missing"))
    );
    // A typo in a key is an error with the path.
    let typo = "[labels.de.model.fleet_vehicle.field.plat]\nlabel = \"Kennzeichen\"\n";
    assert!(check(typo, false)[0].contains("no field \"plat\""));
    // A value left in English is reported once complete.
    let english = obop_pkg::files::template_for("fleet", "de", &builtin).unwrap();
    let e = check(&english, true);
    assert!(
        e.iter().any(|x| x.contains("identical to English")),
        "{e:?}"
    );
    // The shared allow-list is read from labels/identical.json next to the language folders.
    std::fs::write(dir.join("labels").join("identical.json"), "[\"Fleet\"]").unwrap();
    let e = check(&english, true);
    assert!(!e.iter().any(|x| x.starts_with("module.name")), "{e:?}");
    // Whole-file check through the CLI entry point reports a bad file as failure.
    std::fs::write(&file, typo).unwrap();
    assert!(modules_check_files(&[&path], false).is_err());
}

/// The list of stock moves adds no quantities up (goods in, goods out, scrap and drafts are not
/// one number); the report still sums them (U137).
#[test]
fn stock_moves_do_not_add_their_quantities_up() {
    let inventory = Manifest::parse(&Bundled.fetch("inventory").unwrap()).unwrap();
    let moves = inventory
        .model
        .iter()
        .find(|m| m.name == "inventory_move")
        .unwrap();
    let quantity = moves.field.iter().find(|f| f.name == "quantity").unwrap();
    let aggregate = quantity.ui.as_ref().and_then(|u| u.aggregate.as_deref());
    assert_eq!(aggregate, Some("none"));
    let report = moves.ui.as_ref().and_then(|u| u.report.as_ref());
    assert_eq!(report.and_then(|r| r.measure.as_deref()), Some("quantity"));
}

/// A draft journal entry is called by its reference, and a narrow list keeps the reference before
/// the contact (U065).
#[test]
fn draft_journal_entries_are_told_apart_by_their_reference() {
    let accounting = Manifest::parse(&Bundled.fetch("accounting").unwrap()).unwrap();
    let entry = accounting
        .model
        .iter()
        .find(|m| m.name == "accounting_move")
        .unwrap();
    let ui = entry.ui.as_ref().unwrap();
    assert_eq!(ui.title.as_deref(), Some("{number} | {reference}"));
    let at = |name: &str| ui.list.iter().position(|f| f == name).unwrap();
    assert!(at("reference") < at("partner_id"), "{:?}", ui.list);
}

/// A cancelled invoice is final too, and the guard's sentence says so in every language (U064).
#[test]
fn the_invoice_guard_says_that_a_cancelled_invoice_is_final_too() {
    let app = App::new();
    let (module, invoice) = app
        .modules
        .iter()
        .find_map(|m| {
            m.models
                .iter()
                .find(|d| d.name == "invoice")
                .map(|d| (m, d))
        })
        .unwrap();
    let guard = invoice.ext.guard.as_ref().unwrap();
    assert_eq!(
        guard.message,
        Some("A posted or cancelled invoice cannot be changed.")
    );
    for (lang, text) in [
        (
            "de",
            "Eine gebuchte oder verworfene Rechnung kann nicht geändert werden.",
        ),
        (
            "fr",
            "Une facture validée ou annulée ne peut pas être modifiée.",
        ),
        (
            "pl",
            "Wystawionej lub anulowanej faktury nie można zmienić.",
        ),
        ("fi", "Kirjattua tai peruutettua laskua ei voi muuttaa."),
        ("sv", "En utfärdad eller makulerad faktura kan inte ändras."),
        (
            "es",
            "Una factura contabilizada o anulada no se puede modificar.",
        ),
    ] {
        assert_eq!(
            module.translations.guard_message("invoice", lang),
            Some(text),
            "{lang}"
        );
    }
}
