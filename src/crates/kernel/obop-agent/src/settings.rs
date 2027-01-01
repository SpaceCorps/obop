//! The agent's switches: the environment (`OBOP_AI*`, set by the operator or the control plane)
//! and the stored settings `ai.enabled`, `ai.autonomy`, `ai.model`, `ai.disabled_modules` and, for
//! who may use AI and what agents may do (D124), `ai.allowed_groups`, `ai.module_levels` and
//! `ai.external_level`. A value of the last four that cannot be read is an error and never "nothing
//! is set": nothing an agent does goes through until an administrator has set it again.
//!
//! The stored ones have a row of their own in the settings table (`obop_setting/ai`, D118), as the
//! company settings have, and only the commands `ai.configure` and `ai.autonomy_set` write it. They
//! were a key of the instance settings before, an object that the back office reads, changes and
//! saves as a whole: whoever saved the copy they had read earlier put back an old level or switched
//! the agent on again. That key is read until the first change and never written.

use crate::places::{DEFAULT_TURNS, MAX_TURNS};
use obop_agent_policy::Rules;
use obop_storage::{Backend, Fields};
use serde_json::{Map, Value as J};
use std::collections::BTreeMap;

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
pub const DEFAULT_MODEL: &str = "claude-sonnet-5-6";

/// The model ids that are current at the time of this release: what the hosted plans offer.
pub const CURRENT_MODELS: [&str; 3] = ["claude-haiku-5-5", "claude-sonnet-5-6", "claude-opus-5-6"];

/// What the environment says. The key is never printed.
#[derive(Clone)]
pub struct Config {
    /// `OBOP_AI=off`: no agent at all.
    pub off: bool,
    pub base_url: Option<String>,
    pub key: Option<String>,
    /// The default model: `OBOP_AI_MODEL`, else a recommended or first entry of `OBOP_AI_MODELS`, else
    /// [`DEFAULT_MODEL`]. It is the one used when no allowed model is chosen.
    pub model: String,
    /// The models this instance may use (`OBOP_AI_MODELS`, a comma list; the hosted plans set it
    /// to the plan's models). Always holds [`Config::model`], first. The instance's choice is the
    /// setting `ai.model`; a person may pick another one of this list for a chat with `ai.send`
    /// (`model`). No other name is ever asked, and the text of a message never chooses.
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
    /// `OBOP_AI_EU=1`: whoever runs the server says that the model service keeps the data in the
    /// EU. An instance that is EU only asks no other (D117).
    pub in_eu: bool,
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
            in_eu: false,
        }
    }
}

pub(crate) fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// The most models an instance lists, and the longest name: the list is the operator's own, but it
/// is text from the environment and it ends up in a reply.
const MAX_MODELS: usize = 16;
/// The most models an administrator switches on in Customize, AI agents.
pub const MAX_ENABLED: usize = 64;
const MAX_MODEL_CHARS: usize = 80;

/// A model name as the settings keep it: trimmed, with only the characters a model id has.
pub(crate) fn model_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    let ok = !name.is_empty()
        && name.chars().count() <= MAX_MODEL_CHARS
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':' | '/' | '@'));
    ok.then(|| name.to_string())
}

/// The default model and the allowed list from the two variables: `single` is `OBOP_AI_MODEL`,
/// `list` is `OBOP_AI_MODELS`. The default is `single` when it is set, else a recommended id or the first of the list,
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
        .or_else(|| crate::recommendations::best(&listed).map(|(id, _)| id.to_owned()))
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
            in_eu: env("OBOP_AI_EU").is_some_and(|v| v == "1"),
        }
    }

    /// Whether an endpoint and a key are set.
    pub fn configured(&self) -> bool {
        self.base_url.is_some() && self.key.is_some()
    }

    /// The model the instance uses, given the `ai.model` it stored: that one when it is in the
    /// allowed list, else the default, with the reason when something was stored that does not
    /// hold (an unknown name, or one the plan no longer has). A chat may have another one of the
    /// list, which the person picked with `ai.send`.
    pub fn model_in_use(&self, stored: Option<&str>) -> ModelChoice {
        choose(&self.models, stored, &self.model)
    }
}

/// The model to ask among `models`: the `stored` one when it is there, else `fallback` when it is
/// there, else the first. The note says that a stored one does not hold any more. With an empty
/// list the model is empty.
pub fn choose(models: &[String], stored: Option<&str>, fallback: &str) -> ModelChoice {
    let default = models
        .iter()
        .find(|m| *m == fallback)
        .or_else(|| models.first())
        .cloned()
        .unwrap_or_default();
    match stored.map(str::trim).filter(|s| !s.is_empty()) {
        None => ModelChoice {
            model: default,
            note: None,
        },
        Some(s) if models.iter().any(|m| m == s) => ModelChoice {
            model: s.to_string(),
            note: None,
        },
        Some(_) => ModelChoice {
            model: default,
            note: Some(MODEL_NOT_ALLOWED.to_string()),
        },
    }
}

/// Said by `ai.send` for a `model` that is not in the instance's list. It names no model, so a
/// name that someone typed is not echoed.
pub const MODEL_UNAVAILABLE: &str = "That model is not available on this instance.";

/// Said by `ai.status` when the stored `ai.model` is not in the instance's list: the default is
/// used instead. It names no model, so a name that someone typed is not echoed.
pub const MODEL_NOT_ALLOWED: &str = "The model that was chosen for this instance is not one it may use any more, so the default model is used. An administrator can choose another in Customize, AI agents.";

/// The model of a turn, and why it is not the one that was chosen, when that is so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: String,
    pub note: Option<String>,
}

/// The stored settings of the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiSettings {
    pub transcription: BTreeMap<String, String>,
    pub enabled: bool,
    pub level: u8,
    pub level_stored: bool,
    /// The apps no agent reaches.
    pub disabled_modules: Vec<String>,
    /// Who may use AI: `None` is everyone; a list is the people who hold one of its groups, and
    /// administrators always (an empty list: administrators only).
    pub allowed_groups: Option<Vec<String>>,
    /// The apps held tighter than the instance's level, by module id.
    pub module_levels: BTreeMap<String, u8>,
    /// What agents outside the app (tokens, connected AI apps) may do.
    pub external: External,
    /// `ai.model` as stored, before it is held to the allowed list ([`Config::model_in_use`]): a
    /// plan can lose a model after it was chosen.
    pub model: Option<String>,
    /// The models an administrator switched on: `None` is the list of the environment
    /// (`OBOP_AI_MODELS`), or none while an endpoint was connected and nothing was chosen.
    pub enabled_models: Option<Vec<String>>,
    /// Who may use a model, by model: the people who hold one of these groups, and
    /// administrators always. A model that is not named is for everyone who may use AI.
    pub model_groups: BTreeMap<String, Vec<String>>,
    /// Which models may work with an app, by module id: the apps that are named are reached by
    /// these models only, the others by every model.
    pub module_models: BTreeMap<String, Vec<String>>,
}

/// What agents outside the app may do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum External {
    /// Whatever their scopes and the commands' approval say, as before D124.
    #[default]
    AsToken,
    /// Nothing at all.
    Off,
    /// No more than a level of the slider.
    Level(u8),
}

impl External {
    /// The value as the settings store it; `None` is stored as no key.
    pub fn stored(self) -> Option<J> {
        match self {
            Self::AsToken => None,
            Self::Off => Some(J::from("off")),
            Self::Level(n) => Some(J::from(n)),
        }
    }
}

/// Said to a person who may not use AI, and to an agent of theirs.
pub const NO_ACCESS: &str =
    "An administrator has not given your account access to the AI assistant.";
/// Said to an agent outside the app while they are switched off.
pub const AGENTS_OFF: &str =
    "Agents are switched off on this instance (Customize, AI agents, Agents you connect).";

impl AiSettings {
    /// Whether a person who holds `held` may use AI, the assistant and agents of their own.
    pub fn may_use<'a>(&self, held: impl IntoIterator<Item = &'a str>) -> bool {
        obop_agent_policy::may_use(
            held,
            obop_commands::ADMIN_GROUP,
            self.allowed_groups.as_deref(),
        )
    }

    /// The models that are on, before who asks: the administrator's list, else `fallback`.
    pub fn models_on(&self, fallback: &[String]) -> Vec<String> {
        self.enabled_models
            .clone()
            .unwrap_or_else(|| fallback.to_vec())
    }

    /// Whether a person who holds `held` may use `model`.
    pub fn may_use_model<'a>(&self, model: &str, held: impl IntoIterator<Item = &'a str>) -> bool {
        obop_agent_policy::may_use(
            held,
            obop_commands::ADMIN_GROUP,
            self.model_groups.get(model).map(Vec::as_slice),
        )
    }

    /// The apps that `model` may not work with.
    pub fn apps_closed_to(&self, model: &str) -> Vec<String> {
        self.module_models
            .iter()
            .filter(|(_, models)| !models.iter().any(|m| m == model))
            .map(|(app, _)| app.clone())
            .collect()
    }

    /// The rules of the assistant in the app.
    pub fn assistant_rules(&self) -> Rules {
        Rules {
            level: Some(self.level),
            app_levels: self.module_levels.clone(),
            apps_off: self.disabled_modules.iter().cloned().collect(),
        }
    }

    /// The rules of an agent outside the app, or why it may do nothing.
    pub fn external_rules(&self) -> Result<Rules, String> {
        let level = match self.external {
            External::Off => return Err(AGENTS_OFF.into()),
            External::AsToken => None,
            External::Level(n) => Some(n),
        };
        Ok(Rules {
            level,
            ..self.assistant_rules()
        })
    }
}

/// The keys that say who may use AI and what agents may do: read strictly.
const RESTRICTIONS: [&str; 8] = [
    "transcription",
    "allowed_groups",
    "module_levels",
    "external_level",
    "disabled_modules",
    "enabled_models",
    "model_groups",
    "module_models",
];

fn unreadable(key: &str) -> String {
    format!(
        "the stored setting {key} of the AI agents cannot be read, so no agent does anything until an administrator sets it again (ai.configure)"
    )
}

/// A list of names, or nothing.
fn names(ai: &Map<String, J>, key: &str) -> Result<Option<Vec<String>>, String> {
    match ai.get(key) {
        None | Some(J::Null) => Ok(None),
        Some(J::Array(a)) => a
            .iter()
            .map(|v| v.as_str().map(String::from).ok_or_else(|| unreadable(key)))
            .collect::<Result<_, _>>()
            .map(Some),
        Some(_) => Err(unreadable(key)),
    }
}

/// An object of names to lists of names.
fn named_lists(ai: &Map<String, J>, key: &str) -> Result<BTreeMap<String, Vec<String>>, String> {
    match ai.get(key) {
        None | Some(J::Null) => Ok(BTreeMap::new()),
        Some(J::Object(o)) => o
            .keys()
            .map(|k| {
                names(o, k)
                    .map_err(|_| unreadable(key))?
                    .map(|l| (k.clone(), l))
                    .ok_or_else(|| unreadable(key))
            })
            .collect(),
        Some(_) => Err(unreadable(key)),
    }
}

fn level_of(v: &J) -> Option<u8> {
    v.as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .filter(|n| *n <= 3)
}

fn app_levels(ai: &Map<String, J>) -> Result<BTreeMap<String, u8>, String> {
    let key = "module_levels";
    match ai.get(key) {
        None | Some(J::Null) => Ok(BTreeMap::new()),
        Some(J::Object(o)) => o
            .iter()
            .map(|(m, v)| {
                level_of(v)
                    .map(|n| (m.clone(), n))
                    .ok_or_else(|| unreadable(key))
            })
            .collect(),
        Some(_) => Err(unreadable(key)),
    }
}

fn external(ai: &Map<String, J>) -> Result<External, String> {
    let key = "external_level";
    match ai.get(key) {
        None | Some(J::Null) => Ok(External::AsToken),
        Some(J::String(s)) if s == "off" => Ok(External::Off),
        Some(v) => level_of(v)
            .map(External::Level)
            .ok_or_else(|| unreadable(key)),
    }
}

const MODEL: &str = "obop_setting";
/// The row of the assistant's settings.
const ID: &str = "ai";
/// The instance settings, one object in one row, whose `ai` key held them until D118.
const SHARED: &str = "instance";
/// Held for the time of a change, across processes.
const LOCK: &str = "settings.ai";

/// The row of the assistant's settings, when it has one. A row that holds no object is an error and
/// never "nothing is set": that would switch the agent on at a level nobody chose.
fn own(b: &dyn Backend) -> Result<Option<Map<String, J>>, String> {
    let Some(row) = b.get(MODEL, ID)? else {
        return Ok(None);
    };
    row.get("value")
        .and_then(J::as_str)
        .and_then(|t| serde_json::from_str::<Map<String, J>>(t).ok())
        .map(Some)
        .ok_or_else(|| "the stored settings of the AI assistant cannot be read".into())
}

/// The `ai` key of the instance settings as it stands, whatever it is.
pub fn in_the_shared_object(b: &dyn Backend) -> Result<Option<J>, String> {
    Ok(b.get(MODEL, SHARED)?
        .and_then(|f| f.get("value").and_then(J::as_str).map(String::from))
        .and_then(|t| serde_json::from_str::<Map<String, J>>(&t).ok())
        .and_then(|mut all| all.remove("ai")))
}

/// The settings as stored: their own row once there is one, and until the first change what the
/// instance settings say.
pub(crate) fn stored(b: &dyn Backend) -> Result<Map<String, J>, String> {
    if let Some(own) = own(b)? {
        return Ok(own);
    }
    Ok(match in_the_shared_object(b)? {
        Some(J::Object(m)) => m,
        _ => Map::new(),
    })
}

fn put(b: &dyn Backend, all: &Map<String, J>) -> Result<(), String> {
    let mut f = Fields::new();
    f.insert("value".into(), J::from(J::Object(all.clone()).to_string()));
    if !b.update(MODEL, ID, &f)? {
        b.insert(MODEL, ID, &f)?;
    }
    Ok(())
}

fn lock(b: &dyn Backend) -> Result<obop_storage::LockGuard, String> {
    b.lock(LOCK)
        .map_err(|e| format!("the settings of the AI assistant cannot be changed now: {e}"))
}

/// What a change made of the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub before: AiSettings,
    pub after: AiSettings,
    /// The restrictions that could not be read before this change and that it set again. What
    /// `before` holds for them is not what was stored.
    pub unreadable: Vec<&'static str>,
}

/// Lay `patch` over the stored settings: a null takes a key away, and the default holds again. The
/// first change gives the settings their own row, with everything that the instance settings said.
/// Two changes at once both hold: each reads what the other wrote.
pub fn update(b: &dyn Backend, cfg: &Config, patch: &Map<String, J>) -> Result<Change, String> {
    let _held = lock(b)?;
    let mut all = stored(b)?;
    let before = for_the_log(&all, cfg)?;
    let unreadable = RESTRICTIONS
        .into_iter()
        .filter(|&k| patch.contains_key(k) && !readable(&all, k))
        .collect();
    for (k, v) in patch {
        if v.is_null() {
            all.remove(k);
        } else {
            all.insert(k.clone(), v.clone());
        }
    }
    put(b, &all)?;
    Ok(Change {
        before,
        after: for_the_log(&all, cfg)?,
        unreadable,
    })
}

/// Give the settings their own row as they are, when they have none: the instance settings are
/// about to be written without the `ai` key that they are still read from.
pub fn adopt(b: &dyn Backend) -> Result<(), String> {
    let _held = lock(b)?;
    if own(b)?.is_none()
        && let Some(J::Object(old)) = in_the_shared_object(b)?
    {
        put(b, &old)?;
    }
    Ok(())
}

/// Whether the stored value of one of the [`RESTRICTIONS`] can be read (a key that is not stored
/// can).
fn readable(ai: &Map<String, J>, key: &str) -> bool {
    match key {
        "transcription" => ai.get(key).is_none_or(|v| speech_choices(v).is_ok()),
        "module_levels" => app_levels(ai).is_ok(),
        "external_level" => external(ai).is_ok(),
        "model_groups" | "module_models" => named_lists(ai, key).is_ok(),
        _ => names(ai, key).is_ok(),
    }
}

/// The settings as a change and an administrator read them: a restriction that cannot be read is
/// left out, and only that one, so that the change that sets it right can be made and said and the
/// others are still seen.
fn for_the_log(ai: &Map<String, J>, cfg: &Config) -> Result<AiSettings, String> {
    if let Ok(s) = parsed(ai, cfg) {
        return Ok(s);
    }
    let mut plain = ai.clone();
    for k in RESTRICTIONS {
        if !readable(ai, k) {
            plain.remove(k);
        }
    }
    parsed(&plain, cfg)
}

/// Explicit choices override the operator default. Without one only browser dictation is on.
pub const SPEECH_USES: [&str; 3] = ["assistant", "meeting", "voice_chat"];
pub const LIVE_MODELS: [&str; 2] = ["gpt-live-transcribe", "gpt-realtime-whisper"];

pub fn speech_choices(value: &J) -> Result<BTreeMap<String, String>, String> {
    let bad = "Choose a live transcription model, browser (assistant only), or off for each use";
    value
        .as_object()
        .ok_or(bad)?
        .iter()
        .map(|(key, v)| {
            let model = v.as_str().ok_or(bad)?;
            if !SPEECH_USES.contains(&key.as_str())
                || !(model == "off"
                    || LIVE_MODELS.contains(&model)
                    || model.split_once('#').is_some_and(|(proxy, id)| {
                        (proxy == "primary" || crate::provider::valid(proxy))
                            && LIVE_MODELS.contains(&id)
                    })
                    || (key == "assistant" && model == "browser"))
            {
                return Err(bad.to_string());
            }
            Ok((key.clone(), model.to_owned()))
        })
        .collect()
}

pub(crate) fn parsed(ai: &Map<String, J>, cfg: &Config) -> Result<AiSettings, String> {
    let level = ai.get("autonomy").and_then(level_of);
    Ok(AiSettings {
        transcription: ai
            .get("transcription")
            .map(speech_choices)
            .transpose()?
            .unwrap_or_default(),
        enabled: ai.get("enabled").and_then(J::as_bool).unwrap_or(true),
        level: level.unwrap_or(cfg.default_level),
        level_stored: level.is_some(),
        disabled_modules: names(ai, "disabled_modules")?.unwrap_or_default(),
        allowed_groups: names(ai, "allowed_groups")?,
        module_levels: app_levels(ai)?,
        external: external(ai)?,
        model: ai
            .get("model")
            .and_then(J::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        enabled_models: names(ai, "enabled_models")?,
        model_groups: named_lists(ai, "model_groups")?,
        module_models: named_lists(ai, "module_models")?,
    })
}

/// The settings for the administrator who sets them right: what can be read, and why the rest
/// cannot. Nothing is decided by this answer; [`read`] is what every refusal asks.
pub fn read_for_admin(
    backend: &dyn Backend,
    cfg: &Config,
) -> Result<(AiSettings, Option<String>), String> {
    let ai = stored(backend)?;
    match parsed(&ai, cfg) {
        Ok(s) => Ok((s, None)),
        Err(why) => Ok((for_the_log(&ai, cfg)?, Some(why))),
    }
}

/// The settings now. A refused read is the error, never the default (a fault must not switch the
/// agent on at a level the person did not choose).
pub fn read(backend: &dyn Backend, cfg: &Config) -> Result<AiSettings, String> {
    parsed(&stored(backend)?, cfg)
}

/// A stored name in a line of the security log: a model's or a module's name and nothing else that
/// somebody may have written into the old object.
fn named(raw: &str) -> String {
    let (name, id) = crate::provider::route(raw);
    if crate::provider::valid(name) && model_name(id).is_some() {
        return raw.to_owned();
    }
    model_name(raw).unwrap_or_else(|| "(not a name)".into())
}

impl Change {
    /// What the change did to the switch, the model and the modules, for the security log: one part
    /// for each that is not what it was, and an empty text when nothing changed.
    pub fn said(&self) -> String {
        let (before, after) = (&self.before, &self.after);
        let modules = |s: &AiSettings| {
            let names: Vec<String> = s
                .disabled_modules
                .iter()
                .take(20)
                .map(|m| named(m))
                .collect();
            match (names.is_empty(), s.disabled_modules.len() > names.len()) {
                (true, _) => "none".to_string(),
                (_, false) => names.join(", "),
                (_, true) => format!("{} and more", names.join(", ")),
            }
        };
        let model = |s: &AiSettings| s.model.as_deref().map_or("the default".into(), named);
        let who = |s: &AiSettings| match &s.allowed_groups {
            None => "everyone".to_string(),
            Some(g) if g.is_empty() => "administrators only".to_string(),
            Some(g) => {
                let names: Vec<String> = g.iter().take(20).map(|x| named(x)).collect();
                match g.len() > names.len() {
                    true => format!("{} and more", names.join(", ")),
                    false => names.join(", "),
                }
            }
        };
        let levels = |s: &AiSettings| {
            if s.module_levels.is_empty() {
                return "none".to_string();
            }
            let mut names: Vec<String> = s
                .module_levels
                .iter()
                .take(20)
                .map(|(m, n)| format!("{}={n}", named(m)))
                .collect();
            if s.module_levels.len() > names.len() {
                names.push("more".into());
            }
            names.join(", ")
        };
        let outside = |s: &AiSettings| match s.external {
            External::AsToken => "as each token allows".to_string(),
            External::Off => "off".to_string(),
            External::Level(n) => format!("level {n}"),
        };
        // A value that could not be read is said as that, and its change is always said: what
        // stands in `before` for it is not what was stored.
        let unreadable = |key: &str| self.unreadable.contains(&key);
        let was = |key: &str, text: String| {
            if unreadable(key) {
                "a value that could not be read".to_string()
            } else {
                text
            }
        };
        let mut out = Vec::new();
        if before.enabled != after.enabled {
            out.push(format!(
                "enabled from {} to {}",
                before.enabled, after.enabled
            ));
        }
        if before.model != after.model {
            out.push(format!("model from {} to {}", model(before), model(after)));
        }
        if unreadable("allowed_groups") || before.allowed_groups != after.allowed_groups {
            out.push(format!(
                "who may use AI from {} to {}",
                was("allowed_groups", who(before)),
                who(after)
            ));
        }
        if unreadable("module_levels") || before.module_levels != after.module_levels {
            out.push(format!(
                "levels of apps from {} to {}",
                was("module_levels", levels(before)),
                levels(after)
            ));
        }
        if unreadable("external_level") || before.external != after.external {
            out.push(format!(
                "external agents from {} to {}",
                was("external_level", outside(before)),
                outside(after)
            ));
        }
        if unreadable("disabled_modules") || before.disabled_modules != after.disabled_modules {
            out.push(format!(
                "modules left alone from {} to {}",
                was("disabled_modules", modules(before)),
                modules(after)
            ));
        }
        let lists = |l: &BTreeMap<String, Vec<String>>| {
            if l.is_empty() {
                return "none".to_string();
            }
            let mut parts: Vec<String> = l
                .iter()
                .take(20)
                .map(|(k, v)| {
                    let v: Vec<String> = v.iter().take(8).map(|x| named(x)).collect();
                    format!("{}: {}", named(k), v.join(" "))
                })
                .collect();
            if l.len() > parts.len() {
                parts.push("more".into());
            }
            parts.join(", ")
        };
        let on = |s: &AiSettings| match &s.enabled_models {
            None => "the default".to_string(),
            Some(l) if l.is_empty() => "none".to_string(),
            Some(l) => l
                .iter()
                .take(20)
                .map(|x| named(x))
                .collect::<Vec<_>>()
                .join(", "),
        };
        if unreadable("enabled_models") || before.enabled_models != after.enabled_models {
            out.push(format!(
                "models on from {} to {}",
                was("enabled_models", on(before)),
                on(after)
            ));
        }
        if unreadable("model_groups") || before.model_groups != after.model_groups {
            out.push(format!(
                "who may use a model from {} to {}",
                was("model_groups", lists(&before.model_groups)),
                lists(&after.model_groups)
            ));
        }
        if unreadable("transcription") || before.transcription != after.transcription {
            out.push(format!(
                "transcription from {} to {}",
                was(
                    "transcription",
                    serde_json::json!(before.transcription).to_string()
                ),
                serde_json::json!(after.transcription)
            ));
        }
        if unreadable("module_models") || before.module_models != after.module_models {
            out.push(format!(
                "models of apps from {} to {}",
                was("module_models", lists(&before.module_models)),
                lists(&after.module_models)
            ));
        }
        out.join("; ")
    }
}
