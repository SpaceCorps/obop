//! The tools in as few words as the model needs (D118).
//!
//! The generator behind MCP (`obop_mcp::schema::tools`) writes each definition to stand alone, for
//! a client that may read only that one: the filter grammar is in every `list` and `search`, every
//! field of the model is in every action, and the same note on money, dates and personal data is at
//! every field. The assistant sends its list with every call to the model, and that is most of what a
//! turn costs. So here each thing is said once:
//!
//! - how to filter, page and add up, and how money, dates and masked fields are written, in the system
//!   prompt ([`GRAMMAR`]);
//! - the fields of a model in its `search`, as one line of names and kinds; their own descriptions in
//!   its `create` (or, for a person who may not create, in `obop__meta` for that model);
//! - an action says which record it acts on, and that the fields of `update` may go with it.
//!
//! Nothing that a command does or checks changes by it: the calls go through the dispatcher as before,
//! and what is not in a short definition is still accepted.

use obop_commands::{FieldInfo, ModelInfo};
use serde_json::{Map, Value as J, json};

/// What the short definitions leave out, once, for the system prompt.
pub const GRAMMAR: &str = "\
How the tools take and give data:\n\
- X__search finds records. filter is a list of {field, op, value} that must all hold; op is eq, ne, contains, in (value is a list), gt, gte, lt, lte or is_null (no value). order is a list of {field, dir: asc or desc}. limit is the page size (25 when you send none, at most 200). The answer has rows and total, the number of all matches, and next when there are more rows: send it as after, with the same filter, order and limit, to get them.\n\
- To say how many or how much, never count rows: send aggregate instead, {group_by: [at most 2 fields, or {field, bucket} with bucket day, week, month, quarter or year for a date], measures: [{op: count, sum, min, max or avg, field}]}, with a filter but without order and limit. It counts every matching record.\n\
- money is a whole number in the smallest unit of the currency (1250 is 12.50); a decimal is a string (\"12.50\"); a date is YYYY-MM-DD; a datetime is RFC 3339 with an offset or Z; \"party -> party\" in a list of fields is a field that holds the id of a party record.\n\
- A field marked masked holds personal data: you read it as a mask token and cannot filter or sort by it. One marked withheld is never shown to you. One marked read-only is computed or numbered by the system.";

/// The most characters of a description that a short definition keeps.
const WORDS_MAX: usize = 160;
/// The most options of a select that the line of fields names.
const OPTIONS_MAX: usize = 12;

/// `text` up to `max` characters, cut at a word.
pub(crate) fn short(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    let end = head
        .rfind(' ')
        .filter(|i| *i > max / 2)
        .unwrap_or(head.len());
    format!("{}...", head[..end].trim_end_matches([',', ';', ':', ' ']))
}

/// How the agent gets the field, in one word: nothing for a field it reads and writes as it is.
fn mark(f: &FieldInfo) -> Option<&'static str> {
    if f.personal_data && obop_mcp::schema::withheld_from_agents(f.class) {
        Some("withheld")
    } else if f.personal_data {
        Some("masked")
    } else if f.computed || f.sequence {
        Some("read-only")
    } else {
        None
    }
}

/// One field in the line of a model's fields: `title`, `amount_minor money`, `stage new|won|lost`,
/// `party -> party (masked)`.
fn word(f: &FieldInfo) -> String {
    let mut s = f.name.to_string();
    match f.kind {
        "text" | "longtext" => {}
        "select" => {
            s.push(' ');
            s.push_str(
                &f.options
                    .iter()
                    .take(OPTIONS_MAX)
                    .copied()
                    .collect::<Vec<_>>()
                    .join("|"),
            );
            if f.options.len() > OPTIONS_MAX {
                s.push_str("|...");
            }
        }
        "ref" => {
            s.push_str(" -> ");
            s.push_str(f.to.unwrap_or("record"));
        }
        kind => {
            s.push(' ');
            s.push_str(kind);
        }
    }
    if let Some(m) = mark(f) {
        s.push_str(&format!(" ({m})"));
    }
    s
}

/// The fields of a model in one line.
pub fn fields_line(m: &ModelInfo) -> String {
    m.fields.iter().map(word).collect::<Vec<_>>().join("; ")
}

/// The schema of one field: the type and the limits it declares, and in words what its name does not
/// say (`words`: also its own description).
fn property(f: &FieldInfo, words: bool) -> J {
    let mut s = obop_mcp::schema::field_schema(f);
    // The length every text field has by default is not a limit the module chose.
    if f.limits_note.is_empty()
        && let Some(o) = s.as_object_mut()
    {
        o.remove("maxLength");
    }
    let mut says: Vec<String> = Vec::new();
    if words {
        says.push(short(f.description, WORDS_MAX));
    }
    match f.kind {
        "ref" => says.push(format!("id of a {}", f.to.unwrap_or("record"))),
        "money" => says.push("smallest unit".into()),
        "decimal" => {
            if let Some(o) = s.as_object_mut() {
                o.remove("pattern");
            }
            says.push(format!("decimal, {} places", f.scale.unwrap_or(0)));
        }
        "image" | "file" => says.push("id of an uploaded file".into()),
        _ => {}
    }
    if mark(f) == Some("withheld") {
        says.push("withheld: you never see its value".into());
    }
    let says: Vec<String> = says.into_iter().filter(|x| !x.is_empty()).collect();
    if let Some(o) = s.as_object_mut() {
        if says.is_empty() {
            o.remove("description");
        } else {
            o.insert("description".into(), J::from(says.join("; ")));
        }
    }
    s
}

/// The properties of a write: the fields that `full` (the definition that MCP has) names, in the
/// short form. What MCP leaves out (computed and numbered fields, a status in `create`) stays out.
fn properties(m: &ModelInfo, full: &J, words: bool) -> Map<String, J> {
    let named = &full["inputSchema"]["properties"];
    m.fields
        .iter()
        .filter(|f| named.get(f.name).is_some())
        .map(|f| (f.name.to_string(), property(f, words)))
        .collect()
}

fn object(properties: Map<String, J>, required: J) -> J {
    let mut s = json!({"type": "object", "properties": properties});
    if required.as_array().is_some_and(|r| !r.is_empty()) {
        s["required"] = required;
    }
    s
}

fn id_only() -> J {
    json!({"type": "object", "properties": {"id": {"type": "string"}}, "required": ["id"]})
}

/// What is known of the command that a definition is for.
pub struct Command<'a> {
    /// `<model>__<command>`.
    pub name: &'a str,
    pub model: &'a str,
    /// The command alone.
    pub command: &'a str,
    /// The command's own description.
    pub words: &'a str,
    pub needs_approval: bool,
    /// The command is about the model as a whole and takes no record.
    pub whole_model: bool,
    /// The definition that MCP has.
    pub full: &'a J,
}

/// The short definition of one command, in the shape of the model API: `{name, description,
/// input_schema}`. `offered` says whether another command of the same model is offered too.
pub fn definition(c: &Command<'_>, m: Option<&ModelInfo>, offered: &dyn Fn(&str) -> bool) -> J {
    let say = |description: String, input_schema: J| json!({"name": c.name, "description": description, "input_schema": input_schema});
    if c.model == "personal_google" {
        return say(c.words.into(), c.full["inputSchema"].clone());
    }
    let Some(m) = m else {
        // Not a command of a model (`plan.get`): as it is.
        return say(
            short(
                c.full["description"].as_str().unwrap_or(c.words),
                2 * WORDS_MAX,
            ),
            c.full["inputSchema"].clone(),
        );
    };
    let model = c.model;
    let own = short(c.words, 2 * WORDS_MAX);
    let waits = if c.needs_approval {
        " A person must approve it."
    } else {
        ""
    };
    match c.command {
        "search" | "list" => {
            let mut p = json!({
                "filter": {"type": "array", "items": {"type": "object"}},
                "order": {"type": "array", "items": {"type": "object"}},
                "limit": {"type": "integer"},
            });
            if c.command == "search" {
                p["after"] = json!({"type": "string"});
                p["aggregate"] = json!({"type": "object"});
            } else {
                p["offset"] = json!({"type": "integer"});
            }
            let does = if c.command == "search" {
                "Find, count or add up"
            } else {
                "List"
            };
            say(
                format!(
                    "{does} {model} records ({}). Fields: {}",
                    short(m.description, WORDS_MAX).trim_end_matches('.'),
                    fields_line(m)
                ),
                json!({"type": "object", "properties": p}),
            )
        }
        "get" => say(format!("One {model} by its id"), id_only()),
        "create" => say(
            format!("{own}{waits}"),
            object(
                properties(m, c.full, true),
                c.full["inputSchema"]["required"].clone(),
            ),
        ),
        "update" => {
            let mut p = properties(m, c.full, !offered("create"));
            p.insert("id".into(), json!({"type": "string"}));
            say(
                format!("{own} Send the id and only the fields that change.{waits}"),
                object(p, json!(["id"])),
            )
        }
        "delete" => say(format!("{own}{waits}"), id_only()),
        "bulk_create" => say(
            format!(
                "Create many {model} records in one call: rows is a list of objects with the fields of {model}__create.{waits}"
            ),
            rows_schema(),
        ),
        "bulk_upsert" => say(
            format!(
                "Change or create many {model} records in one call: rows is a list of objects with the fields of {model}__update; key is \"id\" (each row names a record that exists) or a list of unique fields.{waits}"
            ),
            {
                let mut s = rows_schema();
                s["properties"]["key"] = json!({});
                s
            },
        ),
        "bulk_delete" => say(
            format!("Delete many {model} records in one call.{waits}"),
            json!({"type": "object", "properties": {"ids": {"type": "array", "items": {"type": "string"}}}, "required": ["ids"]}),
        ),
        // An action: the record it acts on. The fields that some actions need filled are those of
        // `update`, or named here for a person who may not update.
        _ => {
            let also = if offered("update") {
                format!(" Fields of {model}__update may be sent with it.")
            } else {
                let names: Vec<&str> = m
                    .fields
                    .iter()
                    .filter(|f| c.full["inputSchema"]["properties"].get(f.name).is_some())
                    .map(|f| f.name)
                    .collect();
                if names.is_empty() {
                    String::new()
                } else {
                    format!(" May take: {}.", names.join(", "))
                }
            };
            let input = if c.whole_model {
                json!({"type": "object", "properties": {}})
            } else {
                id_only()
            };
            say(format!("{own}{waits}{also}"), input)
        }
    }
}

fn rows_schema() -> J {
    json!({"type": "object", "properties": {
        "rows": {"type": "array", "items": {"type": "object"}},
        "mode": {"type": "string", "enum": ["all_or_nothing", "partial"]},
        "dry_run": {"type": "boolean"},
    }, "required": ["rows"]})
}

/// A field in full, for the description of one model: its kind, its own description, the options and
/// what it points at.
pub fn field_in_full(f: &FieldInfo) -> J {
    let mut o = json!({"name": f.name, "kind": f.kind, "description": f.description});
    if f.required {
        o["required"] = json!(true);
    }
    if f.kind == "select" {
        o["options"] = json!(f.options);
    }
    if let Some(to) = f.to {
        o["to"] = json!(to);
    }
    if f.governed {
        o["moves_by"] = json!("its action");
    }
    if let Some(m) = mark(f) {
        o["mark"] = json!(m);
    }
    o
}
