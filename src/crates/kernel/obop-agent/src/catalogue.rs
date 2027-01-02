//! The tools of one turn: the commands the signed-in person may call, narrowed by the autonomy
//! level and the always-excluded models, in the shape the model API wants. They come from the same
//! generator as the MCP server (`obop_mcp::schema::tools`), so every installed module is there,
//! now and later, and a tool means exactly what it means over MCP. What the model reads of them is
//! the short form of `crate::brief`, because the list goes out with every call to the model (D118).

use crate::brief;
use obop_commands::devices::never_for_mobile;
use obop_commands::{Dispatcher, ModelInfo, ModuleInfo, Principal, Surface};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The read-only tool that describes the instance (the same one MCP offers).
pub const META: &str = obop_mcp::schema::META_TOOL;
/// Two-step mode: find tools by words.
pub const SEARCH: &str = "search_tools";
/// Two-step mode: call a tool found by `search_tools`.
pub const CALL: &str = "call_tool";
/// More tools than this and the model is given `search_tools` and `call_tool` instead of the list.
pub const TWO_STEP_ABOVE: usize = 48;
/// The same when the definitions together are longer than this many characters, however few they
/// are (D118): the list is sent with every call, and a model chooses worse from a long one.
pub const TWO_STEP_ABOVE_CHARS: usize = 16_000;
/// How many definitions `search_tools` answers at most, and how long they are together at most. The
/// first is always there, and the names of the matches that were left out are.
pub const FOUND_MAX: usize = 5;
pub const FOUND_CHARS: usize = 8_000;
/// How many further matches are named.
const FOUND_NAMES: usize = 15;
/// The longest answer of `obop__meta` for one module before its fields are left out.
const MODULE_CHARS: usize = 12_000;

/// What a command does to the business, and how a level answers it: one rule for the assistant and
/// for agents outside the app (`obop-agent-policy`, D124).
pub use obop_agent_policy::{Effect, Rules, Verdict, effect_of};

/// Models whose commands the agent never gets, at any level: people and access, keys and tokens,
/// sign-in providers, devices, the security log, connections (they hold secrets), billing, and the
/// agent's own history and the private calendar directory.
const EXCLUDED_MODELS: &[&str] = &[
    "user_account",
    "service_account",
    "service_key",
    "agent_token",
    "api_key",
    "device",
    "sso_provider",
    "sso_grant",
    "google_sign_in",
    "oauth_client",
    "oauth_grant",
    "security_event",
    "connection",
    "calendar",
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

/// What the assistant never gets, whatever any setting says, for `ai.reach`: the models and apps
/// that are left out by name. Besides these, every command behind an administrative or approving
/// group is left out (see [`excluded`]).
pub fn never() -> J {
    json!({
        "models": EXCLUDED_MODELS,
        "model_prefixes": ["billing", "hr_", "payroll"],
        "model_parts": ["credit_scor"],
        "apps": ["hr", "payroll"],
        "groups": "administrative and approving groups, except reviewed proposals to add equipment, create stock locations or products, and validate moves",
    })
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
    obop_agent_policy::verdict(level, e) != Verdict::Refuse
}

/// Whether a call of this effect is turned into a proposal at the level, whatever the command
/// says: at level 2 every change, at level 3 what commits, sends or pays.
pub fn proposes(level: u8, e: Effect) -> bool {
    obop_agent_policy::verdict(level, e) == Verdict::Propose
}

/// Only these commands may borrow a manager scope for a single proposal.
/// Check all three identifiers so a package cannot substitute another group.
pub(crate) fn asset_proposal(id: &str, module: &str, group: &str) -> bool {
    matches!(
        (module, group, id),
        (
            "inventory",
            "inventory.manager",
            "inventory_warehouse.create" | "inventory_location.create" | "inventory_move.validate"
        ) | ("product", "product.manager", "product.create")
            | (
                "equipment",
                "equipment.manager",
                "equipment_category.create"
                    | "equipment_item.create"
                    | "equipment_item.bulk_create"
            )
    )
}

/// One tool as the model sees it, and what the agent knows about it.
#[derive(Debug, Clone)]
pub struct Offered {
    pub id: String,
    pub effect: Effect,
    pub(crate) proposal_group: Option<&'static str>,
    /// The app (module) of the command, which may be held tighter than the instance (D124).
    pub module: String,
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
    /// The short definition (`crate::brief`) of every tool the model is shown, sorted by name. A
    /// `list` whose model has a `search` is offered and not shown: `search` answers the same rows,
    /// and how many there are.
    pub tools: Vec<J>,
    /// More tools than the model is given at once: it gets `search_tools` and `call_tool`.
    pub two_step: bool,
    /// What the level and the apps allow (D124): each call is asked about again with its own
    /// effect (an `update` that moves a status is a commit).
    pub rules: Rules,
    /// The modules and models the agent may read, for `obop__meta`.
    modules: Vec<ModuleInfo>,
}

/// Build the catalogue of `person` at `level`, with the modules of `disabled` left alone.
pub fn build(d: &Dispatcher, person: &Principal, level: u8, disabled: &[String]) -> Catalogue {
    let rules = Rules {
        apps_off: disabled.iter().cloned().collect(),
        ..Rules::at(level)
    };
    build_with(d, person, rules)
}

/// Build the catalogue of `person` under `rules`: the level of the instance and what each app
/// allows on top of it.
pub fn build_with(d: &Dispatcher, person: &Principal, rules: Rules) -> Catalogue {
    // A follow-up delegated to an outside agent has context only. Never construct
    // an assistant principal with the owner's groups for this turn.
    if !person.is_person() {
        return Catalogue {
            agent: person.clone(),
            offered: BTreeMap::new(),
            tools: Vec::new(),
            two_step: false,
            rules,
            modules: Vec::new(),
        };
    }
    let disabled: Vec<String> = rules.apps_off.iter().cloned().collect();
    let mut by_name: BTreeMap<String, Offered> = BTreeMap::new();
    let mut said: BTreeMap<String, (&'static str, bool, bool)> = BTreeMap::new();
    let mut scopes: BTreeSet<String> = BTreeSet::new();
    for c in d.catalog(Surface::Mcp, person) {
        let Some((model, _)) = c.id.split_once('.') else {
            continue;
        };
        let module = d.model_owner(model).unwrap_or_default();
        let proposal_group =
            asset_proposal(&c.id, &module, c.permission_group).then_some(c.permission_group);
        if d.is_person_only(&c.id)
            || (proposal_group.is_none() && excluded(model, &module, c.permission_group, &disabled))
        {
            continue;
        }
        // The plan commands are not the agent's to use except `plan.get` (its own proposals).
        if model == obop_commands::plans::MODEL && c.id != "plan.get" {
            continue;
        }
        let effect = if proposal_group.is_some() {
            Effect::Commit
        } else {
            effect_of(&c.id, c.needs_approval)
        };
        if rules.verdict(&module, effect) == Verdict::Refuse {
            continue;
        }
        if proposal_group.is_none() && c.permission_group != obop_commands::ANY_GROUP {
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
        said.insert(
            obop_commands::names::to_mcp(&c.id),
            (
                c.description,
                c.needs_approval || proposal_group.is_some(),
                c.whole_model,
            ),
        );
        by_name.insert(
            obop_commands::names::to_mcp(&c.id),
            Offered {
                id: c.id.clone(),
                effect,
                proposal_group,
                module,
                governed,
            },
        );
    }
    let groups: Vec<&str> = person.groups.iter().map(String::as_str).collect();
    let scope_list: Vec<&str> = scopes.iter().map(String::as_str).collect();
    // Its own principal, apart from the person's agent tokens (Z41, D118): what is counted or kept
    // per principal is its own. Still an agent of that person, with no group they do not hold.
    let agent = Principal::agent(
        &format!("{}{}", person.id, obop_commands::ASSISTANT_OF),
        &groups,
        &scope_list,
    );
    // The same generator as `tools/list`, said in the short form.
    let modules = d.meta(Surface::Mcp, &agent);
    let models: HashMap<&str, &ModelInfo> = modules
        .iter()
        .flat_map(|m| m.models.iter())
        .map(|m| (m.name.as_str(), m))
        .collect();
    let mut tools = Vec::new();
    let mut offered = BTreeMap::new();
    // Generate the additional schemas only for commands already visible to the person.
    // The ordinary principal and its reads never inherit these scopes.
    let mut schemas = agent.clone();
    if let Some(scopes) = &mut schemas.scopes {
        scopes.extend(
            by_name
                .values()
                .filter_map(|o| o.proposal_group.map(str::to_owned)),
        );
    }
    let full: Vec<J> = obop_mcp::schema::tools(d, &schemas)
        .into_iter()
        .filter(|t| t["name"].as_str().is_some_and(|n| by_name.contains_key(n)))
        .collect();
    let there: BTreeSet<&str> = full.iter().filter_map(|t| t["name"].as_str()).collect();
    for t in &full {
        let Some(name) = t["name"].as_str() else {
            continue;
        };
        let Some(o) = by_name.get(name) else { continue };
        offered.insert(name.to_string(), o.clone());
        let Some((model, command)) = o.id.split_once('.') else {
            continue;
        };
        let with = |other: &str| there.contains(format!("{model}__{other}").as_str());
        if command == "list" && with("search") {
            continue;
        }
        let (words, needs_approval, whole_model) = said.get(name).copied().unwrap_or_default();
        let mut tool = brief::definition(
            &brief::Command {
                name,
                model,
                command,
                words,
                needs_approval,
                whole_model,
                full: t,
            },
            models.get(model).copied(),
            &with,
        );
        if o.proposal_group.is_some() && command == "create" {
            tool["input_schema"] = t["inputSchema"].clone();
        }
        // A level that offers no actions does not show a status as a field to set: the call
        // would be refused (see `Offered::effect_of_call`).
        if rules.verdict(&o.module, Effect::Commit) == Verdict::Refuse
            // Mutable indexing inserts a null value for absent properties (e.g. setting.get).
            && let Some(props) = tool["input_schema"].get_mut("properties").and_then(J::as_object_mut)
        {
            for g in &o.governed {
                props.remove(g.as_str());
            }
        }
        tools.push(tool);
    }
    let length: usize = tools.iter().map(length_of).sum();
    let two_step = tools.len() > TWO_STEP_ABOVE || length > TWO_STEP_ABOVE_CHARS;
    Catalogue {
        agent,
        offered,
        tools,
        two_step,
        rules,
        modules,
    }
}

/// How long a value is as the model gets it.
fn length_of(v: &J) -> usize {
    v.to_string().chars().count()
}

/// Words for what a person wants done, and the command that does it.
const MEANS: &[(&str, &str)] = &[
    ("list", "search"),
    ("find", "search"),
    ("show", "search"),
    ("count", "search"),
    ("sum", "search"),
    ("total", "search"),
    ("many", "search"),
    ("much", "search"),
    ("report", "search"),
    ("add", "create"),
    ("new", "create"),
    ("make", "create"),
    ("change", "update"),
    ("edit", "update"),
    ("set", "update"),
    ("remove", "delete"),
];

/// The words of a question to `search_tools`: lower case, each once, without the plural, and with
/// the command that a word stands for.
fn words_of(query: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for w in query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 1)
    {
        if let Some((_, command)) = MEANS.iter().find(|(said, _)| *said == w) {
            out.insert((*command).to_string());
            continue;
        }
        let one = if let Some(stem) = w.strip_suffix("ies").filter(|s| s.len() > 2) {
            format!("{stem}y")
        } else {
            w.strip_suffix('s')
                .filter(|s| s.len() > 2 && !s.ends_with('s'))
                .unwrap_or(w)
                .to_string()
        };
        out.insert(one);
    }
    out
}

impl Catalogue {
    /// The search of `model` that answers a page and how many there are in all, when it has one.
    pub fn paged_search(&self, model: &str) -> Option<String> {
        let search = format!("{model}__search");
        self.offered.contains_key(&search).then_some(search)
    }

    /// The tools handed to the model: all of them, or the two-step pair, and always `obop__meta`
    /// and `ask_user` (`crate::ask`).
    pub fn for_model(&self) -> Vec<J> {
        let meta = json!({
            "name": META,
            "description": "What this instance holds. Without arguments: the modules and the names of their models. With model: that model's fields, what they mean, and its tools. With module: its models described.",
            "input_schema": {"type": "object", "properties": {"model": {"type": "string"}, "module": {"type": "string"}}},
        });
        let ask = crate::ask::definition();
        if !self.two_step {
            let mut v = vec![meta, ask];
            v.extend(self.tools.iter().cloned());
            return v;
        }
        let apps: Vec<&str> = self.known().map(|m| m.id.as_str()).collect();
        vec![
            meta,
            ask,
            json!({
                "name": SEARCH,
                "description": format!("Find the tools you need: this instance has {} of them, named <model>__<command> (lead__search, invoice__create), in the modules {}. Ask in English with the name of a record and what to do with it, such as 'invoice search' or 'party create'. Returns the best matches with their input schemas; call them with {CALL}.", self.tools.len(), apps.join(", ")),
                "input_schema": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]},
            }),
            json!({
                "name": CALL,
                "description": format!("Call a tool that {SEARCH} returned: its name, and arguments that fit its input schema."),
                "input_schema": {"type": "object", "properties": {"name": {"type": "string"}, "arguments": {"type": "object"}}, "required": ["name"]},
            }),
        ]
    }

    /// `search_tools`: the best matches for the words of `query`, best first: at most
    /// [`FOUND_MAX`] definitions of at most [`FOUND_CHARS`] characters together (the first is always
    /// there), and the names of the next ones.
    pub fn search(&self, query: &str) -> J {
        let words = words_of(query);
        let mut scored: Vec<(usize, &J)> = self
            .tools
            .iter()
            .map(|t| {
                let name = t["name"].as_str().unwrap_or("").to_lowercase();
                let about = t["description"].as_str().unwrap_or("").to_lowercase();
                let parts: Vec<&str> = name.split('_').filter(|p| !p.is_empty()).collect();
                let score: usize = words
                    .iter()
                    .map(|w| {
                        let w = w.as_str();
                        if parts.contains(&w) {
                            6
                        } else if name.contains(w) {
                            3
                        } else {
                            usize::from(about.contains(w))
                        }
                    })
                    .sum();
                (score, t)
            })
            .filter(|(s, _)| *s > 0)
            .collect();
        // Of two that fit as well, the plain command comes before the one for many records.
        scored.sort_by_key(|(s, t)| {
            let bulk = t["name"].as_str().is_some_and(|n| n.contains("__bulk_"));
            (std::cmp::Reverse(*s), bulk)
        });
        let mut found: Vec<J> = Vec::new();
        let mut more: Vec<&str> = Vec::new();
        let mut used = 0;
        for (_, t) in scored {
            let n = length_of(t);
            if found.is_empty() || (found.len() < FOUND_MAX && used + n <= FOUND_CHARS) {
                used += n;
                found.push(t.clone());
            } else if more.len() < FOUND_NAMES {
                more.extend(t["name"].as_str());
            }
        }
        if found.is_empty() {
            return json!({"tools": [], "say": format!("No tool has these words. Ask with the name of a record, in English; {META} names them all.")});
        }
        let mut out = json!({"tools": found});
        if !more.is_empty() {
            out["also"] = json!(more);
        }
        out
    }

    /// The modules that hold a model the agent has a tool for.
    fn known(&self) -> impl Iterator<Item = &ModuleInfo> {
        self.modules
            .iter()
            .filter(|m| m.models.iter().any(|x| self.has_tools(&x.name)))
    }

    fn has_tools(&self, model: &str) -> bool {
        let prefix = format!("{model}__");
        self.offered
            .range(prefix.clone()..)
            .next()
            .is_some_and(|(n, _)| n.starts_with(&prefix))
    }

    /// `obop__meta`: what the instance holds, as far as the agent has tools for it. `ask` names a
    /// `model`, a `module` or neither, and the answer is short enough for a turn in each case.
    pub fn about(&self, ask: &J) -> Result<J, String> {
        let named = |k: &str| {
            ask[k]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase)
        };
        if let Some(model) = named("model") {
            let Some((module, m)) = self
                .known()
                .flat_map(|x| x.models.iter().map(move |m| (x, m)))
                .find(|(_, m)| m.name == model && self.has_tools(&m.name))
            else {
                return Err(format!(
                    "there is no model {:?} for you; call {META} without arguments for their names",
                    brief::short(&model, 60)
                ));
            };
            let prefix = format!("{model}__");
            let tools: Vec<&str> = self
                .offered
                .keys()
                .filter(|n| n.starts_with(&prefix))
                .map(String::as_str)
                .collect();
            let mut out = json!({
                "model": m.name,
                "module": module.id,
                "description": m.description,
                "fields": m.fields.iter().map(brief::field_in_full).collect::<Vec<_>>(),
                "tools": tools,
            });
            let parts: Vec<String> = m
                .children
                .iter()
                .filter(|c| self.has_tools(&c.model))
                .map(|c| format!("{} (its {} is this record)", c.model, c.via))
                .collect();
            if !parts.is_empty() {
                out["parts"] = json!(parts);
            }
            return Ok(out);
        }
        if let Some(module) = named("module") {
            let Some(x) = self
                .known()
                .find(|x| x.id.to_lowercase() == module || x.name.to_lowercase() == module)
            else {
                return Err(format!(
                    "there is no module {:?} for you; call {META} without arguments for their names",
                    brief::short(&module, 60)
                ));
            };
            let models = |with_fields: bool| -> Vec<J> {
                x.models
                    .iter()
                    .filter(|m| self.has_tools(&m.name))
                    .map(|m| {
                        let mut o = json!({"model": m.name, "description": brief::short(m.description, 200)});
                        if with_fields {
                            o["fields"] = J::from(brief::fields_line(m));
                        }
                        o
                    })
                    .collect()
            };
            let mut out = json!({"module": x.id, "name": x.name, "description": brief::short(&x.description, 300), "models": models(true)});
            if length_of(&out) > MODULE_CHARS {
                out["models"] = J::Array(models(false));
            }
            return Ok(out);
        }
        let modules: Vec<J> = self
            .known()
            .map(|x| {
                let models: Vec<&str> = x
                    .models
                    .iter()
                    .filter(|m| self.has_tools(&m.name))
                    .map(|m| m.name.as_str())
                    .collect();
                json!({"module": x.id, "name": x.name, "models": models})
            })
            .collect();
        Ok(json!({"modules": modules}))
    }
}
