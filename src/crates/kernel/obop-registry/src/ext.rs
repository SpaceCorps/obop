//! Per-model extensions that later features hang on `ModelDef` (wave 2 of the storage steps).
//!
//! `ModelDef` carries one member, `ext: ModelExt`, so that adding record history (D75), declared
//! indexes (D78) or immutability guards (D77) never changes every `ModelDef` literal again. These
//! are types only: nothing reads them yet, no manifest key sets them, and every existing model has
//! `ModelExt::default()`, which means "no history setting, no declared index, no guard".

use crate::Lit;

/// What a model declares for the features that arrive after the first storage step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelExt {
    /// A native command namespace without records. Only explicit commands are available.
    pub commands_only: bool,
    /// Record history (D75).
    pub history: History,
    /// Indexes the package declares for this model (D78); the automatic ones are not listed here.
    pub indexes: Vec<IndexDef>,
    /// Database-enforced immutability (D77); none: the model is not guarded.
    pub guard: Option<Guard>,
    /// The fields of the model include the platform's system fields (D75). Set by
    /// `ModelDef::with_system_fields` and by nothing else: a model whose own declared field has a
    /// reserved name (a module installed before the name was reserved) never has it, so that
    /// field stays an ordinary, writable field.
    pub system_fields: bool,
    /// `[model.ui]` and `[[model.child]]` (D95); `None`: none declared.
    pub ui: Option<std::sync::Arc<crate::ui::ModelUi>>,
    /// `[[model.rule]]` (D88, first slice): conditions every write of the model keeps true.
    pub rules: Vec<crate::model_rules::ModelRule>,
    /// `[model.no_overlap]` (D88 amendment): no two records of one key with overlapping times.
    pub no_overlap: Option<crate::model_rules::NoOverlap>,
    /// `layout = "typed"` (D104): the model has a table of its own on PostgreSQL, with the columns
    /// this declares; `None`: the records are documents. Set by `ModelDef::with_typed`.
    pub typed: Option<TypedDecl>,
    /// `read_only = true` (D103, P2): the records are written by the owning module's publisher and
    /// by nobody else. Only a direct holder of the model's write group, a principal that holds the
    /// group by name, may call a command that writes the model. The instance administrator does
    /// not hold the group by being an administrator. Reading is unchanged.
    pub read_only: bool,
}

/// The declaration of a typed model (D104): the table, as `obop-storage` builds it.
#[derive(Debug, Clone)]
pub struct TypedDecl(pub std::sync::Arc<obop_storage::typed::TypedSpec>);

impl PartialEq for TypedDecl {
    fn eq(&self, other: &Self) -> bool {
        *self.0 == *other.0
    }
}

impl Eq for TypedDecl {}

/// Record history of one model (D75). A model that does not turn it off keeps the full history,
/// for ever.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    /// Whether the platform keeps history for this model and offers the generated command
    /// `<model>.history`. `false` in `History::default()`, and no manifest key sets it: the
    /// command layer switches it on for the models it records history for, which it does not yet
    /// (the first slice of D75 only prepares the storage), so no model has the command yet.
    pub enabled: bool,
    /// Why the model keeps no history (`history = "none"` and `history_reason` in the manifest);
    /// `None` means it keeps the full history.
    pub off_reason: Option<&'static str>,
    /// Days to keep history entries; `None` keeps them for ever.
    pub retention_days: Option<u32>,
}

impl crate::ModelDef {
    /// `read_only = true` (D103, P2): the records are written by a direct holder of the model's
    /// write group only. See [`ModelExt::read_only`].
    pub fn read_only(mut self) -> Self {
        self.ext.read_only = true;
        self
    }
}

// ---- declared indexes (D78) ----------------------------------------------------------------

/// The kind of an index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexKind {
    /// Ordered index over one to four stored fields.
    Btree,
    /// Trigram index over exactly one text field, for `contains`.
    Trigram,
    /// Members index over a `shared_with` field; created automatically only.
    Members,
}

/// The comparison of one condition of a partial index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CondOp {
    Eq,
    Ne,
    In,
    /// `true`: the field is null; `false`: the field is not null.
    IsNull(bool),
}

/// One condition of a partial index (`where` in the manifest). Literals are the same type the
/// rules use; `Lit::Null` is never valid here, `CondOp::IsNull` covers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexCond {
    pub field: &'static str,
    pub op: CondOp,
    pub values: Vec<Lit>,
}

/// An index on one model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDef {
    /// Stored fields in order, each with `true` for descending. The id is always appended.
    pub cols: Vec<(&'static str, bool)>,
    pub kind: IndexKind,
    /// Conditions of a partial index; empty for a plain index.
    pub filter: Vec<IndexCond>,
}

// ---- immutability guards (D77) --------------------------------------------------------------

/// The states of a governed select field in which a rule applies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateSet {
    pub field: &'static str,
    pub values: Vec<&'static str>,
}

/// An edge that leaves an immutable state, by a declared action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    /// The state the action moves the record to.
    pub to: &'static str,
    /// The declared transition action that is allowed to do it.
    pub action: &'static str,
    /// Stored fields that action may change on the way out.
    pub may_change: Vec<&'static str>,
}

/// A date field and where its lock comes from (exactly one of the two): `setting`, a dotted key of
/// the instance settings that holds a lock date (records dated on or before it are frozen), or
/// `closed_by`, a model of periods (`start_on`, `end_on` and a select with the option `closed`;
/// records dated inside a closed period are frozen).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockDate {
    pub field: &'static str,
    pub setting: Option<&'static str>,
    pub closed_by: Option<&'static str>,
}

/// The guard a model declares (D77): when its records are frozen, and what may still change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guard {
    /// The records in these states are frozen.
    pub immutable_when: Option<StateSet>,
    /// Stored fields that stay editable on a frozen record.
    pub mutable_fields: Vec<&'static str>,
    /// The only moves a frozen record may make.
    pub exit_to: Vec<Exit>,
    /// The records in these states cannot be deleted.
    pub no_delete_when: Option<StateSet>,
    /// Records dated on or before the lock date are frozen.
    pub lock_date: Option<LockDate>,
    /// A ref field of this model: a record is frozen while its parent is.
    pub children_of: Option<&'static str>,
    /// Records can be created and read, never changed or deleted.
    pub append_only: bool,
    /// What an interface says about a frozen record ("A posted invoice cannot be changed."); plain
    /// English, at most 200 characters. Display only (D95).
    pub message: Option<&'static str>,
}

// ---- the typed layout (D104) ----------------------------------------------------------------

use obop_storage::typed::{IdDefault, PgType, TypedField};

/// The install gate of a typed model (D104 Decision 1): the declaration says what the model's
/// own fields are. Path `<module>.<model>.layout` for the model, `<module>.<model>.<field>` for a
/// field.
pub(crate) fn check_typed(m: &crate::Module) -> Vec<crate::Violation> {
    let mut v = Vec::new();
    for model in &m.models {
        let Some(TypedDecl(spec)) = &model.ext.typed else {
            continue;
        };
        let mp = format!("{}.{}", m.id, model.name);
        let mut bad = |path: String, problem: String| {
            v.push(crate::Violation { path, problem });
        };
        let lp = format!("{mp}.layout");
        if spec.model != model.name {
            bad(
                lp.clone(),
                format!(
                    "the typed declaration is for {}, not this model",
                    spec.model
                ),
            );
            continue;
        }
        if model.name.len() > 63 || model.name.starts_with("obop_") || model.name.starts_with("pg_")
        {
            bad(lp.clone(), "a typed model's name is at most 63 characters and does not begin with obop_ or pg_".into());
        }
        if !model.ext.indexes.is_empty() {
            bad(
                lp.clone(),
                "a typed model cannot declare an index yet (D104 Decision 8: the indexes of a typed table are not built)"
                    .into(),
            );
        }
        if model.history_on() || model.ext.guard.is_some() {
            // Tracking and guards on a typed table are packages of their own (D104 Decision 11).
            bad(
                lp.clone(),
                "a typed model cannot keep history or declare a guard yet".into(),
            );
        }
        let stored: Vec<&crate::FieldDef> = model
            .fields
            .iter()
            .filter(|f| f.computed.is_none())
            .collect();
        for tf in &spec.fields {
            let fp = format!("{mp}.{}", tf.name);
            let Some(f) = stored.iter().find(|f| f.name == tf.name) else {
                bad(
                    fp,
                    "the typed declaration names a field that is not a stored field of this model"
                        .into(),
                );
                continue;
            };
            if let Some(why) = kind_problem(f, tf, spec) {
                bad(fp, why);
            }
            if tf.not_null
                && !(f.required
                    || tf.default.is_some()
                    || tf.identity.is_some()
                    || tf.generated.is_some())
            {
                bad(
                    format!("{mp}.{}", tf.name),
                    "not_null needs required, a pg_default, an identity or a generated expression"
                        .into(),
                );
            }
        }
        // A rule of uniqueness compares the values as they are written. An unconstrained numeric
        // holds 15.0 and 15.00 as two values that the database calls equal, and the unique index
        // of a typed table (D57, not built) is what would say so: until then the rule is refused.
        for f in &stored {
            let Some(u) = &f.unique else { continue };
            for name in std::iter::once(f.name).chain(u.with.iter().copied()) {
                if spec
                    .field(name)
                    .is_some_and(|t| matches!(t.ty, PgType::Numeric))
                {
                    bad(
                        format!("{mp}.{}", f.name),
                        format!(
                            "a uniqueness rule cannot use the unconstrained numeric column {name} yet"
                        ),
                    );
                }
            }
        }
        // Every stored field of the model is a column: a typed model's field set is closed.
        for f in &stored {
            if !spec.fields.iter().any(|t| t.name == f.name) {
                bad(
                    format!("{mp}.{}", f.name),
                    "a stored field of a typed model must be declared in its typed layout".into(),
                );
            }
        }
        if spec.id_default == IdDefault::Uuid && spec.id_type != obop_storage::typed::IdType::Uuid {
            bad(lp, "id_default uuid needs id_type uuid".into());
        }
    }
    v
}

/// Why the field's kind cannot be the column `tf` (the table of D104 Decision 3), if it cannot.
fn kind_problem(
    f: &crate::FieldDef,
    tf: &TypedField,
    spec: &obop_storage::typed::TypedSpec,
) -> Option<String> {
    use crate::FieldKind as K;
    let ok = match (&f.kind, &tf.ty) {
        (K::Text | K::LongText | K::Ref(_), PgType::Text | PgType::Uuid) => true,
        // The kinds of D104 Decision 2: an unconstrained `numeric` column holds a `numeric` field
        // (and no text field: a text field would compare and order it as text), `jsonb` a `json`
        // field and `text[]` a `text_list` field.
        (K::Numeric, PgType::Numeric)
        | (K::Json, PgType::Jsonb)
        | (K::TextList, PgType::TextArray) => true,
        (K::Image(_) | K::File(_), PgType::Text) => true,
        (K::Number | K::Money, PgType::SmallInt | PgType::Integer | PgType::BigInt) => true,
        (K::Date, PgType::Date)
        | (K::Datetime, PgType::Timestamptz)
        | (K::Bool, PgType::Boolean) => true,
        (K::Select(_), PgType::Text) => true,
        (K::Select(options), PgType::Enum(name)) => {
            let labels = spec
                .enums
                .iter()
                .find(|e| &e.name == name)
                .map(|e| e.labels.clone());
            labels.is_some_and(|l| {
                l.len() == options.len() && l.iter().zip(options.iter()).all(|(a, b)| a == b)
            })
        }
        (
            K::Decimal {
                precision, scale, ..
            },
            PgType::NumericPs {
                precision: p,
                scale: s,
            },
        ) => p == precision && s == scale,
        _ => false,
    };
    (!ok).then(|| {
        format!(
            "a {} field cannot be the column type {}",
            f.kind.name(),
            tf.ty.sql()
        )
    })
}

// ---- reads of a module's own typed models (D99 Decision 18) ----------------------------------

/// What is wrong with the reads `module` declares for its own SQL (`NativeModule::sql_reads`), one
/// line each and every line naming the module and the model; empty when the declaration holds.
/// Needs no database. The rules:
///
/// - the model is one of this module's own models, and is on the typed layout: the document layout
///   has no table with columns, so a model that is not typed is refused;
/// - a column is `id` or a stored field of the model with a typed column; a computed field has no
///   column, and `obop_seq` is obop's;
/// - a field is never readable when its class is `secret`, when it has no class (an unclassified
///   field is treated as secret everywhere in obop), or when it is hidden on every screen. **The
///   registry has no sealed kind of field**, so "never sealed" is these three tests and no more:
///   a field that holds a sealed envelope or another opaque secret value, and that is classed
///   `internal` or `none` and not hidden, passes. The author classes such a field `secret`
///   (the guide for customer crates says so);
/// - a field is readable only when it is named in `SqlRead::with_personal` if it is restricted
///   in the command layer, and SQL applies none of that: a field of personal data
///   (`personal_data`, or the class `confidential_hr`, `special_category` or `financial`), or a
///   field with a permission group of its own (a group other than the model's read group, which
///   decides who sees the field in a command). A field that is not restricted is not named there,
///   so the acknowledgement is of exactly the restricted columns;
/// - `id` is a plain column and may stand in either list. The registry has no class for a model's
///   key, so the build cannot tell a key that is a personal identifier (an e-mail address, a
///   number of a person) from one that is not, and does not ask: a module whose key is personal
///   names `id` in `with_personal` (it is accepted there), and a model that can use a generated
///   key (D104 `id_default`) should. The command layer applies no field rule to `id` either:
///   every reader of the model gets it, so there is nothing for a column that is the key to
///   skip; row rules are not applied by SQL for any column.
pub fn read_problems(
    module: &crate::Module,
    reads: &[obop_storage::modread::SqlRead],
) -> Vec<String> {
    use obop_types::DataClass;
    let mut out = Vec::new();
    for r in reads {
        let who = format!(
            "module {}: the read of the model {:?}",
            module.id,
            r.model()
        );
        let Some(model) = module.models.iter().find(|m| m.name == r.model()) else {
            out.push(format!(
                "{who}: {:?} is not a model of this module; a module reads its own models only",
                r.model()
            ));
            continue;
        };
        let Some(TypedDecl(spec)) = &model.ext.typed else {
            out.push(format!(
                "{who}: the model is on the document layout, which has no table with columns of its own; a read needs layout = \"typed\" (D104, ModelDef::with_typed)"
            ));
            continue;
        };
        for (col, personal) in r
            .columns()
            .iter()
            .map(|c| (*c, false))
            .chain(r.personal().iter().map(|c| (*c, true)))
        {
            if col == "id" {
                continue;
            }
            if spec.field(col).is_none() {
                out.push(format!(
                    "{who}: {col:?} is not a column of the model's table: a column is id or a stored field of the typed declaration"
                ));
                continue;
            }
            let Some(f) = model.fields.iter().find(|f| f.name == col) else {
                out.push(format!("{who}: {col:?} is not a field of the model"));
                continue;
            };
            if f.computed.is_some() {
                out.push(format!(
                    "{who}: {col:?} is a computed field, which is not stored and has no column"
                ));
                continue;
            }
            // A stored generated column (D104 `generated`) is a copy of the stored fields its
            // expression reads: it takes the strictest class of them. `lower(pass)` of a secret
            // field is as secret as the field.
            let sources: Vec<&crate::FieldDef> = spec
                .field(col)
                .and_then(|t| t.generated.as_ref())
                .map(|g| {
                    g.reads()
                        .iter()
                        .filter_map(|r| model.fields.iter().find(|x| x.name == r.as_str()))
                        .collect()
                })
                .unwrap_or_default();
            let mut stop = false;
            for src in std::iter::once(f).chain(sources.iter().copied()) {
                let name = if src.name == col {
                    format!("{col:?}")
                } else {
                    format!("{col:?} (generated from {:?})", src.name)
                };
                let class = src.class.unwrap_or(DataClass::Secret);
                if class == DataClass::Secret {
                    out.push(format!(
                        "{who}: {name} is {}: a secret column is never readable in SQL (read it through a command)",
                        if src.class.is_none() {
                            "unclassified, which counts as secret"
                        } else {
                            "of the data class secret"
                        }
                    ));
                    stop = true;
                    break;
                }
                if src.hints.as_ref().is_some_and(|h| h.ui.hidden) {
                    out.push(format!(
                        "{who}: {name} is hidden on every screen, so it may hold a sealed value: a sealed or hidden column is never readable in SQL"
                    ));
                    stop = true;
                    break;
                }
            }
            if stop {
                continue;
            }
            let is_personal = std::iter::once(f)
                .chain(sources.iter().copied())
                .any(|x| x.personal_data || x.class.is_some_and(|c| c.is_sensitive()));
            let own_group = std::iter::once(f)
                .chain(sources.iter().copied())
                .any(|x| x.permission_group != model.read_group);
            if (is_personal || own_group) && !personal {
                let from = if sources.is_empty() {
                    ""
                } else {
                    " (a generated column takes the strictest class of the fields it reads)"
                };
                let why = if is_personal {
                    format!("personal or sensitive data{from}")
                } else {
                    format!(
                        "in the field group {:?}, which is not the model's read group {:?}, so the command layer shows it to fewer (or other) callers than the model's{from}",
                        f.permission_group, model.read_group
                    )
                };
                out.push(format!(
                    "{who}: {col:?} is {why} (SQL applies no row rule, field group or masking): name it in SqlRead::with_personal"
                ));
            }
            if !is_personal && !own_group && personal {
                out.push(format!(
                    "{who}: {col:?} is not personal, sensitive or in a field group of its own: name it in the plain list, so that with_personal names exactly the restricted columns"
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod read_tests {
    use super::read_problems;
    use crate::{FieldDef, ModelDef, Module};
    use obop_storage::modread::SqlRead;
    use obop_storage::typed::{IdDefault, IdType, PgType, TypedField, TypedSpec};
    use obop_types::DataClass;

    fn model(fields: Vec<FieldDef>, typed: bool) -> ModelDef {
        let names: Vec<&'static str> = fields.iter().map(|f| f.name).collect();
        let m = ModelDef {
            name: "item",
            description: "d",
            read_group: "m.user",
            write_group: "m.user",
            access: None,
            fields,
            commands: vec![],
            ext: Default::default(),
        };
        if !typed {
            return m;
        }
        let spec = TypedSpec::new(
            "item",
            IdType::Text,
            IdDefault::None,
            names
                .iter()
                .map(|n| TypedField::new(n, PgType::Text))
                .collect(),
            vec![],
        )
        .unwrap();
        m.with_typed(spec)
    }

    fn f(name: &'static str, class: Option<DataClass>, personal: bool) -> FieldDef {
        let mut f = FieldDef::new(name, "d", DataClass::None, personal, "m.user");
        f.class = class;
        f
    }

    /// A field of its own permission group.
    fn fg(name: &'static str, class: Option<DataClass>, group: &'static str) -> FieldDef {
        let mut f = FieldDef::new(name, "d", DataClass::None, false, group);
        f.class = class;
        f
    }

    /// A list of columns that lives for the whole test run.
    fn cols(v: &[&'static str]) -> &'static [&'static str] {
        Box::leak(v.to_vec().into_boxed_slice())
    }

    fn module(m: ModelDef) -> Module {
        Module {
            id: "m".into(),
            models: vec![m],
            ..Module::default()
        }
    }

    fn fields() -> Vec<FieldDef> {
        vec![
            f("plain", Some(DataClass::None), false),
            f("internal", Some(DataClass::Internal), false),
            f("who", Some(DataClass::Internal), true),
            f("pay", Some(DataClass::Financial), false),
            f("health", Some(DataClass::SpecialCategory), false),
            f("pass", Some(DataClass::Secret), false),
            f("unclassified", None, false),
            f("sealed_body", Some(DataClass::Internal), false).hidden(),
            // A group of its own: the command layer shows it to the admins only.
            fg("hr_note", Some(DataClass::Internal), "m.admin"),
            // Holds an opaque value (an envelope, a token) and is neither hidden nor secret.
            f("opaque", Some(DataClass::Internal), false),
        ]
    }

    #[test]
    fn a_read_that_holds_has_no_problem() {
        let m = module(model(fields(), true));
        let r = SqlRead::new("item", &["id", "plain", "internal"]).with_personal(&["who", "pay"]);
        assert_eq!(read_problems(&m, &[r]), Vec::<String>::new());
    }

    #[test]
    fn a_secret_an_unclassified_and_a_hidden_field_are_never_readable() {
        let m = module(model(fields(), true));
        for (col, why) in [
            ("pass", "of the data class secret"),
            ("unclassified", "unclassified, which counts as secret"),
            ("sealed_body", "hidden on every screen"),
        ] {
            // Not even as a column that is acknowledged as personal.
            for r in [
                SqlRead::new("item", cols(&[col])),
                SqlRead::new("item", &["id"]).with_personal(cols(&[col])),
            ] {
                let p = read_problems(&m, &[r]);
                assert_eq!(p.len(), 1, "{col}: {p:?}");
                assert!(
                    p[0].contains("module m: the read of the model \"item\"") && p[0].contains(why),
                    "{col}: {p:?}"
                );
            }
        }
    }

    #[test]
    fn a_personal_or_sensitive_field_needs_its_own_entry_and_only_such_a_field_may_have_one() {
        let m = module(model(fields(), true));
        for col in ["who", "pay", "health"] {
            let p = read_problems(&m, &[SqlRead::new("item", cols(&[col]))]);
            assert!(
                p.len() == 1
                    && p[0].contains("personal or sensitive data")
                    && p[0].contains("with_personal"),
                "{col}: {p:?}"
            );
            assert!(
                read_problems(
                    &m,
                    &[SqlRead::new("item", &["id"]).with_personal(cols(&[col]))]
                )
                .is_empty()
            );
        }
        // A field that is not restricted may not be named there, so that `with_personal` names
        // the restricted columns and no other (`id` is plain and may stand in either list: see
        // the test of the key column).
        let p = read_problems(
            &m,
            &[SqlRead::new("item", &["id"]).with_personal(&["plain", "internal"])],
        );
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(
            p.iter()
                .all(|x| x.contains("is not personal, sensitive or in a field group of its own")),
            "{p:?}"
        );
    }

    #[test]
    fn a_field_with_a_permission_group_of_its_own_needs_the_acknowledgement_a_personal_field_needs()
    {
        let m = module(model(fields(), true));
        // In the plain list: refused, naming both groups.
        let p = read_problems(&m, &[SqlRead::new("item", &["hr_note"])]);
        assert!(
            p.len() == 1
                && p[0].contains("\"hr_note\" is in the field group \"m.admin\"")
                && p[0].contains("not the model's read group \"m.user\"")
                && p[0].contains("SQL applies no row rule, field group or masking")
                && p[0].contains("SqlRead::with_personal"),
            "{p:?}"
        );
        // Named apart: accepted.
        assert!(
            read_problems(
                &m,
                &[SqlRead::new("item", &["id"]).with_personal(&["hr_note"])]
            )
            .is_empty()
        );
        // A field in the model's own group is not restricted by one, and stays plain.
        assert!(read_problems(&m, &[SqlRead::new("item", &["plain"])]).is_empty());
    }

    #[test]
    fn the_key_column_is_plain_and_may_stand_in_either_list_and_the_build_does_not_ask_about_it() {
        let m = module(model(fields(), true));
        // The registry has no class for a model's key: the build cannot tell a personal
        // identifier from another, and `id` passes in the plain list as before.
        assert!(read_problems(&m, &[SqlRead::new("item", &["id", "plain"])]).is_empty());
        // An author whose key is personal (an e-mail address) says so, and it is accepted.
        assert!(
            read_problems(
                &m,
                &[SqlRead::new("item", &["plain"]).with_personal(&["id"])]
            )
            .is_empty()
        );
        // The guide says both.
        let guide = include_str!("../../../../../docs/CUSTOMER-BUILDS.md");
        assert!(
            guide.contains("the registry has no class for a model's key")
                && guide.contains("name `id` in `with_personal`"),
            "the guide for customer crates must say what to do with a personal key"
        );
    }

    #[test]
    fn an_opaque_value_in_a_field_that_is_neither_hidden_nor_secret_is_accepted_and_the_guide_says_to_class_it_secret()
     {
        let m = module(model(fields(), true));
        // The registry has no sealed kind of field. What is checked is the class (secret, or none,
        // which counts as secret) and `hidden`; a field that holds an envelope and is classed
        // `internal` and shown on a screen passes, and SQL reads the envelope as it is stored.
        assert!(read_problems(&m, &[SqlRead::new("item", &["opaque"])]).is_empty());
        // So the author is told to class such a field `secret`, in the guide and in the record.
        let guide = include_str!("../../../../../docs/CUSTOMER-BUILDS.md");
        assert!(
            guide.contains("The registry has no sealed kind of field")
                && guide.contains("class such a field `secret`"),
            "the guide for customer crates must tell the author to class an opaque field secret"
        );
        let record = include_str!("../../../../../docs/DECISIONS.md");
        assert!(
            record.contains("The registry has no sealed kind of field")
                && record.contains("secret class, unclassified, or hidden on every screen"),
            "the record must say what the check is"
        );
        // Classed secret, it is refused.
        let mut sealed = fields();
        sealed.push(f("opaque_secret", Some(DataClass::Secret), false));
        let m = module(model(sealed, true));
        assert_eq!(
            read_problems(&m, &[SqlRead::new("item", &["opaque_secret"])]).len(),
            1
        );
    }

    #[test]
    fn a_model_that_is_not_typed_or_not_the_modules_or_a_column_that_is_not_stored_is_refused() {
        let doc = module(model(fields(), false));
        let p = read_problems(&doc, &[SqlRead::new("item", &["id"])]);
        assert!(
            p.len() == 1
                && p[0].contains(
                    "module m: the read of the model \"item\": the model is on the document layout"
                ),
            "{p:?}"
        );
        let m = module(model(fields(), true));
        let p = read_problems(&m, &[SqlRead::new("other", &["id"])]);
        assert!(p[0].contains("is not a model of this module"), "{p:?}");
        let p = read_problems(&m, &[SqlRead::new("item", &["nope", "obop_seq"])]);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(
            p.iter()
                .all(|x| x.contains("is not a column of the model's table"))
        );
    }
    /// A typed model whose stored fields are text, with `generated` as (name, expression) pairs
    /// for the columns that PostgreSQL computes.
    fn generated_model(fields: Vec<FieldDef>, generated: &[(&str, &str)]) -> ModelDef {
        use obop_storage::typed::Gen;
        let cols = fields
            .iter()
            .map(|f| {
                let mut t = TypedField::new(f.name, PgType::Text);
                if let Some((_, e)) = generated.iter().find(|(n, _)| *n == f.name) {
                    t.generated = Some(Gen::parse(e).unwrap());
                }
                t
            })
            .collect();
        let spec = TypedSpec::new("item", IdType::Text, IdDefault::None, cols, vec![]).unwrap();
        ModelDef {
            name: "item",
            description: "d",
            read_group: "m.user",
            write_group: "m.user",
            access: None,
            fields,
            commands: vec![],
            ext: Default::default(),
        }
        .with_typed(spec)
    }

    #[test]
    fn a_generated_column_takes_the_strictest_class_of_the_fields_it_reads() {
        // `pass_lc` is classed plain and is `lower(pass)` of a secret field: it is as secret as the
        // field (round 5: it passed as plain).
        let m = module(generated_model(
            vec![
                f("pass", Some(DataClass::Secret), false),
                f("pass_lc", Some(DataClass::None), false),
                f("name", Some(DataClass::None), false),
                f("name_lc", Some(DataClass::None), false),
                f("who", Some(DataClass::Internal), true),
                f("who_lc", Some(DataClass::None), false),
                f("hr", Some(DataClass::Internal), false),
            ],
            &[
                ("pass_lc", "lower(pass)"),
                ("name_lc", "lower(name)"),
                ("who_lc", "lower(who)"),
            ],
        ));
        let p = read_problems(&m, &[SqlRead::new("item", &["pass_lc"])]);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(
            p[0].contains("generated from \"pass\"") && p[0].contains("secret"),
            "{p:?}"
        );
        // Generated from a plain field, it is plain.
        assert_eq!(
            read_problems(&m, &[SqlRead::new("item", &["name_lc"])]),
            Vec::<String>::new()
        );
        // Generated from a personal field, it is named with the personal columns, and only there.
        let p = read_problems(&m, &[SqlRead::new("item", &["who_lc"])]);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(
            p[0].contains("with_personal") && p[0].contains("strictest class"),
            "{p:?}"
        );
        assert_eq!(
            read_problems(
                &m,
                &[SqlRead::new("item", &["id"]).with_personal(&["who_lc"])]
            ),
            Vec::<String>::new()
        );
    }
}
