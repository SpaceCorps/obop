//! The agent's switches: the environment (`OBOP_AI*`, set by the operator or the control plane)
//! and the instance settings (`ai.enabled`, `ai.autonomy`, `ai.disabled_modules`, kept in the
//! `ai` object of the one settings record that Customize writes).

use crate::places::{DEFAULT_TURNS, MAX_TURNS};
use obop_storage::{Backend, Fields};
use serde_json::{Value as J, json};

/// The four stops of the autonomy slider (spec D110 section 4), by number.
pub const LEVELS: [(&str, &str); 4] = [
    (
        "Read only",
        "Reads and answers; no change is offered to the agent.",
    ),
    (
        "Read and draft",
        "Also creates and edits draft records; nothing is posted, sent or paid.",
    ),
    (
        "Assistant",
        "Proposes every change; each waits in the approvals inbox until a person approves it.",
    ),
    (
        "Full",
        "Draft changes apply at once; anything that posts, sends or pays still waits for a person.",
    ),
];

/// The level when nothing says otherwise: Assistant.
pub const DEFAULT_LEVEL: u8 = 2;

/// The model asked when `OBOP_AI_MODEL` is not set: the middle one of the three that the hosted
/// plans may call. The ids are those of the proxy (`obop-platform` `plans.rs`, hosted-ai.md section
/// 1); a test holds this one to [`CURRENT_MODELS`], so that a retired id cannot stay as the default.
pub const DEFAULT_MODEL: &str = "claude-sonnet-5-5";

/// The model ids that are current at the time of this release: what the hosted plans offer.
pub const CURRENT_MODELS: [&str; 3] = ["claude-haiku-5-5", "claude-sonnet-5-5", "claude-opus-5-5"];

/// What the environment says. The key is never printed.
#[derive(Clone)]
pub struct Config {
    /// `OBOP_AI=off`: no agent at all.
    pub off: bool,
    pub base_url: Option<String>,
    pub key: Option<String>,
    /// The default model: `OBOP_AI_MODEL`, else the first of `OBOP_AI_MODELS`, else
    /// [`DEFAULT_MODEL`]. It is the one used when no allowed model is chosen.
    pub model: String,
    /// The models this instance may use (`OBOP_AI_MODELS`, a comma list; the hosted plans set it
    /// to the plan's models). Always holds [`Config::model`], first. A person's message never
    /// names a model: the choice is the setting `ai.model`, accepted only when it is in this list.
    pub models: Vec<String>,
    /// `OBOP_AI_AUTONOMY`: the level until a person sets one.
    pub default_level: u8,
    /// The plan of the instance (`OBOP_AI_PLAN`), shown by `ai.status`.
    pub plan: Option<String>,
    /// `OBOP_AI_TURNS`: how many turns the whole instance runs at once (`crate::places`).
    pub turns: usize,
    /// `OBOP_AI_PROMPT_CACHE`: mark what the provider may keep for the next call (`crate::llm`). On
    /// unless it is `off`, for an endpoint that does not take the marks.
    pub prompt_cache: bool,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("off", &self.off)
            .field("base_url", &self.base_url)
            .field("key", &self.key.as_ref().map(|_| "(set)"))
            .field("model", &self.model)
            .field("models", &self.models)
            .finish_non_exhaustive()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            off: false,
            base_url: None,
            key: None,
            model: DEFAULT_MODEL.into(),
            models: vec![DEFAULT_MODEL.into()],
            default_level: DEFAULT_LEVEL,
            plan: None,
            turns: DEFAULT_TURNS,
            prompt_cache: true,
        }
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The most models an instance lists, and the longest name: the list is the operator's own, but it
/// is text from the environment and it ends up in a reply.
const MAX_MODELS: usize = 16;
const MAX_MODEL_CHARS: usize = 80;

/// A model name as the settings keep it: trimmed, with only the characters a model id has.
fn model_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    let ok = !name.is_empty()
        && name.chars().count() <= MAX_MODEL_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':' | '/' | '@'));
    ok.then(|| name.to_string())
}

/// The default model and the allowed list from the two variables: `single` is `OBOP_AI_MODEL`,
/// `list` is `OBOP_AI_MODELS`. The default is `single` when it is set, else the first of the list,
/// else [`DEFAULT_MODEL`]; the list is the names given (a name that is no model id and a repeat are
/// left out, at most 16 are kept) with the default always in it, first. Pure, so a test can try
/// every case.
pub fn models_from(single: Option<&str>, list: Option<&str>) -> (String, Vec<String>) {
    let mut listed: Vec<String> = Vec::new();
    for raw in list.unwrap_or("").split(',') {
        if let Some(n) = model_name(raw)
            && !listed.contains(&n)
            && listed.len() < MAX_MODELS
        {
            listed.push(n);
        }
    }
    let default = single
        .and_then(model_name)
        .or_else(|| listed.first().cloned())
        .unwrap_or_else(|| DEFAULT_MODEL.to_string());
    let mut models = vec![default.clone()];
    models.extend(listed.into_iter().filter(|m| *m != default));
    (default, models)
}

/// The places of the instance from `OBOP_AI_TURNS`: a whole number from 1 to [`MAX_TURNS`]. Anything
/// else is left aside with a line in the log, and the default is used. Pure but for the line.
pub fn turns_from(raw: Option<&str>) -> usize {
    match raw.map(str::parse::<usize>) {
        None => DEFAULT_TURNS,
        Some(Ok(n)) if (1..=MAX_TURNS).contains(&n) => n,
        Some(_) => {
            eprintln!(
                "ai: OBOP_AI_TURNS must be a whole number from 1 to {MAX_TURNS}; {DEFAULT_TURNS} is used"
            );
            DEFAULT_TURNS
        }
    }
}

impl Config {
    pub fn from_env() -> Self {
        let (model, models) = models_from(
            env("OBOP_AI_MODEL").as_deref(),
            env("OBOP_AI_MODELS").as_deref(),
        );
        let is_off = |name: &str| {
            env(name)
                .is_some_and(|v| matches!(v.to_lowercase().as_str(), "off" | "0" | "false" | "no"))
        };
        Self {
            off: is_off("OBOP_AI"),
            base_url: env("OBOP_AI_BASE_URL"),
            key: env("OBOP_AI_KEY"),
            model,
            models,
            default_level: env("OBOP_AI_AUTONOMY")
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|n| *n <= 3)
                .unwrap_or(DEFAULT_LEVEL),
            plan: env("OBOP_AI_PLAN"),
            turns: turns_from(env("OBOP_AI_TURNS").as_deref()),
            prompt_cache: !is_off("OBOP_AI_PROMPT_CACHE"),
        }
    }

    /// Whether an endpoint and a key are set.
    pub fn configured(&self) -> bool {
        self.base_url.is_some() && self.key.is_some()
    }

    /// The model a turn asks, given the `ai.model` the instance stored: that one when it is in
    /// the allowed list, else the default, with the reason when something was stored that does not
    /// hold (an unknown name, or one the plan no longer has). The model never comes from a message.
    pub fn model_in_use(&self, stored: Option<&str>) -> ModelChoice {
        match stored.map(str::trim).filter(|s| !s.is_empty()) {
            None => ModelChoice {
                model: self.model.clone(),
                note: None,
            },
            Some(s) if self.models.iter().any(|m| m == s) => ModelChoice {
                model: s.to_string(),
                note: None,
            },
            Some(_) => ModelChoice {
                model: self.model.clone(),
                note: Some(MODEL_NOT_ALLOWED.to_string()),
            },
        }
    }
}

/// Said by `ai.status` when the stored `ai.model` is not in the instance's list: the default is
/// used instead. It names no model, so a name that someone typed is not echoed.
pub const MODEL_NOT_ALLOWED: &str = "The model that was chosen for this instance is not one it may use any more, so the default model is used. An administrator can choose another in Customize, AI.";

/// The model of a turn, and why it is not the one that was chosen, when that is so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: String,
    pub note: Option<String>,
}

/// The stored settings of the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiSettings {
    pub enabled: bool,
    pub level: u8,
    pub level_stored: bool,
    pub disabled_modules: Vec<String>,
    /// `ai.model` as stored, before it is held to the allowed list ([`Config::model_in_use`]).
    pub model: Option<String>,
}

const MODEL: &str = "obop_setting";
const ID: &str = "instance";

fn stored(backend: &dyn Backend) -> Result<J, String> {
    Ok(backend
        .get(MODEL, ID)?
        .and_then(|f| f.get("value").and_then(J::as_str).map(String::from))
        .and_then(|t| serde_json::from_str::<J>(&t).ok())
        .filter(J::is_object)
        .unwrap_or_else(|| json!({})))
}

/// The settings now. A refused read is the error, never the default (a fault must not switch the
/// agent on at a level the person did not choose).
pub fn read(backend: &dyn Backend, cfg: &Config) -> Result<AiSettings, String> {
    let all = stored(backend)?;
    let ai = &all["ai"];
    let level = ai["autonomy"].as_u64().filter(|n| *n <= 3);
    Ok(AiSettings {
        enabled: ai["enabled"].as_bool().unwrap_or(true),
        level: level.map_or(cfg.default_level, |n| n as u8),
        level_stored: level.is_some(),
        disabled_modules: ai["disabled_modules"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default(),
        model: ai["model"]
            .as_str()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    })
}

/// Store the level in the `ai` object, leaving every other setting as it is.
pub fn write_level(backend: &dyn Backend, level: u8) -> Result<(), String> {
    let mut all = stored(backend)?;
    if !all["ai"].is_object() {
        all["ai"] = json!({});
    }
    all["ai"]["autonomy"] = json!(level);
    let mut f = Fields::new();
    f.insert("value".into(), J::from(all.to_string()));
    if !backend.update(MODEL, ID, &f)? {
        backend.insert(MODEL, ID, &f)?;
    }
    Ok(())
}

/// Store the model the instance uses (`ai.model`), or clear it with `None` (the default model is
/// used again). It is held to the allowed list when it is read ([`Config::model_in_use`]), so a
/// name that is not allowed is kept but not used.
pub fn write_model(backend: &dyn Backend, model: Option<&str>) -> Result<(), String> {
    let mut all = stored(backend)?;
    if !all["ai"].is_object() {
        all["ai"] = json!({});
    }
    match model {
        Some(m) => all["ai"]["model"] = json!(m),
        None => {
            if let Some(o) = all["ai"].as_object_mut() {
                o.remove("model");
            }
        }
    }
    let mut f = Fields::new();
    f.insert("value".into(), J::from(all.to_string()));
    if !backend.update(MODEL, ID, &f)? {
        backend.insert(MODEL, ID, &f)?;
    }
    Ok(())
}
