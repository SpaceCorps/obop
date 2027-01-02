//! Layer 3 registry: model, field and command metadata, and the D41 install gate.

use obop_types::DataClass;
pub use obop_values::Round;
use obop_values::{MAX_PRECISION, MAX_SCALE};
use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

pub mod customer;
pub mod expr;
pub mod ext;
pub mod guard;
pub mod index;
pub mod labels;
pub mod limits;
pub mod model_rules;
pub mod rules;
pub mod template;
pub mod ui;
pub use ext::{
    CondOp, Exit, Guard, History, IndexCond, IndexDef, IndexKind, LockDate, ModelExt, StateSet,
    TypedDecl,
};
pub use labels::Translations;
pub use limits::{
    Bound, Breach, DEFAULT_LONGTEXT_MAX, DEFAULT_TEXT_MAX, LONGTEXT_MAX_CAP, Limits, Pattern,
    TEXT_MAX_CAP, char_count, limits_note,
};
pub use model_rules::{Applies, ModelRule, NoOverlap};
pub use rules::{
    Access, Assertion, Computed, Effect, EffectKind, Lit, Locator, Reset, SeqFormat, SequenceSpec,
    ShowsOption, ShowsWhen, Src, Target, Unique,
};
pub use ui::{
    ActionUi, ChildDecl, DefaultLit, DefaultSpec, FieldHints, FieldUi, Filter, ModelUi, ModuleUi,
};

/// Registry metadata uses `&'static str`. Modules installed at runtime build their names from
/// manifests, so those strings are interned: each distinct string is leaked once, which bounds
/// the cost at the number of distinct names ever installed.
pub fn intern(s: &str) -> &'static str {
    static POOL: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut pool = POOL.get_or_init(Default::default).lock().unwrap();
    if let Some(found) = pool.get(s) {
        return found;
    }
    let leaked: &'static str = Box::leak(s.to_owned().into_boxed_str());
    pool.insert(leaked);
    leaked
}

/// The type of a field (D47). Serialised lowercase (`FieldKind::name`) in manifests and in
/// `/api/meta`. Cheap to clone: options are shared, the target model name is interned.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FieldKind {
    /// JSON string.
    #[default]
    Text,
    /// JSON string, multi-line.
    LongText,
    /// JSON integer.
    Number,
    /// JSON integer in minor currency units, never a float.
    Money,
    /// JSON string `YYYY-MM-DD`, a real calendar date.
    Date,
    /// JSON boolean.
    Bool,
    /// JSON string, one of the options (in status order for a `state` field).
    Select(Arc<[&'static str]>),
    /// JSON string: the id of an existing record of the named model.
    Ref(&'static str),
    /// JSON string: the id (64 lowercase hex characters, the SHA-256) of a stored image blob
    /// (D60). The number is the largest accepted upload in bytes; 0 means the default.
    Image(u32),
    /// As `Image`, for a document kept byte for byte and served as a download.
    File(u32),
    /// JSON string: an exact decimal in its canonical form, always exactly `scale` fractional
    /// digits (`"12.3400"`), never a JSON number (D72). `precision` (at most 38) counts all
    /// digits, `scale` (0 to 12) those after the point. `round` is the import path's rounding
    /// mode for input with too many fractional digits; without it such input is an error. In a
    /// computed field it is the rounding of the result (default `half_even`).
    Decimal {
        precision: u8,
        scale: u8,
        round: Option<Round>,
    },
    /// JSON string: an instant with microsecond precision, always UTC, always
    /// `YYYY-MM-DDTHH:MM:SS.ffffffZ` (D72).
    Datetime,
    /// JSON string: PostgreSQL's unconstrained `numeric`, each value keeping its own scale
    /// (`"1.50"` stays `"1.50"`, `"1e2"` is `"100"`), `NaN`, `Infinity` and `-Infinity` included
    /// (D104 Decision 2, the kind `numeric`). It compares and orders as a number.
    Numeric,
    /// Any JSON value, stored as `jsonb` holds it (D104 Decision 2, the kind `json`). It has no
    /// sort key: a filter, an order or a group on it is refused.
    Json,
    /// JSON array of strings and nulls, kept in their order, as a PostgreSQL `text[]` holds them
    /// (D104 Decision 2, the kind `text_list`). It has no sort key.
    TextList,
}

impl FieldKind {
    /// The lowercase name used in manifests and `/api/meta`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::LongText => "longtext",
            Self::Number => "number",
            Self::Money => "money",
            Self::Date => "date",
            Self::Bool => "bool",
            Self::Select(_) => "select",
            Self::Ref(_) => "ref",
            Self::Image(_) => "image",
            Self::File(_) => "file",
            Self::Decimal { .. } => "decimal",
            Self::Datetime => "datetime",
            Self::Numeric => "numeric",
            Self::Json => "json",
            Self::TextList => "text_list",
        }
    }

    /// Whether a JSON `null` written to a field of this kind is a value of its own and not the
    /// empty value: only in the kind `json`, as `jsonb` keeps `'null'` apart from SQL NULL (D104
    /// Decision 2, OR-47 (a)). In a field of every other kind a null and an absent key are one
    /// value. A required field of a kind that keeps a null counts a null as set (OR-47, the
    /// ruling of 2026-12-04); an absent key is still missing.
    pub fn keeps_json_null(&self) -> bool {
        matches!(self, Self::Json)
    }

    /// A `decimal` of this shape; `None` when the precision or scale is out of range.
    pub fn decimal(precision: u8, scale: u8, round: Option<Round>) -> Option<Self> {
        ((1..=MAX_PRECISION).contains(&precision) && scale <= MAX_SCALE && scale <= precision)
            .then_some(Self::Decimal {
                precision,
                scale,
                round,
            })
    }

    /// `(precision, scale, round)` of a `decimal`.
    pub fn decimal_shape(&self) -> Option<(u8, u8, Option<Round>)> {
        match self {
            Self::Decimal {
                precision,
                scale,
                round,
            } => Some((*precision, *scale, *round)),
            _ => None,
        }
    }

    /// Whether `name` is one of the kind names.
    pub fn is_known(name: &str) -> bool {
        matches!(
            name,
            "text"
                | "longtext"
                | "number"
                | "money"
                | "date"
                | "bool"
                | "select"
                | "ref"
                | "image"
                | "file"
                | "decimal"
                | "datetime"
                | "numeric"
                | "json"
                | "text_list"
        )
    }

    /// The options of a `select`, empty for every other kind.
    pub fn options(&self) -> &[&'static str] {
        match self {
            Self::Select(o) => o,
            _ => &[],
        }
    }

    /// The target model of a `ref`.
    pub fn target(&self) -> Option<&'static str> {
        match self {
            Self::Ref(t) => Some(t),
            _ => None,
        }
    }

    /// What a valid value is, for "`model.field` must be ..." messages.
    pub fn describe(&self) -> String {
        match self {
            Self::Text | Self::LongText => "a string".into(),
            Self::Number => "an integer".into(),
            Self::Money => "an integer in minor currency units".into(),
            Self::Date => "a real calendar date as YYYY-MM-DD".into(),
            Self::Bool => "true or false".into(),
            Self::Select(o) => format!("one of: {}", o.join(", ")),
            Self::Ref(t) => format!("the id of an existing {t} record"),
            Self::Image(_) => "the id of an uploaded image (upload it with POST /api/blobs)".into(),
            Self::File(_) => "the id of an uploaded file (upload it with POST /api/blobs)".into(),
            Self::Decimal {
                precision, scale, ..
            } => {
                let example = obop_values::decimal::example(*precision, *scale);
                format!(
                    "a decimal number written as a string such as \"{example}\" (at most {precision} digits, {scale} after the point; not a JSON number)"
                )
            }
            Self::Datetime => {
                "an RFC 3339 instant with an offset or Z such as 2026-03-29T01:30:00Z".into()
            }
            Self::Numeric => {
                "a number written as a string such as \"1.50\" (any scale, or NaN, Infinity or -Infinity; not a JSON number)".into()
            }
            Self::Json => "any JSON value".into(),
            Self::TextList => "a list of strings, each of which may be null".into(),
        }
    }

    /// The regular expression for the text of a decimal of this shape (OpenAPI `pattern`):
    /// digits that fit the precision, then up to `scale` fractional digits. Responses always
    /// carry exactly `scale` of them.
    pub fn decimal_pattern(&self) -> Option<String> {
        let (precision, scale, _) = self.decimal_shape()?;
        Some(obop_values::decimal::pattern(precision, scale))
    }

    /// The largest upload in bytes this field accepts (`image` and `file` only): the field's own
    /// limit, else 5 MiB for an image and 25 MiB for a file, never more than 64 MiB.
    pub fn max_bytes(&self) -> Option<usize> {
        let cap = |n: u32, default: usize| {
            if n == 0 {
                default
            } else {
                (n as usize).min(64 * 1024 * 1024)
            }
        };
        match self {
            Self::Image(n) => Some(cap(*n, 5 * 1024 * 1024)),
            Self::File(n) => Some(cap(*n, 25 * 1024 * 1024)),
            _ => None,
        }
    }

    /// Whether the field holds a blob id.
    pub fn is_blob(&self) -> bool {
        matches!(self, Self::Image(_) | Self::File(_))
    }
}

/// Whether `s` is a real calendar date written `YYYY-MM-DD` (leap years included).
pub fn is_valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| -> Option<u32> {
        let part = s.get(r)?;
        if part.bytes().all(|c| c.is_ascii_digit()) {
            part.parse().ok()
        } else {
            None
        }
    };
    let (Some(y), Some(m), Some(d)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    y >= 1 && (1..=days).contains(&d)
}

#[derive(Debug, Clone)]
pub struct FieldDef {
    pub name: &'static str,
    pub description: &'static str,
    pub class: Option<DataClass>,
    pub permission_group: &'static str,
    pub personal_data: bool,
    pub kind: FieldKind,
    pub required: bool,
    /// Computed on read from the record and its children; never stored or written (D57).
    pub computed: Option<Arc<Computed>>,
    /// No two records may share this value (D57).
    pub unique: Option<Unique>,
    /// Numbered by the system (D57).
    pub sequence: Option<Arc<SequenceSpec>>,
    /// A text field whose value is shown with the label of the option it equals in a select
    /// field (D52 amendment). Display only.
    pub shows_option: Option<Arc<ShowsOption>>,
    /// Length and range limits (D90); `None`: none declared (a text field still has the default
    /// length, see [`FieldDef::effective_max_length`]).
    pub limits: Option<Arc<Limits>>,
    /// UI hints and the rules that come with them (D95): `default`, `fill_from`, `readonly`,
    /// `ref_filter` and `[model.field.ui]`; `None`: none declared.
    pub hints: Option<Arc<FieldHints>>,
}

#[derive(Debug, Clone)]
pub struct CommandDef {
    pub name: &'static str,
    pub description: &'static str,
    pub permission_group: &'static str,
    /// Agents may only propose this command; a human approves it (D18, D42). Posting, paying
    /// and destructive commands set this.
    pub needs_approval: bool,
    /// Exposed through generated REST, MCP and CLI (D41: all or none, so this is not optional).
    pub surfaces: Surfaces,
    /// Set when the command is a state transition (D48): it moves a `select` field to a new
    /// value. The field is then governed: generic `create` and `update` may not set it freely.
    pub transition: Option<Transition>,
    /// What the action does besides moving the state, in the same operation (D56).
    pub effects: Vec<Effect>,
    /// Conditions that must hold before the action runs (D56).
    pub asserts: Vec<Assertion>,
    /// `[model.action.ui]` (D95): how the interface offers the action, the fields its input may
    /// carry (`needs`) and who may not run it (`not_by`); `None`: none declared.
    pub ui: Option<Arc<ActionUi>>,
    /// The command is about the model as a whole and takes no record id (docs/ISSUES.md U66):
    /// the record panel leaves it out and a list offers it instead (`whole_model` in `/api/meta`).
    pub whole_model: bool,
}

/// A declared state transition: set `field` to `to`, only when it currently equals `from` (if
/// given). Part of the registry metadata so every surface and the generic commands agree on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    pub field: &'static str,
    pub from: Option<&'static str>,
    pub to: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surfaces {
    pub rest: bool,
    pub mcp: bool,
    pub cli: bool,
}

impl CommandDef {
    pub fn new(
        name: &'static str,
        description: &'static str,
        permission_group: &'static str,
    ) -> Self {
        Self {
            name,
            description,
            permission_group,
            needs_approval: false,
            surfaces: Surfaces::ALL,
            transition: None,
            effects: Vec::new(),
            asserts: Vec::new(),
            ui: None,
            whole_model: false,
        }
    }

    /// Declare the command a transition of `field` (strings are interned, so literals and
    /// manifest text both work).
    pub fn transition(mut self, field: &str, from: Option<&str>, to: &str) -> Self {
        self.transition = Some(Transition {
            field: intern(field),
            from: from.map(intern),
            to: intern(to),
        });
        self
    }

    /// A command of the model as a whole, which takes no record id (see `whole_model`).
    pub fn of_model(mut self) -> Self {
        self.whole_model = true;
        self
    }

    pub fn approval(mut self) -> Self {
        self.needs_approval = true;
        self
    }
}

impl FieldDef {
    pub fn new(
        name: &'static str,
        description: &'static str,
        class: DataClass,
        personal_data: bool,
        permission_group: &'static str,
    ) -> Self {
        Self {
            name,
            description,
            class: Some(class),
            permission_group,
            personal_data,
            kind: FieldKind::Text,
            required: false,
            computed: None,
            unique: None,
            sequence: None,
            shows_option: None,
            limits: None,
            hints: None,
        }
    }

    pub fn kind(mut self, kind: FieldKind) -> Self {
        self.kind = kind;
        self
    }

    /// A `select` with these options (interned, so literals and manifest strings both work).
    pub fn select(self, options: &[&str]) -> Self {
        let o: Vec<&'static str> = options.iter().map(|x| intern(x)).collect();
        self.kind(FieldKind::Select(o.into()))
    }

    /// A `ref` to records of `model`.
    pub fn reference(self, model: &str) -> Self {
        self.kind(FieldKind::Ref(intern(model)))
    }

    /// An exact `decimal` of `precision` digits, `scale` of them after the point (D72).
    pub fn decimal(self, precision: u8, scale: u8) -> Self {
        self.kind(FieldKind::Decimal {
            precision,
            scale,
            round: None,
        })
    }

    /// A `decimal` whose import path rounds extra fractional digits with `round`, and whose
    /// computed value (if any) is rounded the same way.
    pub fn decimal_rounded(self, precision: u8, scale: u8, round: Round) -> Self {
        self.kind(FieldKind::Decimal {
            precision,
            scale,
            round: Some(round),
        })
    }

    /// An instant with microsecond precision (D72).
    pub fn datetime(self) -> Self {
        self.kind(FieldKind::Datetime)
    }

    pub fn required(mut self) -> Self {
        self.required = true;
        self
    }
}

impl Surfaces {
    pub const ALL: Self = Self {
        rest: true,
        mcp: true,
        cli: true,
    };

    fn is_all_or_none(self) -> bool {
        (self.rest && self.mcp && self.cli) || !(self.rest || self.mcp || self.cli)
    }
}

#[derive(Debug, Clone)]
pub struct ModelDef {
    pub name: &'static str,
    pub description: &'static str,
    /// Group that may call the generated `get` and `list` commands.
    pub read_group: &'static str,
    /// Group that may call the generated `create` and `update` commands.
    pub write_group: &'static str,
    pub fields: Vec<FieldDef>,
    /// Custom commands beyond the generated CRUD set.
    pub commands: Vec<CommandDef>,
    /// Row-level access rules (D58); none: the groups decide alone.
    pub access: Option<Access>,
    /// Record history, declared indexes and the immutability guard; `Default::default()` for a
    /// model that declares none of them. New per-model settings of that kind go into `ModelExt`,
    /// not into this struct, so that no `ModelDef` literal changes again.
    pub ext: ModelExt,
}

impl ModelDef {
    /// Generated `get`, `list`, `search`, `create`, `bulk_create`, `update` and `delete` (and
    /// `history` for a model whose history is on, see [`ModelDef::history_on`]), followed by the
    /// custom commands. The REST, MCP and CLI surfaces are derived from this list (D29, D41, D49).
    pub fn all_commands(&self) -> Vec<CommandDef> {
        if self.ext.commands_only {
            return self.commands.clone();
        }
        let crud = CommandDef::new;
        let create = crud("create", "Create a record", self.write_group);
        // Creating many at once needs exactly the approval that creating one needs (D70).
        let mut bulk = crud(
            "bulk_create",
            "Create many records in one call (at most 1000): rows as a list of objects, or csv text with field names as headers. Every row gets the checks of create. All or nothing by default; mode partial keeps the good rows and reports the bad ones; dry_run checks without writing; idempotency_key makes a retried call return the first answer; source {system, table, ids} (one source id per row) records where each row came from, so a row that was imported before is reported as already_imported with its record id and not created again (on_existing error refuses it instead)",
            self.write_group,
        );
        bulk.needs_approval = create.needs_approval;
        // Writing many records by key or by id (D103). An upsert may update, so it needs the
        // approval that either `create` or `update` needs; a bulk delete needs the approval of
        // `delete`, which an agent never has (it only proposes).
        let update = crud("update", "Update fields of a record", self.write_group);
        let mut upsert = crud(
            "bulk_upsert",
            "Create or update many records in one call (at most 1000), by id or by a declared unique key: rows as a list of objects, or csv text with field names as headers. key is id (the default: each row names a record that exists, and an unknown id is refused) or a list of field names that is one of the model's unique rules (a row whose key is stored is updated, any other row is created). Every row gets the checks of create or update and the guards of those commands. A row that changes nothing is counted as unchanged and writes no history and no audit entry. All or nothing by default; mode partial keeps the good rows and reports the bad ones; dry_run checks without writing; idempotency_key makes a retried call return the first answer",
            self.write_group,
        );
        upsert.needs_approval = create.needs_approval || update.needs_approval;
        let bulk_delete = crud(
            "bulk_delete",
            "Delete many records in one call (at most 1000), by ids or by a declared unique key (key and rows). Every record gets the checks and guards of delete (a record that is referred to, frozen or numbered gaplessly is refused); a record that does not exist, or that you may not see, is counted as missing. All or nothing by default; mode partial keeps the good rows; dry_run checks without writing; idempotency_key makes a retried call return the first answer. Agents only propose this call",
            self.write_group,
        )
        .approval();
        let mut v = vec![
            crud("get", "Read one record by id", self.read_group),
            crud(
                "list",
                "List records; optional filter, order, limit and offset",
                self.read_group,
            ),
            crud(
                "search",
                "Like list, but returns {rows, total} with the count before limit and offset",
                self.read_group,
            ),
            create,
            bulk,
            update,
            crud(
                "delete",
                "Delete a record that no other record refers to",
                self.write_group,
            )
            .approval(),
        ];
        // An installed package that has an action of one of these names keeps it, and so has no
        // generated command of that name (as for `history`).
        if !self.commands.iter().any(|c| c.name == "bulk_upsert") {
            v.push(upsert);
        }
        if !self.commands.iter().any(|c| c.name == "bulk_delete") {
            v.push(bulk_delete);
        }
        if self.history_on() {
            v.push(crud(
                "history",
                "Read the change history of one record, newest first: who changed what and when (id, limit up to 200, after)",
                self.read_group,
            ));
        }
        v.extend(self.commands.iter().cloned());
        v
    }

    /// Whether the platform keeps the change history of this model and so offers the generated
    /// command `history`: the command layer has switched it on (`ext.history.enabled`; none does
    /// yet), the package did not turn it off, and the model has no action of its own called
    /// `history` (a package installed before the name was taken keeps its action, and so has no
    /// generated command of that name).
    pub fn history_on(&self) -> bool {
        !self.ext.commands_only
            && self.ext.history.enabled
            && self.ext.history.off_reason.is_none()
            && !self.commands.iter().any(|c| c.name == "history")
    }

    /// Whether `name` is a command the platform generates for this model: one of
    /// [`GENERATED_COMMANDS`], except `history` on a model that declares an action of that name
    /// itself (see [`ModelDef::history_on`]), which is that action.
    pub fn is_generated_command(&self, name: &str) -> bool {
        !self.ext.commands_only
            && GENERATED_COMMANDS.contains(&name)
            && !(LATER_GENERATED.contains(&name) && self.commands.iter().any(|c| c.name == name))
    }

    /// This model with the typed layout of D104: a table of its own on PostgreSQL, and the write
    /// contract of its columns on every backend. The spec's model is this model, and each of its
    /// fields is a stored field of this one (the install gate says otherwise).
    pub fn with_typed(mut self, spec: obop_storage::typed::TypedSpec) -> ModelDef {
        self.ext.typed = Some(ext::TypedDecl(std::sync::Arc::new(spec)));
        self
    }

    /// This definition with the [`system_defs`] appended (the fields the platform adds to every
    /// tracked model, read by the model's read group), and `ext.system_fields` set. Doing it
    /// again changes nothing. A model that declares one of the names itself (a module installed
    /// before the names were reserved) is returned as it is: its field stays its own.
    pub fn with_system_fields(&self) -> ModelDef {
        let mut def = self.clone();
        if def.ext.system_fields || self.fields.iter().any(|f| is_system_name(f.name)) {
            return def;
        }
        def.fields.extend(system_defs(self.read_group));
        def.ext.system_fields = true;
        def
    }

    /// The transitions declared by this model's commands, with the command that runs each.
    pub fn transitions(&self) -> impl Iterator<Item = (&CommandDef, Transition)> {
        self.commands
            .iter()
            .filter_map(|c| c.transition.map(|t| (c, t)))
    }

    /// Fields that are the target of at least one declared transition (D48).
    pub fn governed_fields(&self) -> Vec<&'static str> {
        let mut v: Vec<&'static str> = self.transitions().map(|(_, t)| t.field).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

/// Command names the platform generates; a custom command cannot use them. `history` is one of
/// them (D75), but a model has it only when its history is on (`ModelDef::history_on`).
pub const GENERATED_COMMANDS: [&str; 10] = [
    "get",
    "list",
    "search",
    "create",
    "bulk_create",
    "update",
    "delete",
    "bulk_upsert",
    "bulk_delete",
    "history",
];

/// The generated names that were taken after packages could already have used them for an action
/// of their own: `history` (D75), `bulk_upsert` and `bulk_delete` (D103). The install gate refuses
/// the name for a new package or version; a package that is installed already keeps its action,
/// and its model then has no generated command of that name.
pub const LATER_GENERATED: [&str; 3] = ["history", "bulk_upsert", "bulk_delete"];

/// Record keys the platform sets itself on every tracked record (D75), in storage order. The
/// install gate refuses a field of this name (see [`RESERVED_FIELDS`]).
pub const SYSTEM_FIELDS: [&str; 6] = [
    "created_at",
    "updated_at",
    "created_by",
    "updated_by",
    "row_version",
    "sys_backfilled",
];

/// Names a field cannot take (the install gate refuses them, with [`rename_hint`]): the system
/// fields, the record id and `if_version`, the optimistic-lock input of `update`.
pub const RESERVED_FIELDS: [&str; 8] = [
    "created_at",
    "updated_at",
    "created_by",
    "updated_by",
    "row_version",
    "sys_backfilled",
    "id",
    "if_version",
];

/// Model names the platform keeps for its own records (D75, D76, D77, D78); the install gate
/// refuses a model of this name.
pub const RESERVED_MODELS: [&str; 5] = [
    "record_change",
    "storage_event",
    "storage_index",
    "data_guard",
    // The devices of mobile apps (the D64 amendment), a built-in model of the Customize module.
    "device",
];

/// The tables the program's own crates read and write by name: the accounts and their sessions
/// (`auth_user`, `auth_token`, `auth_mfa_token`, `auth_passkey`, the single sign-on records), the
/// OAuth grants, the package records, the migration ledger, the backups, the sealed keys and the
/// pseudonym, origin and external-id tables of the connectors, the counters of the document
/// sequences (`sequence_counter`), the log of security events and the rest. The tables of the
/// forum, the status page and the control plane (`community_*`, `status_*`, `platform_*`) are on it
/// too: they live in the database of the control plane, not in an instance's, but the program names
/// them, and an instance has no use for a package that declares one.
///
/// A table is named by a model, and the generated commands of a model reach the table of that
/// name. A package that declared a model of one of these names (the manifest rule lets the package
/// `auth` declare `auth_user`) would get create, update, delete, list and search over it: the
/// password hashes, the bearer tokens, the record of the packages themselves. The installer
/// reserves these names beside [`RESERVED_MODELS`] and the models of the built-in modules, so no
/// package is installed, upgraded, rolled back or loaded with one. The list does not depend on
/// what the dispatcher had registered when the installer was made. The models of the built-in
/// modules (the branding among them) are not in it: the installer refuses those because their
/// module owns them. Nor are the models of bundled packages that the program also spells (the shop's
/// orders, the signing requests): the package owns them while it is installed, and they are
/// a gap that `internal_tables_scan_tests` lists in `BUNDLED_MODELS` and that docs/ISSUES.md N17
/// keeps open (the list is not proven complete).
///
/// The binary's `internal_tables_scan_tests` reads the code of every crate and fails when it finds
/// the name of a table that is on no list, so a table added to the program in a way it can read is
/// added here, or the build fails; `recorded_tables_tests` does the same for the models the real
/// `App` asks the storage for while it runs a few flows (`Flaky::models_asked`), which reach only
/// some of these tables. Neither sees a name built at run time, and N17 lists the other gaps.
/// (`obop_record` and `obop_record_change` are the SQL tables of the SQLite and PostgreSQL stores:
/// not models, listed because the name is the program's.)
pub const INTERNAL_TABLES: [&str; 72] = [
    "auth_external",
    "auth_mfa_token",
    "auth_passkey",
    "auth_service",
    "auth_sso_google_link",
    "auth_sso_grant",
    "auth_sso_link",
    "auth_sso_provider",
    "auth_token",
    "auth_user",
    "bank_matching",
    "bulk_idempotency",
    "calendar_meeting",
    "calendar_preferences",
    "community_audit",
    "community_category",
    "community_member",
    "community_post",
    "community_probe",
    "community_session",
    "community_thread",
    "connector_dead",
    "connector_extmap",
    "connector_job",
    "connector_key",
    "connector_oauth_state",
    "connector_origin",
    "connector_personal_google",
    "connector_pseudonym",
    "connector_pseudonym_key",
    "connector_seen",
    "connector_vault",
    "import_map",
    "invoice_credit",
    "invoice_posting",
    "oas_import_map",
    "oas_import_run",
    "oas_invoice_original",
    "oauth_client",
    "oauth_grant",
    "oauth_refresh",
    "obop_ai_vault",
    "obop_backup",
    "obop_blob",
    "obop_drill_probe",
    "obop_fake_payment",
    "obop_file_storage",
    "obop_meta",
    "obop_migration",
    "obop_migration_plan",
    "obop_package",
    "obop_record",
    "obop_record_change",
    "obop_restore_drill",
    "obop_setting",
    "obop_storage_attestation",
    "obop_update",
    "platform_account_end",
    "platform_instance",
    "platform_meta",
    "platform_release",
    "platform_update_token",
    "security_event",
    "sequence_counter",
    "sie_exchange",
    "status_day",
    "status_incident",
    "status_maint",
    "status_probe_api",
    "status_recent",
    "time_billing",
    "vat_computation",
];

/// The built-in model of a reserved name, by the module that owns it: the one place a reserved
/// name is allowed (the `platform` module declares `device` itself).
pub const OWNED_RESERVED: [(&str, &str); 1] = [("platform", "device")];

/// Whether `name` is one of the [`SYSTEM_FIELDS`].
pub fn is_system_name(name: &str) -> bool {
    SYSTEM_FIELDS.contains(&name)
}

/// A name a package can use instead of a reserved field name, for the message of the gate.
/// Empty for a name that is not reserved.
pub fn rename_hint(name: &str) -> &'static str {
    match name {
        "created_at" => "recorded_at",
        "updated_at" => "modified_at",
        "created_by" => "author",
        "updated_by" => "last_editor",
        "row_version" => "revision",
        "sys_backfilled" => "estimated",
        "if_version" => "expected_version",
        "id" => "reference",
        // Not a field: the name to use for an action that would be called `history`.
        "history" => "show_history",
        "bulk_upsert" => "upsert_many",
        "bulk_delete" => "delete_many",
        _ => "",
    }
}

/// What a generated command of [`LATER_GENERATED`] does, for the refusal of an action of that name.
pub fn generated_what(name: &str) -> &'static str {
    match name {
        "history" => "it reads the change history of a record",
        "bulk_upsert" => "it creates or updates many records in one call",
        "bulk_delete" => "it deletes many records in one call",
        _ => "",
    }
}

/// The definitions of the [`SYSTEM_FIELDS`], in that order, for a model whose read group is
/// `read_group`: every one is read-only for everybody and is read by the holders of that group.
/// The timestamps are `Text` for now, holding `YYYY-MM-DDTHH:MM:SS.ffffffZ` (the canonical text of
/// a `datetime` sorts as the instant it names, so filter and order already work); they become
/// `Datetime` when the query pushdown (D76) knows that kind for them.
pub fn system_defs(read_group: &'static str) -> Vec<FieldDef> {
    let at =
        |name, description| FieldDef::new(name, description, DataClass::None, false, read_group);
    let who =
        |name, description| FieldDef::new(name, description, DataClass::Internal, true, read_group);
    vec![
        at("created_at", "When the record was created (set by the system)"),
        at("updated_at", "When the record last changed (set by the system)"),
        who(
            "created_by",
            "Who created the record: a login, or system:internal, public:anonymous or connector:<id>",
        ),
        who("updated_by", "Who changed the record last (same values as created_by)"),
        at(
            "row_version",
            "Counts the changes of the record, starting at 1; send it back as if_version to refuse a change made on an older state",
        )
        .kind(FieldKind::Number),
        at(
            "sys_backfilled",
            "True when created_at is an estimate because the record is older than the change tracking",
        )
        .kind(FieldKind::Bool),
    ]
}

/// Most rows one `bulk_create` call takes (D70).
pub const MAX_BULK_ROWS: usize = 1000;

#[derive(Debug, Clone, Default)]
pub struct Module {
    pub id: String,
    /// Name shown in the app launcher.
    pub name: String,
    /// What the module does, in English (empty for modules that declare none).
    pub description: String,
    pub models: Vec<ModelDef>,
    /// Network destinations the module declares in `obop.toml` (D41).
    pub network_destinations: Vec<String>,
    /// Names and descriptions in other languages (D52). English stays the source.
    pub translations: Arc<Translations>,
    /// Version, author, licence, core requirement and the other catalogue data (D55).
    pub meta: ModuleMeta,
}

/// The categories a module may declare (D55).
pub const MODULE_CATEGORIES: [&str; 9] = [
    "finance",
    "sales",
    "supply-chain",
    "people",
    "services",
    "marketing",
    "productivity",
    "platform",
    "other",
];

/// How settled a module is (D55).
pub const MATURITIES: [&str; 3] = ["stable", "beta", "experimental"];

/// What a module says about itself besides its models: the `[module]` table of `obop.toml` for a
/// package, the same fields declared in code for a built-in module (D55). Empty strings mean
/// "not declared".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModuleMeta {
    /// Public release notes of this version, displayed alongside the module summary.
    pub changelog: String,
    /// Semantic version. Built-in modules version with the core.
    pub version: String,
    /// One line for the card, at most 140 characters.
    pub summary: String,
    pub author: String,
    pub authors: Vec<String>,
    /// SPDX expression, `LicenseRef-...`, `proprietary` or `UNLICENSED`.
    pub license: String,
    pub homepage: String,
    pub repository: String,
    pub documentation: String,
    pub support: String,
    pub keywords: Vec<String>,
    pub categories: Vec<String>,
    /// A built-in icon name; an unknown one falls back to a default.
    pub icon: String,
    /// Semver requirement on the core version, for example `^0.2`.
    pub requires_core: String,
    /// `stable`, `beta` or `experimental`.
    pub maturity: String,
    /// Module id and semver requirement, in declaration order.
    pub dependencies: Vec<(String, String)>,
    /// Optional interoperability, informative only: module id and semver range.
    pub supported_modules: Vec<(String, String)>,
    /// `[module] home` and `launcher` (D95).
    pub ui: ModuleUi,
    /// Who wrote a module that is compiled into the binary (D98); not declared for a package.
    pub origin: Origin,
}

/// Who wrote a module that is compiled into the binary (D98 Decision 5).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Origin {
    /// Not said: a package, or a `ModuleMeta` built by hand.
    #[default]
    Undeclared,
    /// A module of obop's own crates: author SpaceCorps, licence AGPL-3.0-only (`first_party`).
    FirstParty,
    /// A module of a customer's own crate, compiled into the customer's build
    /// (`ModuleMeta::customer`, `obop-native`). It names its own author and licence.
    Customer,
}

impl Origin {
    /// The word `modules list` and the `--version` of a customer build print.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Undeclared => "undeclared",
            Self::FirstParty => "first-party",
            Self::Customer => "customer",
        }
    }
}

impl ModuleMeta {
    /// The metadata of a first-party built-in module: versioned with the core, licensed as the
    /// core is (D1), requiring exactly the core series it ships with.
    pub fn first_party(
        summary: &str,
        categories: &[&str],
        keywords: &[&str],
        icon: &str,
        dependencies: &[&str],
    ) -> Self {
        let v = obop_types::CORE_VERSION;
        let mut parts = v.split('.');
        let (major, minor) = (parts.next().unwrap_or("0"), parts.next().unwrap_or("0"));
        Self {
            version: v.to_string(),
            changelog: String::new(),
            summary: summary.to_string(),
            author: "SpaceCorps".into(),
            authors: Vec::new(),
            license: "AGPL-3.0-only".into(),
            homepage: "https://github.com/SpaceCorps/obop".into(),
            repository: "https://github.com/SpaceCorps/obop".into(),
            documentation: String::new(),
            support: String::new(),
            keywords: keywords.iter().map(|x| x.to_string()).collect(),
            categories: categories.iter().map(|x| x.to_string()).collect(),
            icon: icon.to_string(),
            requires_core: format!("^{major}.{minor}"),
            maturity: "stable".into(),
            // Built-in modules version with the core, so each supports the series it ships with.
            dependencies: dependencies
                .iter()
                .map(|d| (d.to_string(), format!("^{major}.{minor}")))
                .collect(),
            supported_modules: Vec::new(),
            ui: ModuleUi::default(),
            origin: Origin::FirstParty,
        }
    }
}

impl Module {
    /// Every permission group the module refers to, sorted and de-duplicated.
    pub fn permission_groups(&self) -> Vec<&'static str> {
        let mut g: Vec<&'static str> = self
            .models
            .iter()
            .flat_map(|m| {
                [m.read_group, m.write_group]
                    .into_iter()
                    .chain(m.fields.iter().map(|f| f.permission_group))
                    .chain(m.commands.iter().map(|c| c.permission_group))
                    .chain(m.access.iter().flat_map(|a| a.see_all.iter().copied()))
            })
            .collect();
        g.sort_unstable();
        g.dedup();
        g
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub path: String,
    pub problem: String,
}

/// The D41 install gate: every model, field and command carries a description, a permission
/// group and a data class; personal data cannot be classed `none`; surfaces are all or none.
pub fn check_module(m: &Module) -> Vec<Violation> {
    let mut v = check_basics(m, true);
    v.extend(ext::check_typed(m));
    // What a customer module may say about its author and licence (D98 Decision 5).
    v.extend(customer::check_meta(m));
    // Rules (D56 to D58). Effects on models outside the module cannot be resolved here; the
    // install checks them against the dependencies (`check_module_in`).
    v.extend(rules::check_rules(m, &|_| None, false));
    v.extend(ui::check(m, &|_| None, false));
    v.extend(guard::check(m, &|_| None, false));
    v
}

/// As [`check_module`], for a module that is already installed and is registered again when the
/// server starts (or put back after a failed upgrade): a field or model that has a reserved name
/// (D75) is left alone, because the module was installed when the name was free. It stays an
/// ordinary field of an untracked model, and the next upgrade of the module is refused by
/// [`check_module`] until the name is changed. An action effect that writes a constant outside
/// its field's limits (K44 c) is let through too: the action is refused when it runs. Everything
/// else is checked as before.
pub fn check_installed_module(m: &Module) -> Vec<Violation> {
    let mut v = check_basics(m, false);
    v.extend(ext::check_typed(m));
    v.extend(rules::check_installed_rules(m, &|_| None));
    v.extend(ui::check(m, &|_| None, false));
    v.extend(guard::check(m, &|_| None, false));
    v
}

/// Like `check_module`, with `lookup` finding the models of the dependencies, so an effect on a
/// model outside the module is checked too, and an unknown one is a violation.
pub fn check_module_in(
    m: &Module,
    lookup: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
) -> Vec<Violation> {
    let mut v = check_basics(m, true);
    v.extend(ext::check_typed(m));
    v.extend(rules::check_rules(m, lookup, true));
    v.extend(ui::check(m, lookup, true));
    v.extend(guard::check(m, lookup, true));
    v
}

/// What the gate says about a field of a reserved name, if the name is reserved.
fn reserved_field_problem(name: &str) -> Option<String> {
    let hint = rename_hint(name);
    match name {
        "id" => Some(format!(
            "a field cannot be named `id`; it is the record id (call it `{hint}` instead)"
        )),
        "if_version" => Some(format!(
            "a field cannot be named `if_version`; update, delete and actions take it to refuse a change made on an older state of the record (call the field `{hint}` instead)"
        )),
        n if is_system_name(n) => Some(format!(
            "a field cannot be named `{n}`; the platform sets it on every record and it is read-only (call the field `{hint}` instead)"
        )),
        _ => None,
    }
}

/// `reserved`: refuse the names of the system fields, `if_version` and the reserved models
/// (a module being installed or upgraded); `false` for one that is only being registered again.
fn check_basics(m: &Module, reserved: bool) -> Vec<Violation> {
    let mut v = Vec::new();
    // Declared indexes and their caps (D78).
    index::check(m, &mut v);
    let mut bad = |path: String, problem: &str| {
        v.push(Violation {
            path,
            problem: problem.into(),
        })
    };
    for model in &m.models {
        let mp = format!("{}.{}", m.id, model.name);
        if model.description.trim().is_empty() {
            bad(mp.clone(), "model has no description");
        }
        if model.read_group.trim().is_empty() || model.write_group.trim().is_empty() {
            bad(mp.clone(), "model has no read or write permission group");
        }
        if reserved
            && RESERVED_MODELS.contains(&model.name)
            && !OWNED_RESERVED.contains(&(m.id.as_str(), model.name))
        {
            bad(
                mp.clone(),
                &format!(
                    "a model cannot be named `{}`; the platform keeps that name for its own records (D75 to D78), so give the model another name",
                    model.name
                ),
            );
        }
        check_history_setting(model, &mp, &mut bad);
        check_read_only(model, &mp, &mut bad);
        for f in &model.fields {
            let fp = format!("{mp}.{}", f.name);
            if f.description.trim().is_empty() {
                bad(fp.clone(), "field has no description");
            }
            if f.permission_group.trim().is_empty() {
                bad(fp.clone(), "field has no permission group");
            }
            match f.class {
                None => bad(
                    fp.clone(),
                    "field has no data class (use `none` explicitly if not personal)",
                ),
                Some(DataClass::None) if f.personal_data => {
                    bad(fp.clone(), "personal data cannot be classed `none`")
                }
                _ => {}
            }
            // `id` was never allowed; the other reserved names are new (D75).
            if (reserved || f.name == "id")
                && let Some(problem) = reserved_field_problem(f.name)
            {
                bad(fp.clone(), &problem);
            }
            // Length and range limits (D90), also for a package that is registered again.
            for problem in limits::problems(f) {
                bad(fp.clone(), &problem);
            }
            match &f.kind {
                FieldKind::Select(o) if o.is_empty() => {
                    bad(fp.clone(), "select field has no options")
                }
                FieldKind::Select(o) => {
                    let mut seen = HashSet::new();
                    if o.iter().any(|x| x.is_empty() || !seen.insert(*x)) {
                        bad(fp.clone(), "select options must be non-empty and unique");
                    }
                }
                FieldKind::Ref(t) if t.trim().is_empty() => {
                    bad(fp.clone(), "ref field has no target model")
                }
                FieldKind::Decimal {
                    precision, scale, ..
                } if !(1..=MAX_PRECISION).contains(precision)
                    || *scale > MAX_SCALE
                    || scale > precision =>
                {
                    bad(
                        fp.clone(),
                        "a decimal needs a precision of 1 to 38 and a scale of 0 to 12, not above the precision",
                    )
                }
                _ => {}
            }
        }
        let mut command_names = HashSet::new();
        for c in &model.commands {
            // `history` became a generated name with D75: an action of that name in a package
            // that is already installed is let through, like the reserved field names.
            let generated = GENERATED_COMMANDS.contains(&c.name)
                && (reserved || !LATER_GENERATED.contains(&c.name));
            let twice = !command_names.insert(c.name);
            if generated && LATER_GENERATED.contains(&c.name) && !twice {
                bad(
                    format!("{mp}::{}", c.name),
                    &format!(
                        "an action cannot be named `{}`: it is a generated command ({}; call the action `{}` instead)",
                        c.name,
                        generated_what(c.name),
                        rename_hint(c.name)
                    ),
                );
            } else if generated || twice {
                bad(
                    format!("{mp}::{}", c.name),
                    "command name is generated or declared twice",
                );
            }
            if let Some(t) = c.transition {
                match model.fields.iter().find(|f| f.name == t.field) {
                    Some(f) if matches!(f.kind, FieldKind::Select(_)) => {
                        let o = f.kind.options();
                        if t.from.iter().chain([&t.to]).any(|v| !o.contains(v)) {
                            bad(
                                format!("{mp}::{}", c.name),
                                "transition uses a value that is not an option of the field",
                            );
                        }
                    }
                    _ => bad(
                        format!("{mp}::{}", c.name),
                        "transition must act on a declared select field",
                    ),
                }
            }
        }
        for c in &model.all_commands() {
            let cp = format!("{mp}::{}", c.name);
            if c.description.trim().is_empty() {
                bad(cp.clone(), "command has no description");
            }
            if c.permission_group.trim().is_empty() {
                bad(cp.clone(), "command has no permission group");
            }
            if !c.surfaces.is_all_or_none() {
                bad(cp, "command must be on REST, MCP and CLI or on none (D41)");
            }
        }
    }
    v
}

/// A read-only model (D103, P2) is written by one holder of its write group, the publisher, and
/// by nobody by hand. That holds only when the write group is a group an account is given by
/// name, and when no action of the model is a hand-run way to change its records: a governed
/// record is written by people, so the gate refuses the key on a model that has an action.
fn check_read_only(model: &ModelDef, mp: &str, bad: &mut impl FnMut(String, &str)) {
    if !model.ext.read_only {
        return;
    }
    let path = format!("{mp}.read_only");
    if matches!(model.write_group.trim(), "*" | "platform.admin") {
        bad(
            path.clone(),
            "a read-only model needs a write_group that accounts hold by name: the instance administrator group and `*` are held by everybody who administers or signs in, so nobody would be refused",
        );
    }
    if let Some(a) = model.commands.first() {
        bad(
            path,
            &format!(
                "a read-only model cannot have an action ({} is one): a record that an action governs is written by people, and a read-only record by its publisher only",
                a.name
            ),
        );
    }
}

/// The history setting of a model (D75): turning it off needs a reason, and is refused where the
/// record of what changed is the point: a model with personal data of a sensitive class, or with
/// a state field that actions move.
fn check_history_setting(model: &ModelDef, mp: &str, bad: &mut impl FnMut(String, &str)) {
    let h = &model.ext.history;
    if let Some(reason) = h.off_reason {
        let path = format!("{mp}.history");
        if reason.trim().is_empty() {
            bad(
                path.clone(),
                "history = \"none\" needs a reason (history_reason)",
            );
        }
        if let Some(f) = model
            .fields
            .iter()
            .find(|f| f.class.is_some_and(DataClass::is_sensitive))
        {
            bad(
                path.clone(),
                &format!(
                    "history cannot be turned off for a model with a sensitive field ({} is class {})",
                    f.name,
                    f.class.map_or("none", DataClass::as_str)
                ),
            );
        }
        if let Some(g) = model.governed_fields().first() {
            bad(
                path.clone(),
                &format!(
                    "history cannot be turned off for a model whose state field {g} actions move"
                ),
            );
        }
        if h.retention_days.is_some() {
            bad(
                path,
                "a retention in days means nothing when history is turned off",
            );
        }
    } else if h.retention_days == Some(0) {
        bad(
            format!("{mp}.history"),
            "history_retention_days must be at least 1",
        );
    }
}

#[cfg(test)]
mod limits_tests;

#[cfg(test)]
mod intern_tests {
    #[test]
    fn same_string_same_pointer() {
        assert!(std::ptr::eq(
            super::intern("abc"),
            super::intern(&String::from("abc"))
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(class: Option<DataClass>, personal: bool) -> FieldDef {
        FieldDef {
            name: "email",
            description: "Email",
            class,
            permission_group: "base.user",
            personal_data: personal,
            kind: FieldKind::Text,
            required: false,
            computed: None,
            unique: None,
            sequence: None,
            shows_option: None,
            limits: None,
            hints: None,
        }
    }

    fn module(f: FieldDef) -> Module {
        Module {
            id: "t".into(),
            name: "T".into(),
            models: vec![ModelDef {
                name: "party",
                description: "Party",
                read_group: "g",
                write_group: "g",
                access: None,
                fields: vec![f],
                commands: vec![],
                ext: Default::default(),
            }],
            network_destinations: vec![],
            description: String::new(),
            translations: Default::default(),
            meta: Default::default(),
        }
    }

    #[test]
    fn complete_module_passes() {
        assert!(check_module(&module(field(Some(DataClass::Internal), true))).is_empty());
    }

    #[test]
    fn missing_class_fails() {
        let v = check_module(&module(field(None, false)));
        assert_eq!(v.len(), 1);
        assert!(v[0].problem.contains("no data class"));
    }

    #[test]
    fn personal_data_cannot_be_none() {
        assert_eq!(
            check_module(&module(field(Some(DataClass::None), true))).len(),
            1
        );
    }

    #[test]
    fn partial_surfaces_fail() {
        let mut m = module(field(Some(DataClass::None), false));
        m.models[0].commands.push(CommandDef {
            name: "merge",
            description: "Merge",
            permission_group: "base.admin",
            needs_approval: false,
            surfaces: Surfaces {
                rest: true,
                mcp: false,
                cli: true,
            },
            transition: None,
            effects: vec![],
            asserts: vec![],
            ui: None,
            whole_model: false,
        });
        assert_eq!(check_module(&m).len(), 1);
    }

    fn gate(f: FieldDef) -> Vec<Violation> {
        check_module(&module(f))
    }

    fn ok_field() -> FieldDef {
        field(Some(DataClass::Internal), true)
    }

    #[test]
    fn typed_fields_pass_when_well_formed() {
        assert!(gate(ok_field().select(&["a", "b"]).required()).is_empty());
        assert!(gate(ok_field().reference("party")).is_empty());
    }

    #[test]
    fn select_needs_unique_options() {
        assert!(
            gate(ok_field().select(&[]))[0]
                .problem
                .contains("no options")
        );
        assert!(
            gate(ok_field().select(&["a", "a"]))[0]
                .problem
                .contains("unique")
        );
    }

    #[test]
    fn ref_needs_a_target() {
        assert!(gate(ok_field().reference(""))[0].problem.contains("target"));
    }

    #[test]
    fn generated_commands_include_search_and_an_approval_gated_delete() {
        let m = module(ok_field());
        let cmds = m.models[0].all_commands();
        let names: Vec<_> = cmds.iter().map(|c| c.name).collect();
        assert_eq!(
            names,
            [
                "get",
                "list",
                "search",
                "create",
                "bulk_create",
                "update",
                "delete",
                "bulk_upsert",
                "bulk_delete"
            ]
        );
        // An agent only proposes a delete, one or many (D103); nothing else needs approval.
        for c in ["delete", "bulk_delete"] {
            assert!(cmds.iter().find(|x| x.name == c).unwrap().needs_approval);
        }
        assert!(
            cmds.iter()
                .filter(|c| !matches!(c.name, "delete" | "bulk_delete"))
                .all(|c| !c.needs_approval)
        );
        assert!(
            cmds.iter()
                .all(|c| c.permission_group == "g" && c.surfaces == Surfaces::ALL)
        );
    }

    #[test]
    fn transitions_make_governed_fields_and_are_gated() {
        let mut m = module(ok_field().select(&["a", "b", "c"]));
        m.models[0].fields[0].name = "state";
        m.models[0].commands = vec![
            CommandDef::new("go", "Go", "g").transition("state", Some("a"), "b"),
            CommandDef::new("stop", "Stop", "g").transition("state", None, "c"),
        ];
        assert!(check_module(&m).is_empty());
        assert_eq!(m.models[0].governed_fields(), ["state"]);
        assert_eq!(m.models[0].transitions().count(), 2);
        // Off-option values, a missing field and a non-select field are gate violations.
        m.models[0].commands[0] =
            CommandDef::new("go", "Go", "g").transition("state", Some("a"), "z");
        assert!(check_module(&m)[0].problem.contains("not an option"));
        m.models[0].commands[0] = CommandDef::new("go", "Go", "g").transition("ghost", None, "b");
        assert!(
            check_module(&m)[0]
                .problem
                .contains("declared select field")
        );
        let mut text = module(ok_field());
        text.models[0].commands =
            vec![CommandDef::new("go", "Go", "g").transition("email", None, "b")];
        assert!(
            check_module(&text)[0]
                .problem
                .contains("declared select field")
        );
    }

    #[test]
    fn custom_commands_cannot_reuse_generated_names_or_each_other() {
        let mut m = module(ok_field());
        m.models[0].commands = vec![CommandDef::new("delete", "x", "g")];
        assert!(
            check_module(&m)[0]
                .problem
                .contains("generated or declared twice")
        );
        m.models[0].commands = vec![
            CommandDef::new("a", "x", "g"),
            CommandDef::new("a", "x", "g"),
        ];
        assert!(
            check_module(&m)[0]
                .problem
                .contains("generated or declared twice")
        );
    }

    #[test]
    fn a_field_cannot_be_named_id() {
        let mut f = ok_field();
        f.name = "id";
        assert!(gate(f)[0].problem.contains("`id`"));
    }

    /// The tables of the program are a sorted list of plain names that does not repeat a reserved
    /// model (the installer takes the union, and a name twice would hide a slip), and the names
    /// that matter most are on it.
    #[test]
    fn the_internal_tables_are_a_sorted_list_of_plain_names() {
        assert!(
            INTERNAL_TABLES.windows(2).all(|w| w[0] < w[1]),
            "sorted, once each"
        );
        for name in INTERNAL_TABLES {
            assert!(
                name.starts_with(|c: char| c.is_ascii_lowercase())
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
                "{name}"
            );
            assert!(
                !RESERVED_MODELS.contains(&name),
                "{name} is reserved already"
            );
        }
        // The accounts, the sessions, the OAuth grants, the package records and the log of
        // security events, which only its own commands may write.
        for name in [
            "auth_user",
            "auth_token",
            "oauth_grant",
            "obop_package",
            "security_event",
        ] {
            assert!(INTERNAL_TABLES.contains(&name), "{name}");
        }
    }

    #[test]
    fn the_reserved_names_are_exactly_these() {
        assert_eq!(
            SYSTEM_FIELDS,
            [
                "created_at",
                "updated_at",
                "created_by",
                "updated_by",
                "row_version",
                "sys_backfilled"
            ]
        );
        // The system fields in the same order, then the record id and the optimistic-lock input.
        assert_eq!(RESERVED_FIELDS[..6], SYSTEM_FIELDS);
        assert_eq!(RESERVED_FIELDS[6..], ["id", "if_version"]);
        assert_eq!(
            RESERVED_MODELS,
            [
                "record_change",
                "storage_event",
                "storage_index",
                "data_guard",
                "device"
            ]
        );
        // No name appears twice in a list.
        for list in [
            &SYSTEM_FIELDS[..],
            &RESERVED_FIELDS[..],
            &RESERVED_MODELS[..],
        ] {
            let set: HashSet<_> = list.iter().collect();
            assert_eq!(set.len(), list.len());
        }
        // `history` is the last generated command: its name is taken, but a model has it only
        // when its history is on (below). `bulk_upsert` and `bulk_delete` (D103) are generated
        // for every model; the three names taken after packages could have used them are the
        // ones an installed package may keep as an action.
        assert_eq!(
            GENERATED_COMMANDS,
            [
                "get",
                "list",
                "search",
                "create",
                "bulk_create",
                "update",
                "delete",
                "bulk_upsert",
                "bulk_delete",
                "history"
            ]
        );
        assert_eq!(LATER_GENERATED, ["history", "bulk_upsert", "bulk_delete"]);
        assert!(
            LATER_GENERATED
                .iter()
                .all(|n| GENERATED_COMMANDS.contains(n))
        );
        assert_eq!(rename_hint("bulk_upsert"), "upsert_many");
        assert_eq!(rename_hint("bulk_delete"), "delete_many");
        // Every reserved name has a hint for a name to use instead, and the hint is free.
        for n in RESERVED_FIELDS {
            let hint = rename_hint(n);
            assert!(!hint.is_empty(), "{n}");
            assert!(!RESERVED_FIELDS.contains(&hint), "{n} -> {hint}");
        }
        assert_eq!(rename_hint("created_at"), "recorded_at");
        assert_eq!(rename_hint("if_version"), "expected_version");
        assert_eq!(rename_hint("history"), "show_history");
        assert_eq!(rename_hint("email"), "");
        assert!(is_system_name("row_version"));
        assert!(!is_system_name("id") && !is_system_name("if_version"));
    }

    #[test]
    fn the_gate_refuses_every_reserved_field_name_and_says_what_to_use() {
        for name in RESERVED_FIELDS {
            let mut f = ok_field();
            f.name = name;
            let v = gate(f);
            assert_eq!(v.len(), 1, "{name}: {v:?}");
            assert_eq!(v[0].path, format!("t.party.{name}"));
            assert!(
                v[0].problem.contains(&format!("`{name}`")),
                "{}",
                v[0].problem
            );
            assert!(
                v[0].problem.contains(&format!("`{}`", rename_hint(name))),
                "{}",
                v[0].problem
            );
        }
        // Names that merely contain a reserved one are ordinary.
        for name in [
            "created_at_utc",
            "row_versions",
            "my_updated_by",
            "identifier",
        ] {
            let mut f = ok_field();
            f.name = name;
            assert!(gate(f).is_empty(), "{name}");
        }
    }

    #[test]
    fn a_module_that_is_already_installed_keeps_a_name_that_was_free() {
        let mut f = ok_field();
        f.name = "created_at";
        let m = module(f);
        assert_eq!(check_module(&m).len(), 1, "installing it is refused");
        assert!(
            check_installed_module(&m).is_empty(),
            "registering it again is not"
        );
        // `id` was never free, so it is refused in both.
        let mut id = ok_field();
        id.name = "id";
        assert_eq!(check_installed_module(&module(id)).len(), 1);
        // Nor does the exemption cover the other rules.
        let mut bad = module(field(None, false));
        bad.models[0].fields[0].name = "updated_at";
        assert_eq!(check_installed_module(&bad).len(), 1);
        assert_eq!(check_module(&bad).len(), 2);
        // A model of a reserved name likewise.
        let mut model = module(ok_field());
        model.models[0].name = "record_change";
        assert_eq!(check_module(&model).len(), 1);
        assert!(check_module(&model)[0].problem.contains("`record_change`"));
        assert!(check_installed_module(&model).is_empty());
        for reserved in RESERVED_MODELS {
            model.models[0].name = reserved;
            assert_eq!(check_module(&model).len(), 1, "{reserved}");
        }
    }

    #[test]
    fn the_name_device_belongs_to_the_built_in_model_of_the_devices_of_mobile_apps() {
        // A package cannot install a model of that name: its records would be read, renamed and
        // ended as the devices of people (the D64 amendment).
        let mut m = module(ok_field());
        m.models[0].name = "device";
        let problems = check_module(&m);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].problem.contains("`device`"));
        // The module that owns the model is the one place it may be declared.
        m.id = "platform".into();
        assert!(check_module(&m).is_empty());
        // Another name of the owner's is not made reserved by that.
        let mut other = module(ok_field());
        other.id = "platform".into();
        other.models[0].name = "record_change";
        assert_eq!(check_module(&other).len(), 1);
    }

    #[test]
    fn history_is_a_generated_command_only_where_it_is_on() {
        let mut m = module(ok_field());
        let names = |m: &Module| -> Vec<&'static str> {
            m.models[0].all_commands().iter().map(|c| c.name).collect()
        };
        // Nothing switches it on yet: no model has it, whatever its settings say.
        assert!(!m.models[0].history_on());
        assert_eq!(names(&m).len(), 9);
        assert!(!names(&m).contains(&"history"));
        m.models[0].ext.history.retention_days = Some(30);
        assert!(!names(&m).contains(&"history"));
        // Switched on (by the command layer), it comes after `delete` and before the custom ones,
        // read by the read group, and the gate accepts the model.
        m.models[0].ext.history.enabled = true;
        m.models[0].commands = vec![CommandDef::new("merge", "Merge", "g")];
        assert!(m.models[0].history_on());
        let all = m.models[0].all_commands();
        assert_eq!(
            all.iter().map(|c| c.name).collect::<Vec<_>>(),
            [
                "get",
                "list",
                "search",
                "create",
                "bulk_create",
                "update",
                "delete",
                "bulk_upsert",
                "bulk_delete",
                "history",
                "merge"
            ]
        );
        let h = all.iter().find(|c| c.name == "history").unwrap();
        assert_eq!(h.permission_group, "g");
        assert!(!h.needs_approval && h.surfaces == Surfaces::ALL && h.transition.is_none());
        assert!(check_module(&m).is_empty(), "{:?}", check_module(&m));
        // Turned off with a reason, it is not there.
        m.models[0].ext.history.off_reason = Some("a counter nobody audits");
        m.models[0].ext.history.retention_days = None;
        assert!(!m.models[0].history_on());
        assert!(!names(&m).contains(&"history"));
        assert!(check_module(&m).is_empty(), "{:?}", check_module(&m));
        // A custom command cannot take the name, on or off, and the message says what to use.
        m.models[0].commands = vec![CommandDef::new("history", "x", "g")];
        let v = check_module(&m);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!(v[0].path, "t.party::history");
        assert!(v[0].problem.contains("`history`"), "{}", v[0].problem);
        assert!(v[0].problem.contains("`show_history`"), "{}", v[0].problem);
    }

    #[test]
    fn an_installed_model_keeps_an_action_called_history_and_so_has_no_generated_one() {
        let mut m = module(ok_field().select(&["a", "b"]));
        m.models[0].fields[0].name = "state";
        m.models[0].commands =
            vec![CommandDef::new("history", "Mine", "g").transition("state", Some("a"), "b")];
        // Installing or upgrading it is refused; registering it again is not.
        assert_eq!(check_module(&m).len(), 1);
        let v = check_installed_module(&m);
        assert!(v.is_empty(), "{v:?}");
        // Twice is still twice, and the other generated names were never free.
        m.models[0]
            .commands
            .push(CommandDef::new("history", "Again", "g"));
        assert_eq!(check_installed_module(&m).len(), 1);
        m.models[0].commands = vec![CommandDef::new("delete", "x", "g")];
        assert_eq!(check_installed_module(&m).len(), 1);
        // The action is the action: it is not a generated command, the platform does not add
        // its own `history` beside it even when the history of the model is switched on, and
        // there is one command of that name.
        m.models[0].commands = vec![CommandDef::new("history", "Mine", "g")];
        m.models[0].ext.history.enabled = true;
        assert!(!m.models[0].is_generated_command("history"));
        assert!(m.models[0].is_generated_command("delete"));
        assert!(!m.models[0].history_on());
        let names: Vec<_> = m.models[0].all_commands().iter().map(|c| c.name).collect();
        assert_eq!(
            names.iter().filter(|n| **n == "history").count(),
            1,
            "{names:?}"
        );
        assert_eq!(
            m.models[0]
                .all_commands()
                .iter()
                .find(|c| c.name == "history")
                .unwrap()
                .description,
            "Mine"
        );
        // A model without such an action sees `history` as a generated name.
        let plain = module(ok_field());
        assert!(plain.models[0].is_generated_command("history"));
    }

    #[test]
    fn an_installed_package_with_an_action_called_bulk_upsert_keeps_it() {
        for name in ["bulk_upsert", "bulk_delete"] {
            let mut m = module(ok_field());
            m.models[0].commands = vec![CommandDef::new(name, "Mine", "g")];
            // A new package or version is refused, and told what to call the action.
            let v = check_module(&m);
            assert_eq!(v.len(), 1, "{name}: {v:?}");
            assert!(
                v[0].problem.contains(&format!("`{name}`")),
                "{}",
                v[0].problem
            );
            assert!(
                v[0].problem.contains(&format!("`{}`", rename_hint(name))),
                "{}",
                v[0].problem
            );
            // One that is installed already is registered again, keeps its action, and the model
            // has no generated command of the name.
            let v = check_installed_module(&m);
            assert!(v.is_empty(), "{name}: {v:?}");
            assert!(!m.models[0].is_generated_command(name));
            let all = m.models[0].all_commands();
            assert_eq!(
                all.iter().filter(|c| c.name == name).count(),
                1,
                "{name}: its own, and no generated one"
            );
            assert_eq!(
                all.iter().find(|c| c.name == name).unwrap().description,
                "Mine"
            );
            // The other of the two is still generated.
            let other = if name == "bulk_upsert" {
                "bulk_delete"
            } else {
                "bulk_upsert"
            };
            assert!(m.models[0].is_generated_command(other));
            assert!(all.iter().any(|c| c.name == other));
            // Twice is still twice.
            m.models[0]
                .commands
                .push(CommandDef::new(name, "Again", "g"));
            assert_eq!(check_installed_module(&m).len(), 1);
        }
        // A model that declares nothing of the kind has both.
        let plain = module(ok_field());
        for name in ["bulk_upsert", "bulk_delete"] {
            assert!(plain.models[0].is_generated_command(name));
        }
    }

    #[test]
    fn history_may_not_be_turned_off_where_the_record_of_changes_is_the_point() {
        let off = |mut m: Module, reason: &'static str| {
            m.models[0].ext.history.off_reason = Some(reason);
            check_module(&m)
        };
        assert!(off(module(ok_field()), "a counter").is_empty());
        // No reason.
        let v = off(module(ok_field()), "  ");
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].path, "t.party.history");
        assert!(v[0].problem.contains("needs a reason"));
        // A sensitive class, in each of the three.
        for class in [
            DataClass::ConfidentialHr,
            DataClass::SpecialCategory,
            DataClass::Financial,
        ] {
            let v = off(module(field(Some(class), true)), "not needed");
            assert_eq!(v.len(), 1, "{class:?}");
            assert!(
                v[0].problem.contains("sensitive field (email"),
                "{}",
                v[0].problem
            );
        }
        // The other classes are fine, including `secret` (its values are never recorded anyway).
        for class in [
            DataClass::None,
            DataClass::Internal,
            DataClass::Secret,
            DataClass::PublicDirectory,
        ] {
            assert!(
                off(module(field(Some(class), false)), "not needed").is_empty(),
                "{class:?}"
            );
        }
        // A state field that actions move.
        let mut m = module(ok_field().select(&["a", "b"]));
        m.models[0].fields[0].name = "state";
        m.models[0].commands =
            vec![CommandDef::new("go", "Go", "g").transition("state", Some("a"), "b")];
        let v = off(m, "not needed");
        assert_eq!(v.len(), 1);
        assert!(
            v[0].problem.contains("state field state"),
            "{}",
            v[0].problem
        );
        // A retention means nothing without history, and must be at least a day with it.
        let mut r = module(ok_field());
        r.models[0].ext.history.retention_days = Some(0);
        assert!(check_module(&r)[0].problem.contains("at least 1"));
        r.models[0].ext.history.retention_days = Some(7);
        r.models[0].ext.history.off_reason = Some("a counter");
        assert!(check_module(&r)[0].problem.contains("retention"));
    }

    #[test]
    fn system_defs_are_complete_definitions_of_the_right_kind_and_class() {
        let defs = system_defs("g");
        assert_eq!(
            defs.iter().map(|d| d.name).collect::<Vec<_>>(),
            SYSTEM_FIELDS
        );
        let by = |n: &str| defs.iter().find(|d| d.name == n).unwrap();
        for d in &defs {
            assert_eq!(d.permission_group, "g");
            assert!(!d.description.is_empty() && d.computed.is_none() && d.sequence.is_none());
            assert!(!d.required && d.unique.is_none());
        }
        assert_eq!(by("created_at").kind, FieldKind::Text);
        assert_eq!(by("updated_at").kind, FieldKind::Text);
        assert_eq!(by("row_version").kind, FieldKind::Number);
        assert_eq!(by("sys_backfilled").kind, FieldKind::Bool);
        // Who is personal data of class internal, so an agent sees a mask token (D40).
        for n in ["created_by", "updated_by"] {
            assert_eq!(
                (by(n).class, by(n).personal_data),
                (Some(DataClass::Internal), true)
            );
        }
        for n in ["created_at", "updated_at", "row_version", "sys_backfilled"] {
            assert_eq!(
                (by(n).class, by(n).personal_data),
                (Some(DataClass::None), false)
            );
        }
        // The definitions pass the rest of the gate (they are not for packages to declare).
        let mut m = module(ok_field());
        m.models[0].fields = defs;
        let v = check_installed_module(&m);
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn with_system_fields_appends_once_and_marks_the_model() {
        let m = module(ok_field());
        let plain = &m.models[0];
        assert!(
            !plain.is_system_field("created_at"),
            "an ordinary model has no such field"
        );
        let tracked = plain.with_system_fields();
        assert_eq!(tracked.fields.len(), 1 + 6);
        assert_eq!(
            tracked
                .fields
                .iter()
                .skip(1)
                .map(|f| f.name)
                .collect::<Vec<_>>(),
            SYSTEM_FIELDS
        );
        assert!(tracked.ext.system_fields && !plain.ext.system_fields);
        assert!(
            tracked
                .fields
                .iter()
                .skip(1)
                .all(|f| f.permission_group == "g")
        );
        // Again: the same.
        let twice = tracked.with_system_fields();
        assert_eq!(twice.fields.len(), tracked.fields.len());
        assert_eq!(twice.ext, tracked.ext);
        // Every system name is a system field of it, and `if_version` is not (it is reserved, but
        // it is an input, not a field); other fields are as before.
        for n in SYSTEM_FIELDS {
            assert!(tracked.is_system_field(n), "{n}");
        }
        assert!(!tracked.is_system_field("email") && !tracked.is_system_field("if_version"));
        // A model that declares one of the names itself (a module from before the name was
        // reserved) is left alone and its field stays an ordinary one.
        let mut own = ok_field();
        own.name = "created_at";
        let mine = module(own);
        let left = mine.models[0].with_system_fields();
        assert_eq!(left.fields.len(), 1);
        assert!(!left.ext.system_fields);
        assert!(!left.is_system_field("created_at"));
        assert!(!left.is_system_field("updated_at"));
    }

    #[test]
    fn a_model_has_no_extensions_unless_it_declares_them() {
        let m = ModelExt::default();
        assert_eq!(m, ModelExt::default());
        assert_eq!(m.history, History::default());
        assert_eq!(m.history.off_reason, None);
        assert_eq!(m.history.retention_days, None);
        assert!(m.indexes.is_empty());
        assert!(m.guard.is_none());
        // A guard compares by value, so a gate or a diff can tell two declarations apart.
        let guard = |v: &'static str| Guard {
            immutable_when: Some(StateSet {
                field: "state",
                values: vec![v],
            }),
            mutable_fields: vec![],
            exit_to: vec![Exit {
                to: "draft",
                action: "reopen",
                may_change: vec![],
            }],
            no_delete_when: None,
            lock_date: Some(LockDate {
                field: "date",
                setting: Some("accounting.lock_date"),
                closed_by: None,
            }),
            children_of: None,
            append_only: false,
            message: None,
        };
        assert_eq!(guard("posted"), guard("posted"));
        assert_ne!(guard("posted"), guard("paid"));
        let index = IndexDef {
            cols: vec![("driver", false), ("day", true)],
            kind: IndexKind::Btree,
            filter: vec![IndexCond {
                field: "state",
                op: CondOp::Ne,
                values: vec![Lit::Text("cancelled".into())],
            }],
        };
        assert_eq!(index.clone(), index);
    }

    #[test]
    fn kind_names_and_descriptions() {
        assert_eq!(FieldKind::Money.name(), "money");
        assert_eq!(FieldKind::default(), FieldKind::Text);
        let f = ok_field().select(&["x", "y"]);
        assert_eq!(f.kind.describe(), "one of: x, y");
        assert_eq!(f.kind.options(), ["x", "y"]);
        assert_eq!(ok_field().reference("party").kind.target(), Some("party"));
        assert!(FieldKind::is_known("longtext") && !FieldKind::is_known("float"));
    }

    #[test]
    fn decimal_and_datetime_kinds_describe_themselves() {
        assert!(FieldKind::is_known("decimal") && FieldKind::is_known("datetime"));
        assert_eq!(FieldKind::Datetime.name(), "datetime");
        let d = FieldKind::decimal(10, 2, None).unwrap();
        assert_eq!(d.name(), "decimal");
        assert_eq!(d.decimal_shape(), Some((10, 2, None)));
        assert!(d.describe().contains("\"12.33\"") && d.describe().contains("not a JSON number"));
        assert_eq!(
            d.decimal_pattern().unwrap(),
            "^-?(0|[1-9][0-9]{0,7})(\\.[0-9]{1,2})?$"
        );
        assert_eq!(
            FieldKind::decimal(2, 2, None)
                .unwrap()
                .decimal_pattern()
                .unwrap(),
            "^-?0(\\.[0-9]{1,2})?$"
        );
        assert_eq!(
            FieldKind::decimal(5, 0, None)
                .unwrap()
                .decimal_pattern()
                .unwrap(),
            "^-?(0|[1-9][0-9]{0,4})$"
        );
        // The example in the description is a value of the shape, in every shape (it used to
        // be `12.` for a whole number and `12.33` where only one digit is left of the point).
        for (p, s, example) in [
            (5, 0, "12"),
            (1, 0, "1"),
            (2, 2, "0.33"),
            (3, 2, "1.33"),
            (10, 2, "12.33"),
            (38, 12, "12.333333333333"),
        ] {
            let k = FieldKind::decimal(p, s, None).unwrap();
            assert!(
                k.describe().contains(&format!("\"{example}\"")),
                "decimal({p}, {s}): {}",
                k.describe()
            );
            let parsed = obop_values::Decimal::parse_for(example, p, s, None)
                .unwrap_or_else(|e| panic!("decimal({p}, {s}) example {example}: {e}"));
            assert_eq!(parsed.to_string(), example);
        }
        for (p, s) in [(0, 0), (39, 2), (10, 13), (2, 3)] {
            assert!(FieldKind::decimal(p, s, None).is_none(), "{p},{s}");
        }
        assert!(FieldKind::Datetime.describe().contains("RFC 3339"));
        // The gate refuses a decimal declared outside its limits and takes a good one.
        assert!(gate(ok_field().decimal(38, 12)).is_empty());
        assert!(gate(ok_field().datetime()).is_empty());
        assert!(
            gate(ok_field().decimal(39, 2))[0]
                .problem
                .contains("precision of 1 to 38")
        );
        assert!(
            gate(ok_field().decimal(10, 13))[0]
                .problem
                .contains("scale of 0 to 12")
        );
    }

    #[test]
    fn dates_are_checked_against_the_calendar() {
        for ok in ["2024-02-29", "2000-02-29", "2023-12-31", "0001-01-01"] {
            assert!(is_valid_date(ok), "{ok}");
        }
        for bad in [
            "2023-02-29",
            "1900-02-29",
            "2024-13-01",
            "2024-00-10",
            "2024-04-31",
            "2024-1-01",
            "2024-01-001",
            "20240101",
            "2024/01/01",
            "+024-01-01",
            "0000-01-01",
            "",
        ] {
            assert!(!is_valid_date(bad), "{bad}");
        }
    }
}
