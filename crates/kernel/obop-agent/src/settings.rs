//! The agent's switches: the environment (`OBOP_AI*`, set by the operator or the control plane)
//! and the instance settings (`ai.enabled`, `ai.autonomy`, `ai.disabled_modules`, kept in the
//! `ai` object of the one settings record that Customize writes).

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
    pub model: String,
    /// `OBOP_AI_AUTONOMY`: the level until a person sets one.
    pub default_level: u8,
    /// The plan of the instance (`OBOP_AI_PLAN`), shown by `ai.status`.
    pub plan: Option<String>,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("off", &self.off)
            .field("base_url", &self.base_url)
            .field("key", &self.key.as_ref().map(|_| "(set)"))
            .field("model", &self.model)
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
            default_level: DEFAULT_LEVEL,
            plan: None,
        }
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

impl Config {
    pub fn from_env() -> Self {
        let d = Self::default();
        Self {
            off: env("OBOP_AI")
                .is_some_and(|v| matches!(v.to_lowercase().as_str(), "off" | "0" | "false" | "no")),
            base_url: env("OBOP_AI_BASE_URL"),
            key: env("OBOP_AI_KEY"),
            model: env("OBOP_AI_MODEL").unwrap_or(d.model),
            default_level: env("OBOP_AI_AUTONOMY")
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|n| *n <= 3)
                .unwrap_or(DEFAULT_LEVEL),
            plan: env("OBOP_AI_PLAN"),
        }
    }

    /// Whether an endpoint and a key are set.
    pub fn configured(&self) -> bool {
        self.base_url.is_some() && self.key.is_some()
    }
}

/// The stored settings of the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiSettings {
    pub enabled: bool,
    pub level: u8,
    pub level_stored: bool,
    pub disabled_modules: Vec<String>,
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
