//! The tools of one turn: the commands the signed-in person may call, narrowed by the autonomy
//! level and the always-excluded models, in the shape the model API wants. They come from the same
//! generator as the MCP server (`obop_mcp::schema::tools`), so every installed module is there,
//! now and later, and a tool means exactly what it means over MCP.

use obop_commands::devices::never_for_mobile;
use obop_commands::{Dispatcher, Principal, Surface};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

/// The read-only tool that describes the instance (the same one MCP offers).
pub const META: &str = obop_mcp::schema::META_TOOL;
/// Two-step mode: find tools by words.
pub const SEARCH: &str = "search_tools";
/// Two-step mode: call a tool found by `search_tools`.
pub const CALL: &str = "call_tool";
/// More tools than this and the model is given `search_tools` and `call_tool` instead of the list.
pub const TWO_STEP_ABOVE: usize = 48;

/// What a command does to the business, as far as the autonomy levels care.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Effect {
    /// Reads: get, list, search, history.
    Read,
    /// Creates or edits a record; nothing is posted, sent or paid by it.
    Draft,
    /// Everything else: an action (post, confirm, send), a delete, anything that needs approval.
    Commit,
}

/// The effect of the command `id` (`model.command`). A command that is not known to be a read or
/// a draft is a commit: the safe reading.
pub fn effect_of(id: &str, needs_approval: bool) -> Effect {
    let cmd = id.split_once('.').map_or("", |(_, c)| c);
    match cmd {
        "get" | "list" | "search" | "history" => Effect::Read,
        "create" | "update" | "bulk_create" | "bulk_upsert" if !needs_approval => Effect::Draft,
        _ => Effect::Commit,
    }
}

/// Models whose commands the agent never gets, at any level: people and access, keys and tokens,
/// sign-in providers, devices, the security log, connections (they hold secrets), billing, and the
/// agent's own history.
const EXCLUDED_MODELS: &[&str] = &[
    "user_account",
    "service_account",
    "service_key",
    "agent_token",
    "api_key",
    "device",
    "sso_provider",
    "sso_grant",
    "oauth_client",
    "oauth_grant",
    "security_event",
    "connection",
    "ai",
    "ai_session",
    "ai_message",
    "instance_brand",
];

/// Model name prefixes and fragments that are excluded: billing, HR and credit scoring are
/// decisions about people or money that no agent takes (GDPR Art. 22, the spec's off list).
fn model_excluded(model: &str, module: &str) -> bool {
    EXCLUDED_MODELS.contains(&model)
        || model.starts_with("billing")
        || model.starts_with("hr_")
        || model.starts_with("payroll")
        || model.contains("credit_scor")
        || matches!(module, "hr" | "payroll")
}

/// Whether the agent may never use the command: its model is excluded, the group it needs is
/// administrative or approving, or the person turned its module off.
///
/// "Administrative or approving" is the one predicate that keeps such groups off a phone's token
/// (`obop_commands::devices::never_for_mobile`: the groups of the platform, every `*.admin`,
/// `*_admin`, `*.manager`, `*.approver`, `*_approver`, `*.officer`, `*.designer`, `*.reviewer`,
/// `*.publisher`, `*.preparer`, `*.owner` and `*_owner`, and a list of named ones). Exposure is
/// therefore decided by the group a command asks for and not by a list of models: a model that a
/// module adds next year, behind an administrative group, is out of the agent's reach by default
/// (AGT6). The model names above stay as a second line for models behind a plain user group.
pub fn excluded(model: &str, module: &str, group: &str, disabled: &[String]) -> bool {
    model_excluded(model, module)
        || never_for_mobile(group)
        || (!module.is_empty() && disabled.iter().any(|m| m == module))
}

/// Whether the level offers an effect at all.
pub fn offers(level: u8, e: Effect) -> bool {
    match level {
        0 => e == Effect::Read,
        1 => e != Effect::Commit,
        _ => true,
    }
}

/// Whether a call of this effect is turned into a proposal at the level, whatever the command
/// says: at level 2 every change, at level 3 what commits, sends or pays.
pub fn proposes(level: u8, e: Effect) -> bool {
    match level {
        2 => e != Effect::Read,
        3 => e == Effect::Commit,
        _ => false,
    }
}

/// One tool as the model sees it, and what the agent knows about it.
#[derive(Debug, Clone)]
pub struct Offered {
    pub id: String,
    pub effect: Effect,
    /// For the `update` of a model that has governed state fields (D48: a field that is the target
    /// of an action, such as a lead's `stage`): their names. An update that names one of them is an
    /// action, not an edit (see [`Offered::effect_of_call`]); empty for every other command.
    pub governed: Vec<String>,
}

impl Offered {
    /// The governed fields that a call with these arguments names (AGT1). Naming one is enough, also
    /// with the value it already has: whether it is a move is the dispatcher's business, and the
    /// agent takes the safe reading.
    pub fn moves(&self, args: &J) -> Vec<&str> {
        self.governed
            .iter()
            .map(String::as_str)
            .filter(|g| args.get(*g).is_some())
            .collect()
    }

    /// What this call does, as far as the autonomy levels care. The class of the command is its
    /// effect, except that an `update` which names a governed field is the action that moves it
    /// (the generated `update` runs the model's transition for it, with that action's group and
    /// approval), and so a commit: the levels that offer no actions refuse it, the others propose it.
    pub fn effect_of_call(&self, args: &J) -> Effect {
        if self.effect == Effect::Draft && !self.moves(args).is_empty() {
            Effect::Commit
        } else {
            self.effect
        }
    }
}

/// The tools of a turn.
pub struct Catalogue {
    /// The principal the commands run as: the person's agent, scoped to the groups of the tools.
    pub agent: Principal,
    /// Tool name (`model__command`) to the command and its effect. `obop__meta` is not in it.
    pub offered: BTreeMap<String, Offered>,
    /// The model API form of every offered tool, sorted by name.
    pub tools: Vec<J>,
    /// More tools than the model is given at once: it gets `search_tools` and `call_tool`.
    pub two_step: bool,
}

/// Build the catalogue of `person` at `level`.
pub fn build(d: &Dispatcher, person: &Principal, level: u8, disabled: &[String]) -> Catalogue {
    let mut by_name: BTreeMap<String, Offered> = BTreeMap::new();
    let mut scopes: BTreeSet<String> = BTreeSet::new();
    for c in d.catalog(Surface::Mcp, person) {
        let Some((model, _)) = c.id.split_once('.') else {
            continue;
        };
        let module = d.model_owner(model).unwrap_or_default();
        if excluded(model, &module, c.permission_group, disabled) {
            continue;
        }
        // The plan commands are not the agent's to use except `plan.get` (its own proposals).
        if model == obop_commands::plans::MODEL && c.id != "plan.get" {
            continue;
        }
        let effect = effect_of(&c.id, c.needs_approval);
        if !offers(level, effect) {
            continue;
        }
        if c.permission_group != obop_commands::ANY_GROUP {
            scopes.insert(c.permission_group.to_string());
        }
        // The generated `update` also moves a status when the call names it (AGT1).
        let governed: Vec<String> = if c.id.ends_with(".update") {
            d.model_def(model)
                .map(|m| m.governed_fields().into_iter().map(String::from).collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        by_name.insert(
            obop_commands::names::to_mcp(&c.id),
            Offered {
                id: c.id.clone(),
                effect,
                governed,
            },
        );
    }
    let groups: Vec<&str> = person.groups.iter().map(String::as_str).collect();
    let scope_list: Vec<&str> = scopes.iter().map(String::as_str).collect();
    let agent = Principal::agent(&format!("{}/agent", person.id), &groups, &scope_list);
    // The same generator as `tools/list`: schemas, descriptions, the approval notes.
    let mut tools = Vec::new();
    let mut offered = BTreeMap::new();
    for t in obop_mcp::schema::tools(d, &agent) {
        let Some(name) = t["name"].as_str() else {
            continue;
        };
        if let Some(o) = by_name.get(name) {
            let mut schema = t["inputSchema"].clone();
            // A level that offers no actions does not show a status as a field to set: the call
            // would be refused (see `Offered::effect_of_call`).
            if !offers(level, Effect::Commit)
                && let Some(props) = schema["properties"].as_object_mut()
            {
                for g in &o.governed {
                    props.remove(g.as_str());
                }
            }
            tools.push(json!({
                "name": name,
                "description": t["description"],
                "input_schema": schema,
            }));
            offered.insert(name.to_string(), o.clone());
        }
    }
    let two_step = tools.len() > TWO_STEP_ABOVE;
    Catalogue {
        agent,
        offered,
        tools,
        two_step,
    }
}

impl Catalogue {
    /// The tools handed to the model: all of them, or the two-step pair, and always `obop__meta`.
    pub fn for_model(&self) -> Vec<J> {
        let meta = json!({
            "name": META,
            "description": "Describes this instance: modules, models, the fields you may read (with kind, required, select options and ref targets) and actions. Start here when you do not know the data.",
            "input_schema": {"type": "object", "properties": {}},
        });
        if !self.two_step {
            let mut v = vec![meta];
            v.extend(self.tools.iter().cloned());
            return v;
        }
        vec![
            meta,
            json!({
                "name": SEARCH,
                "description": format!("This instance has {} tools. Find the ones you need by words (a model or what you want to do, such as 'invoice create' or 'party search'). Returns up to 8 with their input schemas; call them with call_tool.", self.tools.len()),
                "input_schema": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]},
            }),
            json!({
                "name": CALL,
                "description": "Call a tool that search_tools returned: name and arguments (an object that fits that tool's input schema).",
                "input_schema": {"type": "object", "properties": {"name": {"type": "string"}, "arguments": {"type": "object"}}, "required": ["name"]},
            }),
        ]
    }

    /// `search_tools`: the best matches for the words of `query`, at most 8.
    pub fn search(&self, query: &str) -> J {
        let words: Vec<String> = query
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect();
        let mut scored: Vec<(usize, &J)> = self
            .tools
            .iter()
            .map(|t| {
                let name = t["name"].as_str().unwrap_or("").to_lowercase();
                let desc = t["description"].as_str().unwrap_or("").to_lowercase();
                let score: usize = words
                    .iter()
                    .map(|w| {
                        3 * usize::from(name.contains(w.as_str()))
                            + usize::from(desc.contains(w.as_str()))
                    })
                    .sum();
                (score, t)
            })
            .filter(|(s, _)| *s > 0)
            .collect();
        scored.sort_by_key(|a| std::cmp::Reverse(a.0));
        J::Array(scored.into_iter().take(8).map(|(_, t)| t.clone()).collect())
    }
}
