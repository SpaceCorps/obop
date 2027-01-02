//! `obop.toml` for declarative packages (code tier X1, D11): models, fields with data classes,
//! permission groups and state-transition actions. X3/X4 extensions are explicit and
//! separately authorised. No extension runs during installation.

use crate::semver::{Req, Version};
use crate::spdx::{self, LicenseKind};
use obop_command_api::{PublicRead, PublicReceipt, PublicSpec, PublicSubmit};
use obop_registry::labels::{LangLabels, ModelShape, Shape, Translations, check_labels};
use obop_registry::rules::{MAX_ASSERT_KEY, MAX_EFFECTS, SeqFormat, assert_key_ok};
use obop_registry::{
    Access, Assertion, Bound, CommandDef, Computed, Effect, EffectKind, FieldDef, FieldKind,
    GENERATED_COMMANDS, History, LATER_GENERATED, Limits, Lit, Locator, MATURITIES,
    MODULE_CATEGORIES, ModelDef, ModelExt, Module, ModuleMeta, Reset, SequenceSpec, ShowsOption,
    Src, Target, Unique, check_installed_module, check_module, intern,
};
use obop_types::DataClass;
use serde::Deserialize;

mod extension;
pub use extension::Extension;

pub const MAX_BYTES: usize = 256 * 1024;
const MAX_MODELS: usize = 50;
const MAX_FIELDS: usize = 200;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub module: Meta,
    #[serde(default)]
    pub model: Vec<ModelM>,
    /// Translations (D52): `[labels.<lang>.module]`, `.model.<m>`, `.model.<m>.field.<f>`
    /// (with `.options`), `.model.<m>.action.<a>` and `.model.<m>.action.<a>.assert.<key>` (the
    /// message of an assertion). Optional; English is the manifest itself.
    #[serde(default)]
    pub labels: std::collections::BTreeMap<String, LangLabels>,
    /// `[[migration]]` (D63): declarative steps that move existing records to the shape of this
    /// version when an older version is upgraded.
    #[serde(default)]
    pub migration: Vec<MigrationM>,
    /// `[[pg_enum]]` (D104): enum types of the typed models of this package, labels in sort order.
    #[serde(default)]
    pub pg_enum: Vec<PgEnumM>,
    /// The text this manifest was parsed from (what is stored and installed).
    #[serde(skip)]
    pub text: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Meta {
    pub id: String,
    /// Semantic version of the module (`1.2.3`, `1.2.3-beta.1`).
    pub version: String,
    pub name: String,
    pub description: String,
    /// One line for the card in the module catalogue, at most 140 characters (D55).
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub authors: Vec<String>,
    /// SPDX expression, `LicenseRef-...`, `proprietary` or `UNLICENSED`. Required for bundled and
    /// marketplace packages.
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub homepage: String,
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub documentation: String,
    #[serde(default)]
    pub support: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    /// A built-in icon name; unknown names fall back to a generic icon in the interface.
    #[serde(default)]
    pub icon: String,
    /// Release notes of this version, shown before an update (D63). Plain text, at most 8000
    /// characters.
    #[serde(default)]
    pub changelog: String,
    /// The core versions the module runs on, a semver requirement such as `^0.2` or
    /// `>=0.2, <0.4`. Required (D63).
    #[serde(default)]
    pub requires_core: String,
    /// `stable`, `beta` or `experimental`.
    #[serde(default)]
    pub maturity: String,
    /// Retired (D63): the any-version shorthand. Kept only so the error can say what to write.
    #[serde(default)]
    pub depends: Vec<String>,
    /// `[module.dependencies]`: module id to the versions of it this module supports, a semver
    /// range that is required for every dependency, for example `hr = ">=0.1, <1"`. A
    /// dependency on a built-in module is checked against the core version.
    #[serde(default)]
    pub dependencies: std::collections::BTreeMap<String, String>,
    /// Optional interoperability, not a dependency, permission or installation decision.
    #[serde(default)]
    pub supported_modules: std::collections::BTreeMap<String, String>,
    /// Exact DNS hosts of the declared remote commands (D41). Empty for X1 and X3.
    #[serde(default)]
    pub network_destinations: Vec<String>,
    /// D95: where the app opens, a model of the package or `"overview"`.
    pub home: Option<String>,
    /// D95: `false` keeps the app off the launcher (it lives under another app).
    pub launcher: Option<bool>,
}

/// `[[migration]]` (D63): one declarative data step of an upgrade.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MigrationM {
    /// The installed versions the step applies to, a requirement such as `<0.4`.
    pub from: String,
    /// `rename_field`, `set_default`, `drop_field`, `reformat_field`, `fill_from` or
    /// `link_by_name`.
    pub op: String,
    pub model: String,
    /// The field: the old name for `rename_field`, the field filled for `set_default`, the field
    /// removed for `drop_field`.
    pub field: String,
    /// `rename_field`: the new name (a field of this version).
    pub to: Option<String>,
    /// `set_default`: the value written to every record where the field is empty.
    pub value: Option<toml::Value>,
    /// `drop_field`: must be `true`, because the values are deleted.
    #[serde(default)]
    pub confirm: bool,
    /// `fill_from`: where the value comes from, `ref.field` (a ref of this model and a field of
    /// the record it points at), as a field's `fill_from` says it. `link_by_name`: the text field
    /// of this model whose value is matched against the `name` of the record the ref points at.
    pub source: Option<String>,
    /// A sentence for the plan the administrator confirms.
    #[serde(default)]
    pub description: String,
}

/// `[[pg_enum]]` (D104).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PgEnumM {
    pub name: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelM {
    /// `"document"` (the default) or `"typed"` (D104): whether the model has a table of its own
    /// with real columns on PostgreSQL.
    pub layout: Option<String>,
    /// `layout = "typed"`: the type of the key column (`text`, `uuid`, `bigint`, `integer` or
    /// `smallint`; default `text`).
    pub id_type: Option<String>,
    /// `layout = "typed"`: how the key is made (`none`, `uuid`, `sequence`, `identity` or
    /// `identity_by_default`; default `none`).
    pub id_default: Option<String>,
    pub name: String,
    pub description: String,
    pub read_group: String,
    pub write_group: String,
    #[serde(default)]
    pub field: Vec<FieldM>,
    #[serde(default)]
    pub action: Vec<ActionM>,
    /// Operator-approved, named record commands. A transition cannot call one as an effect.
    #[serde(default)]
    pub extension: Vec<Extension>,
    /// What anonymous visitors may read and submit (D50). Absent: nothing is public.
    pub public: Option<PublicM>,
    /// Row-level access rules (D58). Absent: the groups decide alone.
    pub access: Option<AccessM>,
    /// `"full"` (the default) or `"none"`: whether the platform keeps the change history of the
    /// records (D75). `"none"` needs `history_reason` and is refused by the gate for a model with
    /// a sensitive field or a state field that actions move.
    pub history: Option<String>,
    /// Why the model keeps no history; only with `history = "none"`.
    pub history_reason: Option<String>,
    /// Days to keep history entries; absent keeps them for ever. Not with `history = "none"`.
    pub history_retention_days: Option<u32>,
    /// `[model.ui]` (D95): how the records are shown.
    pub ui: Option<ModelUiM>,
    /// `[[model.child]]` (D95): models drawn inside this model's form, besides the ones named
    /// `<model>_<x>` with one ref to it.
    #[serde(default)]
    pub child: Vec<ChildM>,
    /// `[model.guard]` (D77, command-layer check): when records are frozen and what may still
    /// change.
    pub guard: Option<GuardM>,
    /// `[[model.rule]]` (D88, own fields): conditions every write keeps true.
    #[serde(default)]
    pub rule: Vec<RuleM>,
    /// `[model.no_overlap]` (D88 amendment): no two records of one key with overlapping times.
    pub no_overlap: Option<NoOverlapM>,
    /// D103 (P2): the records are written by the module's publisher, a principal that holds the
    /// `write_group` by name, and by nobody by hand; the instance administrator does not hold the
    /// group by being an administrator. Reading is unchanged. Not with an action, a public
    /// submission or a write group the administrator holds (the gate refuses those).
    #[serde(default)]
    pub read_only: bool,
    /// `[[model.index]]` (D78): declared indexes. A `unique` one is turned into the D57 `unique`
    /// and `unique_with` of its first field when the manifest is read, and is not kept here.
    #[serde(default)]
    pub index: Vec<IndexM>,
}

/// `[[model.index]]` (D78): `fields` (one to four stored fields, a leading `-` for descending;
/// the id is appended), `kind` (`btree`, the default, or `trigram` on exactly one text field),
/// `unique` (btree only, not with `where`; sugar for D57 `unique` and `unique_with`) and `where`
/// (at most three conditions).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndexM {
    pub fields: Vec<String>,
    pub kind: Option<String>,
    #[serde(default)]
    pub unique: bool,
    #[serde(default, rename = "where")]
    pub where_: Vec<WhereM>,
}

/// One condition of `[[model.index]] where`: `{ field = "state", op = "ne", value = "cancelled" }`,
/// `{ field = "state", op = "in", values = ["a", "b"] }`, `{ field = "end_on", op = "is_null" }`
/// (`value = false` for "is not null").
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhereM {
    pub field: String,
    pub op: String,
    pub value: Option<toml::Value>,
    pub values: Option<Vec<toml::Value>>,
}

/// `[[model.rule]]` (D88).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleM {
    pub key: String,
    pub expr: String,
    pub message: String,
    /// `touched` (the default) or `always`.
    pub applies: Option<String>,
}

/// `[model.no_overlap]` (D88 amendment of 2026-11-17).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoOverlapM {
    /// The rule key: `assert_key` of a refusal and the label slot `rule.<key>`.
    pub rule: String,
    /// The fields two records share to clash, such as `["resource_id", "day"]`; empty (`[]`):
    /// every record of the model is compared with every other (fiscal years).
    pub key: Vec<String>,
    pub start: String,
    pub end: String,
    /// U9: the end is the last day (or number) of the interval, not the first after it.
    #[serde(default)]
    pub inclusive_end: bool,
    /// The select field `ignore_states` names options of; `state` when absent.
    pub state_field: Option<String>,
    #[serde(default)]
    pub ignore_states: Vec<String>,
    /// `<ref field of key>.<number field>`: how many records of one key may overlap at once
    /// (`resource_id.capacity`); 1 when absent.
    pub capacity: Option<String>,
    pub message: String,
}

/// `[model.guard]` (D77).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuardM {
    pub immutable_when: Option<StatesM>,
    #[serde(default)]
    pub mutable_fields: Vec<String>,
    #[serde(default)]
    pub exit_to: Vec<ExitM>,
    pub no_delete_when: Option<StatesM>,
    pub lock_date: Option<LockDateM>,
    pub children_of: Option<String>,
    #[serde(default)]
    pub append_only: bool,
    pub message: Option<String>,
}

/// States of a governed select: `["posted"]` (the model's one governed select) or
/// `{ field = "state", values = ["posted"] }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum StatesM {
    Values(Vec<String>),
    Full { field: String, values: Vec<String> },
}

/// An exit edge: `"cancelled"` (the one action that moves a frozen record there) or
/// `{ to = "cancelled", action = "cancel", may_change = [...] }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ExitM {
    To(String),
    Full(ExitFull),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExitFull {
    pub to: String,
    pub action: Option<String>,
    #[serde(default)]
    pub may_change: Vec<String>,
}

/// `lock_date = { field = "date", closed_by = "accounting_period" }` or `{ field, setting }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockDateM {
    pub field: String,
    pub setting: Option<String>,
    pub closed_by: Option<String>,
}

/// `[model.ui]` (D95).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelUiM {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    #[serde(default)]
    pub list: Vec<String>,
    #[serde(default)]
    pub card: Vec<String>,
    pub card_sum: Option<String>,
    #[serde(default)]
    pub quick_create: Vec<String>,
    pub order: Option<String>,
    pub default_view: Option<String>,
    pub menu: Option<String>,
    pub menu_section: Option<String>,
    pub menu_order: Option<i64>,
    pub calendar: Option<CalendarM>,
    pub report: Option<ReportM>,
    #[serde(default)]
    pub section: Vec<SectionM>,
    #[serde(default)]
    pub filter: Vec<FilterM>,
    pub default_filter: Option<String>,
    pub public_url: Option<String>,
}

/// `[model.ui] calendar = { start, end, color }`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CalendarM {
    pub start: String,
    pub end: Option<String>,
    pub color: Option<String>,
}

/// `[model.ui] report = { rows, cols, measure }`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportM {
    pub rows: Option<String>,
    pub cols: Option<String>,
    pub measure: Option<String>,
}

/// `[[model.ui.section]]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SectionM {
    pub label: String,
    pub fields: Vec<String>,
    #[serde(default)]
    pub collapsed: bool,
    #[serde(default)]
    pub show_in: Vec<String>,
}

/// `[[model.ui.filter]]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterM {
    pub label: String,
    #[serde(rename = "where")]
    pub where_: String,
}

/// `[[model.child]]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildM {
    pub model: String,
    pub via: String,
    pub shape: Option<String>,
}

/// `[model.field.ui]` (D95).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldUiM {
    pub display: Option<String>,
    pub aggregate: Option<String>,
    #[serde(default)]
    pub tones: std::collections::BTreeMap<String, String>,
    pub warn_before_days: Option<u32>,
    #[serde(default)]
    pub hidden: bool,
    pub currency_from: Option<String>,
    pub readonly_when: Option<String>,
}

/// `[model.action.ui]` (D95).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionUiM {
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub danger: bool,
    pub confirm: Option<String>,
    pub done: Option<String>,
    pub group: Option<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    pub not_by: Option<String>,
}

/// `[model.access]`: which records a caller may see and change besides the groups (D58).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccessM {
    /// A text field holding the user id (username) of the person the record belongs to.
    pub own: Option<String>,
    /// A ref field: the record is visible when the record it points at is.
    pub via: Option<String>,
    /// A bool field: the record is visible to everyone who may read the model when true.
    pub public_field: Option<String>,
    /// A text field of user ids separated by commas, semicolons, spaces or line breaks (the eight
    /// ASCII separators of `obop_storage::keyexpr::MEMBER_SEPARATORS`; nothing is trimmed): those
    /// people see the record.
    pub shared_with: Option<String>,
    /// The holders of this group (or of any of these groups) see every record.
    pub see_all_group: Option<OneOrMany>,
}

/// A group name or a list of them.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

impl OneOrMany {
    pub fn all(&self) -> Vec<&str> {
        match self {
            Self::One(s) => vec![s.as_str()],
            Self::Many(v) => v.iter().map(String::as_str).collect(),
        }
    }
}

/// `[model.public]`: declarative public exposure (D50).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublicM {
    /// Anonymous visitors may read published records. Needs `published_field` and `fields`.
    #[serde(default)]
    pub read: bool,
    /// A `bool` field (public when true) or a `select` field (public when it equals
    /// `published_value`).
    pub published_field: Option<String>,
    pub published_value: Option<String>,
    /// A select option meaning "was public, retired for good": answered with 410.
    pub gone_value: Option<String>,
    /// The only fields a public read returns.
    #[serde(default)]
    pub fields: Vec<String>,
    pub order_by: Option<String>,
    /// `asc` (default) or `desc`.
    pub order_dir: Option<String>,
    /// Anonymous visitors may create records.
    #[serde(default)]
    pub submit: bool,
    #[serde(default)]
    pub submit_fields: Vec<String>,
    pub rate_limit_per_hour: Option<u32>,
    /// A `secret` text field holding an unguessable token: whoever holds the token may read the
    /// record back through `receipt_fields` (an order confirmation).
    pub receipt_token_field: Option<String>,
    /// A ref to the model that has a token: this record is shown with its parent (order lines).
    pub receipt_parent: Option<String>,
    #[serde(default)]
    pub receipt_fields: Vec<String>,
    /// The server may read every field of the records for its own checks (never public).
    #[serde(default)]
    pub server_read: bool,
    /// Number fields the server changes atomically when it creates an order (stock, a code's
    /// use counter).
    #[serde(default)]
    pub server_adjust: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldM {
    /// `layout = "typed"` (D104): the exact PostgreSQL column type, from the closed list
    /// (`text`, `uuid`, `smallint`, `integer`, `bigint`, `numeric`, `numeric(p,s)`, `date`,
    /// `timestamptz`, `boolean`, `jsonb`, `text[]`, `enum:<name>`).
    pub pg_type: Option<String>,
    /// `layout = "typed"`: `NOT NULL`.
    #[serde(default)]
    pub not_null: bool,
    /// `layout = "typed"`: the column default, a closed form (`now()`, `CURRENT_DATE`,
    /// `gen_random_uuid()`, `(now() AT TIME ZONE 'zone')::date`) or a literal of the type.
    pub pg_default: Option<toml::Value>,
    /// `layout = "typed"`: `always` or `by_default`, on an integer field.
    pub identity: Option<String>,
    /// `layout = "typed"`: a stored generated column, an expression of the closed grammar.
    pub generated: Option<String>,
    /// `layout = "typed"`: the collation of a text column.
    pub collation: Option<String>,
    pub name: String,
    pub description: String,
    /// One of the data classes of CONVENTIONS section 5, or `none` for explicitly non-personal.
    pub class: String,
    #[serde(default)]
    pub personal_data: bool,
    /// Defaults to the model's read group.
    pub group: Option<String>,
    /// Field kind (D47, D60): text, longtext, number, money, date, bool, select, ref, image or
    /// file.
    #[serde(default = "default_kind")]
    pub kind: String,
    /// Allowed values; only for `select`. For a `state` field they are the status order.
    #[serde(default)]
    pub options: Vec<String>,
    /// Target model; only for `ref`.
    pub to: Option<String>,
    /// Must be present and non-null on create. Defaults to false.
    #[serde(default)]
    pub required: bool,
    /// Largest upload in bytes; only for `image` (default 5 MiB) and `file` (default 25 MiB),
    /// at most 64 MiB.
    pub max_bytes: Option<u32>,
    /// `kind = "decimal"`: digits in all, 1 to 38 (D72).
    pub precision: Option<u32>,
    /// `kind = "decimal"`: digits after the point, 0 to 12 and not above the precision.
    pub scale: Option<u32>,
    /// `kind = "decimal"`: `half_even`, `half_up` or `down`. On a stored field it is how the
    /// import path rounds input with too many fractional digits (without it such input is an
    /// error); on a computed field it is how the result and every division are rounded.
    pub round: Option<String>,
    /// Computed when the record is read, from an expression over its fields and child records
    /// (D57): `sum(lines.amount)`, `quantity * unit_price`. Read-only.
    pub computed: Option<String>,
    /// No two records may have the same value (D57).
    #[serde(default)]
    pub unique: bool,
    /// Scope of `unique`: the value need only be unique among records equal in these fields.
    #[serde(default)]
    pub unique_with: Vec<String>,
    /// `kind = "sequence"`: the number template, for example `INV-{year}-{seq:05}`.
    pub format: Option<String>,
    /// `kind = "sequence"`: the action that numbers the record (default: when it is created).
    pub assign_on: Option<String>,
    /// `kind = "sequence"`: numbered records cannot be deleted, so the series has no hole.
    #[serde(default)]
    pub gapless: bool,
    /// `kind = "sequence"`: `never` (default), `year` or `month`.
    pub reset: Option<String>,
    /// `kind = "text"` or `"longtext"`: `model.field` of a select field. The value, when it
    /// equals an option of that field, is shown with the option's label in the active language;
    /// anything else is shown as stored. Display only (D52 amendment).
    pub shows_option_of: Option<String>,
    /// Only with `shows_option_of`: an expression (section 3.8 of docs/MODULES.md, the part the
    /// browser evaluates) on the same record. The label shows only while it holds, because the
    /// field may also hold free text.
    pub when: Option<String>,
    /// `kind = "text"` or `"longtext"` (D90): the most characters (Unicode scalar values, not
    /// bytes) a written value has, 1 to 10,000 for `text` and 1 to 1,000,000 for `longtext`.
    /// Without it the field has the default of its kind (2,048 and 100,000).
    pub max_length: Option<u32>,
    /// `kind = "text"` or `"longtext"` (D90): the fewest characters a written value has, at
    /// least 1 and not above `max_length`. A value is counted as stored: nothing is trimmed.
    pub min_length: Option<u32>,
    /// `kind = "number"`, `"money"` or `"decimal"` (D90): the smallest value, inclusive. A whole
    /// number (a TOML integer) for `number` and `money`; for `decimal` a string (`"0.10"`) or a TOML
    /// integer with at most `scale` fractional digits (fewer are padded to the scale) that fits the
    /// precision. A TOML float is refused because it is not exact.
    pub min: Option<toml::Value>,
    /// As `min`: the largest value, inclusive.
    pub max: Option<toml::Value>,
    /// D95: filled in by the server on create when the field is missing: a literal of the field's
    /// kind, or `"today"`, `"today+N"`, `"$user"`, `"$instance.currency"`, `"$open:<model>"`.
    pub default: Option<toml::Value>,
    /// D95: `ref.field`, copied on create from the record the ref points at when the field is
    /// missing, if the caller may read it.
    pub fill_from: Option<String>,
    /// D95: only the server sets the field; create and update refuse it (`readonly_field`).
    #[serde(default)]
    pub readonly: bool,
    /// D95, a ref field: what the record it names must satisfy, such as
    /// `"active = true && project_id = $project_id"`.
    pub ref_filter: Option<String>,
    /// `[model.field.ui]` (D95).
    pub ui: Option<FieldUiM>,
    /// `kind = "text"` (K45): a named format every written value must have:
    /// `"currency_code"`, `"iban"`, `"vat_id"` or `"email"`.
    pub pattern: Option<String>,
    /// D78: one ascending btree index on this stored field.
    #[serde(default)]
    pub index: bool,
}

/// The registry kind of a manifest field (`sequence` is a text field that is numbered).
fn kind_of(f: &FieldM) -> FieldKind {
    match f.kind.as_str() {
        "longtext" => FieldKind::LongText,
        "number" => FieldKind::Number,
        "money" => FieldKind::Money,
        "date" => FieldKind::Date,
        "datetime" => FieldKind::Datetime,
        "decimal" => FieldKind::Decimal {
            precision: f.precision.unwrap_or(0) as u8,
            scale: f.scale.unwrap_or(0) as u8,
            round: f.round.as_deref().and_then(obop_values::Round::parse),
        },
        "bool" => FieldKind::Bool,
        "select" => FieldKind::Select(
            f.options
                .iter()
                .map(|o| intern(o))
                .collect::<Vec<_>>()
                .into(),
        ),
        "ref" => FieldKind::Ref(intern(f.to.as_deref().unwrap_or(""))),
        "image" => FieldKind::Image(f.max_bytes.unwrap_or(0)),
        "file" => FieldKind::File(f.max_bytes.unwrap_or(0)),
        "numeric" => FieldKind::Numeric,
        "json" => FieldKind::Json,
        "text_list" => FieldKind::TextList,
        _ => FieldKind::Text,
    }
}

/// One bound of `min` or `max` (D90) as the registry holds it. A `number` or `money` bound is a
/// TOML integer; a `decimal` bound is a string (or an integer) that fits the field's precision,
/// with at most `scale` fractional digits, and is kept at the scale of the field. A float is
/// refused: it is not exact.
fn bound_of(key: &str, v: &toml::Value, f: &FieldM) -> Result<Bound, String> {
    use toml::Value as T;
    match (f.kind.as_str(), v) {
        ("number" | "money", T::Integer(n)) => Ok(Bound::Int(*n)),
        ("number" | "money", T::Float(_)) => Err(format!(
            "`{key}` must be a whole number for kind {:?}, not a float",
            f.kind
        )),
        ("number" | "money", _) => Err(format!(
            "`{key}` must be a whole number (a TOML integer without quotes) for kind {:?}",
            f.kind
        )),
        ("decimal", T::Float(_)) => Err(format!(
            "`{key}` of a decimal field must be written as a string such as \"0.10\": a TOML float is not exact"
        )),
        ("decimal", T::String(_) | T::Integer(_)) => {
            let text = match v {
                T::String(s) => s.clone(),
                other => other.to_string(),
            };
            let (Some(p), Some(sc)) = (f.precision, f.scale) else {
                return Err(format!(
                    "`{key}` needs the precision and scale of the decimal"
                ));
            };
            obop_values::Decimal::parse_for(&text, p as u8, sc as u8, None)
                .map(Bound::Dec)
                .map_err(|e| {
                    format!(
                        "`{key}` {text:?} is not a decimal that fits decimal({p}, {sc}) with at most {sc} digits after the point: {e}"
                    )
                })
        }
        ("decimal", _) => Err(format!(
            "`{key}` of a decimal field must be a string such as \"0.10\""
        )),
        // A day, as a string or a TOML local date (`min = 1900-01-01`).
        ("date", T::String(_) | T::Datetime(_)) => {
            let text = match v {
                T::String(s) => s.clone(),
                other => other.to_string(),
            };
            Bound::date(&text).ok_or_else(|| {
                format!("`{key}` {text:?} of a date field must be a real day written as YYYY-MM-DD")
            })
        }
        ("date", _) => Err(format!(
            "`{key}` of a date field must be a day such as \"1900-01-01\""
        )),
        _ => Err(format!(
            "`min` and `max` are only valid for kind \"number\", \"money\", \"decimal\" or \"date\", not {:?}",
            f.kind
        )),
    }
}

/// The named format of a text field (K45), parsed; whether the kind takes one is the gate's.
fn pattern_of(f: &FieldM) -> Result<Option<obop_registry::Pattern>, String> {
    f.pattern
        .as_deref()
        .map(|p| {
            obop_registry::Pattern::parse(p).ok_or_else(|| {
                format!(
                    "`pattern` {p:?} is not a known format; use \"currency_code\", \"iban\", \"vat_id\" or \"email\""
                )
            })
        })
        .transpose()
}

/// The limits a field declares (D90), parsed; their meaning (which kind they fit, `min` above
/// `max`, a length above the cap) is the D41 gate's, which `field_def` runs on the result.
fn limits_of(f: &FieldM) -> Result<Limits, String> {
    Ok(Limits {
        min_length: f.min_length,
        max_length: f.max_length,
        min: f.min.as_ref().map(|v| bound_of("min", v, f)).transpose()?,
        max: f.max.as_ref().map(|v| bound_of("max", v, f)).transpose()?,
        pattern: pattern_of(f)?,
    })
}

/// A field of `f`'s kind and limits, to hold a value against (`set_default`).
pub(crate) fn probe(f: &FieldM) -> Result<FieldDef, String> {
    Ok(
        FieldDef::new(intern(&f.name), "", DataClass::None, false, "")
            .kind(kind_of(f))
            .with_limits(limits_of(f)?),
    )
}

/// Whether `v` is a value the field can hold, for `set_default`. `installed` is true when the
/// manifest is the text of a package that is already installed: the step was checked, or not
/// needed, when that copy went in, and it is read as the previous core read it (a float for a
/// number or money field is let through, no limit applies), so that a server still starts with
/// the module its data belongs to. Only an install or an upgrade refuses what D90 refuses.
fn default_matches(f: &FieldM, v: &toml::Value, installed: bool) -> Result<(), String> {
    use toml::Value as T;
    let ok = match (f.kind.as_str(), v) {
        ("text" | "longtext" | "date" | "ref", T::String(_)) => true,
        // A whole number: a float is not stored by a write either, and it would also skip the
        // bounds of the field (D90).
        ("number" | "money", T::Integer(_)) => true,
        // The previous core let a float through here, so an installed package may carry one.
        ("number" | "money", T::Float(_)) if installed => true,
        ("datetime", T::String(s)) => obop_values::Instant::parse(s).is_ok(),
        // A decimal default is a string ("12.50") or a whole number; a TOML float is not exact.
        ("decimal", T::String(s)) => match (f.precision, f.scale) {
            (Some(p), Some(sc)) => {
                obop_values::Decimal::parse_for(s, p as u8, sc as u8, None).is_ok()
            }
            _ => false,
        },
        ("decimal", T::Integer(n)) => match (f.precision, f.scale) {
            (Some(p), Some(sc)) => {
                obop_values::Decimal::parse_for(&n.to_string(), p as u8, sc as u8, None).is_ok()
            }
            _ => false,
        },
        ("bool", T::Boolean(_)) => true,
        ("select", T::String(s)) => f.options.iter().any(|o| o == s),
        ("select", _) => false,
        _ => false,
    };
    if ok {
        if installed { Ok(()) } else { limits_hold(f, v) }
    } else {
        Err(format!(
            "the value does not fit the {} field {}{}",
            f.kind,
            f.name,
            if f.kind == "select" {
                format!(" (options: {})", f.options.join(", "))
            } else if matches!(f.kind.as_str(), "image" | "file" | "sequence") {
                " (it cannot be given a default)".to_string()
            } else if matches!(f.kind.as_str(), "number" | "money") {
                " (a whole number, written without a decimal point)".to_string()
            } else {
                String::new()
            }
        ))
    }
}

/// A `set_default` value is held to the limits of its field like any write (D90): a step cannot
/// store what the field would refuse. A field whose limits do not parse is reported where its
/// limits are read, not here.
fn limits_hold(f: &FieldM, v: &toml::Value) -> Result<(), String> {
    use toml::Value as T;
    let Ok(d) = probe(f) else { return Ok(()) };
    let refused = |b: obop_registry::Breach, shown: &str| {
        format!(
            "the value is outside the limits of {}: it must be {}",
            f.name,
            b.detail(shown)
        )
    };
    match (f.kind.as_str(), v) {
        ("text" | "longtext", T::String(s)) => d.check_text(s).map_err(|b| refused(b, "")),
        ("number" | "money", T::Integer(n)) => {
            d.check_int(*n).map_err(|b| refused(b, &n.to_string()))
        }
        ("decimal", T::String(_) | T::Integer(_)) => {
            let (Some(p), Some(sc)) = (f.precision, f.scale) else {
                return Ok(());
            };
            let text = match v {
                T::String(s) => s.clone(),
                other => other.to_string(),
            };
            match obop_values::Decimal::parse_for(&text, p as u8, sc as u8, None) {
                Ok(x) => d.check_decimal(x).map_err(|b| refused(b, &x.to_string())),
                Err(_) => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

fn default_kind() -> String {
    "text".into()
}

/// A state transition: set `field` to `to`, only when it currently equals `from` (if given).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionM {
    pub name: String,
    pub description: String,
    pub field: String,
    pub from: Option<String>,
    pub to: String,
    /// Defaults to the model's write group.
    pub group: Option<String>,
    /// Agents may only propose it (D18). Defaults to false.
    #[serde(default)]
    pub approval: bool,
    /// What the action does besides moving the state, in the same operation (D56).
    #[serde(default)]
    pub effect: Vec<EffectM>,
    /// Conditions that must hold before the action runs (D56).
    #[serde(default)]
    pub assert: Vec<AssertM>,
    /// `[model.action.ui]` (D95).
    pub ui: Option<ActionUiM>,
}

/// An assertion: an expression, or an expression with the message to show when it fails and a
/// `key` to translate the message by.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum AssertM {
    Plain(String),
    Full(AssertFull),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertFull {
    pub expr: String,
    pub message: Option<String>,
    /// A short name, unique in the action (`[a-z_]{1,40}`): `[labels.<lang>.model.<m>.action.<a>.assert.<key>]`
    /// translates the message, and a REST refusal names it as `assert_key`.
    pub key: Option<String>,
}

/// `[[model.action.effect]]` (D56): one thing an action does in the same operation as its
/// transition.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectM {
    /// `create`, `update`, `adjust`, `set_state` or `set` (D95: fields of the record itself).
    pub kind: String,
    /// The model of the records created or changed; for `set` the model of the action (it may
    /// be left out).
    #[serde(default)]
    pub model: String,
    /// `create`: a name that later effects use as `$created.name`.
    #[serde(rename = "as")]
    pub name: Option<String>,
    /// Repeat once per child record of this record (a model with a ref to this one).
    pub for_each: Option<String>,
    pub for_each_via: Option<String>,
    /// Run only when this expression about the record is true.
    pub when: Option<String>,
    /// `create`: field = value.
    pub map: Option<std::collections::BTreeMap<String, toml::Value>>,
    /// `update`: field = value.
    pub set: Option<std::collections::BTreeMap<String, toml::Value>>,
    /// `update`, `adjust`, `set_state`: a ref field of this record naming the record to act on.
    #[serde(rename = "ref")]
    pub ref_field: Option<String>,
    /// `update`, `set_state`: act on every record of `model` that refers to this one.
    #[serde(default)]
    pub children: bool,
    /// With `children`: which ref field, if the model has several to this one.
    pub via: Option<String>,
    /// `adjust`: find the one record whose fields equal these values.
    #[serde(rename = "match")]
    pub match_fields: Option<std::collections::BTreeMap<String, toml::Value>>,
    /// `adjust`: the number or money field to change.
    pub field: Option<String>,
    /// `adjust`: `add` or `subtract`.
    pub op: Option<String>,
    /// `adjust`: the amount, `$self.quantity` or a whole number.
    pub by: Option<toml::Value>,
    /// `adjust` with `match`: create the record when none matches.
    #[serde(default)]
    pub create_missing: bool,
    /// `adjust`: the field may not end below this.
    pub min: Option<i64>,
    /// `set_state`: the action of `model` to run.
    pub action: Option<String>,
}

fn ident_ok(s: &str) -> bool {
    let mut c = s.chars();
    c.next().is_some_and(|f| f.is_ascii_lowercase())
        && s.len() <= 40
        && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '_')
}

fn group_ok(g: &str) -> bool {
    g.split_once('.')
        .is_some_and(|(a, b)| ident_ok(a) && ident_ok(b))
}

/// An `https://` URL without whitespace or control characters, at most 200 long.
fn https_url_ok(u: &str) -> bool {
    u.len() <= 200
        && u.strip_prefix("https://").is_some_and(|rest| {
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            !host.is_empty()
                && host.contains('.')
                && !host.starts_with(['.', '-'])
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':')
        })
        && !u.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn keyword_ok(k: &str) -> bool {
    (2..=24).contains(&k.len())
        && k.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && k.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn icon_ok(i: &str) -> bool {
    i.len() <= 30
        && i.starts_with(|c: char| c.is_ascii_lowercase())
        && i.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A dependency declared by a module: the id and what version it must have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    pub id: String,
    pub req: Req,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_as(text, false)
    }

    /// As [`Manifest::parse`], for the text of a package that is already installed: the one name
    /// that was free when it was installed and is taken now, an action called `history`, is let
    /// through, so a server still starts with the module its data belongs to (see
    /// [`Manifest::to_module_installed`]). Everything else is checked as for an upload.
    pub fn parse_installed(text: &str) -> Result<Self, String> {
        Self::parse_as(text, true)
    }

    fn parse_as(text: &str, installed: bool) -> Result<Self, String> {
        if text.len() > MAX_BYTES {
            return Err(format!("manifest is larger than {} KiB", MAX_BYTES / 1024));
        }
        let mut m: Manifest =
            toml::from_str(text).map_err(|e| format!("invalid obop.toml: {e}"))?;
        m.text = text.to_string();
        m.desugar_unique_indexes()?;
        m.validate(installed)?;
        Ok(m)
    }

    /// The manifest `text` joined with a sibling labels document (`<id>.labels.toml`, only
    /// `[labels.<lang>...]` tables). Both are plain TOML, so the combined document is their
    /// concatenation; that text is what is stored, installed and served.
    pub fn combine(text: &str, labels: &str) -> String {
        if labels.trim().is_empty() {
            return text.to_string();
        }
        format!("{}\n\n{labels}", text.trim_end())
    }

    /// The structure labels may refer to.
    pub fn shape(&self) -> Shape {
        Shape {
            models: self
                .model
                .iter()
                .map(|m| {
                    (
                        m.name.clone(),
                        ModelShape {
                            fields: m
                                .field
                                .iter()
                                .map(|f| {
                                    (
                                        f.name.clone(),
                                        (f.kind == "select")
                                            .then(|| f.options.iter().cloned().collect()),
                                    )
                                })
                                .collect(),
                            actions: m
                                .action
                                .iter()
                                .map(|a| {
                                    (
                                        a.name.clone(),
                                        a.assert
                                            .iter()
                                            .filter_map(|x| match x {
                                                AssertM::Full(f) if f.message.is_some() => {
                                                    f.key.clone()
                                                }
                                                _ => None,
                                            })
                                            .collect(),
                                    )
                                })
                                .chain(
                                    m.extension
                                        .iter()
                                        .map(|e| (e.name.clone(), Default::default())),
                                )
                                .collect(),
                            guard_message: m.guard.as_ref().is_some_and(|g| g.message.is_some()),
                            rules: m
                                .rule
                                .iter()
                                .map(|r| r.key.clone())
                                .chain(m.no_overlap.iter().map(|n| n.rule.clone()))
                                .collect(),
                            filters: m
                                .ui
                                .iter()
                                .flat_map(|u| &u.filter)
                                .map(|f| obop_registry::labels::filter_key(&f.label))
                                .collect(),
                            sections: m
                                .ui
                                .iter()
                                .flat_map(|u| &u.section)
                                .map(|s| obop_registry::labels::filter_key(&s.label))
                                .collect(),
                            confirms: m
                                .action
                                .iter()
                                .filter(|a| a.ui.as_ref().is_some_and(|u| u.confirm.is_some()))
                                .map(|a| a.name.clone())
                                .collect(),
                            dones: m
                                .action
                                .iter()
                                .filter(|a| a.ui.as_ref().is_some_and(|u| u.done.is_some()))
                                .map(|a| a.name.clone())
                                .collect(),
                        },
                    )
                })
                .collect(),
        }
    }

    /// Structural rules that need no knowledge of what is already installed.
    fn validate(&self, installed: bool) -> Result<(), String> {
        let id = &self.module.id;
        if !ident_ok(id) {
            return Err(format!(
                "module id {id:?} must be lowercase letters, digits and _, starting with a letter"
            ));
        }
        if Version::parse(&self.module.version).is_err() {
            return Err("version must look like 1.2.3".into());
        }
        if self.module.name.trim().is_empty() || self.module.description.trim().is_empty() {
            return Err("module needs a name and a description".into());
        }
        self.validate_meta()?;
        self.validate_extensions()?;
        if self.model.len() > MAX_MODELS
            || self.model.iter().map(|m| m.field.len()).sum::<usize>() > MAX_FIELDS
        {
            return Err("package is too large".into());
        }
        let mut seen = std::collections::HashSet::new();
        for m in &self.model {
            if !ident_ok(&m.name) || !(m.name == *id || m.name.starts_with(&format!("{id}_"))) {
                return Err(format!(
                    "model {:?} must be {id:?} or start with \"{id}_\"",
                    m.name
                ));
            }
            if !seen.insert(&m.name) {
                return Err(format!("model {} is declared twice", m.name));
            }
            Self::validate_history(m)?;
            if m.read_only
                && m.public
                    .as_ref()
                    .is_some_and(|p| p.submit || !p.server_adjust.is_empty())
            {
                return Err(format!(
                    "{}: a read-only model cannot take public submissions or server_adjust: an anonymous visitor would write it",
                    m.name
                ));
            }
            for g in [&m.read_group, &m.write_group]
                .into_iter()
                .chain(m.field.iter().filter_map(|f| f.group.as_ref()))
                .chain(m.action.iter().filter_map(|a| a.group.as_ref()))
            {
                if !group_ok(g) {
                    return Err(format!("permission group {g:?} must look like module.role"));
                }
            }
            if let Some(a) = &m.access {
                for g in a.see_all_group.iter().flat_map(OneOrMany::all) {
                    if !group_ok(g) {
                        return Err(format!(
                            "{}.access: see_all_group {g:?} must look like module.role",
                            m.name
                        ));
                    }
                }
            }
            let mut names = std::collections::HashSet::new();
            for f in &m.field {
                if !ident_ok(&f.name) || f.name == "id" || !names.insert(&f.name) {
                    return Err(format!("{}.{}: bad or repeated field name", m.name, f.name));
                }
                if DataClass::parse(&f.class).is_none() {
                    return Err(format!(
                        "{}.{}: unknown data class {:?}",
                        m.name, f.name, f.class
                    ));
                }
                self.check_kind(m, f)?;
            }
            let mut actions = std::collections::HashSet::new();
            for a in &m.action {
                let later = LATER_GENERATED.contains(&a.name.as_str());
                let generated =
                    GENERATED_COMMANDS.contains(&a.name.as_str()) && !(installed && later);
                if !ident_ok(&a.name) || generated {
                    let hint = if later {
                        format!(
                            " (it is a generated command: {}; call the action `{}` instead)",
                            obop_registry::generated_what(&a.name),
                            obop_registry::rename_hint(&a.name)
                        )
                    } else {
                        String::new()
                    };
                    return Err(format!("{}: bad action name {:?}{hint}", m.name, a.name));
                }
                if !actions.insert(&a.name) {
                    return Err(format!("{}: action {:?} is declared twice", m.name, a.name));
                }
                let Some(f) = m.field.iter().find(|f| f.name == a.field) else {
                    return Err(format!(
                        "{}.{}: acts on undeclared field {:?}",
                        m.name, a.name, a.field
                    ));
                };
                if f.kind != "select" {
                    return Err(format!(
                        "{}.{}: acts on {}, which is a {} field; an action moves a select field between its options",
                        m.name, a.name, f.name, f.kind
                    ));
                }
                for v in a.from.iter().chain(std::iter::once(&a.to)) {
                    if !f.options.contains(v) {
                        return Err(format!(
                            "{}.{}: {v:?} is not one of the options of {} ({})",
                            m.name,
                            a.name,
                            f.name,
                            f.options.join(", ")
                        ));
                    }
                }
                if a.from.as_ref() == Some(&a.to) {
                    return Err(format!(
                        "{}.{}: `from` and `to` are both {:?}; an action must change the state",
                        m.name, a.name, a.to
                    ));
                }
            }
        }
        // Expressions, formats and effects must at least read correctly; their meaning is
        // checked against the models by the gate (`to_module`).
        self.build_models()?;
        self.public_specs()?;
        check_labels(&self.labels, &self.shape())?;
        self.validate_migrations(installed)?;
        Ok(())
    }

    /// `[[model.index]] unique = true` is D57's `unique` of its first field with the others as
    /// `unique_with`, so one uniqueness path remains (D78 Decision 1). It is moved out of the
    /// declared indexes here, before anything else reads the manifest.
    fn desugar_unique_indexes(&mut self) -> Result<(), String> {
        for m in &mut self.model {
            let mut kept = Vec::new();
            for ix in std::mem::take(&mut m.index) {
                if !ix.unique {
                    kept.push(ix);
                    continue;
                }
                let at = format!("{}: index {:?}", m.name, ix.fields);
                if matches!(ix.kind.as_deref(), Some(k) if k != "btree") {
                    return Err(format!("{at}: unique needs a btree index"));
                }
                if !ix.where_.is_empty() {
                    return Err(format!(
                        "{at}: a unique index takes no where (a partial unique index is not supported)"
                    ));
                }
                if ix.fields.is_empty() || ix.fields.len() > 4 {
                    return Err(format!("{at}: an index has 1 to 4 fields"));
                }
                if let Some(d) = ix.fields.iter().find(|f| f.starts_with('-')) {
                    return Err(format!("{at}: unique has no direction, {d:?}"));
                }
                let first = &ix.fields[0];
                let Some(f) = m.field.iter_mut().find(|f| f.name == *first) else {
                    return Err(format!("{at}: {first} is not a field of {}", m.name));
                };
                if f.unique {
                    return Err(format!(
                        "{at}: {first} is already unique; declare one unique rule per field"
                    ));
                }
                f.unique = true;
                f.unique_with = ix.fields[1..].to_vec();
            }
            m.index = kept;
        }
        Ok(())
    }

    /// The declared indexes of a model as registry definitions: `index = true` on fields, then
    /// each `[[model.index]]`. Their meaning is checked by the gate (`obop_registry::index`).
    fn declared_indexes(m: &ModelM) -> Result<Vec<obop_registry::IndexDef>, String> {
        use obop_registry::{CondOp, IndexCond, IndexDef, IndexKind, Lit};
        let lit = |v: &toml::Value, at: &str| -> Result<Lit, String> {
            match v {
                toml::Value::String(s) => Ok(Lit::Text(s.clone())),
                toml::Value::Integer(i) => Ok(Lit::Int(*i)),
                toml::Value::Boolean(b) => Ok(Lit::Bool(*b)),
                _ => Err(format!(
                    "{at}: a where value is a string, an integer or a boolean"
                )),
            }
        };
        let mut out = Vec::new();
        for f in m.field.iter().filter(|f| f.index) {
            out.push(IndexDef {
                cols: vec![(intern(&f.name), false)],
                kind: IndexKind::Btree,
                filter: Vec::new(),
            });
        }
        for (i, ix) in m.index.iter().enumerate() {
            let at = format!("{}: index {}", m.name, i + 1);
            let kind = match ix.kind.as_deref() {
                None | Some("btree") => IndexKind::Btree,
                Some("trigram") => IndexKind::Trigram,
                Some(k) => {
                    return Err(format!(
                        "{at}: kind must be btree or trigram, not {k:?} (a members index is made for access.shared_with)"
                    ));
                }
            };
            let mut cols = Vec::new();
            for f in &ix.fields {
                let (name, desc) = match f.strip_prefix('-') {
                    Some(n) => (n, true),
                    None => (f.as_str(), false),
                };
                if !ident_ok(name) {
                    return Err(format!("{at}: {f:?} is not a field name"));
                }
                cols.push((intern(name), desc));
            }
            let mut filter = Vec::new();
            for w in &ix.where_ {
                if !ident_ok(&w.field) {
                    return Err(format!("{at}: where: {:?} is not a field name", w.field));
                }
                let (op, values) = match w.op.as_str() {
                    "eq" | "ne" => {
                        let v = w.value.as_ref().ok_or_else(|| {
                            format!("{at}: where: {} on {} needs a value", w.op, w.field)
                        })?;
                        (
                            if w.op == "eq" { CondOp::Eq } else { CondOp::Ne },
                            vec![lit(v, &at)?],
                        )
                    }
                    "in" => {
                        let vs = w.values.as_ref().ok_or_else(|| {
                            format!("{at}: where: in on {} needs values = [...]", w.field)
                        })?;
                        (
                            CondOp::In,
                            vs.iter().map(|v| lit(v, &at)).collect::<Result<_, _>>()?,
                        )
                    }
                    "is_null" => {
                        let yes = match &w.value {
                            None => true,
                            Some(toml::Value::Boolean(b)) => *b,
                            Some(_) => {
                                return Err(format!(
                                    "{at}: where: is_null takes value = true or false"
                                ));
                            }
                        };
                        (CondOp::IsNull(yes), Vec::new())
                    }
                    o => {
                        return Err(format!(
                            "{at}: where: op must be eq, ne, in or is_null, not {o:?}"
                        ));
                    }
                };
                filter.push(IndexCond {
                    field: intern(&w.field),
                    op,
                    values,
                });
            }
            out.push(IndexDef { cols, kind, filter });
        }
        Ok(out)
    }

    /// The three history keys of a model (D75) say one thing between them.
    fn validate_history(m: &ModelM) -> Result<(), String> {
        let (name, reason) = (&m.name, m.history_reason.as_deref().map(str::trim));
        match m.history.as_deref() {
            None | Some("full") => {
                if reason.is_some() {
                    return Err(format!(
                        "{name}: history_reason only goes with history = \"none\""
                    ));
                }
            }
            Some("none") => {
                if reason.is_none_or(str::is_empty) {
                    return Err(format!(
                        "{name}: history = \"none\" needs a history_reason that says why the changes of its records need not be kept"
                    ));
                }
                if m.history_retention_days.is_some() {
                    return Err(format!(
                        "{name}: history_retention_days means nothing with history = \"none\""
                    ));
                }
            }
            Some(other) => {
                return Err(format!(
                    "{name}: history must be \"full\" or \"none\", not {other:?}"
                ));
            }
        }
        if m.history_retention_days == Some(0) {
            return Err(format!("{name}: history_retention_days must be at least 1"));
        }
        Ok(())
    }

    /// `[[migration]]` (D63): each step names a model and field of this package and says what to
    /// do to the records of an older version. The steps are checked against the shape of this
    /// version, so a step that could never run is refused when the package is read.
    fn validate_migrations(&self, installed: bool) -> Result<(), String> {
        if self.migration.len() > 100 {
            return Err("a package may declare at most 100 migration steps".into());
        }
        for (i, st) in self.migration.iter().enumerate() {
            let at = format!("migration {} ({} {}.{})", i + 1, st.op, st.model, st.field);
            let from = Req::parse(&st.from).map_err(|e| format!("{at}: from: {e}"))?;
            if !from.is_satisfiable() {
                return Err(format!("{at}: from = {:?} matches no version", st.from));
            }
            let Some(model) = self.model.iter().find(|m| m.name == st.model) else {
                return Err(format!(
                    "{at}: the package declares no model {}; a step can only change this package's own models",
                    st.model
                ));
            };
            if !ident_ok(&st.field) {
                return Err(format!("{at}: {:?} is not a field name", st.field));
            }
            let exists = |name: &str| model.field.iter().find(|f| f.name == name);
            match st.op.as_str() {
                "rename_field" => {
                    let Some(to) = &st.to else {
                        return Err(format!("{at}: rename_field needs `to`, the new name"));
                    };
                    if exists(to).is_none() {
                        return Err(format!(
                            "{at}: the new name {to} is not a field of {} in this version",
                            st.model
                        ));
                    }
                    // A field that became computed keeps no stored value of its own (the computed
                    // value is read instead), so its old stored values may move to a new field.
                    if exists(&st.field).is_some_and(|f| f.computed.is_none()) {
                        return Err(format!(
                            "{at}: {} is still a stored field of {} in this version, so it is not renamed away",
                            st.field, st.model
                        ));
                    }
                    if st.value.is_some() || st.confirm {
                        return Err(format!("{at}: rename_field takes only `to`"));
                    }
                }
                "set_default" => {
                    let Some(f) = exists(&st.field) else {
                        return Err(format!(
                            "{at}: {} is not a field of {} in this version",
                            st.field, st.model
                        ));
                    };
                    let Some(v) = &st.value else {
                        return Err(format!("{at}: set_default needs `value`"));
                    };
                    default_matches(f, v, installed).map_err(|e| format!("{at}: {e}"))?;
                    if st.to.is_some() || st.confirm {
                        return Err(format!("{at}: set_default takes only `value`"));
                    }
                }
                "drop_field" => {
                    if exists(&st.field).is_some() {
                        return Err(format!(
                            "{at}: {} is still a field of {} in this version, so there is nothing to drop",
                            st.field, st.model
                        ));
                    }
                    if !st.confirm {
                        return Err(format!(
                            "{at}: dropping a field deletes its values from every record; add confirm = true to say so"
                        ));
                    }
                    if st.to.is_some() || st.value.is_some() {
                        return Err(format!("{at}: drop_field takes only `confirm`"));
                    }
                }
                "reformat_field" => {
                    // D72: rewrite the stored values of a decimal or datetime field in the form of
                    // its current shape (after a change of `scale` or `precision`).
                    let Some(f) = exists(&st.field) else {
                        return Err(format!(
                            "{at}: {} is not a field of {} in this version",
                            st.field, st.model
                        ));
                    };
                    if !matches!(f.kind.as_str(), "decimal" | "datetime") {
                        return Err(format!(
                            "{at}: reformat_field is for decimal and datetime fields, and {} is {}",
                            st.field, f.kind
                        ));
                    }
                    if f.computed.is_some() {
                        return Err(format!(
                            "{at}: {} is computed and stores nothing, so there is nothing to reformat",
                            st.field
                        ));
                    }
                    if st.to.is_some() || st.value.is_some() || st.confirm {
                        return Err(format!("{at}: reformat_field takes no other key"));
                    }
                }
                "fill_from" => {
                    // Q8: the value a field's `fill_from` gives a new record, for the records made
                    // before the field had it: copied through a ref, never over a value.
                    let Some(f) = exists(&st.field) else {
                        return Err(format!(
                            "{at}: {} is not a field of {} in this version",
                            st.field, st.model
                        ));
                    };
                    let Some((via, from)) = st.source.as_deref().and_then(|s| s.split_once('.'))
                    else {
                        return Err(format!(
                            "{at}: fill_from needs `source = \"ref.field\"`, the ref of {} and the field of the record it points at",
                            st.model
                        ));
                    };
                    let Some(r) = exists(via).filter(|r| r.kind == "ref") else {
                        return Err(format!("{at}: {via} is not a ref field of {}", st.model));
                    };
                    if let Some(target) = self.model.iter().find(|m| Some(&m.name) == r.to.as_ref())
                    {
                        let Some(src) = target.field.iter().find(|x| x.name == from) else {
                            return Err(format!("{at}: {from} is not a field of {}", target.name));
                        };
                        if src.kind != f.kind || src.to != f.to {
                            return Err(format!(
                                "{at}: {}.{from} is a {} and {} is a {}; the kinds must be the same",
                                target.name, src.kind, st.field, f.kind
                            ));
                        }
                    }
                    if f.computed.is_some() || st.to.is_some() || st.value.is_some() || st.confirm {
                        return Err(format!(
                            "{at}: fill_from fills a stored field and takes only `source`"
                        ));
                    }
                }
                "link_by_name" => {
                    // R8: a ref set from a text field that names the record (`head` -> `head_id`).
                    let Some(f) = exists(&st.field).filter(|f| f.kind == "ref") else {
                        return Err(format!(
                            "{at}: {} is not a ref field of {} in this version",
                            st.field, st.model
                        ));
                    };
                    let Some(src) = st.source.as_deref().and_then(exists) else {
                        return Err(format!(
                            "{at}: link_by_name needs `source`, a text field of {} in this version",
                            st.model
                        ));
                    };
                    if !matches!(src.kind.as_str(), "text" | "") {
                        return Err(format!("{at}: {} is not a text field", src.name));
                    }
                    if let Some(target) = self.model.iter().find(|m| Some(&m.name) == f.to.as_ref())
                        && !target.field.iter().any(|x| x.name == "name")
                    {
                        return Err(format!(
                            "{at}: {} has no field name to match against",
                            target.name
                        ));
                    }
                    if st.to.is_some() || st.value.is_some() || st.confirm {
                        return Err(format!("{at}: link_by_name takes only `source`"));
                    }
                }
                other => {
                    return Err(format!(
                        "{at}: unknown op {other:?} (use rename_field, set_default, drop_field, reformat_field, fill_from or link_by_name)"
                    ));
                }
            }
            if st.source.is_some() && !matches!(st.op.as_str(), "fill_from" | "link_by_name") {
                return Err(format!(
                    "{at}: `source` belongs to fill_from and link_by_name only"
                ));
            }
        }
        Ok(())
    }

    /// The `[module]` keys of D55: licence, links, keywords, categories, core requirement,
    /// maturity, summary and the dependency tables. Every one is optional here; the catalogue
    /// rules that make some of them required are in `catalog_problems`.
    fn validate_meta(&self) -> Result<(), String> {
        let m = &self.module;
        let s = &m.summary;
        if s.chars().count() > 140 || s.contains('\n') {
            return Err("summary must be one line of at most 140 characters".into());
        }
        if m.author.chars().count() > 100 {
            return Err("author is longer than 100 characters".into());
        }
        if m.authors.len() > 10
            || m.authors
                .iter()
                .any(|a| a.trim().is_empty() || a.chars().count() > 100)
        {
            return Err("authors takes at most 10 names of 1 to 100 characters".into());
        }
        if !m.license.is_empty() {
            spdx::check(&m.license).map_err(|e| format!("license: {e}"))?;
        }
        for (key, url) in [
            ("homepage", &m.homepage),
            ("repository", &m.repository),
            ("documentation", &m.documentation),
            ("support", &m.support),
        ] {
            if !url.is_empty() && !https_url_ok(url) {
                return Err(format!(
                    "{key} must be an https:// URL (got {url:?}); plain http and other schemes are refused"
                ));
            }
        }
        if m.keywords.len() > 10 {
            return Err("keywords takes at most 10 entries".into());
        }
        let mut seen = std::collections::HashSet::new();
        for k in &m.keywords {
            if !keyword_ok(k) || !seen.insert(k) {
                return Err(format!(
                    "keyword {k:?} must be unique, 2 to 24 lowercase letters, digits or -"
                ));
            }
        }
        if m.categories.len() > 3 {
            return Err("categories takes at most 3 entries".into());
        }
        for (i, c) in m.categories.iter().enumerate() {
            if !MODULE_CATEGORIES.contains(&c.as_str()) {
                return Err(format!(
                    "unknown category {c:?} (use {})",
                    MODULE_CATEGORIES.join(", ")
                ));
            }
            if m.categories[..i].contains(c) {
                return Err(format!("category {c:?} is listed twice"));
            }
        }
        if !m.icon.is_empty() && !icon_ok(&m.icon) {
            return Err(format!(
                "icon {:?} must be a lowercase icon name such as \"project\"",
                m.icon
            ));
        }
        if !m.maturity.is_empty() && !MATURITIES.contains(&m.maturity.as_str()) {
            return Err(format!(
                "maturity must be one of {} (got {:?})",
                MATURITIES.join(", "),
                m.maturity
            ));
        }
        if m.changelog.chars().count() > 8000 {
            return Err("changelog is longer than 8000 characters".into());
        }
        if m.requires_core.trim().is_empty() {
            return Err(
                "requires_core is required: declare the core versions this module runs on, for example requires_core = \"^0.2\" or \">=0.2, <0.4\""
                    .into(),
            );
        }
        let core = Req::parse(&m.requires_core).map_err(|e| format!("requires_core: {e}"))?;
        if !core.is_satisfiable() {
            return Err(format!(
                "requires_core = {:?} matches no version: the range is empty",
                m.requires_core
            ));
        }
        if !m.depends.is_empty() {
            return Err(format!(
                "depends = [...] is no longer accepted: every dependency must name the versions it supports. Write [module.dependencies] with a range for each, for example {} = \">=0.1, <1\"",
                m.depends[0]
            ));
        }
        if m.dependencies.len() > 20 {
            return Err("a module may declare at most 20 dependencies".into());
        }
        for (d, req) in &m.dependencies {
            if !ident_ok(d) {
                return Err(format!("[module.dependencies]: {d:?} is not a module id"));
            }
            if req.trim().is_empty() {
                return Err(format!(
                    "[module.dependencies] {d}: the version range is empty; write the versions of {d} this module supports, for example {d} = \">=0.1, <1\""
                ));
            }
            let r = Req::parse(req).map_err(|e| format!("[module.dependencies] {d}: {e}"))?;
            if !r.is_satisfiable() {
                return Err(format!(
                    "[module.dependencies] {d} = {req:?} matches no version: the range is empty"
                ));
            }
        }
        if m.dependencies.contains_key(&m.id) {
            return Err(format!("{} depends on itself", m.id));
        }
        if m.supported_modules.len() > 20 {
            return Err("a module may declare at most 20 supported modules".into());
        }
        for (id, req) in &m.supported_modules {
            if !ident_ok(id) || id == &m.id {
                return Err(format!(
                    "[module.supported_modules]: {id:?} is not another module id"
                ));
            }
            if m.dependencies.contains_key(id) {
                return Err(format!(
                    "[module.supported_modules] {id}: already a required dependency"
                ));
            }
            if req.trim().is_empty() {
                return Err(format!(
                    "[module.supported_modules] {id}: the version range is empty"
                ));
            }
            let r = Req::parse(req).map_err(|e| format!("[module.supported_modules] {id}: {e}"))?;
            if !r.is_satisfiable() {
                return Err(format!(
                    "[module.supported_modules] {id} = {req:?} matches no version"
                ));
            }
        }
        Ok(())
    }

    /// The requirement on the core version (`*` when the manifest declares none).
    pub fn core_req(&self) -> Req {
        Req::parse(&self.module.requires_core).unwrap_or_else(|_| Req::any())
    }

    /// Every dependency with the versions it supports, `[module.dependencies]` in id order.
    pub fn requirements(&self) -> Vec<Requirement> {
        self.module
            .dependencies
            .iter()
            .map(|(id, r)| Requirement {
                id: id.clone(),
                req: Req::parse(r).unwrap_or_else(|_| Req::any()),
            })
            .collect()
    }

    /// Optional interoperability, in id order. Never used by dependency resolution.
    pub fn supported_requirements(&self) -> Vec<Requirement> {
        self.module
            .supported_modules
            .iter()
            .map(|(id, r)| Requirement {
                id: id.clone(),
                req: Req::parse(r).unwrap_or_else(|_| Req::any()),
            })
            .collect()
    }

    /// The ids of the modules this one depends on.
    pub fn dependency_ids(&self) -> Vec<String> {
        self.requirements().into_iter().map(|r| r.id).collect()
    }

    pub fn semver(&self) -> Version {
        Version::parse(&self.module.version).unwrap_or_else(|_| Version::new(0, 0, 0))
    }

    /// What a package must declare to be listed in a catalogue (bundled or marketplace).
    pub fn catalog_problems(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.module.license.is_empty() {
            v.push(
                "license is required for marketplace and bundled packages (an SPDX expression such as Apache-2.0, or LicenseRef-<name>)"
                    .to_string(),
            );
        }
        v.extend(self.unbounded().into_iter().map(|u| {
            format!(
                "{u} has no upper bound: a catalogue package names the versions it was written for, for example \"^0.2\" or \">=0.2, <0.4\""
            )
        }));
        v
    }

    /// The ranges that promise to work on every future version: the core requirement and the
    /// dependencies, named as the manifest writes them.
    pub fn unbounded(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.core_req().is_bounded() {
            out.push(format!("requires_core = {:?}", self.module.requires_core));
        }
        for r in self.requirements() {
            if !r.req.is_bounded() {
                out.push(format!("dependency {} = {:?}", r.id, r.req.as_str()));
            }
        }
        for r in self.supported_requirements() {
            if !r.req.is_bounded() {
                out.push(format!("supported module {} = {:?}", r.id, r.req.as_str()));
            }
        }
        out
    }

    /// Things worth knowing that do not stop an install.
    pub fn warnings(&self) -> Vec<String> {
        let mut v = Vec::new();
        for u in self.unbounded() {
            v.push(format!(
                "{u} has no upper bound, so the module promises to run on every future version; name the versions it was written for"
            ));
        }
        if self.module.license.is_empty() {
            v.push("no license is declared".to_string());
        } else if let Ok(kind) = spdx::check(&self.module.license) {
            match kind {
                LicenseKind::Proprietary => {
                    v.push("the module is proprietary: its terms are not open source".to_string())
                }
                LicenseKind::Custom => v.push(
                    "the licence uses LicenseRef-...: read the terms that come with the module"
                        .to_string(),
                ),
                LicenseKind::Spdx => {}
            }
        }
        v
    }

    /// The languages the package ships labels for.
    pub fn label_languages(&self) -> Vec<String> {
        self.labels.keys().cloned().collect()
    }

    /// The public declarations of the package (D50), checked for shape. The field-level gate
    /// (data classes, personal data) runs in `to_module` and again at registration.
    pub fn public_specs(&self) -> Result<Vec<PublicSpec>, String> {
        let mut out = Vec::new();
        for m in &self.model {
            let Some(p) = &m.public else { continue };
            let at = format!("{}.public", m.name);
            for n in p
                .fields
                .iter()
                .chain(&p.submit_fields)
                .chain(p.published_field.iter())
                .chain(p.order_by.iter())
                .chain(&p.receipt_fields)
                .chain(p.receipt_token_field.iter())
                .chain(p.receipt_parent.iter())
                .chain(&p.server_adjust)
            {
                if !m.field.iter().any(|f| &f.name == n) {
                    return Err(format!("{at}: no field {n:?}"));
                }
            }
            if !p.read
                && (p.published_field.is_some()
                    || p.published_value.is_some()
                    || p.gone_value.is_some()
                    || !p.fields.is_empty()
                    || p.order_by.is_some()
                    || p.order_dir.is_some())
            {
                return Err(format!(
                    "{at}: published_field, fields, order_by and friends need read = true"
                ));
            }
            if !p.submit && (!p.submit_fields.is_empty() || p.rate_limit_per_hour.is_some()) {
                return Err(format!(
                    "{at}: submit_fields and rate_limit_per_hour need submit = true"
                ));
            }
            if p.submit && p.rate_limit_per_hour.is_none() {
                return Err(format!("{at}: submit = true needs rate_limit_per_hour"));
            }
            if p.read && p.published_field.is_none() {
                return Err(format!(
                    "{at}: read = true needs published_field, so only published records are public"
                ));
            }
            let has_receipt = p.receipt_token_field.is_some() || p.receipt_parent.is_some();
            if !has_receipt && !p.receipt_fields.is_empty() {
                return Err(format!(
                    "{at}: receipt_fields need receipt_token_field or receipt_parent"
                ));
            }
            if !p.read && !p.submit && !has_receipt && !p.server_read && p.server_adjust.is_empty()
            {
                return Err(format!("{at}: declares nothing public"));
            }
            let desc = match p.order_dir.as_deref() {
                None | Some("asc") => false,
                Some("desc") => true,
                Some(o) => return Err(format!("{at}: order_dir must be asc or desc, not {o:?}")),
            };
            out.push(PublicSpec {
                model: m.name.clone(),
                read: p.read.then(|| PublicRead {
                    published_field: p.published_field.clone().unwrap_or_default(),
                    published_value: p.published_value.clone(),
                    gone_value: p.gone_value.clone(),
                    fields: p.fields.clone(),
                    order_by: p.order_by.clone(),
                    order_desc: desc,
                }),
                submit: p.submit.then(|| PublicSubmit {
                    fields: p.submit_fields.clone(),
                    rate_limit_per_hour: p.rate_limit_per_hour.unwrap_or(1),
                }),
                receipt: has_receipt.then(|| PublicReceipt {
                    token_field: p.receipt_token_field.clone(),
                    parent_field: p.receipt_parent.clone(),
                    fields: p.receipt_fields.clone(),
                }),
                server_read: p.server_read,
                server_adjust: p.server_adjust.clone(),
            });
        }
        Ok(out)
    }

    /// Consistency of `kind`, `options`, `to` and `required` on one field.
    fn check_kind(&self, m: &ModelM, f: &FieldM) -> Result<(), String> {
        let at = format!("{}.{}", m.name, f.name);
        if !FieldKind::is_known(&f.kind) && f.kind != "sequence" {
            return Err(format!(
                "{at}: unknown kind {:?} (use text, longtext, number, money, date, datetime, decimal, bool, select, ref, sequence, image or file)",
                f.kind
            ));
        }
        let is_seq = f.kind == "sequence";
        if !is_seq
            && (f.format.is_some() || f.assign_on.is_some() || f.gapless || f.reset.is_some())
        {
            return Err(format!(
                "{at}: format, assign_on, gapless and reset are only valid for kind \"sequence\""
            ));
        }
        if is_seq {
            if f.format.is_none() {
                return Err(format!(
                    "{at}: a sequence needs a format such as \"INV-{{year}}-{{seq:05}}\""
                ));
            }
            if f.computed.is_some() || f.unique || !f.unique_with.is_empty() || f.required {
                return Err(format!(
                    "{at}: a sequence is numbered by the system; it cannot be computed, required or have unique (it is unique already)"
                ));
            }
        }
        if f.computed.is_some() && (f.required || f.unique || !f.unique_with.is_empty()) {
            return Err(format!(
                "{at}: a computed field cannot be required or unique"
            ));
        }
        if !f.unique && !f.unique_with.is_empty() {
            return Err(format!("{at}: unique_with needs unique = true"));
        }
        if let Some(of) = &f.shows_option_of {
            if !matches!(f.kind.as_str(), "text" | "longtext") {
                return Err(format!(
                    "{at}: `shows_option_of` is only valid for kind \"text\" or \"longtext\", not {:?}",
                    f.kind
                ));
            }
            let so = ShowsOption::parse(of, f.when.as_deref()).map_err(|e| format!("{at}: {e}"))?;
            // A target outside this package is checked at install time, against what is
            // registered then (and what the package depends on); a target inside it must really
            // be one of its models. Its field and options are checked by the gate.
            let own =
                so.model == self.module.id || so.model.starts_with(&format!("{}_", self.module.id));
            if own && !self.model.iter().any(|x| x.name == so.model) {
                return Err(format!(
                    "{at}: `shows_option_of` names model {}, which this package does not declare",
                    so.model
                ));
            }
        } else if f.when.is_some() {
            return Err(format!(
                "{at}: `when` is only valid together with `shows_option_of`"
            ));
        }
        if f.kind != "select" && !f.options.is_empty() {
            return Err(format!("{at}: options are only valid for kind \"select\""));
        }
        if !matches!(f.kind.as_str(), "image" | "file") && f.max_bytes.is_some() {
            return Err(format!(
                "{at}: `max_bytes` is only valid for kind \"image\" or \"file\""
            ));
        }
        if let Some(n) = f.max_bytes
            && !(1024..=64 * 1024 * 1024).contains(&n)
        {
            return Err(format!(
                "{at}: `max_bytes` must be between 1024 and 67108864 (64 MiB)"
            ));
        }
        if f.kind != "ref" && f.to.is_some() {
            return Err(format!("{at}: `to` is only valid for kind \"ref\""));
        }
        if f.kind == "decimal" {
            let (Some(p), Some(sc)) = (f.precision, f.scale) else {
                return Err(format!(
                    "{at}: a decimal needs `precision` (digits in all, 1 to 38) and `scale` (digits after the point, 0 to 12), for example precision = 12, scale = 2"
                ));
            };
            if !(1..=u32::from(obop_values::MAX_PRECISION)).contains(&p) {
                return Err(format!("{at}: `precision` must be from 1 to 38, not {p}"));
            }
            if sc > u32::from(obop_values::MAX_SCALE) || sc > p {
                return Err(format!(
                    "{at}: `scale` must be from 0 to 12 and not above the precision ({p}), not {sc}"
                ));
            }
            if let Some(r) = &f.round
                && obop_values::Round::parse(r).is_none()
            {
                return Err(format!(
                    "{at}: `round` must be half_even, half_up or down, not {r:?}"
                ));
            }
        } else if f.precision.is_some() || f.scale.is_some() || f.round.is_some() {
            return Err(format!(
                "{at}: `precision`, `scale` and `round` are only valid for kind \"decimal\""
            ));
        }
        if f.kind == "select" {
            if f.options.is_empty() {
                return Err(format!("{at}: a select needs options"));
            }
            let mut seen = std::collections::HashSet::new();
            for o in &f.options {
                if o.trim().is_empty() || !seen.insert(o) {
                    return Err(format!(
                        "{at}: select options must be non-empty and unique (got {o:?})"
                    ));
                }
            }
        }
        if f.kind == "ref" {
            let Some(to) = f.to.as_deref() else {
                return Err(format!("{at}: a ref needs `to`, the target model"));
            };
            if !ident_ok(to) {
                return Err(format!("{at}: `to` {to:?} is not a model name"));
            }
            // A target outside this package is checked at install time, against what is
            // registered then; a target inside it must really be one of its models.
            let own = to == self.module.id || to.starts_with(&format!("{}_", self.module.id));
            if own && !self.model.iter().any(|x| x.name == to) {
                return Err(format!(
                    "{at}: `to` names {to:?}, which this package does not declare"
                ));
            }
        }
        Ok(())
    }

    /// Models that `ref` fields and `shows_option_of` point at, and effects write to, and that
    /// this package does not declare: they must be registered already when the package is
    /// installed, and its dependencies must provide them.
    pub fn external_refs(&self) -> Vec<(String, String)> {
        let mut v = Vec::new();
        for m in &self.model {
            for f in &m.field {
                if let Some(to) = &f.to
                    && f.kind == "ref"
                    && !self.model.iter().any(|x| &x.name == to)
                {
                    v.push((format!("{}.{}", m.name, f.name), to.clone()));
                }
                if let Some((to, _)) = f.shows_option_of.as_deref().and_then(|s| s.split_once('.'))
                    && !self.model.iter().any(|x| x.name == to)
                {
                    v.push((
                        format!("{}.{} shows_option_of", m.name, f.name),
                        to.to_string(),
                    ));
                }
            }
            for c in &m.child {
                if !self.model.iter().any(|x| x.name == c.model) {
                    v.push((format!("{} child", m.name), c.model.clone()));
                }
            }
            for a in &m.action {
                for (i, e) in a.effect.iter().enumerate() {
                    // A `set` effect without a model changes the record itself (D95).
                    if !e.model.is_empty() && !self.model.iter().any(|x| x.name == e.model) {
                        v.push((
                            format!("{}.{} effect {}", m.name, a.name, i + 1),
                            e.model.clone(),
                        ));
                    }
                }
            }
        }
        v
    }

    /// Permission groups the package refers to.
    pub fn groups(&self) -> Vec<String> {
        let mut g: Vec<String> = self
            .model
            .iter()
            .flat_map(|m| {
                [m.read_group.clone(), m.write_group.clone()]
                    .into_iter()
                    .chain(m.field.iter().filter_map(|f| f.group.clone()))
                    .chain(m.action.iter().filter_map(|a| a.group.clone()))
                    .chain(m.extension.iter().map(|e| e.group.clone()))
                    .chain(
                        m.access
                            .iter()
                            .flat_map(|a| a.see_all_group.iter().flat_map(OneOrMany::all))
                            .map(String::from),
                    )
            })
            .collect();
        g.sort();
        g.dedup();
        g
    }

    /// The catalogue metadata as the registry keeps it.
    pub fn module_meta(&self) -> ModuleMeta {
        let m = &self.module;
        ModuleMeta {
            changelog: m.changelog.clone(),
            version: m.version.clone(),
            summary: m.summary.clone(),
            author: m.author.clone(),
            authors: m.authors.clone(),
            license: m.license.clone(),
            homepage: m.homepage.clone(),
            repository: m.repository.clone(),
            documentation: m.documentation.clone(),
            support: m.support.clone(),
            keywords: m.keywords.clone(),
            categories: m.categories.clone(),
            icon: m.icon.clone(),
            requires_core: m.requires_core.clone(),
            maturity: m.maturity.clone(),
            dependencies: self
                .requirements()
                .into_iter()
                .map(|r| (r.id, r.req.to_string()))
                .collect(),
            supported_modules: self
                .supported_requirements()
                .into_iter()
                .map(|r| (r.id, r.req.to_string()))
                .collect(),
            ui: obop_registry::ModuleUi {
                home: m.home.clone(),
                launcher: m.launcher,
            },
            origin: Default::default(),
        }
    }

    fn lit_or_src(v: &toml::Value, at: &str) -> Result<Src, String> {
        match v {
            toml::Value::String(t) => Src::parse(t).map_err(|e| format!("{at}: {e}")),
            toml::Value::Integer(n) => Ok(Src::Const(Lit::Int(*n))),
            toml::Value::Boolean(b) => Ok(Src::Const(Lit::Bool(*b))),
            _ => Err(format!(
                "{at}: a value is text, a whole number, true/false or a $variable"
            )),
        }
    }

    fn mapping(
        what: &str,
        m: &std::collections::BTreeMap<String, toml::Value>,
    ) -> Result<Vec<(&'static str, Src)>, String> {
        m.iter()
            .map(|(k, v)| {
                if !ident_ok(k) {
                    return Err(format!("{what}: {k:?} is not a field name"));
                }
                Ok((intern(k), Self::lit_or_src(v, &format!("{what}: {k}"))?))
            })
            .collect()
    }

    /// An effect as registry data. Everything that can be said without knowing the other models
    /// is checked here; the gate checks the rest.
    fn effect_of(m: &ModelM, a: &ActionM, i: usize, e: &EffectM) -> Result<Effect, String> {
        let what = format!("{}.{} effect {}", m.name, a.name, i + 1);
        let own = e.kind == "set" && e.model.is_empty();
        if !own && !ident_ok(&e.model) {
            return Err(format!("{what}: {:?} is not a model name", e.model));
        }
        let stray = |name: &str, present: bool| {
            if present {
                Err(format!("{what}: {name} does not apply to {}", e.kind))
            } else {
                Ok(())
            }
        };
        let need = |name: &str, present: bool| {
            if present {
                Ok(())
            } else {
                Err(format!("{what}: {} needs {name}", e.kind))
            }
        };
        if e.name.is_some() && e.kind != "create" {
            return Err(format!("{what}: `as` is only for create"));
        }
        if let Some(n) = &e.name
            && !ident_ok(n)
        {
            return Err(format!("{what}: {n:?} is not a name"));
        }
        let target = || -> Result<Target, String> {
            match (&e.ref_field, e.children) {
                (Some(r), false) => {
                    stray("via", e.via.is_some())?;
                    if !ident_ok(r) {
                        return Err(format!("{what}: {r:?} is not a field name"));
                    }
                    Ok(Target::Ref(intern(r)))
                }
                (None, true) => {
                    if let Some(v) = &e.via
                        && !ident_ok(v)
                    {
                        return Err(format!("{what}: {v:?} is not a field name"));
                    }
                    Ok(Target::Children(e.via.as_deref().map(intern)))
                }
                (Some(_), true) => Err(format!("{what}: use ref or children, not both")),
                (None, false) => Err(format!(
                    "{what}: {} needs ref (a ref field of this record) or children = true",
                    e.kind
                )),
            }
        };
        let model = intern(if own { &m.name } else { &e.model });
        let kind = match e.kind.as_str() {
            "set" => {
                stray("map", e.map.is_some())?;
                stray("ref", e.ref_field.is_some())?;
                stray("children", e.children)?;
                stray("via", e.via.is_some())?;
                stray("match", e.match_fields.is_some())?;
                stray("field", e.field.is_some())?;
                stray("op", e.op.is_some())?;
                stray("by", e.by.is_some())?;
                stray("create_missing", e.create_missing)?;
                stray("min", e.min.is_some())?;
                stray("action", e.action.is_some())?;
                stray("for_each", e.for_each.is_some())?;
                if model != m.name {
                    return Err(format!(
                        "{what}: set changes the record itself, so its model is {} (leave model out)",
                        m.name
                    ));
                }
                let Some(set) = &e.set else {
                    return Err(format!("{what}: set needs set = {{ field = value }}"));
                };
                EffectKind::Update {
                    model,
                    target: Target::This,
                    set: Self::mapping(&what, set)?,
                }
            }
            "create" => {
                stray("set", e.set.is_some())?;
                stray("ref", e.ref_field.is_some())?;
                stray("children", e.children)?;
                stray("via", e.via.is_some())?;
                stray("match", e.match_fields.is_some())?;
                stray("field", e.field.is_some())?;
                stray("op", e.op.is_some())?;
                stray("by", e.by.is_some())?;
                stray("create_missing", e.create_missing)?;
                stray("min", e.min.is_some())?;
                stray("action", e.action.is_some())?;
                let Some(map) = &e.map else {
                    return Err(format!("{what}: create needs map"));
                };
                EffectKind::Create {
                    model,
                    map: Self::mapping(&what, map)?,
                    name: e.name.clone(),
                }
            }
            "update" => {
                stray("map", e.map.is_some())?;
                stray("match", e.match_fields.is_some())?;
                stray("field", e.field.is_some())?;
                stray("op", e.op.is_some())?;
                stray("by", e.by.is_some())?;
                stray("create_missing", e.create_missing)?;
                stray("min", e.min.is_some())?;
                stray("action", e.action.is_some())?;
                let Some(set) = &e.set else {
                    return Err(format!("{what}: update needs set"));
                };
                EffectKind::Update {
                    model,
                    target: target()?,
                    set: Self::mapping(&what, set)?,
                }
            }
            "adjust" => {
                stray("map", e.map.is_some())?;
                stray("set", e.set.is_some())?;
                stray("children", e.children)?;
                stray("via", e.via.is_some())?;
                stray("action", e.action.is_some())?;
                need("field", e.field.is_some())?;
                need("op", e.op.is_some())?;
                need("by", e.by.is_some())?;
                let field = e.field.as_deref().unwrap_or_default();
                if !ident_ok(field) {
                    return Err(format!("{what}: {field:?} is not a field name"));
                }
                let subtract = match e.op.as_deref() {
                    Some("add") => false,
                    Some("subtract") => true,
                    other => {
                        return Err(format!(
                            "{what}: op must be \"add\" or \"subtract\", not {other:?}"
                        ));
                    }
                };
                let locator = match (&e.ref_field, &e.match_fields) {
                    (Some(r), None) => {
                        if !ident_ok(r) {
                            return Err(format!("{what}: {r:?} is not a field name"));
                        }
                        Locator::Ref(intern(r))
                    }
                    (None, Some(mf)) => Locator::Match(Self::mapping(&what, mf)?),
                    (Some(_), Some(_)) => {
                        return Err(format!("{what}: use ref or match, not both"));
                    }
                    (None, None) => {
                        return Err(format!(
                            "{what}: adjust needs ref (a ref field of this record) or match"
                        ));
                    }
                };
                let by = Self::lit_or_src(
                    e.by.as_ref().unwrap_or(&toml::Value::Integer(0)),
                    &format!("{what}: by"),
                )?;
                EffectKind::Adjust {
                    model,
                    locator,
                    field: intern(field),
                    subtract,
                    by,
                    create_missing: e.create_missing,
                    min: e.min,
                }
            }
            "set_state" => {
                stray("map", e.map.is_some())?;
                stray("set", e.set.is_some())?;
                stray("match", e.match_fields.is_some())?;
                stray("field", e.field.is_some())?;
                stray("op", e.op.is_some())?;
                stray("by", e.by.is_some())?;
                stray("create_missing", e.create_missing)?;
                stray("min", e.min.is_some())?;
                need("action", e.action.is_some())?;
                let action = e.action.as_deref().unwrap_or_default();
                if !ident_ok(action) {
                    return Err(format!("{what}: {action:?} is not an action name"));
                }
                EffectKind::SetState {
                    model,
                    target: target()?,
                    action: intern(action),
                }
            }
            other => {
                return Err(format!(
                    "{what}: unknown kind {other:?} (use create, update, adjust, set_state or set)"
                ));
            }
        };
        stray(
            "for_each_via",
            e.for_each.is_none() && e.for_each_via.is_some(),
        )
        .map_err(|_| format!("{what}: for_each_via needs for_each"))?;
        let mut eff = Effect::new(kind);
        eff.for_each = e.for_each.clone();
        eff.for_each_via = e.for_each_via.clone();
        if let Some(w) = &e.when {
            eff.when = Some(std::sync::Arc::new(
                obop_registry::expr::Expr::parse(w).map_err(|er| format!("{what}: when: {er}"))?,
            ));
            eff.when_source = Some(w.clone());
        }
        Ok(eff)
    }

    fn field_def(&self, m: &ModelM, f: &FieldM) -> Result<FieldDef, String> {
        let at = format!("{}.{}", m.name, f.name);
        let kind = kind_of(f);
        let limits = limits_of(f).map_err(|e| format!("{at}: {e}"))?;
        let sequence = if f.kind == "sequence" {
            let format = SeqFormat::parse(f.format.as_deref().unwrap_or_default())
                .map_err(|e| format!("{at}: format: {e}"))?;
            let reset = match f.reset.as_deref() {
                None => Reset::Never,
                Some(r) => Reset::parse(r).ok_or_else(|| {
                    format!("{at}: reset must be never, year or month, not {r:?}")
                })?,
            };
            if let Some(a) = &f.assign_on
                && !ident_ok(a)
            {
                return Err(format!("{at}: assign_on {a:?} is not an action name"));
            }
            Some(std::sync::Arc::new(SequenceSpec {
                format,
                assign_on: f.assign_on.as_deref().map(intern),
                gapless: f.gapless,
                reset,
            }))
        } else {
            None
        };
        let computed = match &f.computed {
            Some(src) => Some(std::sync::Arc::new(
                Computed::parse(src).map_err(|e| format!("{at}: computed: {e}"))?,
            )),
            None => None,
        };
        for w in &f.unique_with {
            if !ident_ok(w) {
                return Err(format!("{at}: unique_with: {w:?} is not a field name"));
            }
        }
        let shows_option = match &f.shows_option_of {
            Some(of) => Some(std::sync::Arc::new(
                ShowsOption::parse(of, f.when.as_deref()).map_err(|e| format!("{at}: {e}"))?,
            )),
            None => None,
        };
        let def = FieldDef {
            name: intern(&f.name),
            description: intern(&f.description),
            class: DataClass::parse(&f.class),
            permission_group: intern(f.group.as_deref().unwrap_or(&m.read_group)),
            personal_data: f.personal_data,
            kind,
            required: f.required,
            computed,
            unique: f.unique.then(|| Unique {
                with: f.unique_with.iter().map(|w| intern(w)).collect(),
            }),
            sequence,
            shows_option,
            limits: (!limits.is_empty()).then(|| std::sync::Arc::new(limits)),
            hints: Self::field_hints(f).map_err(|e| format!("{at}: {e}"))?,
        };
        // The limits are checked here as well as by the gate, so the error of a bad one names the
        // file's field before anything else is parsed (D90).
        if let Some(problem) = obop_registry::limits::problems(&def).into_iter().next() {
            return Err(format!("{at}: {problem}"));
        }
        Ok(def)
    }

    /// The D95 hints of a field, read; their meaning is checked by the gate (`obop_registry::ui`).
    fn field_hints(
        f: &FieldM,
    ) -> Result<Option<std::sync::Arc<obop_registry::FieldHints>>, String> {
        use obop_registry::ui::{DefaultLit, DefaultSpec, Filter, Path};
        let default = match &f.default {
            None => None,
            Some(toml::Value::String(t)) => Some(DefaultSpec::parse_text(t)?),
            Some(toml::Value::Integer(n)) => Some(DefaultSpec::Literal(DefaultLit::Int(*n))),
            Some(toml::Value::Boolean(b)) => Some(DefaultSpec::Literal(DefaultLit::Bool(*b))),
            Some(_) => {
                return Err(
                    "default is text, a whole number or true/false (write a decimal as text, \"12.50\")"
                        .into(),
                );
            }
        };
        let ui = match &f.ui {
            None => obop_registry::FieldUi::default(),
            Some(u) => obop_registry::FieldUi {
                display: u.display.clone(),
                aggregate: u.aggregate.clone(),
                tones: u.tones.clone(),
                warn_before_days: u.warn_before_days,
                hidden: u.hidden,
                currency_from: u.currency_from.clone(),
                readonly_when: u.readonly_when.clone(),
            },
        };
        let hints = obop_registry::FieldHints {
            default,
            fill_from: f
                .fill_from
                .as_deref()
                .map(Path::parse)
                .transpose()
                .map_err(|e| format!("fill_from: {e}"))?,
            readonly: f.readonly,
            ref_filter: f
                .ref_filter
                .as_deref()
                .map(Filter::parse)
                .transpose()
                .map_err(|e| format!("ref_filter: {e}"))?,
            ui,
        };
        Ok((!hints.is_empty()).then(|| std::sync::Arc::new(hints)))
    }

    /// `[model.ui]` and `[[model.child]]`, read; the gate checks what they name.
    fn model_ui(m: &ModelM) -> Result<Option<std::sync::Arc<obop_registry::ModelUi>>, String> {
        use obop_registry::ui::{CalendarUi, ChildDecl, Filter, ReportUi, UiFilter, UiSection};
        let u = m.ui.clone().unwrap_or_default();
        let ui = obop_registry::ModelUi {
            title: u.title,
            subtitle: u.subtitle,
            list: u.list,
            card: u.card,
            card_sum: u.card_sum,
            quick_create: u.quick_create,
            order: u.order,
            default_view: u.default_view,
            menu: u.menu,
            menu_section: u.menu_section,
            menu_order: u.menu_order,
            calendar: u.calendar.map(|c| CalendarUi {
                start: c.start,
                end: c.end,
                color: c.color,
            }),
            report: u.report.map(|r| ReportUi {
                rows: r.rows,
                cols: r.cols,
                measure: r.measure,
            }),
            sections: u
                .section
                .into_iter()
                .map(|s| UiSection {
                    label: s.label,
                    fields: s.fields,
                    collapsed: s.collapsed,
                    show_in: s.show_in,
                })
                .collect(),
            filters: u
                .filter
                .into_iter()
                .map(|f| {
                    Ok(UiFilter {
                        filter: Filter::parse(&f.where_).map_err(|e| {
                            format!("{}.ui filter {:?}: where: {e}", m.name, f.label)
                        })?,
                        label: f.label,
                    })
                })
                .collect::<Result<_, String>>()?,
            default_filter: u.default_filter,
            public_url: u.public_url,
            children: m
                .child
                .iter()
                .map(|c| ChildDecl {
                    model: c.model.clone(),
                    via: c.via.clone(),
                    shape: c.shape.clone(),
                })
                .collect(),
        };
        Ok((!ui.is_empty()).then(|| std::sync::Arc::new(ui)))
    }

    /// `[model.guard]`, read: the short forms resolved against the model's actions. The gate
    /// (`obop_registry::guard::check`) checks the rest.
    fn model_guard(
        m: &ModelM,
        commands: &[CommandDef],
    ) -> Result<Option<obop_registry::Guard>, String> {
        use obop_registry::ext::{Exit, LockDate, StateSet};
        let Some(g) = &m.guard else {
            return Ok(None);
        };
        let at = |key: &str, e: String| format!("{}.guard.{key}: {e}", m.name);
        // The governed select fields of the model, for the short forms.
        let mut governed: Vec<&str> = commands
            .iter()
            .filter_map(|c| c.transition.map(|t| t.field))
            .collect();
        governed.sort_unstable();
        governed.dedup();
        let states = |key: &str, s: &StatesM| -> Result<StateSet, String> {
            let (field, values) = match s {
                StatesM::Full { field, values } => (intern(field), values),
                StatesM::Values(values) => match governed.as_slice() {
                    [one] => (intern(one), values),
                    [] => {
                        return Err(at(
                            key,
                            "no action of the model moves a state; a guard follows a governed state".into(),
                        ));
                    }
                    _ => {
                        return Err(at(
                            key,
                            format!(
                                "the model has several governed fields ({}): write {key} = {{ field = \"...\", values = [...] }}",
                                governed.join(", ")
                            ),
                        ));
                    }
                },
            };
            Ok(StateSet {
                field,
                values: values.iter().map(|v| intern(v)).collect(),
            })
        };
        let immutable_when = g
            .immutable_when
            .as_ref()
            .map(|s| states("immutable_when", s))
            .transpose()?;
        let mut exit_to = Vec::new();
        for e in &g.exit_to {
            let (to, action, may_change) = match e {
                ExitM::To(to) => (to.as_str(), None, &[][..]),
                ExitM::Full(f) => (f.to.as_str(), f.action.as_deref(), &f.may_change[..]),
            };
            let action = match action {
                Some(a) => intern(a),
                None => {
                    // The one declared action that moves a frozen record to `to`.
                    let frozen = immutable_when.as_ref().ok_or_else(|| {
                        at(
                            "exit_to",
                            "an exit leaves an immutable state: declare immutable_when".into(),
                        )
                    })?;
                    let found: Vec<&'static str> = commands
                        .iter()
                        .filter(|c| {
                            c.transition.is_some_and(|t| {
                                t.field == frozen.field
                                    && t.to == to
                                    && t.from.is_none_or(|f| frozen.values.contains(&f))
                            })
                        })
                        .map(|c| c.name)
                        .collect();
                    match found.as_slice() {
                        [one] => *one,
                        [] => {
                            return Err(at(
                                "exit_to",
                                format!("no action moves a frozen record to {to:?}"),
                            ));
                        }
                        _ => {
                            return Err(at(
                                "exit_to",
                                format!(
                                    "several actions move a frozen record to {to:?} ({}): name one with {{ to, action }}",
                                    found.join(", ")
                                ),
                            ));
                        }
                    }
                }
            };
            exit_to.push(Exit {
                to: intern(to),
                action,
                may_change: may_change.iter().map(|f| intern(f)).collect(),
            });
        }
        Ok(Some(obop_registry::Guard {
            immutable_when,
            mutable_fields: g.mutable_fields.iter().map(|f| intern(f)).collect(),
            exit_to,
            no_delete_when: g
                .no_delete_when
                .as_ref()
                .map(|s| states("no_delete_when", s))
                .transpose()?,
            lock_date: g.lock_date.as_ref().map(|l| LockDate {
                field: intern(&l.field),
                setting: l.setting.as_deref().map(intern),
                closed_by: l.closed_by.as_deref().map(intern),
            }),
            children_of: g.children_of.as_deref().map(intern),
            append_only: g.append_only,
            message: g.message.as_deref().map(intern),
        }))
    }

    /// The models as registry data, rules included. Syntax errors in expressions, formats and
    /// effects are reported here, with the model, field or action they are in.
    fn build_models(&self) -> Result<Vec<ModelDef>, String> {
        let mut out = Vec::new();
        for m in &self.model {
            let fields = m
                .field
                .iter()
                .map(|f| self.field_def(m, f))
                .collect::<Result<Vec<_>, _>>()?;
            let mut commands = Vec::new();
            for a in &m.action {
                let c = CommandDef::new(
                    intern(&a.name),
                    intern(&a.description),
                    intern(a.group.as_deref().unwrap_or(&m.write_group)),
                );
                let mut c = c.transition(&a.field, a.from.as_deref(), &a.to);
                if a.approval {
                    c = c.approval();
                }
                if let Some(u) = &a.ui {
                    c = c.ui(obop_registry::ActionUi {
                        primary: u.primary,
                        danger: u.danger,
                        confirm: u.confirm.clone(),
                        done: u.done.clone(),
                        group: u.group.clone(),
                        needs: u.needs.clone(),
                        not_by: u.not_by.clone(),
                    });
                }
                if a.effect.len() > MAX_EFFECTS {
                    return Err(format!(
                        "{}.{}: an action has at most {MAX_EFFECTS} effects",
                        m.name, a.name
                    ));
                }
                if a.assert.len() > 8 {
                    return Err(format!("{}.{}: at most 8 assertions", m.name, a.name));
                }
                for (i, e) in a.effect.iter().enumerate() {
                    c.effects.push(Self::effect_of(m, a, i, e)?);
                }
                for x in &a.assert {
                    let (src, msg, key) = match x {
                        AssertM::Plain(s) => (s.as_str(), None, None),
                        AssertM::Full(f) => {
                            (f.expr.as_str(), f.message.as_deref(), f.key.as_deref())
                        }
                    };
                    let mut parsed = Assertion::parse(src, msg)
                        .map_err(|e| format!("{}.{}: assert {src:?}: {e}", m.name, a.name))?;
                    if let Some(k) = key {
                        if !assert_key_ok(k) {
                            return Err(format!(
                                "{}.{}: assert {src:?}: the key {k:?} must be 1 to {MAX_ASSERT_KEY} lowercase letters or underscores",
                                m.name, a.name
                            ));
                        }
                        if c.asserts.iter().any(|o| o.key.as_deref() == Some(k)) {
                            return Err(format!(
                                "{}.{}: assert {src:?}: the key {k:?} is used twice in the action",
                                m.name, a.name
                            ));
                        }
                        parsed = parsed.keyed(k);
                    }
                    c.asserts.push(parsed);
                }
                commands.push(c);
            }
            commands.extend(m.extension.iter().map(Extension::command));
            let access = m.access.as_ref().map(|a| Access {
                own: a.own.as_deref().map(intern),
                via: a.via.as_deref().map(intern),
                public_field: a.public_field.as_deref().map(intern),
                shared_with: a.shared_with.as_deref().map(intern),
                see_all: a
                    .see_all_group
                    .iter()
                    .flat_map(OneOrMany::all)
                    .map(intern)
                    .collect(),
            });
            let guard = Self::model_guard(m, &commands)?;
            let (rules, no_overlap) = Self::model_rules(m)?;
            let typed = self.model_typed(m)?;
            out.push(ModelDef {
                name: intern(&m.name),
                description: intern(&m.description),
                read_group: intern(&m.read_group),
                write_group: intern(&m.write_group),
                access,
                fields,
                commands,
                ext: ModelExt {
                    history: History {
                        // The command layer enables the history of the models it records.
                        enabled: false,
                        off_reason: (m.history.as_deref() == Some("none"))
                            .then(|| intern(m.history_reason.as_deref().unwrap_or("").trim())),
                        retention_days: m.history_retention_days,
                    },
                    ui: Self::model_ui(m)?,
                    guard,
                    rules,
                    no_overlap,
                    typed,
                    read_only: m.read_only,
                    indexes: Self::declared_indexes(m)?,
                    ..ModelExt::default()
                },
            });
        }
        Ok(out)
    }

    /// The typed layout of `m` (D104), when it declares one: the table, from the keys of the model
    /// and its fields. Anything that says what the table is without `layout = "typed"` is refused,
    /// and what the closed lists do not allow is refused with the key named.
    fn model_typed(&self, m: &ModelM) -> Result<Option<obop_registry::TypedDecl>, String> {
        use obop_storage::typed::{
            DefaultForm, EnumDef, Gen, IdDefault, IdType, Identity, PgType, TypedField, TypedSpec,
        };
        let name = &m.name;
        let typed = match m.layout.as_deref() {
            None | Some("document") => false,
            Some("typed") => true,
            Some(other) => {
                return Err(format!(
                    "{name}: layout must be \"document\" or \"typed\", not {other:?}"
                ));
            }
        };
        let field_keys = m.field.iter().any(|f| {
            f.pg_type.is_some()
                || f.not_null
                || f.pg_default.is_some()
                || f.identity.is_some()
                || f.generated.is_some()
                || f.collation.is_some()
        });
        if !typed {
            if m.id_type.is_some() || m.id_default.is_some() || field_keys {
                return Err(format!(
                    "{name}: id_type, id_default, pg_type, not_null, pg_default, identity, generated and collation need layout = \"typed\""
                ));
            }
            return Ok(None);
        }
        let id_type = match m.id_type.as_deref() {
            None => IdType::Text,
            Some(t) => IdType::parse(t).ok_or_else(|| {
                format!(
                    "{name}: id_type must be text, uuid, bigint, integer or smallint, not {t:?}"
                )
            })?,
        };
        let id_default = match m.id_default.as_deref() {
            None => IdDefault::None,
            Some(t) => IdDefault::parse(t).ok_or_else(|| {
                format!("{name}: id_default must be none, uuid, sequence, identity or identity_by_default, not {t:?}")
            })?,
        };
        let enums: Vec<EnumDef> = self
            .pg_enum
            .iter()
            .map(|e| EnumDef {
                name: e.name.clone(),
                labels: e.labels.clone(),
            })
            .collect();
        let mut fields = Vec::new();
        for f in m.field.iter().filter(|f| f.computed.is_none()) {
            let at = format!("{name}.{}", f.name);
            let ty = match f.pg_type.as_deref() {
                Some(t) => PgType::parse(t).ok_or_else(|| {
                    format!("{at}: pg_type {t:?} is not one of text, uuid, smallint, integer, bigint, numeric, numeric(p,s), date, timestamptz, boolean, jsonb, text[], enum:<name>")
                })?,
                None => match f.kind.as_str() {
                    "number" | "money" => PgType::BigInt,
                    "decimal" => PgType::NumericPs {
                        precision: u8::try_from(f.precision.unwrap_or(0)).unwrap_or(0),
                        scale: u8::try_from(f.scale.unwrap_or(0)).unwrap_or(0),
                    },
                    "date" => PgType::Date,
                    "datetime" => PgType::Timestamptz,
                    "bool" => PgType::Boolean,
                    "numeric" => PgType::Numeric,
                    "json" => PgType::Jsonb,
                    "text_list" => PgType::TextArray,
                    _ => PgType::Text,
                },
            };
            let mut tf = TypedField::new(&f.name, ty);
            tf.not_null = f.not_null;
            tf.collation = f.collation.clone();
            tf.identity = match f.identity.as_deref() {
                None => None,
                Some("always") => Some(Identity::Always),
                Some("by_default") => Some(Identity::ByDefault),
                Some(o) => {
                    return Err(format!(
                        "{at}: identity must be always or by_default, not {o:?}"
                    ));
                }
            };
            if let Some(g) = &f.generated {
                tf.generated = Some(Gen::parse(g).ok_or_else(|| {
                    format!("{at}: generated is not an expression of the closed grammar")
                })?);
            }
            if let Some(d) = &f.pg_default {
                tf.default = Some(match d {
                    toml::Value::String(t) => match t.as_str() {
                        "now()" | "CURRENT_TIMESTAMP" => DefaultForm::Now,
                        "CURRENT_DATE" => DefaultForm::CurrentDate,
                        "gen_random_uuid()" => DefaultForm::RandomUuid,
                        other => match other
                            .strip_prefix("(now() AT TIME ZONE '")
                            .and_then(|r| r.strip_suffix("')::date"))
                        {
                            Some(zone)
                                if !zone.is_empty()
                                    && zone.chars().all(|c| {
                                        c.is_ascii_alphanumeric() || "_+-/".contains(c)
                                    }) =>
                            {
                                DefaultForm::DateInZone(zone.to_string())
                            }
                            _ => DefaultForm::Literal(serde_json::Value::String(other.to_string())),
                        },
                    },
                    toml::Value::Integer(n) => DefaultForm::Literal(serde_json::Value::from(*n)),
                    toml::Value::Boolean(b) => DefaultForm::Literal(serde_json::Value::Bool(*b)),
                    toml::Value::Array(a) => DefaultForm::Literal(serde_json::Value::Array(
                        a.iter()
                            .map(|e| {
                                e.as_str()
                                    .map(|s| serde_json::Value::String(s.into()))
                                    .ok_or_else(|| {
                                        format!("{at}: pg_default is a list of texts, and one element is not text")
                                    })
                            })
                            .collect::<Result<Vec<_>, String>>()?,
                    )),
                    _ => {
                        return Err(format!(
                            "{at}: pg_default must be a string, a whole number, true or false, or a list of texts"
                        ));
                    }
                });
            }
            fields.push(tf);
        }
        // Only the enum types a field names are made.
        let used: Vec<EnumDef> = enums
            .into_iter()
            .filter(|e| {
                fields
                    .iter()
                    .any(|f| matches!(&f.ty, PgType::Enum(n) if *n == e.name))
            })
            .collect();
        let spec = TypedSpec::new(name, id_type, id_default, fields, used)?;
        Ok(Some(obop_registry::TypedDecl(std::sync::Arc::new(spec))))
    }

    /// `[[model.rule]]` and `[model.no_overlap]` of `m` (D88), parsed; their meaning is checked by
    /// the install gate (`obop_registry::model_rules::problems`).
    fn model_rules(
        m: &ModelM,
    ) -> Result<
        (
            Vec<obop_registry::ModelRule>,
            Option<obop_registry::NoOverlap>,
        ),
        String,
    > {
        use obop_registry::model_rules::{Applies, ModelRule, no_overlap};
        if m.public.as_ref().is_some_and(|p| p.submit)
            && (!m.rule.is_empty() || m.no_overlap.is_some())
        {
            return Err(format!(
                "{}: a model that takes public submissions cannot declare rules yet",
                m.name
            ));
        }
        let mut rules = Vec::new();
        for r in &m.rule {
            let applies = match r.applies.as_deref() {
                None => Applies::Touched,
                Some(a) => Applies::parse(a).ok_or_else(|| {
                    format!(
                        "{}: rule {:?}: applies must be \"touched\" or \"always\", not {a:?}",
                        m.name, r.key
                    )
                })?,
            };
            rules.push(
                ModelRule::parse(&r.key, &r.expr, &r.message, applies)
                    .map_err(|e| format!("{}: rule {:?}: {e}", m.name, r.key))?,
            );
        }
        let overlap = m
            .no_overlap
            .as_ref()
            .map(|n| {
                no_overlap(
                    &n.rule,
                    &n.key,
                    &n.start,
                    &n.end,
                    n.state_field.as_deref(),
                    &n.ignore_states,
                    &n.message,
                )
            })
            .map(
                |o| match m.no_overlap.as_ref().and_then(|n| n.capacity.as_deref()) {
                    Some(c) => o.with_capacity(c),
                    None => o,
                },
            )
            .map(|o| o.inclusive(m.no_overlap.as_ref().is_some_and(|n| n.inclusive_end)));
        Ok((rules, overlap))
    }

    /// Build registry metadata and run the D41 install gate over it.
    pub fn to_module(&self) -> Result<Module, String> {
        self.build_module(true)
    }

    /// As [`Manifest::to_module`], for a package that is already installed and is registered
    /// again (server start, a failed upgrade put back, a rollback): a field or model whose name
    /// was free when the package was installed and is reserved now (D75) is let through, so a
    /// server never starts without a module its data belongs to. Installing or upgrading uses
    /// `to_module`, which refuses the name.
    pub fn to_module_installed(&self) -> Result<Module, String> {
        self.build_module(false)
    }

    fn build_module(&self, reserved: bool) -> Result<Module, String> {
        let mut models = self.build_models()?;
        let translations = Translations::from_labels(&self.labels);
        obop_registry::model_rules::attach_messages(&mut models, &translations);
        let module = Module {
            id: self.module.id.clone(),
            name: self.module.name.clone(),
            description: self.module.description.clone(),
            models,
            network_destinations: self.module.network_destinations.clone(),
            translations: std::sync::Arc::new(translations),
            meta: self.module_meta(),
        };
        let mut public_problems = Vec::new();
        for spec in self.public_specs()? {
            if let Some(def) = module.models.iter().find(|d| d.name == spec.model)
                && let Err(e) = spec.check(def)
            {
                public_problems.push(e);
            }
        }
        if !public_problems.is_empty() {
            return Err(public_problems.join("; "));
        }
        let violations = if reserved {
            check_module(&module)
        } else {
            check_installed_module(&module)
        };
        if violations.is_empty() {
            Ok(module)
        } else {
            Err(violations
                .iter()
                .map(|v| format!("{}: {}", v.path, v.problem))
                .collect::<Vec<_>>()
                .join("; "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semver::Version;

    pub const FLEET: &str = r#"
[module]
id = "fleet"
version = "0.1.0"
name = "Fleet"
description = "Vehicles and drivers"
requires_core = "^0.2"

[[model]]
name = "fleet_vehicle"
description = "A vehicle"
read_group = "fleet.user"
write_group = "fleet.manager"

  [[model.field]]
  name = "plate"
  description = "Registration plate"
  class = "none"

  [[model.field]]
  name = "driver"
  description = "Name of the assigned driver"
  class = "internal"
  personal_data = true

  [[model.field]]
  name = "state"
  description = "available or in_service"
  class = "none"
  kind = "select"
  options = ["available", "in_service"]

  [[model.action]]
  name = "dispatch"
  description = "Put an available vehicle in service"
  field = "state"
  from = "available"
  to = "in_service"
"#;

    #[test]
    fn valid_manifest_becomes_a_module_that_passes_the_gate() {
        let m = Manifest::parse(FLEET).unwrap();
        let module = m.to_module().unwrap();
        assert_eq!(module.models[0].all_commands().len(), 10);
        assert_eq!(m.groups(), ["fleet.manager", "fleet.user"]);
    }

    fn err(text: &str) -> String {
        Manifest::parse(text)
            .and_then(|m| m.to_module().map(|_| ()))
            .unwrap_err()
    }

    #[test]
    fn rejects_bad_input() {
        assert!(
            err(&FLEET.replace("class = \"internal\"", "class = \"bogus\""))
                .contains("unknown data class")
        );
        assert!(
            err(&FLEET.replace("name = \"fleet_vehicle\"", "name = \"party\"")).contains("must be")
        );
        assert!(err(&FLEET.replace("id = \"fleet\"", "id = \"Fleet\"")).contains("module id"));
        assert!(err(&FLEET.replace("0.1.0", "1.0")).contains("version"));
        assert!(err(&FLEET.replace("fleet.user", "everyone")).contains("module.role"));
        assert!(
            err(&FLEET.replace("field = \"state\"", "field = \"ghost\""))
                .contains("undeclared field")
        );
        assert!(err(&format!("{FLEET}\nbogus = 1")).contains("invalid obop.toml"));
        assert!(
            err(&FLEET.replace(
                "version = \"0.1.0\"",
                "version = \"0.1.0\"\nnetwork_destinations = [\"evil.example\"]"
            ))
            .contains("network")
        );
        assert!(err(&"x".repeat(MAX_BYTES + 1)).contains("larger"));
    }

    #[test]
    fn personal_data_cannot_be_unclassified() {
        // `class = "none"` on a field marked personal_data trips the D41 gate.
        let bad = FLEET.replace(
            "class = \"internal\"\n  personal_data = true",
            "class = \"none\"\n  personal_data = true",
        );
        assert!(err(&bad).contains("personal data cannot be classed"));
    }

    /// FLEET with a ref added.
    fn typed() -> String {
        FLEET
            .replace(
                "[[model.action]]",
                "[[model.field]]\n  name = \"parent_id\"\n  description = \"Parent vehicle\"\n  class = \"none\"\n  kind = \"ref\"\n  to = \"fleet_vehicle\"\n  required = true\n\n  [[model.action]]",
            )
    }

    #[test]
    fn kinds_options_to_and_required_reach_the_registry() {
        let module = Manifest::parse(&typed()).unwrap().to_module().unwrap();
        let f = &module.models[0].fields;
        assert_eq!(f[0].kind, FieldKind::Text, "kind defaults to text");
        assert!(!f[0].required);
        assert_eq!(f[2].kind.name(), "select");
        assert_eq!(f[2].kind.options(), ["available", "in_service"]);
        assert_eq!(f[3].kind.target(), Some("fleet_vehicle"));
        assert!(f[3].required);
    }

    #[test]
    fn every_kind_name_parses() {
        for k in ["text", "longtext", "number", "money", "date", "bool"] {
            let t = FLEET.replace(
                "name = \"plate\"",
                &format!("name = \"plate\"\n  kind = \"{k}\""),
            );
            let module = Manifest::parse(&t).unwrap().to_module().unwrap();
            assert_eq!(module.models[0].fields[0].kind.name(), k);
        }
    }

    #[test]
    fn decimal_and_datetime_fields_parse_with_their_shape() {
        let at = |extra: &str| {
            FLEET.replace("name = \"plate\"", &format!("name = \"plate\"\n  {extra}"))
        };
        let kind_of = |t: &str| {
            Manifest::parse(t).unwrap().to_module().unwrap().models[0].fields[0]
                .kind
                .clone()
        };
        assert_eq!(
            kind_of(&at("kind = \"decimal\"\n  precision = 12\n  scale = 2")),
            FieldKind::Decimal {
                precision: 12,
                scale: 2,
                round: None
            }
        );
        assert_eq!(
            kind_of(&at(
                "kind = \"decimal\"\n  precision = 38\n  scale = 12\n  round = \"half_even\""
            )),
            FieldKind::Decimal {
                precision: 38,
                scale: 12,
                round: Some(obop_registry::Round::HalfEven)
            }
        );
        assert_eq!(kind_of(&at("kind = \"datetime\"")), FieldKind::Datetime);
        for (extra, want) in [
            ("kind = \"decimal\"", "needs `precision`"),
            ("kind = \"decimal\"\n  precision = 12", "needs `precision`"),
            (
                "kind = \"decimal\"\n  precision = 0\n  scale = 0",
                "from 1 to 38",
            ),
            (
                "kind = \"decimal\"\n  precision = 39\n  scale = 2",
                "from 1 to 38",
            ),
            (
                "kind = \"decimal\"\n  precision = 12\n  scale = 13",
                "0 to 12",
            ),
            (
                "kind = \"decimal\"\n  precision = 2\n  scale = 3",
                "not above the precision",
            ),
            (
                "kind = \"decimal\"\n  precision = 12\n  scale = 2\n  round = \"up\"",
                "half_even, half_up or down",
            ),
            (
                "kind = \"money\"\n  precision = 12",
                "only valid for kind \"decimal\"",
            ),
            (
                "kind = \"datetime\"\n  scale = 2",
                "only valid for kind \"decimal\"",
            ),
            ("round = \"down\"", "only valid for kind \"decimal\""),
            (
                "kind = \"decimal\"\n  precision = 12.5\n  scale = 2",
                "invalid obop.toml",
            ),
        ] {
            let e = err(&at(extra));
            assert!(e.contains(want), "{extra:?} -> {e}");
        }
        // A migration default for a decimal is a string or a whole number, never a float.
        let t = at("kind = \"decimal\"\n  precision = 6\n  scale = 2");
        let f = Manifest::parse(&t).unwrap().model[0].field[0].clone();
        let v = |s: &str| toml::from_str::<toml::Table>(s).unwrap()["v"].clone();
        let ok = |x: &str| default_matches(&f, &v(&format!("v = {x}")), false).is_ok();
        assert!(ok("\"12.5\"") && ok("12"));
        assert!(!ok("12.5") && !ok("\"1.234\"") && !ok("\"1e3\"") && !ok("true") && !ok("1234567"));
        let t = at("kind = \"datetime\"");
        let f = Manifest::parse(&t).unwrap().model[0].field[0].clone();
        let ok = |x: &str| default_matches(&f, &v(&format!("v = {x}")), false).is_ok();
        assert!(ok("\"2026-03-29T01:30:00Z\"") && !ok("\"2026-03-29\"") && !ok("5"));
    }

    #[test]
    fn rejects_inconsistent_field_kinds() {
        let at = |extra: &str| {
            FLEET.replace("name = \"plate\"", &format!("name = \"plate\"\n  {extra}"))
        };
        assert!(err(&at("kind = \"float\"")).contains("unknown kind"));
        assert!(err(&at("options = [\"a\"]")).contains("options are only valid"));
        assert!(
            err(&at("kind = \"money\"\n  options = [\"a\"]"))
                .contains("only valid for kind \"select\"")
        );
        assert!(err(&at("to = \"fleet_vehicle\"")).contains("`to` is only valid"));
        assert!(err(&at("kind = \"select\"")).contains("needs options"));
        assert!(err(&at("kind = \"select\"\n  options = []")).contains("needs options"));
        assert!(err(&at("kind = \"select\"\n  options = [\"a\", \"a\"]")).contains("unique"));
        assert!(err(&at("kind = \"ref\"")).contains("needs `to`"));
        assert!(err(&at("kind = \"ref\"\n  to = \"Bad Name\"")).contains("not a model name"));
        assert!(err(&at("kind = \"ref\"\n  to = \"fleet_ghost\"")).contains("does not declare"));
        assert!(err(&at("required = \"yes\"")).contains("invalid obop.toml"));
    }

    #[test]
    fn refs_to_other_packages_wait_for_install_time() {
        let t = FLEET.replace(
            "name = \"plate\"",
            "name = \"plate\"\n  kind = \"ref\"\n  to = \"party\"",
        );
        let m = Manifest::parse(&t).unwrap();
        assert_eq!(
            m.external_refs(),
            [("fleet_vehicle.plate".to_string(), "party".to_string())]
        );
        assert!(
            Manifest::parse(&typed())
                .unwrap()
                .external_refs()
                .is_empty()
        );
    }

    #[test]
    fn a_field_named_id_is_refused() {
        assert!(err(&FLEET.replace("name = \"plate\"", "name = \"id\"")).contains("field name"));
    }

    #[test]
    fn action_transitions_must_use_the_options_of_a_select() {
        let bad_to = typed().replace("to = \"in_service\"", "to = \"scrapped\"");
        assert!(err(&bad_to).contains("not one of the options"));
        let bad_from = typed().replace("from = \"available\"", "from = \"missing\"");
        assert!(err(&bad_from).contains("not one of the options"));
        assert!(Manifest::parse(&typed()).is_ok());
    }

    #[test]
    fn duplicate_action_names_are_refused() {
        let twice = format!(
            "{FLEET}\n  [[model.action]]\n  name = \"dispatch\"\n  description = \"again\"\n  field = \"state\"\n  from = \"in_service\"\n  to = \"available\"\n"
        );
        assert!(err(&twice).contains("action \"dispatch\" is declared twice"));
    }

    #[test]
    fn generated_command_names_cannot_be_actions() {
        for name in [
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
        ] {
            let bad = FLEET.replace("name = \"dispatch\"", &format!("name = \"{name}\""));
            assert!(err(&bad).contains("bad action name"), "{name}");
        }
    }

    #[test]
    fn the_install_gate_refuses_the_two_names_with_a_hint() {
        for (name, hint) in [
            ("bulk_upsert", "upsert_many"),
            ("bulk_delete", "delete_many"),
        ] {
            let text = FLEET.replace("name = \"dispatch\"", &format!("name = \"{name}\""));
            let e = err(&text);
            assert!(e.contains(&format!("bad action name \"{name}\"")), "{e}");
            assert!(e.contains(&format!("`{hint}`")), "{e}");
            assert!(e.contains("generated command"), "{e}");
            // A package that is installed already is read, and its action stays an action.
            let m = Manifest::parse_installed(&text).unwrap();
            let module = m.to_module_installed().unwrap();
            let all = module.models[0].all_commands();
            assert_eq!(all.iter().filter(|c| c.name == name).count(), 1, "{name}");
            assert!(
                module.models[0].commands.iter().any(|c| c.name == name),
                "{name}"
            );
            // Only for an installed package.
            assert!(m.to_module().is_err());
        }
    }

    #[test]
    fn a_reserved_field_name_is_refused_when_installing_and_says_what_to_use() {
        for (name, hint) in [
            ("created_at", "recorded_at"),
            ("updated_at", "modified_at"),
            ("created_by", "author"),
            ("updated_by", "last_editor"),
            ("row_version", "revision"),
            ("sys_backfilled", "estimated"),
            ("if_version", "expected_version"),
        ] {
            let text = FLEET.replace("name = \"plate\"", &format!("name = \"{name}\""));
            // The text is a good manifest: only the gate objects, and names the field and the hint.
            let m = Manifest::parse(&text).unwrap();
            let e = m.to_module().unwrap_err();
            assert!(e.contains(&format!("fleet.fleet_vehicle.{name}")), "{e}");
            assert!(e.contains(&format!("`{name}`")), "{e}");
            assert!(e.contains(&format!("`{hint}`")), "{e}");
            // An installed package with that name is registered all the same.
            let module = m.to_module_installed().unwrap();
            assert_eq!(module.models[0].fields[0].name, name);
        }
    }

    #[test]
    fn an_action_called_history_is_refused_when_installing_and_kept_when_installed() {
        let text = FLEET.replace("name = \"dispatch\"", "name = \"history\"");
        let e = err(&text);
        assert!(e.contains("bad action name \"history\""), "{e}");
        assert!(e.contains("`show_history`"), "{e}");
        // The text of a package that is installed already is read, and its module is built.
        let m = Manifest::parse_installed(&text).unwrap();
        let module = m.to_module_installed().unwrap();
        assert!(
            module.models[0]
                .commands
                .iter()
                .any(|c| c.name == "history")
        );
        assert_eq!(
            module.models[0].all_commands().len(),
            10,
            "the seven generated, the two bulk writes and its own, and not a second history"
        );
        // Only that name is let through, and only for an installed package; `to_module` still
        // refuses the module built from it.
        let e = m.to_module().unwrap_err();
        assert!(e.contains("`show_history`"), "{e}");
        for name in [
            "get",
            "list",
            "search",
            "create",
            "bulk_create",
            "update",
            "delete",
        ] {
            let bad = FLEET.replace("name = \"dispatch\"", &format!("name = \"{name}\""));
            assert!(Manifest::parse_installed(&bad).is_err(), "{name}");
        }
    }

    #[test]
    fn a_reserved_model_name_is_refused_when_installing() {
        for (id, model) in [
            ("record", "record_change"),
            ("storage", "storage_event"),
            ("storage", "storage_index"),
            ("data", "data_guard"),
        ] {
            let text = FLEET
                .replace("id = \"fleet\"", &format!("id = \"{id}\""))
                .replace("name = \"fleet_vehicle\"", &format!("name = \"{model}\""));
            let m = Manifest::parse(&text).unwrap();
            let e = m.to_module().unwrap_err();
            assert!(e.contains(&format!("`{model}`")), "{e}");
            assert!(m.to_module_installed().is_ok());
        }
    }

    fn with_history(keys: &str) -> String {
        FLEET.replace(
            "write_group = \"fleet.manager\"
",
            &format!(
                "write_group = \"fleet.manager\"
{keys}
"
            ),
        )
    }

    #[test]
    fn the_history_keys_reach_the_registry_and_change_nothing_yet() {
        let plain = Manifest::parse(FLEET).unwrap().to_module().unwrap();
        assert_eq!(plain.models[0].ext, ModelExt::default());
        // `full` is the default and sets nothing.
        let full = Manifest::parse(&with_history(
            "history = \"full\"
history_retention_days = 90",
        ))
        .unwrap()
        .to_module()
        .unwrap();
        let h = &full.models[0].ext.history;
        assert_eq!((h.off_reason, h.retention_days), (None, Some(90)));
        // Nothing enables a model's history from a manifest: the model has no `history` command.
        assert!(!h.enabled && !full.models[0].history_on());
        assert_eq!(full.models[0].all_commands().len(), 10);
        // `none` with a reason, on a model that has no sensitive field and no state field moved by
        // an action (FLEET has both an action and a state, so take the action away).
        let simple = Manifest::parse(&with_history(
            "history = \"none\"
history_reason = \" a counter nobody audits \"",
        ))
        .unwrap();
        let e = simple.to_module().unwrap_err();
        assert!(e.contains("state field state"), "{e}");
        let no_action = |keys: &str| {
            let t = with_history(keys);
            let cut = t.find("  [[model.action]]").unwrap();
            Manifest::parse(&t[..cut]).unwrap()
        };
        let none = no_action(
            "history = \"none\"
history_reason = \" a counter nobody audits \"",
        )
        .to_module()
        .unwrap();
        assert_eq!(
            none.models[0].ext.history.off_reason,
            Some("a counter nobody audits")
        );
        // A sensitive field forbids it.
        let sensitive = no_action(
            "history = \"none\"
history_reason = \"x\"",
        )
        .text
        .replace("class = \"internal\"", "class = \"special_category\"");
        let e = Manifest::parse(&sensitive)
            .unwrap()
            .to_module()
            .unwrap_err();
        assert!(e.contains("sensitive field (driver"), "{e}");
    }

    #[test]
    fn each_history_key_has_its_own_error() {
        for (keys, wants) in [
            ("history = \"maybe\"", "must be \"full\" or \"none\""),
            ("history = \"none\"", "needs a history_reason"),
            (
                "history = \"none\"
history_reason = \"  \"",
                "needs a history_reason",
            ),
            (
                "history_reason = \"why\"",
                "only goes with history = \"none\"",
            ),
            (
                "history = \"none\"
history_reason = \"why\"
history_retention_days = 5",
                "means nothing with history = \"none\"",
            ),
            ("history_retention_days = 0", "at least 1"),
            ("history_retention_days = -1", "invalid obop.toml"),
            ("history = true", "invalid obop.toml"),
        ] {
            let e = Manifest::parse(&with_history(keys)).unwrap_err();
            assert!(e.contains(wants), "{keys}: {e}");
        }
    }

    /// D103 (P2): `read_only` reaches the registry, and the gate refuses what would leave a hand
    /// way round it.
    #[test]
    fn the_read_only_key_reaches_the_registry_and_the_gate_refuses_what_defeats_it() {
        let text_without_action = |keys: &str| {
            let t = with_history(keys);
            let cut = t.find("  [[model.action]]").unwrap();
            t[..cut].to_string()
        };
        let no_action = |keys: &str| Manifest::parse(&text_without_action(keys)).unwrap();
        // Off by default, and `false` says the same.
        let plain = Manifest::parse(FLEET).unwrap().to_module().unwrap();
        assert!(!plain.models[0].ext.read_only);
        let off = no_action("read_only = false").to_module().unwrap();
        assert!(!off.models[0].ext.read_only);
        // On: the model carries it, and its commands are the generated ones.
        let on = no_action("read_only = true").to_module().unwrap();
        assert!(on.models[0].ext.read_only);
        assert_eq!(on.models[0].write_group, "fleet.manager");
        // A model with an action is refused: a record that actions govern is written by people.
        let e = Manifest::parse(&with_history("read_only = true"))
            .unwrap()
            .to_module()
            .unwrap_err();
        assert!(e.contains("fleet_vehicle.read_only"), "{e}");
        assert!(e.contains("cannot have an action"), "{e}");
        // So is a write group that the administrator, or everybody, holds.
        for group in ["platform.admin", "*"] {
            let t = no_action("read_only = true").text.replace(
                "write_group = \"fleet.manager\"",
                &format!("write_group = \"{group}\""),
            );
            let e = Manifest::parse(&t).and_then(|m| m.to_module()).unwrap_err();
            assert!(
                e.contains("write_group") || e.contains("must look like module.role"),
                "{group}: {e}"
            );
        }
        // A public submission is an anonymous write.
        let t = text_without_action(
            "read_only = true
[model.public]
submit = true
submit_fields = [\"plate\"]",
        );
        let e = Manifest::parse(&t).unwrap_err();
        assert!(e.contains("cannot take public submissions"), "{e}");
        // So is a counter that the server adjusts for an anonymous order.
        let t = text_without_action(
            "read_only = true
[model.public]
server_adjust = [\"mileage\"]",
        );
        let e = Manifest::parse(&t).unwrap_err();
        assert!(e.contains("server_adjust"), "{e}");
        // The key is a boolean.
        let e = Manifest::parse(&with_history("read_only = \"yes\"")).unwrap_err();
        assert!(e.contains("invalid obop.toml"), "{e}");
    }

    #[test]
    fn an_action_acts_on_any_select_field_not_only_state() {
        let t = FLEET
            .replace(
                "name = \"plate\"",
                "name = \"priority\"\n  kind = \"select\"\n  options = [\"low\", \"high\"]",
            )
            .replace("field = \"state\"", "field = \"priority\"")
            .replace("from = \"available\"", "from = \"low\"")
            .replace("to = \"in_service\"", "to = \"high\"");
        let module = Manifest::parse(&t).unwrap().to_module().unwrap();
        let model = &module.models[0];
        assert_eq!(model.governed_fields(), ["priority"]);
        let tr = model.commands[0].transition.unwrap();
        assert_eq!(
            (tr.field, tr.from, tr.to),
            ("priority", Some("low"), "high")
        );
        // The governed field is not `state` any more, so `state` stays free.
        assert!(!model.governed_fields().contains(&"state"));
    }

    #[test]
    fn an_action_on_a_field_that_is_not_a_select_is_refused() {
        let bad = FLEET.replace(
            "kind = \"select\"\n  options = [\"available\", \"in_service\"]",
            "",
        );
        let e = err(&bad);
        assert!(
            e.contains("acts on state, which is a text field") && e.contains("select"),
            "{e}"
        );
    }

    #[test]
    fn an_action_must_change_the_state() {
        let bad = FLEET.replace("to = \"in_service\"", "to = \"available\"");
        assert!(err(&bad).contains("`from` and `to` are both"));
    }

    #[test]
    fn transitions_reach_the_registry() {
        let module = Manifest::parse(FLEET).unwrap().to_module().unwrap();
        let (cmd, t) = module.models[0].transitions().next().unwrap();
        assert_eq!(cmd.name, "dispatch");
        assert_eq!(
            (t.field, t.from, t.to),
            ("state", Some("available"), "in_service")
        );
    }

    const LABELS: &str = r#"
[labels.de.module]
name = "Fuhrpark"
description = "Fahrzeuge und Fahrer"

[labels.de.model.fleet_vehicle]
name = "Fahrzeug"
description = "Ein Fahrzeug des Unternehmens"

[labels.de.model.fleet_vehicle.field.plate]
label = "Kennzeichen"
description = "Amtliches Kennzeichen"

[labels.de.model.fleet_vehicle.field.state]
label = "Status"

[labels.de.model.fleet_vehicle.field.state.options]
available = "Verfügbar"
in_service = "Im Einsatz"

[labels.de.model.fleet_vehicle.action.dispatch]
label = "In Betrieb nehmen"
description = "Ein verfügbares Fahrzeug in Betrieb nehmen"

[labels.fi.module]
name = "Autokanta"

[labels.pt-BR.model.fleet_vehicle]
name = "Veículo"
"#;

    fn with_labels(extra: &str) -> String {
        format!("{FLEET}\n{LABELS}\n{extra}")
    }

    #[test]
    fn labels_reach_the_registry_per_language() {
        let m = Manifest::parse(&with_labels("")).unwrap();
        assert_eq!(m.label_languages(), ["de", "fi", "pt-BR"]);
        let module = m.to_module().unwrap();
        let t = &module.translations;
        assert_eq!(t.module.labels["de"], "Fuhrpark");
        assert_eq!(t.module.labels["fi"], "Autokanta");
        assert_eq!(t.module.descriptions["de"], "Fahrzeuge und Fahrer");
        assert_eq!(module.description, "Vehicles and drivers");
        let v = &t.models["fleet_vehicle"];
        assert_eq!(v.entry.labels["de"], "Fahrzeug");
        assert_eq!(v.entry.labels["pt-BR"], "Veículo");
        assert_eq!(v.fields["plate"].entry.labels["de"], "Kennzeichen");
        assert_eq!(
            v.fields["plate"].entry.descriptions["de"],
            "Amtliches Kennzeichen"
        );
        assert_eq!(v.fields["state"].options["in_service"]["de"], "Im Einsatz");
        assert_eq!(v.actions["dispatch"].labels["de"], "In Betrieb nehmen");
        // A package without labels has none.
        assert!(
            Manifest::parse(FLEET)
                .unwrap()
                .to_module()
                .unwrap()
                .translations
                .is_empty()
        );
    }

    #[test]
    fn combine_joins_a_sibling_labels_document() {
        let text = Manifest::combine(FLEET, LABELS);
        let m = Manifest::parse(&text).unwrap();
        assert_eq!(m.label_languages(), ["de", "fi", "pt-BR"]);
        assert_eq!(Manifest::combine(FLEET, "  \n"), FLEET);
    }

    #[test]
    fn bad_labels_are_refused_with_the_path_of_the_mistake() {
        let bad = |extra: &str| err(&format!("{FLEET}\n{extra}"));
        // language code
        assert!(bad("[labels.DE.module]\nname = \"x\"").contains("not a language code"));
        assert!(bad("[labels.deu1.module]\nname = \"x\"").contains("not a language code"));
        assert!(bad("[labels.de_DE.module]\nname = \"x\"").contains("not a language code"));
        // keys must exist (a typo is an error)
        assert!(
            bad("[labels.de.model.fleet_vehikel]\nname = \"x\"")
                .contains("no model \"fleet_vehikel\"")
        );
        assert!(
            bad("[labels.de.model.fleet_vehicle.field.platte]\nlabel = \"x\"")
                .contains("no field \"platte\"")
        );
        assert!(
            bad("[labels.de.model.fleet_vehicle.action.dispach]\nlabel = \"x\"")
                .contains("no action \"dispach\"")
        );
        assert!(
            bad("[labels.de.model.fleet_vehicle.field.state.options]\nretired = \"x\"")
                .contains("no option \"retired\"")
        );
        assert!(
            bad("[labels.de.model.fleet_vehicle.field.plate.options]\na = \"x\"")
                .contains("not a select field")
        );
        // unknown table or key names are refused by the schema, not ignored
        assert!(
            bad("[labels.de.models.fleet_vehicle]\nname = \"x\"").contains("invalid obop.toml")
        );
        assert!(
            bad("[labels.de.model.fleet_vehicle.field.plate]\ntitle = \"x\"")
                .contains("invalid obop.toml")
        );
        // values
        let v = |val: &str| bad(&format!("[labels.de.module]\nname = {val}"));
        assert!(v("\"\"").contains("is empty"));
        assert!(v("\"   \"").contains("is empty"));
        assert!(v("\" padded \"").contains("whitespace"));
        assert!(v("\"two\\nlines\"").contains("control character"));
        assert!(v("\"bell\\u0007\"").contains("control character"));
        assert!(v("\"Hallo {name}\"").contains("placeholder"));
        assert!(v("\"<b>fett</b>\"").contains("placeholder or markup"));
        assert!(v(&format!("\"{}\"", "x".repeat(81))).contains("too long"));
        assert!(
            bad(&format!(
                "[labels.de.module]\ndescription = \"{}\"",
                "x".repeat(401)
            ))
            .contains("too long")
        );
        // a value must be a string
        assert!(v("3").contains("invalid obop.toml"));
    }

    /// FLEET whose action has three assertions: a keyed one with a message, one with a message
    /// and no key, and a bare expression.
    fn fleet_with_assertions() -> String {
        FLEET.replace(
            "  to = \"in_service\"\n",
            "  to = \"in_service\"\n  assert = [\n    { expr = \"is_set(plate)\", message = \"A vehicle needs a plate\", key = \"needs_plate\" },\n    { expr = \"is_set(driver)\", message = \"A vehicle needs a driver\" },\n    \"is_set(plate)\",\n  ]\n",
        )
    }

    const ASSERT_LABELS: &str = r#"
[labels.sv.model.fleet_vehicle.action.dispatch.assert.needs_plate]
message = "Ett fordon behover en registreringsskylt"

[labels.de.model.fleet_vehicle.action.dispatch.assert.needs_plate]
message = "Ein Fahrzeug braucht ein Kennzeichen"
"#;

    #[test]
    fn an_assertion_may_carry_a_key_and_label_tables_translate_its_message() {
        let text = format!("{}\n{ASSERT_LABELS}", fleet_with_assertions());
        let module = Manifest::parse(&text).unwrap().to_module().unwrap();
        let asserts = &module.models[0].commands[0].asserts;
        assert_eq!(asserts.len(), 3);
        assert_eq!(asserts[0].key.as_deref(), Some("needs_plate"));
        assert_eq!(
            asserts[0].message.as_deref(),
            Some("A vehicle needs a plate")
        );
        assert_eq!(
            (asserts[1].key.as_deref(), asserts[2].key.as_deref()),
            (None, None)
        );
        let t = &module.translations;
        let msg = |lang| t.assertion_message("fleet_vehicle", "dispatch", "needs_plate", lang);
        assert_eq!(msg("sv"), Some("Ett fordon behover en registreringsskylt"));
        assert_eq!(msg("de"), Some("Ein Fahrzeug braucht ein Kennzeichen"));
        assert_eq!(msg("fi"), None);
        // Without the tables the package is what it was.
        let plain = Manifest::parse(&fleet_with_assertions())
            .unwrap()
            .to_module()
            .unwrap();
        assert!(plain.translations.is_empty());
    }

    #[test]
    fn assertion_keys_and_their_messages_are_checked_when_the_package_is_installed() {
        let bad = |t: String| err(&t);
        let fleet = fleet_with_assertions();
        // The key: 1 to 40 lowercase letters or underscores, unique in the action.
        for key in [
            "",
            "Needs",
            "needs1",
            "needs-plate",
            "needs plate",
            &"k".repeat(41),
        ] {
            let e = bad(fleet.replace("key = \"needs_plate\"", &format!("key = {key:?}")));
            assert!(
                e.contains("lowercase letters or underscores"),
                "{key:?}: {e}"
            );
        }
        let twice = fleet.replace(
            "    \"is_set(plate)\",\n",
            "    { expr = \"is_set(plate)\", message = \"again\", key = \"needs_plate\" },\n",
        );
        assert!(bad(twice).contains("used twice in the action"));
        // An unknown key in a label table is refused, with the path of the mistake.
        let e = bad(format!(
            "{fleet}\n[labels.sv.model.fleet_vehicle.action.dispatch.assert.needs_plat]\nmessage = \"x\""
        ));
        assert!(
            e.contains("labels.sv.model.fleet_vehicle.action.dispatch.assert.needs_plat")
                && e.contains("no assertion with a message and the key \"needs_plat\""),
            "{e}"
        );
        // So is a key on an action that has none, and an action that does not exist.
        let e = bad(format!(
            "{FLEET}\n[labels.sv.model.fleet_vehicle.action.dispatch.assert.needs_plate]\nmessage = \"x\""
        ));
        assert!(e.contains("no assertion with a message"), "{e}");
        let e = bad(format!(
            "{fleet}\n[labels.sv.model.fleet_vehicle.action.dispach.assert.needs_plate]\nmessage = \"x\""
        ));
        assert!(e.contains("no action \"dispach\""), "{e}");
        // An assertion without a message has nothing for a table to translate.
        let nomsg = fleet.replace("message = \"A vehicle needs a plate\", ", "");
        assert!(Manifest::parse(&nomsg).is_ok(), "a key needs no message");
        let e = bad(format!(
            "{nomsg}\n[labels.sv.model.fleet_vehicle.action.dispatch.assert.needs_plate]\nmessage = \"x\""
        ));
        assert!(e.contains("no assertion with a message"), "{e}");
        // The value rules of a label, with 400 characters as the limit.
        let table = |msg: &str| {
            format!(
                "{fleet}\n[labels.sv.model.fleet_vehicle.action.dispatch.assert.needs_plate]\nmessage = {msg}"
            )
        };
        assert!(Manifest::parse(&table(&format!("\"{}\"", "x".repeat(400)))).is_ok());
        let long = bad(table(&format!("\"{}\"", "x".repeat(401))));
        assert!(
            long.contains("assert.needs_plate.message") && long.contains("too long"),
            "{long}"
        );
        assert!(bad(table("\"Hej {namn}\"")).contains("placeholder"));
        assert!(bad(table("\"a\\nb\"")).contains("control character"));
        assert!(bad(table("\"\"")).contains("is empty"));
        // Nothing but `message` is accepted in the table, and `key` only in the full form.
        assert!(
            bad(format!(
                "{fleet}\n[labels.sv.model.fleet_vehicle.action.dispatch.assert.needs_plate]\ntitle = \"x\""
            ))
            .contains("invalid obop.toml")
        );
        assert!(
            bad(fleet.replace("key = \"needs_plate\"", "key = \"needs_plate\", other = 1"))
                .contains("invalid obop.toml")
        );
    }

    #[test]
    fn labels_count_against_the_size_limit() {
        let big = format!(
            "{FLEET}\n[labels.de.module]\nname = \"x\"\n# {}",
            "y".repeat(MAX_BYTES)
        );
        assert!(err(&big).contains("larger"));
    }

    /// FLEET with extra `[module]` keys inserted after the description.
    fn with_meta(extra: &str) -> String {
        if extra.contains("requires_core") {
            FLEET.replace("requires_core = \"^0.2\"\n", "").replace(
                "description = \"Vehicles and drivers\"\n",
                &format!("description = \"Vehicles and drivers\"\n{extra}\n"),
            )
        } else {
            FLEET.replace(
                "requires_core = \"^0.2\"\n",
                &format!("requires_core = \"^0.2\"\n{extra}\n"),
            )
        }
    }

    fn ok_meta(extra: &str) -> Manifest {
        Manifest::parse(&with_meta(extra)).unwrap_or_else(|e| panic!("{extra}: {e}"))
    }

    #[test]
    fn every_new_key_parses_and_reaches_the_registry() {
        let m = ok_meta(
            r#"summary = "Vehicles in one line"
authors = ["Ada Example", "Sam Example"]
license = "AGPL-3.0-or-later"
homepage = "https://example.com"
repository = "https://github.com/SpaceCorps/obop"
documentation = "https://example.com/docs?x=1#top"
support = "https://example.com/support"
keywords = ["fleet", "vehicles", "e-bike", "v2"]
categories = ["supply-chain", "services"]
icon = "fleet"
requires_core = ">=0.2, <0.4"
maturity = "beta"
"#,
        );
        let meta = m.to_module().unwrap().meta;
        assert_eq!(meta.version, "0.1.0");
        assert_eq!(meta.summary, "Vehicles in one line");
        assert_eq!(meta.authors, ["Ada Example", "Sam Example"]);
        assert_eq!(meta.license, "AGPL-3.0-or-later");
        assert_eq!(meta.documentation, "https://example.com/docs?x=1#top");
        assert_eq!(meta.keywords.len(), 4);
        assert_eq!(meta.categories, ["supply-chain", "services"]);
        assert_eq!(meta.icon, "fleet");
        assert_eq!(meta.requires_core, ">=0.2, <0.4");
        assert_eq!(meta.maturity, "beta");
        assert!(m.core_req().matches(&Version::new(0, 3, 9)));
        assert!(!m.core_req().matches(&Version::new(0, 4, 0)));
        assert!(m.catalog_problems().is_empty());
    }

    #[test]
    fn only_the_licence_is_optional_for_an_upload_and_the_catalogue_wants_bounds() {
        let m = Manifest::parse(FLEET).unwrap();
        assert_eq!(m.module.license, "");
        assert!(m.core_req().is_bounded());
        let w = m.warnings();
        assert!(w.iter().any(|x| x.contains("no license")), "{w:?}");
        assert_eq!(m.catalog_problems().len(), 1);
        // The core range is required, and a range with no upper bound is a warning on an upload
        // and an error in the catalogue (D63).
        let e = err(&FLEET.replace("requires_core = \"^0.2\"\n", ""));
        assert!(e.contains("requires_core is required"), "{e}");
        let e = err(&FLEET.replace("\"^0.2\"", "\"\""));
        assert!(e.contains("requires_core is required"), "{e}");
        let open = Manifest::parse(&FLEET.replace("\"^0.2\"", "\">=0.2\"")).unwrap();
        assert!(
            open.warnings()
                .iter()
                .any(|x| x.contains("has no upper bound"))
        );
        assert!(
            open.catalog_problems()
                .iter()
                .any(|x| x.contains("has no upper bound"))
        );
        let any = Manifest::parse(&FLEET.replace("\"^0.2\"", "\"*\"")).unwrap();
        assert!(!any.unbounded().is_empty());
        let e = err(&FLEET.replace("\"^0.2\"", "\">=2, <1\""));
        assert!(e.contains("matches no version"), "{e}");
        // A proprietary or custom licence is allowed and flagged.
        let w = ok_meta("license = \"proprietary\"").warnings();
        assert!(w.iter().any(|x| x.contains("proprietary")), "{w:?}");
        let w = ok_meta("license = \"LicenseRef-Acme\"").warnings();
        assert!(w.iter().any(|x| x.contains("LicenseRef")), "{w:?}");
        assert!(ok_meta("license = \"UNLICENSED\"").module.license == "UNLICENSED");
    }

    #[test]
    fn each_new_key_has_its_own_error() {
        let long = "x".repeat(141);
        let cases: Vec<(String, &str)> = vec![
            (format!("summary = \"{long}\""), "summary must be one line of at most 140"),
            ("summary = \"a\\nb\"".into(), "summary must be one line"),
            ("license = \"Apache\"".into(), "license: \"Apache\" is not a known SPDX"),
            ("license = \"MIT OR\"".into(), "license:"),
            ("homepage = \"http://example.com\"".into(), "homepage must be an https:// URL"),
            ("repository = \"ftp://example.com\"".into(), "repository must be an https:// URL"),
            ("documentation = \"https://\"".into(), "documentation must be an https:// URL"),
            ("support = \"https://exa mple.com\"".into(), "support must be an https:// URL"),
            ("support = \"https://nodot\"".into(), "support must be an https:// URL"),
            ("keywords = [\"a\"]".into(), "keyword \"a\""),
            ("keywords = [\"Fleet\"]".into(), "keyword \"Fleet\""),
            ("keywords = [\"fleet\", \"fleet\"]".into(), "keyword \"fleet\""),
            ("keywords = [\"aa\",\"bb\",\"cc\",\"dd\",\"ee\",\"ff\",\"gg\",\"hh\",\"ii\",\"jj\",\"kk\"]".into(), "at most 10"),
            ("categories = [\"misc\"]".into(), "unknown category \"misc\""),
            ("categories = [\"sales\", \"sales\"]".into(), "listed twice"),
            ("categories = [\"sales\",\"finance\",\"people\",\"other\"]".into(), "at most 3"),
            ("icon = \"Big Icon\"".into(), "icon \"Big Icon\""),
            ("maturity = \"alpha\"".into(), "maturity must be one of stable, beta, experimental"),
            ("requires_core = \"soon\"".into(), "requires_core:"),
            ("requires_core = \">=2, <1\"".into(), "matches no version"),
            ("authors = [\"\"]".into(), "authors takes at most 10"),
            ("depends = [\"hr\"]".into(), "depends = [...] is no longer accepted"),
            ("[module.dependencies]\nhr = \"nonsense\"".into(), "[module.dependencies] hr:"),
            ("[module.dependencies]\nhr = \"\"".into(), "the version range is empty"),
            ("[module.dependencies]\nhr = \"   \"".into(), "the version range is empty"),
            ("[module.dependencies]\nhr = \">=2, <1\"".into(), "matches no version"),
            ("[module.dependencies]\nfleet = \"^0.1\"".into(), "fleet depends on itself"),
            ("[module.dependencies]\nBad = \"^1\"".into(), "is not a module id"),
            ("changelog = \"\"\n[[migration]]\nfrom = \"<1\"\nop = \"drop_field\"\nmodel = \"fleet_vehicle\"\nfield = \"gone\"".into(), "confirm = true"),
        ];
        for (extra, want) in cases {
            // `depends` keys must come before the table header, which with_meta keeps in order.
            let e = Manifest::parse(&with_meta(&extra)).unwrap_err();
            assert!(e.contains(want), "{extra:?}: wanted {want:?}, got {e}");
        }
        // A dependency value that is not a string is a parse error, not silently accepted.
        let e = Manifest::parse(&with_meta(
            "[module.dependencies]\nhr = { version = \"*\", optional = true }",
        ))
        .unwrap_err();
        assert!(e.contains("invalid obop.toml"), "{e}");
        // Unknown keys stay refused.
        let e = Manifest::parse(&with_meta("optional = true")).unwrap_err();
        assert!(e.contains("unknown field"), "{e}");
        // Prerelease versions are accepted; other shapes are not.
        assert!(Manifest::parse(&FLEET.replace("0.1.0", "1.0.0-rc.1")).is_ok());
        assert!(err(&FLEET.replace("0.1.0", "1.0")).contains("version"));
    }

    // ---- shows_option_of (D52 amendment) ----------------------------------------------------

    /// A case with a status select, and a history entry whose text holds a status key or a note.
    fn desk(text_field: &str) -> String {
        format!(
            r#"
[module]
id = "desk"
version = "0.1.0"
name = "Desk"
description = "Cases and their history"
requires_core = "^0.2"

[[model]]
name = "desk_case"
description = "A case"
read_group = "desk.user"
write_group = "desk.manager"

  [[model.field]]
  name = "status"
  description = "Where the case stands"
  class = "none"
  kind = "select"
  options = ["draft", "pagar", "klar"]

  [[model.field]]
  name = "title"
  description = "Title"
  class = "none"

[[model]]
name = "desk_entry"
description = "A history entry"
read_group = "desk.user"
write_group = "desk.manager"

  [[model.field]]
  name = "kind"
  description = "status or note"
  class = "none"

  [[model.field]]
  name = "count"
  description = "A count"
  class = "none"
  kind = "number"

  [[model.field]]
  name = "text"
  description = "The status key, or a free note"
  class = "none"
  {text_field}
"#
        )
    }

    const SHOWS: &str = "kind = \"longtext\"\n  shows_option_of = \"desk_case.status\"\n  when = \"kind == \\\"status\\\"\"";

    #[test]
    fn a_text_field_that_shows_an_option_reaches_the_registry() {
        let m = Manifest::parse(&desk(SHOWS)).unwrap();
        let module = m.to_module().unwrap();
        let f = module.models[1]
            .fields
            .iter()
            .find(|f| f.name == "text")
            .unwrap();
        let so = f.shows_option.as_ref().expect("the attribute");
        assert_eq!(
            (so.model.as_str(), so.field.as_str()),
            ("desk_case", "status")
        );
        assert_eq!(so.when.as_ref().unwrap().source, "kind == \"status\"");
        assert_eq!(
            f.kind,
            FieldKind::LongText,
            "the stored kind does not change"
        );
        // Without a condition, and on a plain text field.
        let plain = Manifest::parse(&desk("shows_option_of = \"desk_case.status\""))
            .unwrap()
            .to_module()
            .unwrap();
        let f = plain.models[1]
            .fields
            .iter()
            .find(|f| f.name == "text")
            .unwrap();
        assert!(f.shows_option.as_ref().unwrap().when.is_none());
        // Another field of the package has none.
        assert!(
            module.models[0]
                .fields
                .iter()
                .all(|f| f.shows_option.is_none())
        );
        // The target is inside the package, so nothing is left for a dependency to provide.
        assert!(m.external_refs().is_empty());
    }

    #[test]
    fn a_target_in_another_module_is_a_reference_the_dependencies_must_provide() {
        let m = Manifest::parse(&desk("shows_option_of = \"crm_lead.stage\"")).unwrap();
        assert_eq!(
            m.external_refs(),
            [(
                "desk_entry.text shows_option_of".to_string(),
                "crm_lead".to_string()
            )]
        );
        // The gate that sees only this package leaves the target to the install.
        assert!(m.to_module().is_ok());
    }

    #[test]
    fn shows_option_of_is_refused_where_it_cannot_work() {
        let bad = |t: &str| err(&desk(t));
        assert!(
            bad("kind = \"number\"\n  shows_option_of = \"desk_case.status\"")
                .contains("`shows_option_of` is only valid for kind \"text\" or \"longtext\"")
        );
        assert!(
            bad("kind = \"select\"\n  options = [\"a\"]\n  shows_option_of = \"desk_case.status\"")
                .contains("only valid for kind \"text\" or \"longtext\"")
        );
        assert!(
            bad("when = \"kind == \\\"status\\\"\"")
                .contains("`when` is only valid together with `shows_option_of`")
        );
        for target in [
            "status",
            "desk_case",
            "Desk_case.status",
            "desk_case.",
            "a.b.c",
        ] {
            assert!(
                bad(&format!("shows_option_of = {target:?}"))
                    .contains("must look like model.field"),
                "{target}"
            );
        }
        assert!(
            bad("shows_option_of = \"desk_ghost.status\"")
                .contains("names model desk_ghost, which this package does not declare")
        );
        assert!(
            bad("shows_option_of = \"desk_case.ghost\"")
                .contains("shows_option_of desk_case.ghost: desk_case has no field ghost")
        );
        assert!(
            bad("shows_option_of = \"desk_case.title\"")
                .contains("that is a text field; it must be a select field")
        );
        // The condition: syntax, subset, fields of the same record, and true/false.
        let when = |w: &str| {
            bad(&format!(
                "shows_option_of = \"desk_case.status\"\n  when = {w:?}"
            ))
        };
        assert!(when("kind ==").contains("when: "));
        assert!(when("count + 1 > 2").contains("arithmetic cannot be used"));
        assert!(when("title == \"x\"").contains("no field `title`"));
        assert!(when("count").contains("must be a comparison or other true/false expression"));
    }

    #[test]
    fn a_label_table_on_the_text_field_itself_stays_refused() {
        let table = "[labels.sv.model.desk_entry.field.text.options]\npagar = \"Pågår\"";
        let e = err(&format!("{}\n{table}", desk(SHOWS)));
        assert!(e.contains("is not a select field"), "{e}");
        // The select it takes labels from can carry them.
        let ok = format!(
            "{}\n[labels.sv.model.desk_case.field.status.options]\npagar = \"Pågår\"",
            desk(SHOWS)
        );
        assert!(Manifest::parse(&ok).is_ok());
    }

    #[test]
    fn optional_module_support_is_validated_but_not_a_dependency() {
        let m = Manifest::parse(
            r#"
[module]
id = "messaging_extension"
version = "0.1.0"
name = "Messaging extension"
description = "An extension with no app of its own"
license = "AGPL-3.0-only"
requires_core = "^0.2"
launcher = false
[module.dependencies]
base = "^0.2"
[module.supported_modules]
helpdesk = "^0.3"
crm = ">=0.2, <1"
"#,
        )
        .unwrap();
        assert_eq!(m.dependency_ids(), ["base"]);
        assert_eq!(
            m.supported_requirements()
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["crm", "helpdesk"]
        );
        let module = m.to_module().unwrap();
        assert_eq!(module.meta.ui.launcher, Some(false));
        assert!(module.models.is_empty());
        assert_eq!(
            module.meta.supported_modules[0],
            ("crm".into(), ">=0.2, <1".into())
        );
        let described = crate::describe::describe(&[module]);
        assert_eq!(described.packages[0].supported_modules.len(), 2);
        for bad in [
            "[module.supported_modules]\ncrm = \"\"",
            "[module.supported_modules]\ncrm = \">=2, <1\"",
            "[module.supported_modules]\n\"not an id\" = \"^0.2\"",
            "[module.supported_modules]\nfleet = \"^0.2\"",
            "[module.dependencies]\ncrm = \"^0.2\"\n[module.supported_modules]\ncrm = \"^0.2\"",
        ] {
            assert!(
                Manifest::parse(&with_meta(bad))
                    .unwrap_err()
                    .contains("supported_modules"),
                "{bad}"
            );
        }
        let any = ok_meta("[module.supported_modules]\ncrm = \"*\"");
        assert!(
            any.unbounded()
                .iter()
                .any(|u| u.contains("supported module crm"))
        );
    }

    #[test]
    fn every_dependency_carries_its_range() {
        let m = ok_meta("[module.dependencies]\nbase = \"^0.2\"\nhr = \">=0.1, <1\"");
        let r = m.requirements();
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].id.as_str(), r[0].req.to_string()),
            ("base", "^0.2".to_string())
        );
        assert_eq!(
            (r[1].id.as_str(), r[1].req.to_string()),
            ("hr", ">=0.1, <1".to_string())
        );
        assert_eq!(m.dependency_ids(), ["base", "hr"]);
        let meta = m.module_meta();
        assert_eq!(
            meta.dependencies[1],
            ("hr".to_string(), ">=0.1, <1".to_string())
        );
        // A wildcard parses (an upload may use it) but is flagged as unbounded.
        let any = ok_meta("[module.dependencies]\nhr = \"*\"");
        assert!(any.unbounded().iter().any(|u| u.contains("dependency hr")));
        assert!(
            any.catalog_problems()
                .iter()
                .any(|u| u.contains("dependency hr"))
        );
    }

    const TYPED: &str = r#"
[module]
id = "ledger"
version = "0.1.0"
name = "Ledger"
description = "A typed ledger"
requires_core = "^0.2"

[[pg_enum]]
name = "ledger_status"
labels = ["open", "paid", "closed"]

[[model]]
name = "ledger_entry"
description = "An entry"
read_group = "ledger.user"
write_group = "ledger.user"
layout = "typed"
id_type = "bigint"
id_default = "sequence"

  [[model.field]]
  name = "code"
  description = "Code"
  class = "none"
  required = true
  not_null = true
  collation = "C"

  [[model.field]]
  name = "state"
  description = "State"
  class = "none"
  kind = "select"
  options = ["open", "paid", "closed"]
  pg_type = "enum:ledger_status"

  [[model.field]]
  name = "amount"
  description = "Amount"
  class = "none"
  kind = "decimal"
  precision = 12
  scale = 2

  [[model.field]]
  name = "n"
  description = "A small number"
  class = "none"
  kind = "number"
  pg_type = "smallint"

  [[model.field]]
  name = "made_at"
  description = "When"
  class = "none"
  kind = "datetime"
  pg_default = "now()"

  [[model.field]]
  name = "label"
  description = "Label"
  class = "none"
  generated = "upper(code) || '-' || n::text"
"#;

    #[test]
    fn a_typed_model_declares_its_table_and_nothing_else_changes() {
        use obop_storage::typed::{DefaultForm, IdDefault, IdType, PgType};
        let module = Manifest::parse(TYPED).unwrap().to_module().unwrap();
        let spec = &module.models[0]
            .ext
            .typed
            .as_ref()
            .expect("a typed model")
            .0;
        assert_eq!(
            (spec.id_type, spec.id_default),
            (IdType::BigInt, IdDefault::Sequence)
        );
        let ty = |f: &str| spec.field(f).unwrap().ty.clone();
        assert_eq!(ty("code"), PgType::Text);
        assert_eq!(ty("state"), PgType::Enum("ledger_status".into()));
        assert_eq!(
            ty("amount"),
            PgType::NumericPs {
                precision: 12,
                scale: 2
            }
        );
        assert_eq!(ty("n"), PgType::SmallInt);
        assert_eq!(ty("made_at"), PgType::Timestamptz);
        assert_eq!(
            spec.field("made_at").unwrap().default,
            Some(DefaultForm::Now)
        );
        assert!(spec.field("code").unwrap().not_null);
        assert_eq!(spec.field("code").unwrap().collation.as_deref(), Some("C"));
        assert!(spec.field("label").unwrap().generated.is_some());
        assert_eq!(spec.enums.len(), 1);
        // The install gate takes it, and the generated field is a column but not a computed one.
        assert!(obop_registry::check_module(&module).is_empty());
        // A model that declares nothing has no typed layout and no extension at all.
        let plain = Manifest::parse(FLEET).unwrap().to_module().unwrap();
        assert!(plain.models[0].ext.typed.is_none());
    }

    #[test]
    fn the_typed_keys_are_checked() {
        let with = |from: &str, to: &str| TYPED.replace(from, to);
        for (text, needle) in [
            (
                with("layout = \"typed\"", "layout = \"tabular\""),
                "layout must be",
            ),
            (
                with(
                    "layout = \"typed\"
",
                    "",
                ),
                "need layout = \"typed\"",
            ),
            (
                with("id_type = \"bigint\"", "id_type = \"serial\""),
                "id_type must be",
            ),
            (
                with("id_default = \"sequence\"", "id_default = \"magic\""),
                "id_default must be",
            ),
            (
                with("pg_type = \"smallint\"", "pg_type = \"real\""),
                "pg_type \"real\" is not one of",
            ),
            (
                with("pg_type = \"smallint\"", "pg_type = \"text\""),
                "cannot be the column type",
            ),
            (
                with(
                    "generated = \"upper(code) || '-' || n::text\"",
                    "generated = \"pg_sleep(1)\"",
                ),
                "closed grammar",
            ),
            (
                with("pg_default = \"now()\"", "pg_default = 1.5"),
                "pg_default must be",
            ),
            (
                with(
                    "labels = [\"open\", \"paid\", \"closed\"]",
                    "labels = [\"open\", \"closed\", \"paid\"]",
                ),
                "cannot be the column type",
            ),
            (
                with(
                    "pg_type = \"enum:ledger_status\"",
                    "pg_type = \"enum:nope\"",
                ),
                "enum that is not declared",
            ),
            (
                with(
                    "not_null = true",
                    "not_null = false
  identity = \"sometimes\"",
                ),
                "identity must be",
            ),
        ] {
            let e = err(&text);
            assert!(e.contains(needle), "{needle}: {e}");
        }
    }

    /// D104 Decision 2 (OR-48, Q174): the kinds `numeric`, `json` and `text_list` are the columns
    /// `numeric`, `jsonb` and `text[]`, and no other kind is.
    #[test]
    fn the_kinds_numeric_json_and_text_list_are_the_columns_numeric_jsonb_and_text_array() {
        use obop_storage::typed::PgType;
        let field = |name: &str, kind: &str, pg: &str| {
            format!(
                "
  [[model.field]]
  name = \"{name}\"
  description = \"d\"
  class = \"none\"
  kind = \"{kind}\"
{pg}"
            )
        };
        let text = format!(
            "{TYPED}{}{}{}",
            field("price", "numeric", ""),
            field("meta", "json", ""),
            field("tags", "text_list", "")
        );
        let module = Manifest::parse(&text).unwrap().to_module().unwrap();
        let spec = &module.models[0].ext.typed.as_ref().unwrap().0;
        assert_eq!(spec.field("price").unwrap().ty, PgType::Numeric);
        assert_eq!(spec.field("meta").unwrap().ty, PgType::Jsonb);
        assert_eq!(spec.field("tags").unwrap().ty, PgType::TextArray);
        assert!(obop_registry::check_module(&module).is_empty());
        // A kind on a column that does not fit it is refused, and so is a text field that stands
        // for an unconstrained numeric (it would compare as text).
        for (kind, pg) in [
            ("text", "numeric"),
            ("text", "jsonb"),
            ("text", "text[]"),
            ("numeric", "text"),
            ("json", "numeric"),
            ("text_list", "jsonb"),
        ] {
            let text = format!(
                "{TYPED}{}",
                field(
                    "x",
                    kind,
                    &format!(
                        "  pg_type = \"{pg}\"
"
                    )
                )
            );
            let e = err(&text);
            assert!(
                e.contains("cannot be the column type"),
                "{kind} on {pg}: {e}"
            );
        }
    }
}
