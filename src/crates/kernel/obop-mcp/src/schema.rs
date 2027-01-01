//! Tool definitions generated from the registry for one caller (D31): one tool per visible
//! command, named `<model>__<command>`, with a JSON Schema input, an output schema and
//! annotations. Both transports list tools through this module, so they cannot diverge.

use obop_commands::{
    Bound, CommandInfo, Dispatcher, FieldInfo, ModelInfo, Principal, Surface, names,
};
use serde_json::{Value as J, json};
use std::collections::HashMap;

/// The extra read-only tool that returns what `GET /api/meta` returns.
pub const META_TOOL: &str = "obop__meta";

const OPS: [&str; 9] = [
    "eq", "ne", "contains", "in", "gt", "gte", "lt", "lte", "is_null",
];

/// JSON Schema of one field kind (D47).
pub fn field_schema(f: &FieldInfo) -> J {
    let mut s = match f.kind {
        "number" => json!({"type": "integer"}),
        "money" => json!({"type": "integer"}),
        "bool" => json!({"type": "boolean"}),
        // A typed model's dates hold `infinity` and years that no JSON Schema `format` allows.
        "date" | "datetime" if f.wide_range => json!({"type": "string"}),
        "date" => json!({"type": "string", "format": "date"}),
        "datetime" => json!({"type": "string", "format": "date-time"}),
        "decimal" => json!({"type": "string", "pattern": f.decimal_pattern()}),
        "numeric" => json!({"type": "string"}),
        // Any JSON value, a JSON null included (D104 Decision 2).
        "json" => json!({}),
        "text_list" => json!({"type": "array", "items": {"type": ["string", "null"]}}),
        "select" => json!({"type": "string", "enum": f.options}),
        _ => json!({"type": "string"}),
    };
    limit_keywords(&mut s, f);
    let mut desc = f.description.to_string();
    match f.kind {
        "money" => desc.push_str(" (integer, minor currency units such as cents; never a float)"),
        "date" if f.wide_range => desc.push_str(
            " (a calendar date from 4714-11-24 BC to 5874897-12-31, or infinity or -infinity, in the form PostgreSQL writes it: 2026-03-29, 0044-03-15 BC, 10000-01-01, a year of four digits at least and ' BC' after a year before 1 AD)",
        ),
        "datetime" if f.wide_range => desc.push_str(
            " (an instant from 4714-11-24 BC to 294276-12-31, or infinity or -infinity: RFC 3339 with an offset or Z, such as 2026-03-29T01:30:00Z, a year of four to six digits, and ' BC' after the instant for a year before 1 AD; microsecond precision; returned in UTC as YYYY-MM-DDTHH:MM:SS.ffffffZ)",
        ),
        "date" => desc.push_str(" (calendar date, YYYY-MM-DD)"),
        "datetime" => desc.push_str(
            " (an instant: RFC 3339 with an offset or Z, such as 2026-03-29T01:30:00Z; microsecond precision; returned in UTC as YYYY-MM-DDTHH:MM:SS.ffffffZ)",
        ),
        "decimal" => desc.push_str(&format!(
            " (an exact decimal sent and returned as a STRING such as \"{}\", never a JSON number; at most {} digits, exactly {} after the point in answers)",
            f.decimal_example().unwrap_or_default(),
            f.precision.unwrap_or(0),
            f.scale.unwrap_or(0)
        )),
        "numeric" => desc.push_str(
            " (a number sent and returned as a STRING such as \"1.50\", never a JSON number: PostgreSQL's unconstrained numeric, each value keeps its own scale; NaN, Infinity and -Infinity are values; it compares as a number)",
        ),
        "json" => desc.push_str(" (any JSON value; it cannot be filtered or ordered)"),
        "text_list" => desc.push_str(
            " (a list of strings, each of which may be null; it cannot be filtered or ordered)",
        ),
        "ref" => desc.push_str(&format!(
            " (the id of a {} record)",
            f.to.unwrap_or("referenced")
        )),
        "image" | "file" => desc.push_str(
            " (a blob id: 64 lowercase hex characters, returned by an upload; you receive ids and metadata, never the bytes)",
        ),
        _ => {}
    }
    desc.push_str(&f.limits_note);
    if let Some(of) = &f.shows_option_of {
        desc.push_str(&format!(
            " (may hold an option key of {of}; the back office shows that option's label, the stored text is the key)"
        ));
    }
    if f.personal_data && withheld_from_agents(f.class) {
        desc.push_str(" (personal data of a sensitive class: agents are not given it at all)");
    } else if f.personal_data {
        desc.push_str(
            " (personal data: agents read it as a mask token and may send the token back)",
        );
    }
    if f.computed {
        desc.push_str(" (computed from other data when read; read-only, never send it)");
    }
    if f.sequence {
        desc.push_str(" (a number the system assigns; read-only, never send it)");
    }
    if f.unique && !f.sequence {
        desc.push_str(" (must be unique: no other record may have the same value)");
    }
    if f.governed {
        desc.push_str(" (moves only through the model's actions)");
    }
    s["description"] = J::from(desc);
    s
}

/// A bound as JSON: a number for `number` and `money`, the canonical text for `decimal`.
pub fn bound_json(b: Bound) -> J {
    match b {
        Bound::Int(n) => json!(n),
        Bound::Dec(d) => json!(d.to_string()),
        Bound::Date(_) => json!(b.to_string()),
    }
}

/// The length and range limits of a field (D90) as JSON Schema keywords: `maxLength` and
/// `minLength` on a string, `minimum` and `maximum` on an integer. A decimal is a string, which
/// JSON Schema cannot bound by value, so its bounds are the extensions `x-obop-minimum` and
/// `x-obop-maximum` (the canonical text). Fields of personal data get none: an agent sees them as
/// mask tokens (`PERSON_1`), which are not the length or the size of the value.
fn limit_keywords(s: &mut J, f: &FieldInfo) {
    if f.personal_data {
        return;
    }
    if let Some(n) = f.max_length {
        s["maxLength"] = json!(n);
    }
    if let Some(n) = f.min_length {
        s["minLength"] = json!(n);
    }
    let (lo, hi) = if f.kind == "decimal" || f.kind == "date" {
        ("x-obop-minimum", "x-obop-maximum")
    } else {
        ("minimum", "maximum")
    };
    if let Some(b) = f.min {
        s[lo] = bound_json(b);
    }
    if let Some(b) = f.max {
        s[hi] = bound_json(b);
    }
}

fn id_property(model: &str) -> J {
    json!({"type": "string", "description": format!("The id of the {model} record.")})
}

fn query_properties() -> J {
    json!({
        "filter": {
            "type": "array",
            "description": "Conditions, all of which must hold. Fields you cannot read in clear are refused.",
            "items": {
                "type": "object",
                "required": ["field", "op"],
                "properties": {
                    "field": {"type": "string", "description": "A field name, or a path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field): a reference field of this model, then of the model it names, then a field (or id) of the last. A hop the caller may not see leaves the path empty and the row stays."},
                    "op": {"type": "string", "enum": OPS},
                    "value": {"description": "Omit for is_null; an array for in. Decimals and instants are strings; a decimal compares as a number, an instant as a point in time whatever offset it is written with."},
                    "bucket": {"type": "string", "enum": ["day", "week", "iso_week", "month", "quarter", "year"], "description": "On a date or datetime field: compare the period it falls in; value is then the period label (2026-04, 2026-Q2, 2026-W15, 2026-04-01). This is the explicit date-in-zone conversion."},
                    "zone": {"type": "string", "description": "With bucket on a datetime: an IANA time zone name (default: the platform zone)."}
                }
            }
        },
        "order": {
            "type": "array",
            "items": {
                "type": "object",
                "required": ["field"],
                "properties": {
                    "field": {"type": "string", "description": "A field name, or a path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field): a reference field of this model, then of the model it names, then a field (or id) of the last. A hop the caller may not see leaves the path empty and the row stays."},
                    "dir": {"type": "string", "enum": ["asc", "desc"]}
                }
            }
        },
        "limit": {"type": "integer", "minimum": 1, "maximum": 5000, "description": "Page size; ask for a small page."},
        "offset": {"type": "integer", "minimum": 0}
    })
}

/// The `aggregate` input of `search`: groups and measures computed on the server (D4).
fn aggregate_schema() -> J {
    json!({
        "type": "object",
        "description": "Instead of rows, return groups with counts and sums over every matching record. Takes filter (not order, limit or offset).",
        "properties": {
            "group_by": {
                "type": "array",
                "maxItems": 2,
                "items": {"oneOf": [
                    {"type": "string", "description": "A field name, or a path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field; a hop the caller may not see leaves the path empty)."},
                    {"type": "object", "required": ["field"], "properties": {
                        "field": {"type": "string", "description": "A field name, or a path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field)."},
                        "bucket": {"type": "string", "enum": ["day", "week", "iso_week", "month", "quarter", "year"], "description": "Required for date and datetime fields. Weeks start on Monday; iso_week is YYYY-Www; quarter is YYYY-Qn."},
                        "zone": {"type": "string", "description": "For a datetime: an IANA time zone name (default: the platform zone)."}
                    }}
                ]}
            },
            "measures": {
                "type": "array",
                "maxItems": 8,
                "items": {"type": "object", "required": ["op"], "properties": {
                    "op": {"type": "string", "enum": ["count", "sum", "min", "max", "avg"]},
                    "field": {"type": "string", "description": "A path across up to 3 references, r1.r2.f (needs OBOP_QUERY_PUSHDOWN=on, else it is an unknown field), may stand for the field. A number, money or decimal field (avg: decimal only under obop's own text rules). Omit for count of every record; count with a field counts the records where it is not empty. min and max also take date, datetime, text and select fields when the query pushdown follows the database's rules (D105). A decimal measure is a string."},
                    "scale": {"type": "integer", "minimum": 0, "maximum": 12, "description": "avg only: digits after the point (default: the field's; under the database's rules, PostgreSQL's own scale, or 0 when a round is given)."},
                    "round": {"type": "string", "enum": ["half_even", "half_up", "down"], "description": "avg only (default half_even; half_up under the database's rules, with a scale). Under the database's rules a round with no scale rounds to 0 places."}
                }}
            }
        }
    })
}

fn object(properties: J, required: &[String]) -> J {
    let mut s = json!({"type": "object", "properties": properties});
    if !required.is_empty() {
        s["required"] = json!(required);
    }
    s
}

/// `schema` narrowed to what `cmd` of `model` takes, when that command is written by hand and
/// `obop_commands::shapes` says which fields it has: the other properties go, and the required
/// fields are the ones the shape names. A command with no shape keeps the schema it was given.
fn shaped(mut schema: J, model: &str, cmd: &str) -> J {
    let Some(shape) = obop_commands::shapes::shape(model, cmd) else {
        return schema;
    };
    if let Some(props) = schema["properties"].as_object_mut() {
        props.retain(|k, _| shape.takes.contains(&k.as_str()));
    }
    for (field, fewest, most) in shape.lengths {
        if let Some(p) = schema["properties"]
            .get_mut(*field)
            .and_then(J::as_object_mut)
        {
            p.insert("maxLength".into(), json!(most));
            if *fewest > 0 {
                p.insert("minLength".into(), json!(fewest));
            } else {
                p.remove("minLength");
            }
        }
    }
    if shape.requires.is_empty() {
        if let Some(o) = schema.as_object_mut() {
            o.remove("required");
        }
    } else {
        schema["required"] = json!(shape.requires);
    }
    schema
}

fn field_properties(model: &ModelInfo, skip: &[&str]) -> serde_json::Map<String, J> {
    model
        .fields
        .iter()
        // Computed and numbered fields are outputs only.
        .filter(|f| !skip.contains(&f.name) && !f.computed && !f.sequence)
        .map(|f| (f.name.to_string(), field_schema(f)))
        .collect()
}

/// Input schema of command `cmd` of `model`.
pub fn input_schema(model: &ModelInfo, cmd: &str) -> J {
    // Select fields an action moves are governed (D48): they change only through the action.
    let governed: Vec<&str> = model
        .actions
        .iter()
        .filter_map(|a| a.transition.map(|t| t.field))
        .collect();
    match cmd {
        "history" if model.can_history => object(
            json!({"id": id_property(&model.name), "limit":{"type":"integer","minimum":1,"maximum":200},"after":{"type":"integer","minimum":1}}),
            &["id".to_string()],
        ),
        "get" | "delete" => object(json!({"id": id_property(&model.name)}), &["id".to_string()]),
        "list" => object(query_properties(), &[]),
        "search" => {
            let mut props = query_properties();
            props["lang"] = json!({"type": "string", "description": "BCP-47 tag (sv, de-AT) choosing how text is ordered; default is the language-neutral order."});
            props["aggregate"] = aggregate_schema();
            props["after"] = json!({"type": "string", "description": "The next of the previous page, unchanged, with the same filter, order and lang (and a limit): the page that follows it. A cursor works for 24 hours, for the caller that got it."});
            props["total"] = json!({"type": "string", "enum": ["exact", "estimate", "none"], "description": "How the total is counted: exact (the default), estimate (the planner's estimate where the database has one) or none. With total_is_estimate true in the answer the number is an estimate."});
            props["updated_since"] = json!({"type": "string", "description": "A model that tracks changes only: the records changed at or after this instant (2026-10-25T15:40:00.000000Z), ordered by updated_at and id. When next is null the answer carries next_since: pass it as updated_since to continue."});
            object(props, &[])
        }
        "create" => {
            let props = field_properties(model, &governed);
            let required: Vec<String> = model
                .fields
                .iter()
                .filter(|f| f.required && !governed.contains(&f.name) && !f.computed)
                // The server fills in a field that has a default (D95), so it need not be sent.
                .filter(|f| f.hints.as_ref().is_none_or(|h| h.default.is_none()))
                .map(|f| f.name.to_string())
                .collect();
            shaped(object(J::Object(props), &required), &model.name, cmd)
        }
        "bulk_create" => {
            let required: Vec<String> = model
                .fields
                .iter()
                .filter(|f| f.required && !governed.contains(&f.name) && !f.computed)
                // The server fills in a field that has a default (D95), so it need not be sent.
                .filter(|f| f.hints.as_ref().is_none_or(|h| h.default.is_none()))
                .map(|f| f.name.to_string())
                .collect();
            // A decimal that rounds on import takes any number of fractional digits in a row.
            let mut row_props = field_properties(model, &governed);
            for f in model
                .fields
                .iter()
                .filter(|f| f.kind == "decimal" && f.round.is_some())
            {
                if let Some(p) = row_props.get_mut(f.name) {
                    p["pattern"] = json!(f.decimal_import_pattern());
                }
            }
            let row = object(J::Object(row_props), &required);
            object(
                json!({
                    "rows": {
                        "type": "array",
                        "maxItems": 1000,
                        "items": row,
                        "description": "The records to create, one object per row with the fields of create. At most 1000. Give rows or csv."
                    },
                    "csv": {
                        "type": "string",
                        "description": "Instead of rows: the text of a CSV file (UTF-8, comma or semicolon, a header line of field names, at most 1 MiB). Number fields take whole numbers and money minor units; a decimal is written with a point (12.50), a datetime with an offset or Z (2026-03-29T01:30:00Z), and a decimal field that rounds on import takes extra digits; true/false for yes/no fields, the id of the record for references. An empty cell leaves the field out."
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["all_or_nothing", "partial"],
                        "description": "all_or_nothing (default): one bad row creates nothing. partial: the good rows are created and the bad ones reported by row."
                    },
                    "dry_run": {
                        "type": "boolean",
                        "description": "Check every row, number nothing for good and write nothing; the answer lists the problems."
                    },
                    "idempotency_key": {
                        "type": "string",
                        "maxLength": 128,
                        "description": "Any text you make up and reuse when you retry the same call: the retry returns the first answer instead of creating the rows again (kept 24 hours). A key reused for different rows is refused."
                    }
                }),
                &[],
            )
        }
        "bulk_upsert" => {
            // A row may carry the id (key id) or the key fields, and any field `update` takes;
            // nothing is required by the schema, since the rows of an update need only what
            // changes. A decimal that rounds on import takes any number of fractional digits.
            let mut row_props = field_properties(model, &[]);
            row_props.insert("id".into(), id_property(&model.name));
            for f in model
                .fields
                .iter()
                .filter(|f| f.kind == "decimal" && f.round.is_some())
            {
                if let Some(p) = row_props.get_mut(f.name) {
                    p["pattern"] = json!(f.decimal_import_pattern());
                }
            }
            let keys: Vec<&str> = model
                .fields
                .iter()
                .filter(|f| f.unique && !f.sequence)
                .map(|f| f.name)
                .collect();
            object(
                json!({
                    "rows": {
                        "type": "array",
                        "maxItems": 1000,
                        "items": object(J::Object(row_props), &[]),
                        "description": "The records to create or update, one object per row. With key id each row carries the id of a record that exists; with a key of fields each row carries those fields, and a row whose key is stored updates that record while any other row creates one. At most 1000. Give rows or csv."
                    },
                    "csv": {
                        "type": "string",
                        "description": "Instead of rows: the text of a CSV file (UTF-8, comma or semicolon, a header line of field names, with the column id when key is id; at most 1 MiB). Cells are converted as for bulk_create."
                    },
                    "key": {
                        "description": format!("How rows name their records: \"id\" (the default; a row names a record that exists, an unknown id is refused and nothing is created under it) or the list of field names of one unique rule of the model (a field that is unique, with the fields that scope its uniqueness). Unique fields of this model: {}.", if keys.is_empty() { "none".to_string() } else { keys.join(", ") }),
                        "oneOf": [
                            {"type": "string", "enum": ["id"]},
                            {"type": "array", "items": {"type": "string"}, "minItems": 1}
                        ]
                    },
                    "mode": {
                        "type": "string",
                        "enum": ["all_or_nothing", "partial"],
                        "description": "all_or_nothing (default): one bad row writes nothing. partial: the good rows are written and the bad ones reported by row."
                    },
                    "dry_run": {
                        "type": "boolean",
                        "description": "Check every row and write nothing; the answer says what each row would do (created, updated, unchanged, failed)."
                    },
                    "idempotency_key": {
                        "type": "string",
                        "maxLength": 128,
                        "description": "Any text you make up and reuse when you retry the same call: the retry returns the first answer and writes nothing (kept 24 hours). A key reused for a different request is refused."
                    }
                }),
                &[],
            )
        }
        "bulk_delete" => object(
            json!({
                "ids": {
                    "type": "array",
                    "maxItems": 1000,
                    "items": id_property(&model.name),
                    "description": "The ids of the records to delete (key id). At most 1000. Give ids or rows."
                },
                "rows": {
                    "type": "array",
                    "maxItems": 1000,
                    "items": {"type": "object", "description": "The key fields of one record, and nothing else."},
                    "description": "Instead of ids: one object per record with the fields of the key named in key. At most 1000."
                },
                "key": {
                    "description": "How rows name their records: \"id\" (the default) or the list of field names of one unique rule of the model.",
                    "oneOf": [
                        {"type": "string", "enum": ["id"]},
                        {"type": "array", "items": {"type": "string"}, "minItems": 1}
                    ]
                },
                "mode": {
                    "type": "string",
                    "enum": ["all_or_nothing", "partial"],
                    "description": "all_or_nothing (default): one record that cannot be deleted stops the call and deletes nothing. partial: the others are deleted and the refused ones reported by row. A record that does not exist, or that you may not see, is counted as missing and is not an error."
                },
                "dry_run": {
                    "type": "boolean",
                    "description": "Check every row and delete nothing."
                },
                "idempotency_key": {
                    "type": "string",
                    "maxLength": 128,
                    "description": "Any text you make up and reuse when you retry the same call: the retry returns the first answer (kept 24 hours)."
                }
            }),
            &[],
        ),
        "update" => {
            let mut props = field_properties(model, &[]);
            props.insert("id".into(), id_property(&model.name));
            shaped(
                object(J::Object(props), &["id".to_string()]),
                &model.name,
                cmd,
            )
        }
        _ => {
            // An action: the record to act on, and any fields the action needs filled.
            let mut props = field_properties(model, &governed);
            props.insert("id".into(), id_property(&model.name));
            object(J::Object(props), &["id".to_string()])
        }
    }
}

/// Output schema: every result is an object so it can be structured content. `value` is typed
/// by shape only, because masking replaces some fields with strings.
pub fn output_schema(cmd: &str) -> J {
    let value = match cmd {
        "list" => json!({"type": "array", "items": {"type": "object"}}),
        "search" => json!({
            "type": "object",
            "properties": {
                "rows": {"type": "array", "items": {"type": "object"}},
                "total": {"type": "integer", "description": "Matches before limit and offset."},
                "groups": {"type": "array", "description": "With aggregate: {key, count, measures} per group.", "items": {"type": "object"}}
            }
        }),
        _ => json!({"type": "object"}),
    };
    json!({
        "type": "object",
        "properties": {
            "status": {"type": "string", "enum": ["ok", "approval_required"]},
            "value": value,
            "denied": {"type": "array", "items": {"type": "string"}, "description": "Fields withheld from this caller (model.field)."},
            "plan_id": {"type": "string", "description": "With approval_required: the plan a human must approve."},
            "instruction": {"type": "string"}
        },
        "required": ["status"]
    })
}

fn annotations(cmd: &str, model: &str, only_reads: bool) -> J {
    // By name, or because it was registered as a read (`background_work.status`).
    let read_only = only_reads || matches!(cmd, "get" | "list" | "search");
    json!({
        "title": format!("{model} {cmd}"),
        "readOnlyHint": read_only,
        "destructiveHint": matches!(cmd, "delete" | "bulk_delete"),
        // An upsert run again finds its rows unchanged (D103).
        "idempotentHint": read_only || matches!(cmd, "update" | "bulk_upsert"),
        "openWorldHint": false,
    })
}

fn describe(c: &CommandInfo, model: &str, cmd: &str) -> String {
    // A command written by hand has its own line (`obop_commands::shapes`), which says what it takes
    // and that it is for a person.
    if let Some(shape) = obop_commands::shapes::shape(model, cmd) {
        return shape.summary.to_string();
    }
    let mut d = c.description.to_string();
    if c.needs_approval {
        d.push_str(
            " Needs human approval: called with an agent token it does not run, it returns status \"approval_required\" and a plan_id; a person approves or rejects it on the Approvals page of the back office, and plan__get says what became of it.",
        );
    }
    if cmd == "update" {
        d.push_str(
            " A status field only moves through its action; moving it may need approval too.",
        );
    }
    d
}

/// Everything `tools/list` shows this caller, sorted by name.
pub fn tools(d: &Dispatcher, p: &Principal) -> Vec<J> {
    let meta = d.meta(Surface::Mcp, p);
    let models: HashMap<&str, &ModelInfo> = meta
        .iter()
        .flat_map(|m| m.models.iter())
        .map(|m| (m.name.as_str(), m))
        .collect();
    let mut out = vec![json!({
        "name": META_TOOL,
        "title": "obop meta",
        "description": "Describes this instance for the caller: modules, models, the fields the caller may read (with kind, required, select options and ref targets), and actions. Start here.",
        "inputSchema": {"type": "object", "properties": {}},
        "annotations": {"title": "obop meta", "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false},
    })];
    for c in d.catalog(Surface::Mcp, p) {
        let Some((model, cmd)) = c.id.split_once('.') else {
            continue;
        };
        let input = match models.get(model) {
            _ if model == "personal_google" => match cmd {
                "gmail_read" => {
                    json!({"type":"object","properties":{"id":{"type":"string"}},"required":["id"]})
                }
                "gmail_search" => {
                    json!({"type":"object","properties":{"query":{"type":"string"},"after":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":10}}})
                }
                "calendar_events" => {
                    json!({"type":"object","properties":{"start":{"type":"string","format":"date-time"},"end":{"type":"string","format":"date-time"},"after":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":10}},"required":["start","end"]})
                }
                _ => json!({"type":"object","properties":{}}),
            },
            Some(m) => input_schema(m, cmd),
            None if model == obop_commands::plans::MODEL => plan_input_schema(cmd),
            None => {
                json!({"type": "object", "additionalProperties": true, "description": "The same JSON object as the REST request body of this command."})
            }
        };
        let ann = annotations(cmd, model, d.only_reads(&c.id));
        out.push(json!({
            "name": names::to_mcp(&c.id),
            "title": ann["title"],
            "description": describe(&c, model, cmd),
            "inputSchema": input,
            "outputSchema": output_schema(cmd),
            "annotations": ann,
        }));
    }
    out
}

/// The input of the commands of the model `plan` (D97), which are not records of a model.
pub fn plan_input_schema(cmd: &str) -> J {
    let id = json!({"type": "string", "description": "The plan id (plan_id of the approval_required answer)."});
    match cmd {
        "get" => json!({"type": "object", "properties": {"id": id}, "required": ["id"]}),
        "approve" => {
            json!({"type": "object", "properties": {"id": id, "seen_version": {"type": "integer", "description": "The seen_version that plan.get answered: when the record changed since, nothing runs."}}, "required": ["id"]})
        }
        "reject" => {
            json!({"type": "object", "properties": {"id": id, "reason": {"type": "string", "maxLength": 300, "description": "Why, for the agent to read (at most 300 characters)."}}, "required": ["id"]})
        }
        "list" => json!({"type": "object", "properties": {
            "state": {"type": "string", "enum": ["waiting", "decided"]},
            "model": {"type": "string"},
            "record_id": {"type": "string"},
            "mine": {"type": "boolean"},
            "limit": {"type": "integer", "minimum": 1, "maximum": 50},
            "offset": {"type": "integer", "minimum": 0}
        }}),
        _ => json!({"type": "object", "properties": {}}),
    }
}

/// Whether an agent's token is denied a field of this class outright, and not given a mask token
/// (D40: the sensitive classes and secrets).
pub fn withheld_from_agents(class: &str) -> bool {
    use obop_types::DataClass;
    DataClass::parse(class).is_some_and(|c| c.is_sensitive() || c == DataClass::Secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What agents read about `avg` says what the build does with a `round` and no `scale`
    /// (D105 Q181): under the database's rules it rounds to 0 places.
    #[test]
    fn aggregate_schema_says_what_round_without_scale_does() {
        let s = aggregate_schema();
        let measure = &s["properties"]["measures"]["items"]["properties"];
        let text = |k: &str| measure[k]["description"].as_str().unwrap().to_string();
        assert!(text("scale").contains("or 0 when a round is given"));
        assert!(text("round").contains("a round with no scale rounds to 0 places"));
    }

    fn field(kind: &'static str) -> FieldInfo {
        FieldInfo {
            name: "x",
            description: "a field",
            class: "none",
            personal_data: false,
            kind,
            required: false,
            options: vec!["a", "b"],
            to: Some("party"),
            max_bytes: None,
            precision: None,
            scale: None,
            round: None,
            labels: Default::default(),
            descriptions: Default::default(),
            option_labels: Default::default(),
            wide_range: false,
            governed: false,
            computed: false,
            unique: false,
            sequence: false,
            gapless: false,
            shows_option_of: None,
            shows_option_when: None,
            max_length: None,
            min_length: None,
            pattern: None,
            min: None,
            max: None,
            limits_note: String::new(),
            hints: None,
        }
    }

    #[test]
    fn a_text_field_that_shows_an_option_says_so_to_an_agent() {
        let mut f = field("text");
        assert!(
            !field_schema(&f)["description"]
                .as_str()
                .unwrap()
                .contains("option")
        );
        f.shows_option_of = Some("doc.state".into());
        let d = field_schema(&f)["description"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(d.contains("option key of doc.state"), "{d}");
        assert_eq!(
            field_schema(&f)["type"],
            "string",
            "the type does not change"
        );
    }

    /// A date or an instant of a typed model holds PostgreSQL's whole range and `infinity`
    /// (D104, OR-47 (e)): no `format` of JSON Schema allows that, and the description says what is
    /// written. Every other date keeps its `format`.
    #[test]
    fn a_wide_date_has_no_format_and_says_its_forms() {
        for (kind, plain) in [("date", "date"), ("datetime", "date-time")] {
            let mut f = field(kind);
            assert_eq!(field_schema(&f)["format"], plain);
            f.wide_range = true;
            let s = field_schema(&f);
            assert_eq!(s["type"], "string");
            assert!(s.get("format").is_none(), "{s}");
            let d = s["description"].as_str().unwrap();
            assert!(d.contains("infinity") && d.contains("BC"), "{d}");
        }
    }

    #[test]
    fn each_kind_maps_to_json_schema() {
        assert_eq!(field_schema(&field("money"))["type"], "integer");
        assert_eq!(field_schema(&field("number"))["type"], "integer");
        assert_eq!(field_schema(&field("bool"))["type"], "boolean");
        assert_eq!(field_schema(&field("date"))["format"], "date");
        assert_eq!(field_schema(&field("select"))["enum"], json!(["a", "b"]));
        let r = field_schema(&field("ref"));
        assert_eq!(r["type"], "string");
        assert!(r["description"].as_str().unwrap().contains("party"));
        assert_eq!(field_schema(&field("text"))["type"], "string");
        assert_eq!(field_schema(&field("longtext"))["type"], "string");
        let mut pd = field("text");
        pd.personal_data = true;
        assert!(
            field_schema(&pd)["description"]
                .as_str()
                .unwrap()
                .contains("mask")
        );
        // A sensitive class is not masked for an agent, it is withheld: the text must not
        // promise a token.
        for class in ["confidential_hr", "special_category", "financial", "secret"] {
            pd.class = class;
            let d = field_schema(&pd)["description"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(d.contains("not given it at all"), "{class}: {d}");
            assert!(!d.contains("mask"), "{class}: {d}");
        }
        pd.class = "internal";
        assert!(
            field_schema(&pd)["description"]
                .as_str()
                .unwrap()
                .contains("mask token")
        );
    }

    fn model() -> ModelInfo {
        let f = |name: &'static str, kind: &'static str, required: bool| FieldInfo {
            name,
            description: "d",
            class: "none",
            personal_data: false,
            kind,
            required,
            options: vec!["draft", "posted"],
            to: Some("party"),
            max_bytes: None,
            precision: (kind == "decimal").then_some(10),
            scale: (kind == "decimal").then_some(2),
            round: None,
            labels: Default::default(),
            descriptions: Default::default(),
            option_labels: Default::default(),
            wide_range: false,
            governed: false,
            computed: false,
            unique: false,
            sequence: false,
            gapless: false,
            shows_option_of: None,
            shows_option_when: None,
            max_length: None,
            min_length: None,
            pattern: None,
            min: None,
            max: None,
            limits_note: String::new(),
            hints: None,
        };
        ModelInfo {
            name: "doc".into(),
            description: "a doc",
            fields: vec![
                f("title", "text", true),
                f("total", "money", true),
                f("due", "date", false),
                f("paid", "bool", false),
                f("state", "select", true),
                f("customer", "ref", false),
            ],
            actions: vec![CommandInfo {
                id: "doc.post".into(),
                description: "post it",
                permission_group: "x",
                needs_approval: true,
                transition: Some(obop_registry::Transition {
                    field: "state",
                    from: Some("draft"),
                    to: "posted",
                }),
                one_way: None,
                whole_model: false,
                labels: Default::default(),
                descriptions: Default::default(),
                ui: None,
            }],
            read_only: false,
            can_create: true,
            can_bulk_create: true,
            can_bulk_upsert: true,
            can_bulk_delete: true,
            can_history: true,
            can_update: true,
            can_delete: true,
            labels: Default::default(),
            descriptions: Default::default(),
            access: None,
            ui: None,
            children: Vec::new(),
            plurals: Default::default(),
            guard: None,
            guard_messages: Default::default(),
            filter_labels: Default::default(),
            section_labels: Default::default(),
            confirm_labels: Default::default(),
            done_labels: Default::default(),
        }
    }

    #[test]
    fn input_schemas_per_command() {
        let m = model();
        let create = input_schema(&m, "create");
        assert_eq!(create["properties"]["due"]["format"], "date");
        assert_eq!(create["properties"]["paid"]["type"], "boolean");
        assert_eq!(create["properties"]["total"]["type"], "integer");
        assert_eq!(create["properties"]["customer"]["type"], "string");
        // The governed field is not set on create, and so is not required there.
        assert!(create["properties"].get("state").is_none());
        assert_eq!(create["required"], json!(["title", "total"]));
        let update = input_schema(&m, "update");
        assert_eq!(update["required"], json!(["id"]));
        assert_eq!(
            update["properties"]["state"]["enum"],
            json!(["draft", "posted"])
        );
        for c in ["get", "delete", "post"] {
            let s = input_schema(&m, c);
            assert_eq!(s["required"], json!(["id"]), "{c}");
            assert_eq!(s["properties"]["id"]["type"], "string");
        }
        assert!(
            input_schema(&m, "post")["properties"]
                .get("state")
                .is_none()
        );
        for c in ["list", "search"] {
            let s = input_schema(&m, c);
            assert!(s.get("required").is_none());
            assert_eq!(s["properties"]["limit"]["maximum"], 5000);
            assert_eq!(
                s["properties"]["order"]["items"]["properties"]["dir"]["enum"],
                json!(["asc", "desc"])
            );
        }
    }

    #[test]
    fn output_schemas_are_objects() {
        for c in ["list", "search", "get", "post"] {
            assert_eq!(output_schema(c)["type"], "object");
        }
        assert_eq!(
            output_schema("list")["properties"]["value"]["type"],
            "array"
        );
        assert!(output_schema("search")["properties"]["value"]["properties"]["total"].is_object());
    }

    fn limited(kind: &'static str, edit: impl FnOnce(&mut FieldInfo)) -> J {
        let mut f = field(kind);
        edit(&mut f);
        field_schema(&f)
    }

    #[test]
    fn a_text_field_says_its_length_limits() {
        let s = limited("text", |f| {
            f.max_length = Some(2000);
            f.min_length = Some(1);
            f.limits_note = " (from 1 character to 2000 characters)".into();
        });
        assert_eq!(
            (s["maxLength"].clone(), s["minLength"].clone()),
            (json!(2000), json!(1))
        );
        assert!(
            s["description"]
                .as_str()
                .unwrap()
                .starts_with("a field (from 1 character to 2000 characters)")
        );
        // The default is a keyword too (the tool schema is where an agent looks), but it adds
        // no words to the description.
        let s = limited("longtext", |f| f.max_length = Some(100_000));
        assert_eq!(s["maxLength"], 100_000);
        assert!(s.get("minLength").is_none());
        assert_eq!(s["description"], "a field");
    }

    #[test]
    fn a_number_says_its_range_and_a_decimal_does_it_as_exact_strings() {
        for kind in ["number", "money"] {
            let s = limited(kind, |f| {
                f.min = Some(Bound::Int(-5));
                f.max = Some(Bound::Int(100));
            });
            assert_eq!(
                (s["minimum"].clone(), s["maximum"].clone()),
                (json!(-5), json!(100)),
                "{kind}"
            );
            assert!(s.get("x-obop-minimum").is_none());
        }
        let d = |s: &str| Bound::Dec(obop_values::Decimal::parse_for(s, 12, 2, None).unwrap());
        let s = limited("decimal", |f| {
            f.precision = Some(12);
            f.scale = Some(2);
            f.min = Some(d("0.10"));
            f.max = Some(d("99.90"));
        });
        assert_eq!(
            (s["x-obop-minimum"].clone(), s["x-obop-maximum"].clone()),
            (json!("0.10"), json!("99.90"))
        );
        assert!(
            s.get("minimum").is_none() && s.get("maximum").is_none(),
            "{s}"
        );
    }

    #[test]
    fn personal_data_gets_no_keyword_because_an_agent_sees_a_token() {
        let s = limited("text", |f| {
            f.personal_data = true;
            f.class = "internal";
            f.max_length = Some(5);
            f.min_length = Some(3);
        });
        assert!(
            s.get("maxLength").is_none() && s.get("minLength").is_none(),
            "{s}"
        );
    }
}
