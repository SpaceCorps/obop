//! The gates of the conversion of a model between the document layout and the typed layout
//! (D104 Decision 9, under D73): the checks of a migration run, applied to one model.
//!
//! The data decides first and is not a gate that a mode can relax: a value the column cannot hold,
//! a key the model does not declare, a missing collation. Then, as for `obop migrate run`, on
//! PostgreSQL: a verified backup of this database no younger than 24 hours (taken first when a
//! directory is given), the stored plan of this model, room on the volume, a rehearsal receipt for
//! the plan, a free migration lock, a restore point when WAL archiving is on, and `--window` when
//! the model holds more records than D73's limit for a blocking step. A model that holds no
//! records needs none of these: nothing can be lost.
//!
//! The plan is keyed by a digest of the model, the direction, the column specification and the
//! record count, so a plan that was read is the plan that runs, and a receipt for another count or
//! another declaration is refused.

use super::*;
use obop_migrate::ledger::{self, Class as StepClass, Entry, Status};
use obop_storage::{LayoutDirection, LayoutPlan, Op, SwapDone, SwapOptions};

/// What a gated conversion did.
#[derive(Debug, Clone)]
pub struct LayoutRan {
    pub plan: LayoutPlan,
    pub checks: Vec<Check>,
    pub backup: Option<BackupRef>,
    pub restore_point: Option<String>,
    pub done: Option<SwapDone>,
    /// A dry run: the checks that would refuse a real run.
    pub would_refuse: Vec<String>,
    pub dry_run: bool,
}

/// The id of the stored plan of a conversion.
pub fn stored_plan_id(plan: &LayoutPlan) -> String {
    format!("layout-{}", plan.plan_id)
}

fn direction_of(plan: &LayoutPlan) -> LayoutDirection {
    if plan.revert {
        LayoutDirection::Revert
    } else {
        LayoutDirection::Apply
    }
}

/// The plan in words: what the conversion does, and everything that stops it.
pub fn describe_plan(plan: &LayoutPlan) -> String {
    let mut s = format!(
        "plan {}: {} {} ({} records, about {} of documents or table)\n",
        plan.plan_id,
        if plan.revert {
            "revert to documents"
        } else {
            "convert to the typed table"
        },
        plan.model,
        plan.records,
        mib(plan.bytes)
    );
    s.push_str(&format!(
        "  the column specification has the digest {}; the swap is `blocking` for this model (its writes wait, other models' do not)\n",
        &plan.column_digest[..16.min(plan.column_digest.len())]
    ));
    let list = |s: &mut String, title: &str, items: &[obop_storage::LayoutFinding]| {
        if items.is_empty() {
            return;
        }
        s.push_str(&format!("  {title}: {}\n", items.len()));
        for f in items.iter().take(20) {
            s.push_str(&format!("    {} {}: {}\n", f.id, f.field, f.reason));
        }
        if items.len() > 20 {
            s.push_str(&format!("    ... and {} more\n", items.len() - 20));
        }
    };
    list(
        &mut s,
        "values, keys or ids the table cannot hold",
        &plan.refused,
    );
    list(
        &mut s,
        "values the column would hold in another form (never rewritten here)",
        &plan.other_form,
    );
    list(
        &mut s,
        "generated values that differ from what the database computes",
        &plan.generated_differs,
    );
    for m in &plan.environment {
        s.push_str(&format!("  in the way: {m}\n"));
    }
    for m in &plan.collations {
        s.push_str(&format!("  {m}\n"));
    }
    if plan.null_keys > 0 {
        s.push_str(&format!(
            "  {} key(s) hold JSON null in a field that is not json: they are gone after the conversion (a column of that kind has one empty value; a JSON null of a json field is kept)\n",
            plan.null_keys
        ));
    }
    if plan.listed_more {
        s.push_str("  a list stopped at its limit: more are there than shown\n");
    }
    s.push_str(if plan.clean() {
        "  nothing is listed: the data does not stop this conversion\n"
    } else {
        "  the conversion is REFUSED while anything above is listed; fix the data (a package [[migration]], an import, drop_field) and plan again\n"
    });
    s
}

impl Gate {
    /// The conversion `model` would go through, and what stops it. Reads only.
    pub fn layout_plan(
        &self,
        model: &str,
        direction: LayoutDirection,
    ) -> Result<LayoutPlan, String> {
        self.backend.layout_plan(model, direction)
    }

    /// Keep the plan as a record, so that a production run finds the plan that was read.
    pub fn layout_store_plan(&self, plan: &LayoutPlan) -> Result<(), String> {
        let mut f = obop_storage::Fields::new();
        f.insert("kind".into(), "layout".into());
        f.insert("model".into(), plan.model.as_str().into());
        f.insert("direction".into(), direction_of(plan).as_str().into());
        f.insert("column_digest".into(), plan.column_digest.as_str().into());
        f.insert("records".into(), plan.records.into());
        f.insert("created_at".into(), self.clock.now().into());
        self.backend.apply(&[Op::Put {
            model: ledger::PLAN_MODEL.into(),
            id: stored_plan_id(plan),
            fields: f,
        }])
    }

    fn layout_plan_stored(&self, plan: &LayoutPlan) -> Result<bool, String> {
        Ok(self
            .backend
            .get(ledger::PLAN_MODEL, &stored_plan_id(plan))?
            .is_some())
    }

    /// The checks that read and write nothing.
    pub fn layout_preflight(&self, plan: &LayoutPlan) -> Result<Vec<Check>, String> {
        let o = &self.options;
        let mut v = Vec::new();
        let more = if plan.listed_more { " or more" } else { "" };
        add(
            &mut v,
            "layout_data",
            if plan.clean() {
                Level::Pass
            } else {
                Level::Fail
            },
            if plan.clean() {
                format!("{} records, nothing listed", plan.records)
            } else {
                format!(
                    "{}{more} thing(s) are listed (values, keys, forms, generated values or the environment): `obop storage layout plan {}` names them; they are never dropped or rewritten here",
                    plan.listed(),
                    plan.model
                )
            },
        );
        if plan.records == 0 {
            add(
                &mut v,
                "gates",
                Level::Pass,
                "the model holds no records: nothing can be lost, so no backup, plan or rehearsal is asked",
            );
            return Ok(v);
        }
        let m = self.migrator();
        let verify = m.verify()?;
        add(
            &mut v,
            "ledger",
            if verify.ok() {
                Level::Pass
            } else {
                Level::Fail
            },
            if verify.ok() {
                "clean".to_string()
            } else {
                verify.problems.join("; ")
            },
        );
        let lock = lock_level(&self.backend, o.lock_wait);
        add(
            &mut v,
            "lock",
            lock,
            if lock == Level::Pass {
                "no other migration holds the lock"
            } else {
                "another process holds the migration lock (a migration is running, or a server is starting): wait for it"
            },
        );
        let rows = o.window_rows.unwrap_or(obop_migrate::ddl::WINDOW_ROWS);
        let needs = plan.records > rows;
        add(
            &mut v,
            "window",
            if needs && !o.window {
                Level::Fail
            } else {
                Level::Pass
            },
            if needs {
                if o.window {
                    format!(
                        "{} records are swapped in the named window: the writes of the model wait for the copy",
                        plan.records
                    )
                } else {
                    format!(
                        "the model holds {} records, above {rows}: the swap pauses its writes for the whole copy; run in a maintenance window with --window",
                        plan.records
                    )
                }
            } else {
                format!(
                    "{} records, within {rows}: no window is needed",
                    plan.records
                )
            },
        );
        let stored = self.layout_plan_stored(plan)?;
        add(
            &mut v,
            "plan_stored",
            gated(o.mode, !stored),
            if stored {
                format!(
                    "plan {} was stored by `obop storage layout plan`",
                    plan.plan_id
                )
            } else {
                format!(
                    "no stored plan {}: run `obop storage layout plan {}` and read it first",
                    plan.plan_id, plan.model
                )
            },
        );
        self.backup_checks(&mut v);
        self.disk_checks(&mut v, plan.records);
        self.rehearsal_checks(&mut v, &plan.plan_id)?;
        Ok(v)
    }

    /// The gated `obop storage layout apply` and `revert`: preflight, a verified backup, a restore
    /// point, the swap. With `dry_run` it is a preview: it runs every check and lists those that
    /// would refuse a real run, and takes and writes nothing.
    pub fn layout_run(
        &self,
        model: &str,
        direction: LayoutDirection,
        dry_run: bool,
        progress: &mut dyn FnMut(&str),
    ) -> Result<LayoutRan, String> {
        let plan = self.layout_plan(model, direction)?;
        let checks = self.layout_preflight(&plan)?;
        let blocked: Vec<String> = checks
            .iter()
            .filter(|c| c.level == Level::Fail)
            .map(|c| format!("  {}: {}", c.name, c.detail))
            .collect();
        let mut ran = LayoutRan {
            plan: plan.clone(),
            checks,
            backup: None,
            restore_point: None,
            done: None,
            would_refuse: Vec::new(),
            dry_run,
        };
        if dry_run {
            ran.would_refuse = blocked;
            return Ok(ran);
        }
        if !blocked.is_empty() {
            return Err(format!(
                "the conversion of {model} is not allowed to run:\n{}",
                blocked.join("\n")
            ));
        }
        let o = &self.options;
        if plan.records > 0 {
            if let Some(f) = &o.backup_file {
                ran.backup = Some(self.existing_backup(f)?);
            } else if let Some(d) = &o.backup_dir {
                progress("taking a verified backup first");
                ran.backup = Some(self.take_layout_backup(d)?);
            }
            if let Some(b) = &ran.backup {
                progress(&format!("backup {} verified", b.id));
            }
            ran.restore_point = self.layout_restore_point(model, &plan, progress)?;
        }
        // Nobody migrates while the model is swapped.
        let _lock = self.backend.lock("obop.migrate")?;
        let now = self.clock.now();
        let entry = Entry {
            id: format!(
                "layout/{model}/{}-{}",
                now.saturating_mul(1000) + u64::from(std::process::id() % 1000),
                direction_of(&plan).as_str()
            ),
            module: "storage".into(),
            kind: "layout".into(),
            step: format!("{model}/{}", direction_of(&plan).as_str()),
            version: None,
            name: format!("layout {} {model}", direction_of(&plan).as_str()),
            class: StepClass::Backfill,
            ddl: obop_migrate::ddl::Class::Blocking,
            checksum: plan.column_digest.clone(),
            status: Status::Applied,
            at: now,
            duration_ms: 0,
            by: o.actor.clone(),
            role: "application".into(),
            app_version: obop_types::CORE_VERSION.into(),
            backup_id: ran.backup.as_ref().map(|b| b.id.clone()),
            restore_point: ran.restore_point.clone(),
            note: format!(
                "{} records; plan {}; column digest {}",
                plan.records, plan.plan_id, plan.column_digest
            ),
            attempts: 1,
        };
        let opts = SwapOptions {
            ledger: Some((ledger::MODEL.into(), entry.id.clone(), entry.to_fields())),
            ..SwapOptions::default()
        };
        let done = match direction {
            LayoutDirection::Apply => self.backend.layout_apply(model, &opts),
            LayoutDirection::Revert => self.backend.layout_revert(model, &opts),
        }
        .map_err(|e| {
            format!(
                "{e}\nthe document layout is exactly as it was: the swap is one transaction{}",
                ran.backup.as_ref().map_or(String::new(), |b| format!(
                    "; the backup before it is {}",
                    b.path.display()
                ))
            )
        })?;
        ran.done = Some(done);
        Ok(ran)
    }

    /// A verified backup, taken for a conversion.
    fn take_layout_backup(&self, dir: &Path) -> Result<BackupRef, String> {
        let mut settings = Settings::new(dir, self.options.keys.clone());
        settings.modules = self.module_backup.clone();
        let blobs: Option<&dyn Blobs> = self.blobs.as_deref();
        let o = schedule::take(
            &self.backend,
            blobs,
            self.schema()?,
            &settings,
            "pre-layout",
            &*self.clock,
        )?;
        Ok(BackupRef {
            id: o.backup.id.clone(),
            path: PathBuf::from(&o.backup.path),
            age_seconds: 0,
            identity_checked: true,
        })
    }

    /// A restore point on PostgreSQL, so that point-in-time recovery can come back to this moment.
    fn layout_restore_point(
        &self,
        model: &str,
        plan: &LayoutPlan,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Option<String>, String> {
        let Some(server) = &self.server else {
            return Ok(None);
        };
        let name = format!(
            "pre-layout-{}-{}",
            model.chars().take(30).collect::<String>(),
            &plan.plan_id[..8.min(plan.plan_id.len())]
        );
        let archive_mode = server.setting("archive_mode");
        let archiving = match &archive_mode {
            Ok(m) => m.as_deref().is_some_and(|m| matches!(m, "on" | "always")),
            Err(_) => true,
        };
        let state = match &archive_mode {
            Ok(_) if archiving => "on",
            Ok(_) => "off",
            Err(_) => "unknown (the setting could not be read)",
        };
        match server.create_restore_point(&name) {
            Ok(lsn) => {
                progress(&format!("restore point {name} at {lsn}"));
                Ok(Some(format!("{name}@{lsn}")))
            }
            Err(e) if archiving && self.options.mode == Mode::Strict => Err(format!(
                "cannot create the restore point {name}: {e}. WAL archiving is {state}, so the recovery point is part of the gate; grant the role EXECUTE on pg_create_restore_point or run as a role that may"
            )),
            Err(e) => {
                progress(&format!("no restore point ({e}); WAL archiving is {state}"));
                Ok(None)
            }
        }
    }
}

// ---- rehearsal ------------------------------------------------------------------------------------

/// What a rehearsal of a conversion measured.
#[derive(Debug, Clone)]
pub struct LayoutRehearsal {
    pub plan: LayoutPlan,
    pub backup_id: String,
    pub database_id: Option<String>,
    pub engine: String,
    pub records: u64,
    /// The swap, from the model's lock to just before the commit: the pause of the writes.
    pub held_ms: u64,
    pub total_ms: u64,
    /// The way back, which the rehearsal also runs.
    pub revert_ms: u64,
    pub checks: Vec<Check>,
    pub passed: bool,
}

impl LayoutRehearsal {
    pub fn receipt(&self, now: u64) -> Receipt {
        Receipt {
            plan_id: self.plan.plan_id.clone(),
            core_version: obop_types::CORE_VERSION.into(),
            passed: self.passed,
            at: now,
            backup_id: self.backup_id.clone(),
            longest_step_ms: self.held_ms,
            total_ms: self.total_ms,
            database_id: self.database_id.clone(),
            engine: self.engine.clone(),
            records: self.records,
        }
    }

    pub fn render(&self) -> String {
        let mut s = format!(
            "rehearsal of plan {} ({} {}) on a copy of {} in {}:\n  {} records; the swap held the model's lock for {} ms (that is the pause of its writes), {} ms in all; the way back took {} ms\n",
            self.plan.plan_id,
            if self.plan.revert { "revert" } else { "apply" },
            self.plan.model,
            self.backup_id,
            self.engine,
            self.records,
            self.held_ms,
            self.total_ms,
            self.revert_ms
        );
        for c in &self.checks {
            s.push_str(&format!(
                "  {:>5}  {:<18} {}\n",
                c.level.as_str(),
                c.name,
                c.detail
            ));
        }
        s.push_str(if self.passed {
            "REHEARSAL PASSED\n"
        } else {
            "REHEARSAL FAILED\n"
        });
        s
    }
}

/// The model's declaration of the typed layout, as the process that rehearses has it.
pub struct LayoutRehearseOptions {
    pub model: String,
    pub spec: std::sync::Arc<obop_storage::typed::TypedSpec>,
    pub module: String,
    pub backup: PathBuf,
    pub keys: Keys,
    pub scratch: Scratch,
    pub avoid: Option<String>,
    /// The plan of the live database, whose id the receipt carries.
    pub plan: LayoutPlan,
}

/// Restore `backup` into a scratch PostgreSQL database, convert the model there, compare the
/// export before and after (it must be byte for byte the same, but for the JSON null keys), revert
/// it, compare again, and report the pause. Never touches the database the backup came from.
pub fn layout_rehearse(o: &LayoutRehearseOptions) -> Result<LayoutRehearsal, String> {
    let backup_id = drill::data_name(&o.backup);
    let verified = backup::verify_with(&o.backup, &o.keys)?;
    let database_id = verified.manifest.database_id.clone();
    let scratch = o.scratch.open(o.avoid.as_deref())?;
    let engine = scratch.backend.kind().to_string();
    let mut checks = Vec::new();
    if engine != "postgres" {
        return Err(format!(
            "a conversion is rehearsed on a scratch PostgreSQL database (--scratch URL); {engine} cannot hold the table"
        ));
    }
    let latest = obop_migrate::steps().len() as u64;
    backup::restore_sealed(
        &scratch.backend,
        None,
        latest,
        &o.backup,
        backup::RestoreOptions::default(),
        &o.keys,
        &mut |_| {},
    )?;
    scratch.backend.layout_set(&o.spec, &o.module)?;
    let keep_null = o.spec.null_keeping_fields();
    let before = export_digest(&*scratch.backend, &o.model, &keep_null)?;
    let plan = scratch
        .backend
        .layout_plan(&o.model, LayoutDirection::Apply)?;
    // The backup must hold what the plan of this database is about: the same records of the same
    // declaration. (The id of the plan names the direction, which a rehearsal runs both ways.)
    let matches = plan.records == o.plan.records && plan.column_digest == o.plan.column_digest;
    add(
        &mut checks,
        "plan_matches",
        if matches { Level::Pass } else { Level::Fail },
        if matches {
            format!(
                "the backup holds the {} records of plan {}",
                plan.records, o.plan.plan_id
            )
        } else {
            format!(
                "the backup holds {} records of declaration {}, plan {} is for {} records of declaration {}: rehearse a backup taken now",
                plan.records,
                &plan.column_digest[..8.min(plan.column_digest.len())],
                o.plan.plan_id,
                o.plan.records,
                &o.plan.column_digest[..8.min(o.plan.column_digest.len())]
            )
        },
    );
    add(
        &mut checks,
        "layout_data",
        if plan.clean() {
            Level::Pass
        } else {
            Level::Fail
        },
        if plan.clean() {
            "nothing is listed on the copy".to_string()
        } else {
            format!("{} thing(s) are listed on the copy", plan.listed())
        },
    );
    let mut held_ms = 0;
    let mut total_ms = 0;
    let mut revert_ms = 0;
    if plan.clean() {
        let started = Instant::now();
        match scratch
            .backend
            .layout_apply(&o.model, &SwapOptions::default())
        {
            Ok(d) => {
                held_ms = d.held_ms;
                total_ms = started.elapsed().as_millis() as u64;
                add(
                    &mut checks,
                    "apply",
                    Level::Pass,
                    format!("{} records copied", d.records),
                );
                let after = export_digest(&*scratch.backend, &o.model, &keep_null)?;
                add(
                    &mut checks,
                    "export_identical",
                    if after.same_as(&before) {
                        Level::Pass
                    } else {
                        Level::Fail
                    },
                    if after.same_as(&before) {
                        "the export after the swap equals the export before".to_string()
                    } else {
                        format!(
                            "the export differs: {} records and digest {} before, {} records and digest {} after",
                            before.records, before.digest, after.records, after.digest
                        )
                    },
                );
                let started = Instant::now();
                match scratch
                    .backend
                    .layout_revert(&o.model, &SwapOptions::default())
                {
                    Ok(_) => {
                        revert_ms = started.elapsed().as_millis() as u64;
                        let back = export_digest(&*scratch.backend, &o.model, &keep_null)?;
                        add(
                            &mut checks,
                            "round_trip",
                            if back.same_as(&before) {
                                Level::Pass
                            } else {
                                Level::Fail
                            },
                            if back.same_as(&before) {
                                "documents to typed to documents gave the same export".to_string()
                            } else {
                                format!(
                                    "the round trip changed the export: {} records and digest {} before, {} records and digest {} after",
                                    before.records, before.digest, back.records, back.digest
                                )
                            },
                        );
                    }
                    Err(e) => add(&mut checks, "revert", Level::Fail, e),
                }
            }
            Err(e) => add(&mut checks, "apply", Level::Fail, e),
        }
    }
    let passed = checks.iter().all(|c| c.level != Level::Fail);
    Ok(LayoutRehearsal {
        plan: o.plan.clone(),
        backup_id,
        database_id,
        engine,
        records: plan.records,
        held_ms,
        total_ms,
        revert_ms,
        checks,
        passed,
    })
}

/// The records of every model in the database as an export lists them, in order: a count and a
/// SHA-256 over each record's model, id and document. The JSON null keys of the model's
/// documents are not part of it, but those of a `json` field: a typed record keeps those and has
/// no other (D104 Decision 9, amended by OR-47).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportDigest {
    pub records: u64,
    pub digest: String,
}

impl ExportDigest {
    fn same_as(&self, o: &ExportDigest) -> bool {
        self == o
    }
}

/// The digest of the export of the whole database, with the top-level JSON nulls of `model`'s
/// documents left out, except those of the fields named in `keep_null` (its `json` fields).
pub fn export_digest(
    backend: &dyn Backend,
    model: &str,
    keep_null: &[String],
) -> Result<ExportDigest, String> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let mut n = 0u64;
    backend.export(1000, &mut |rows| {
        for (m, id, fields) in rows {
            n += 1;
            h.update(m.as_bytes());
            h.update([0x1f]);
            h.update(id.as_bytes());
            h.update([0x1f]);
            let doc = if m == model {
                let kept: serde_json::Map<String, J> = fields
                    .iter()
                    .filter(|(k, v)| !v.is_null() || keep_null.contains(k))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                J::Object(kept)
            } else {
                J::Object(fields.clone())
            };
            h.update(doc.to_string().as_bytes());
            h.update([0x1e]);
        }
        Ok(())
    })?;
    Ok(ExportDigest {
        records: n,
        digest: obop_keys::hex(&h.finalize()),
    })
}
