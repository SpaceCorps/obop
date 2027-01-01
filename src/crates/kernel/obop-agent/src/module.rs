//! The built-in module `ai` (D110): the chat sessions and messages of each person, the commands that
//! talk to the agent and the autonomy setting. Everything is a command of the registry, so REST,
//! MCP and the CLI are generated from it (OR-4); the web client is one more caller.
//!
//! Sessions belong to the account that started them. An administrator has no special access.
//! Personal agent tokens can explicitly receive history and continuation grants. They see
//! stored placeholders and continue without tools. Only the person manages or deletes chats.
//! Deleting a session deletes its messages for good.

use crate::ask;
use crate::catalogue;
use crate::chat;
use crate::egress;
use crate::llm::{AnthropicLlm, Llm};
use crate::places::Places;
use crate::provider::{self, Connected};
use crate::settings::{self, AiSettings, Config, LEVELS, NO_ACCESS};
use crate::stop::{self, Stoppable};
use crate::turn::{self, Caps, NewMessage, RecordError, Status, TurnInput};
use crate::vault::{self, Restorer};
use crate::words;
use obop_agent_policy::{Effect, Rules, effect_of};
use obop_commands::errors;
use obop_commands::{
    ADMIN_GROUP, ANY_GROUP, ASSISTANT_OF, Actor, AgentGate, Around, Dispatcher, NoRules, Principal,
    Store, Surface, Value, Vault, audit,
};
use obop_connectors::assistant::{Service, authorise};
use obop_masking::{restore_json, restore_text};
use obop_registry::{CommandDef, FieldDef as F, FieldKind, ModelDef, Module, ModuleMeta};
use obop_storage::{Backend, Fields};
use obop_types::DataClass::{Internal, None as NoClass, Secret};
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

pub const SESSION: &str = "ai_session";
pub const MESSAGE: &str = "ai_message";
pub const AI: &str = "ai";

/// The longest message a person may send.
pub const MAX_TEXT_CHARS: usize = 8_000;
/// The longest title of a session.
pub const MAX_TITLE_CHARS: usize = obop_commands::shapes::CHAT_TITLE_MAX as usize;

/// The agent of an instance: its settings from the environment and the model it talks to.
pub struct Agent {
    pub cfg: Config,
    discovery: Option<std::sync::OnceLock<Config>>,
    llm: RwLock<Option<Arc<dyn Llm>>>,
    /// The client of the endpoint an administrator connected, kept while its address and key
    /// stay the same (it holds the last reading of the allowance).
    connected: Mutex<Option<(Connected, Arc<dyn Llm>)>>,
    /// Plain http to a loopback address is allowed (tests).
    loopback: AtomicBool,
    pub caps: Caps,
    /// The turns the whole instance runs at once (D118).
    pub places: Places,
}

impl Agent {
    /// The agent of the environment (`OBOP_AI*`). With an endpoint and a key set it talks to them;
    /// a bad URL leaves it without a model, and `ai.status` says it is not set up.
    pub fn from_env() -> Arc<Agent> {
        let auto =
            settings::env("OBOP_AI_MODEL").is_none() && settings::env("OBOP_AI_MODELS").is_none();
        Self::configured(Config::from_env(), Caps::default(), auto)
    }

    pub fn new(cfg: Config) -> Arc<Agent> {
        Self::with_caps(cfg, Caps::default())
    }

    /// As [`Agent::new`], with the caps of a turn given (tests).
    pub fn with_caps(cfg: Config, caps: Caps) -> Arc<Agent> {
        Self::configured(cfg, caps, false)
    }

    fn configured(cfg: Config, caps: Caps, auto: bool) -> Arc<Agent> {
        let llm: Option<Arc<dyn Llm>> = match (&cfg.base_url, &cfg.key) {
            (Some(b), Some(k)) if !cfg.off => match AnthropicLlm::new(b, k, loopback_allowed()) {
                Ok(c) => Some(Arc::new(c.with_prompt_cache(cfg.prompt_cache))),
                Err(e) => {
                    eprintln!("ai: {e}");
                    None
                }
            },
            _ => None,
        };
        Arc::new(Agent {
            discovery: auto.then(std::sync::OnceLock::new),
            places: Places::new(cfg.turns, caps.max_wait),
            cfg,
            llm: RwLock::new(llm),
            connected: Mutex::new(None),
            loopback: AtomicBool::new(loopback_allowed()),
            caps,
        })
    }

    /// Reach a service on a loopback address over plain http (tests).
    pub fn allow_loopback(&self) {
        self.loopback.store(true, Ordering::Relaxed);
    }

    /// Use `llm` from now on (tests, or a host with its own client).
    pub fn set_llm(&self, llm: Arc<dyn Llm>) {
        *self.llm.write().unwrap_or_else(|e| e.into_inner()) = Some(llm);
    }

    /// The environment's models. Only when the operator supplied an endpoint without either model variable. Ask the
    /// configured host once, after the same checks as a chat, without sending any user data.
    /// A service without a model-list endpoint keeps the documented single-model fallback.
    fn env_config(&self, b: &dyn Backend, enabled: bool) -> &Config {
        let Some(cache) = &self.discovery else {
            return &self.cfg;
        };
        if let Some(cfg) = cache.get() {
            return cfg;
        }
        // A service connected on the screen has its own list; the environment's is not asked.
        let connected = provider::read(b).map_or(true, |s| s.connected.is_some());
        if !enabled || self.cfg.off || connected {
            return &self.cfg;
        }
        let Some(llm) = self.env_llm() else {
            return &self.cfg;
        };
        if authorise(b, &self.env_service(&*llm)).is_err() {
            return &self.cfg;
        }
        cache.get_or_init(|| {
            let mut cfg = self.cfg.clone();
            if let Some(ids) = llm.advertised_models() {
                let (model, models) = crate::recommendations::discover(ids);
                cfg.model = model;
                cfg.models = models;
            }
            cfg
        })
    }

    fn env_service(&self, llm: &dyn Llm) -> Service {
        Service {
            host: llm.endpoint_host(),
            in_eu: self.cfg.in_eu,
            on: true,
        }
    }

    fn env_llm(&self) -> Option<Arc<dyn Llm>> {
        self.llm.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The model in use: the client of the endpoint connected on the screen, else the one of the
    /// environment. `None` also when the connected endpoint's key cannot be opened: the
    /// environment's is never used in its place.
    fn llm(
        &self,
        b: &dyn Backend,
        ring: Option<&obop_keys::KeyRing>,
        model: &str,
    ) -> Option<(Arc<dyn Llm>, Service)> {
        if self.cfg.off {
            return None;
        }
        let (name, id) = provider::route(model);
        let c = match provider::get(b, name) {
            Ok(s) => match s.connected {
                Some(c) if name.is_empty() || s.catalogue.iter().any(|m| m == id) => c,
                None if name.is_empty() => {
                    let llm = self.env_llm()?;
                    let service = self.env_service(&*llm);
                    return Some((llm, service));
                }
                _ => return None,
            },
            Err(e) => {
                eprintln!("ai: the connected AI provider cannot be read: {e}");
                return None;
            }
        };
        let service = Service {
            host: Some(provider::host_of(&c.base_url)),
            in_eu: c.in_eu,
            on: true,
        };
        let mut kept = self.connected.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((of, llm)) = &*kept
            && *of == c
        {
            return Some((llm.clone(), service));
        }
        let key = provider::open(ring?, &c.sealed_key)
            .map_err(|e| eprintln!("ai: {e}"))
            .ok()?;
        let llm: Arc<dyn Llm> = Arc::new(
            AnthropicLlm::new(&c.base_url, &key, self.loopback.load(Ordering::Relaxed))
                .map_err(|e| eprintln!("ai: {e}"))
                .ok()?
                .with_prompt_cache(self.cfg.prompt_cache),
        );
        *kept = Some((c, llm.clone()));
        Some((llm, service))
    }

    /// The models that are on when nobody switched any on: the environment's list, or none for a
    /// connected endpoint.
    fn default_models<'a>(&self, stored: &provider::Stored, env: &'a Config) -> &'a [String] {
        match stored.connected {
            Some(_) => &[],
            None => &env.models,
        }
    }

    /// The models that are on, the ones a person may use when `who` is one.
    fn models_for(&self, b: &dyn Backend, s: &AiSettings, who: Option<&[&str]>) -> Vec<String> {
        let stored = provider::read(b).unwrap_or_default();
        let env = self.env_config(b, s.enabled);
        let mut on = s.models_on(self.default_models(&stored, env));
        // A named-only installation has no implicit primary endpoint.
        if stored.connected.is_none() && self.env_llm().is_none() {
            on.retain(|m| m.contains('#'));
        }
        if let Some(held) = who {
            on.retain(|m| s.may_use_model(m, held.iter().copied()));
        }
        on
    }

    /// The model service of this server as a data flow of the instance, for the connectors'
    /// catalogue, records of processing and checklist (D117); `None` while the server is set to none.
    pub fn service(&self, b: &dyn Backend) -> Option<Service> {
        let settings = settings::read(b, &self.cfg).ok();
        let on = !self.cfg.off && settings.as_ref().is_some_and(|s| s.enabled);
        let name = settings
            .as_ref()
            .and_then(|s| s.model.as_deref())
            .map_or("", |m| provider::route(m).0);
        // No key is needed to say where the data goes.
        if let Some(c) = provider::get(b, name).ok()?.connected {
            return Some(Service {
                host: Some(provider::host_of(&c.base_url)),
                in_eu: c.in_eu,
                on,
            });
        }
        if !name.is_empty() {
            return None;
        }
        let llm = self.llm.read().unwrap_or_else(|e| e.into_inner()).clone();
        llm.map(|llm| Service {
            host: llm.endpoint_host(),
            in_eu: self.cfg.in_eu,
            on,
        })
    }
}

/// Plain http to a loopback address, for tests.
fn loopback_allowed() -> bool {
    std::env::var("OBOP_CONNECTORS_ALLOW_LOOPBACK").is_ok_and(|v| v == "1")
}

fn t(name: &'static str, desc: &'static str) -> F {
    F::new(name, desc, NoClass, false, ANY_GROUP)
}

/// Text a person typed or the model wrote: personal data of class internal, owner only.
fn p(name: &'static str, desc: &'static str) -> F {
    F::new(name, desc, Internal, true, ANY_GROUP)
}

fn session_model() -> ModelDef {
    ModelDef {
        name: SESSION,
        description: "A chat of one person with the agent. The owner may delegate access to history and follow-ups. Only the owner manages the chat. Deleting it deletes its messages and the sealed table of its mask tokens for good. list and search take q: words that its title or a message contain (the words as stored: a person's name that the agent read from a record is a token there)",
        read_group: ANY_GROUP,
        write_group: ANY_GROUP,
        access: None,
        fields: vec![
            p(
                "title",
                "The name of the chat; made from the first message, and the owner can rename it (at most 120 characters)",
            ),
            t("owner", "The account that owns the chat")
                .readonly()
                .unique_with(&["recorded_at"]),
            t("archived", "Hidden from the default list when true").kind(FieldKind::Bool),
            p(
                "preview",
                "The start of the latest message (mask tokens put back for the owner)",
            )
            .readonly(),
            t("model", "The model this chat uses, when the person chose one with ai.send (one of the models of ai.status); ai_session.update does not change it").readonly(),
            t("message_count", "How many messages the chat holds")
                .kind(FieldKind::Number)
                .readonly(),
            t("recorded_at", "When the chat began")
                .datetime()
                .readonly(),
            t("modified_at", "When the latest message came")
                .datetime()
                .readonly(),
            t("deleted_messages", "delete: how many messages the delete removed")
                .kind(FieldKind::Number)
                .readonly(),
            t("turn_stopped", "delete: true when a turn of the chat was running; it stops writing and its answer says the chat is gone")
                .kind(FieldKind::Bool)
                .readonly(),
        ],
        commands: vec![],
        ext: Default::default(),
    }
}

fn message_model() -> ModelDef {
    ModelDef {
        name: MESSAGE,
        description: "One message of a chat: what the person typed, what the agent answered, or what a tool returned. Personal data that the agent read is kept as mask tokens and put back, for the owner who reads it, from the chat's own sealed vault; the model only ever gets the tokens. Only the owner of the chat reads it. Filter by session and order by seq; to show the newest messages of a long chat order by seq descending with a limit, and page back with before (the seq of the oldest one shown)",
        read_group: ANY_GROUP,
        write_group: ANY_GROUP,
        access: None,
        fields: vec![
            t("session", "The chat it belongs to")
                .reference(SESSION)
                .readonly()
                .unique_with(&["seq"]),
            t("owner", "The account that owns the chat").readonly(),
            t("seq", "The place of the message in the chat, from 1").kind(FieldKind::Number).readonly(),
            t("role", "Who wrote it: user, assistant or tool").select(&["user", "assistant", "tool"]).readonly(),
            p("content", "The text. Mask tokens of personal data are put back for the owner who reads it; what is stored and what the model gets is the token").kind(FieldKind::LongText).readonly(),
            t("tool_calls", "The tool calls an assistant message made, or the call a tool message answers: name, input, status (ok, error, proposed, refused) and plan_id")
                .kind(FieldKind::Json)
                .readonly(),
            t("plan_ids", "The proposals this message made: ids of plans that wait in the approvals inbox").kind(FieldKind::Json).readonly(),
            p("questions", "What an assistant message asked the person with ask_user: a list of up to 4 questions, each with header, question, options (label and description) and multiple. The person answers with their next message. Mask tokens of personal data are put back for the owner who reads it").kind(FieldKind::Json).readonly(),
            t("usage", "Tokens the model used for this message").kind(FieldKind::Json).readonly(),
            t("recorded_at", "When it was written").datetime().readonly(),
            t("note", "Set on a row the server wrote to say how a turn ended (the status: failed, capped, unavailable, rejected, allowance_used, disabled or stopped); the text says what was changed. Never written by the model").readonly(),
        ],
        commands: vec![],
        ext: Default::default(),
    }
}

fn ai_model() -> ModelDef {
    ModelDef {
        name: AI,
        description: "The agent of the instance: talk to it, ask whether it is on, see or set how much it may do (the autonomy level, 0 to 3), and say who may use AI and what agents may reach. It uses the same commands as the person, nothing more",
        read_group: ANY_GROUP,
        write_group: ANY_GROUP,
        access: None,
        fields: vec![
            t("session", "send: the chat to continue; omit it to start a new one. The answer names the chat. stop: the chat whose turn is to stop"),
            p("text", "send: what the person says (1 to 8000 characters)").kind(FieldKind::LongText),
            t("status", "send: ok, allowance_used (this month's AI allowance is spent), unavailable, rejected, not_configured, disabled (the agent is switched off, or the instance's data-flow policy does not let a call go to the model), capped (a step, token, time or change cap stopped the turn), failed (the model was cut off in the middle of a tool call: nothing was run; or the chat could not be saved), busy (a turn of this chat, or several of the person's chats, are running, or many people are using the assistant at once: nothing was run), rate_limited (too many sends in a minute: nothing was run), read_only (a chat from before chats kept their own placeholders, or one that holds as much personal data as a chat can, is read and not continued), gone (the chat was deleted while the turn ran) or stopped (the person stopped the turn with ai.stop). Every status but ok, busy, rate_limited, gone and the ones that stop before anything is stored also leaves an assistant message in the chat that says what happened and what was changed"),
            t("notice", "send: a sentence to show the person when status is not ok"),
            p("display", "send: the agent's last text with the values behind mask tokens put back, for the person's own screen (the same text as the last answer in messages)").kind(FieldKind::LongText),
            p("messages", "send: the messages the turn added to the chat, in order (the person's, then the agent's steps and the tool results), with the values behind mask tokens put back for the person; the chat stores the tokens").kind(FieldKind::Json),
            t("plan_ids", "send: ids of the proposals made; each waits for a person in the approvals inbox").kind(FieldKind::Json),
            t("tool_calls", "send: the tool calls of the turn with their status").kind(FieldKind::Json),
            t("changed", "send: the calls of the turn that changed data: name, status (ok: applied, proposed: waits for a person) and plan_id").kind(FieldKind::Json),
            t("usage", "send: tokens and steps of the turn").kind(FieldKind::Json),
            t("title", "send: the title of the chat"),
            t("stopping", "stop: true when a turn of the chat was running and has been told to stop; false when none was").kind(FieldKind::Bool).readonly(),
            t("enabled", "configure: true switches the agent on for the whole instance, false switches it off; status: the agent is on (OBOP_AI is not off and ai.enabled is not false)").kind(FieldKind::Bool),
            t("switched_on", "status: the instance's own switch (ai.configure). enabled is also false when the server's environment turns the agent off, and then this switch cannot turn it on").kind(FieldKind::Bool).readonly(),
            t("configured", "status: an endpoint and a key are set").kind(FieldKind::Bool),
            t("reason", "status: why the agent is not usable, when it is not"),
            t("model", "send: the model this chat uses from now on, one of models; left out, the chat keeps its own, or the instance's model is used. The answer says which one was used. configure: the model to ask, one of models, or an empty text for the default; status: the model it asks: the one the instance chose among the models it may use, else the default"),
            t("models", "status: the models this instance may use (the first is the default)").kind(FieldKind::Json).readonly(),
            t("proxy", "Optional proxy name for connect, refresh_models and disconnect. Omit for the primary service. Named models use proxy#model."),
            t("base_url", "connect: the address of an AI service that speaks the Anthropic Messages API, such as a LiteLLM proxy (which also serves other makers' models)"),
            F::new("api_key", "connect: the key of that service; left out, the stored key stays when the address is the same. It is sealed and no command answers with it", Secret, false, ADMIN_GROUP),
            t("in_eu", "connect: you state that this service keeps the data in the EU").kind(FieldKind::Bool),
            t("provider", "status, for an administrator: where the model is asked: source (screen, environment or none), base_url, key_set, in_eu, the chat models the service last named (catalogue) and when (fetched_at)").kind(FieldKind::Json).readonly(),
            t("enabled_models", "configure: the models that are on, a list, or null for the server's own list; status, for an administrator: the models that are on").kind(FieldKind::Json),
            t("model_groups", "configure: who may use a model: an object of model id to a list of permission groups, or null for none (administrators always may; an empty list: administrators only; a model not named: everyone who may use AI)").kind(FieldKind::Json),
            t("transcription", "Live transcription by use (assistant, meeting, voice_chat). Each value is gpt-live-transcribe, gpt-realtime-whisper, off or, for assistant, browser. Null resets to operator defaults.").kind(FieldKind::Json),
            t("transcription_models", "Available live speech models").kind(FieldKind::Json).readonly(),
            t("module_models", "configure: which models may work with an app: an object of module id to a list of model ids, or null for none (an app not named: every model; an empty list: none)").kind(FieldKind::Json),
            t("running", "status: the ids of the person's chats that have a turn running now").kind(FieldKind::Json).readonly(),
            t("recommendation", "status: suggested model and use case among the models available to you, if known").kind(FieldKind::Json).readonly(),
            t("model_note", "status: why the model in use is not the one that was chosen, when that is so").readonly(),
            t("allowance", "status: what the AI service says of this instance's allowance: spent_usd, limit_usd and resets_at, each null when unknown; null when the service does not say").kind(FieldKind::Json).readonly(),
            t("plan", "status: the plan of the hosting, when there is one").readonly(),
            t("autonomy", "status: the level now (same as level)").kind(FieldKind::Number),
            t("level", "autonomy_get: the level from 0 to 3; autonomy_set: the level to set; status: the level now").kind(FieldKind::Number),
            t("label", "The name of the level: Read only, Read and draft, Assistant or Full").readonly(),
            t("description", "What the level lets the agent do").readonly(),
            t("stored", "Whether a person set the level (false: it is the default)").kind(FieldKind::Bool).readonly(),
            t("disabled_modules", "configure: the ids of the modules no agent reaches, a list or a text with commas, empty for none; status: the modules that are off").kind(FieldKind::Json),
            t("allowed_groups", "configure: who may use AI: null or an empty text for everyone, else the permission groups whose holders may, a list or a text with commas (administrators always may; an empty list: administrators only). It also holds for their agent tokens and connected AI apps; status, for an administrator: the same").kind(FieldKind::Json),
            t("module_levels", "configure: apps held tighter than the level, an object of module id to 0 to 3, null for none. An app can only restrict: Read only, Read and draft or Assistant proposes or refuses more; status, for an administrator: the same").kind(FieldKind::Json),
            t("external_level", "configure: what agents outside the app (tokens and connected AI apps) may do: null or \"token\" for whatever each token allows, \"off\", or a level from 0 to 3; status, for an administrator: the same").kind(FieldKind::Json),
            t("settings_error", "status, for an administrator: a stored setting of who may use AI or of what agents may do cannot be read, so no agent does anything until it is set again").readonly(),
            t("apps", "reach: for each app, what the assistant and agent tokens could do there at all (read, edit, act)").kind(FieldKind::Json).readonly(),
            t("never", "reach: the models and apps the assistant never gets, whatever is set").kind(FieldKind::Json).readonly(),
            t("levels", "autonomy_get: the four levels with their labels and descriptions").kind(FieldKind::Json).readonly(),
        ],
        commands: vec![
            CommandDef::new(
                "send",
                "Say something to the agent and get its answer: give text and, to continue a chat, its session; with model, one of the models of ai.status, the chat uses that model from then on. The agent reads and, as far as the autonomy level allows, proposes or makes changes through the same commands you could use; every proposal waits for a person in the approvals inbox. When it needs you to choose it asks questions with options, in the field questions of its message, and you answer in your next message. Returns session, status, notice, display, messages, plan_ids, tool_calls, usage and model. A delegated agent with chat:read and chat:continue may only continue an existing session, without tools or a model override",
                ANY_GROUP,
            )
            .of_model(),
            CommandDef::new(
                "stop",
                "Stop the turn that is running in a chat of yours: give session. The agent starts nothing more, a call to the model is not waited for, and the chat says that you stopped it and what had been changed by then; what was changed stays changed. Returns session and stopping (false when no turn was running). A person only",
                ANY_GROUP,
            )
            .of_model(),
            CommandDef::new(
                "status",
                "Whether the agent is on and set up, its model and the models it may use, the autonomy level now and the chats that have a turn running. A person only",
                ANY_GROUP,
            )
            .of_model(),
            CommandDef::new(
                "autonomy_get",
                "The autonomy level (0 Read only, 1 Read and draft, 2 Assistant, 3 Full) and the four levels with what each allows. A person only",
                ANY_GROUP,
            )
            .of_model(),
            CommandDef::new(
                "autonomy_set",
                "Set the autonomy level: give level, 0 to 3. Needs platform.admin, a person only; the agent cannot raise its own level",
                ADMIN_GROUP,
            )
            .of_model(),
            CommandDef::new(
                "configure",
                "Set up AI for the instance: enabled, model, disabled_modules, allowed_groups, module_levels, external_level, enabled_models, model_groups, transcription and module_models. What is left out stays as it is; the level has its own command, autonomy_set. Answers what status answers. Needs platform.admin, a person only; the agent cannot change its own settings",
                ADMIN_GROUP,
            )
            .of_model(),
            CommandDef::new(
                "connect",
                "Connect the AI service this instance asks, in place of the one of the server's environment: give base_url and api_key (and in_eu). The service is asked for its models first, and nothing is kept when it does not answer or refuses the key. Answers what status answers. Needs platform.admin, a person only",
                ADMIN_GROUP,
            )
            .of_model(),
            CommandDef::new(
                "disconnect",
                "Forget the connected AI service and its key: the instance asks the one of the server's environment again, if it has one. Answers what status answers. Needs platform.admin, a person only",
                ADMIN_GROUP,
            )
            .of_model(),
            CommandDef::new(
                "refresh_models",
                "Ask the AI service in use which models it has now. Answers what status answers. Needs platform.admin, a person only",
                ADMIN_GROUP,
            )
            .of_model(),
            CommandDef::new(
                "reach",
                "What agents could do in each app, and what the assistant never gets. Needs platform.admin, a person only",
                ADMIN_GROUP,
            )
            .of_model(),
        ],
        ext: Default::default(),
    }
}

/// The module.
pub fn module() -> Module {
    let m = Module {
        id: "ai".into(),
        name: "AI assistant".into(),
        models: vec![session_model(), message_model(), ai_model()],
        network_destinations: vec![],
        description: "The in-app agent: chat sessions with history, and the autonomy level that says how much the agent may do for you. It uses the same commands you can, through the same permissions, masking and approvals.".into(),
        translations: Default::default(),
        meta: ModuleMeta::first_party(
            "An assistant that works through your own permissions: it reads, drafts and proposes, and a person approves.",
            &["platform"],
            &["ai", "assistant", "agent", "chat"],
            "sparkles",
            &[],
        )
        // The assistant lives in the top bar, not on the launcher.
        .home(SESSION)
        .off_launcher(),
    };
    m.translated(&[
        include_str!("../../../../packages/labels/en/ai.toml"),
        include_str!("../../../../packages/labels/de/ai.toml"),
        include_str!("../../../../packages/labels/fr/ai.toml"),
        include_str!("../../../../packages/labels/pl/ai.toml"),
        include_str!("../../../../packages/labels/fi/ai.toml"),
        include_str!("../../../../packages/labels/sv/ai.toml"),
        include_str!("../../../../packages/labels/es/ai.toml"),
    ])
}

type M = BTreeMap<String, Value>;

fn map(v: &Value) -> Result<&M, String> {
    match v {
        Value::Map(m) => Ok(m),
        _ => Err("expected an object".into()),
    }
}

fn txt<'a>(m: &'a M, k: &str) -> &'a str {
    match m.get(k) {
        Some(Value::Text(t)) => t.trim(),
        _ => "",
    }
}

fn now_micros() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
}

pub(crate) fn stamp() -> String {
    obop_values::Instant::from_micros(now_micros()).map_or_else(String::new, |i| i.canonical())
}

fn now_secs() -> u64 {
    u64::try_from(now_micros() / 1_000_000).unwrap_or(0)
}

/// The key ring of the instance, which seals the chats' vaults.
fn ring_of(d: &Dispatcher) -> Option<obop_keys::KeyRing> {
    d.shared_parts().map(|(_, r)| r)
}

/// `preview` of a chat's row with its tokens put back (the owner's own chat).
fn restore_session_fields(r: &mut Restorer<'_>, id: &str, f: &mut Fields) {
    if let Some(J::String(p)) = f.get("preview") {
        let restored = r.text(id, p);
        f.insert("preview".into(), J::from(restored));
    }
}

/// The fields of a message's row besides `content` that hold text of the model: their strings get
/// their tokens put back like it.
const JSON_WITH_TEXT: [&str; 2] = ["tool_calls", "questions"];

/// `content`, `tool_calls` and `questions` of a message's row with their tokens put back.
fn restore_message_fields(r: &mut Restorer<'_>, f: &mut Fields) {
    let session = f
        .get("session")
        .and_then(J::as_str)
        .unwrap_or("")
        .to_string();
    if let Some(J::String(c)) = f.get("content") {
        let restored = r.text(&session, c);
        f.insert("content".into(), J::from(restored));
    }
    for key in JSON_WITH_TEXT {
        if let Some(value) = f.get_mut(key) {
            r.json(&session, value);
        }
    }
}

/// The same for a row as the command returns it, a list of rows, or the answer of a search (an
/// object whose `rows` are the rows).
fn restore_message_value(r: &mut Restorer<'_>, v: &mut Value) {
    match v {
        Value::List(items) => items.iter_mut().for_each(|x| restore_message_value(r, x)),
        Value::Map(m) => {
            if let Some(rows) = m.get_mut("rows") {
                restore_message_value(r, rows);
            }
            let Some(Value::Text(session)) = m.get("session").cloned() else {
                return;
            };
            if let Some(Value::Text(c)) = m.get("content") {
                let restored = r.text(&session, c);
                m.insert("content".into(), Value::Text(restored));
            }
            for key in JSON_WITH_TEXT {
                if let Some(value) = m.get(key) {
                    let mut j = value.to_json();
                    r.json(&session, &mut j);
                    m.insert(key.into(), Value::from_json(&j));
                }
            }
        }
        _ => {}
    }
}

fn with_id(id: &str, f: &Fields) -> Value {
    let mut o = f.clone();
    o.insert("id".into(), J::from(id));
    Value::from_json(&J::Object(o))
}

fn no_record(model: &str, id: &str) -> String {
    obop_commands::errors::no_record(model, id)
}

/// The record `id` of `model` if `owner` owns it. Somebody else's record, and a row the assistant
/// did not write (`chat::ours`), are reported exactly like one that does not exist.
fn owned(b: &dyn Backend, model: &str, id: &str, owner: &str) -> Result<Fields, String> {
    match b.get(model, id)? {
        Some(r) if chat::ours(&r) && r.get("owner").and_then(J::as_str) == Some(owner) => Ok(r),
        _ => Err(no_record(model, id)),
    }
}

/// Add the filter `field op value` to the query's `filter`, whatever else is there.
fn sugar_filter(x: &mut M, field: &str, op: &str, value: Value) {
    let entry = Value::map([
        ("field", Value::text(field)),
        ("op", Value::text(op)),
        ("value", value),
    ]);
    match x.get_mut("filter") {
        Some(Value::List(l)) => l.push(entry),
        _ => {
            x.insert("filter".into(), Value::List(vec![entry]));
        }
    }
}

/// The chat that the query's filter names with `session eq <id>`, when it does.
fn session_in_filter(x: &M) -> Option<String> {
    let Some(Value::List(filters)) = x.get("filter") else {
        return None;
    };
    filters.iter().find_map(|f| {
        let Value::Map(m) = f else { return None };
        let is_session = matches!(m.get("field"), Some(Value::Text(n)) if n == "session");
        let is_eq = matches!(m.get("op"), Some(Value::Text(o)) if o == "eq");
        match (is_session && is_eq, m.get("value")) {
            (true, Some(Value::Text(id))) if !id.is_empty() => Some(id.clone()),
            _ => None,
        }
    })
}

/// `preview` of a chat as the command returns it (a row, a list of rows, or the answer of a
/// search, whose `rows` are the rows) with its tokens put back. Called on the chosen page only.
fn restore_session_value(r: &mut Restorer<'_>, v: &mut Value) {
    match v {
        Value::List(items) => items.iter_mut().for_each(|x| restore_session_value(r, x)),
        Value::Map(m) => {
            if let Some(rows) = m.get_mut("rows") {
                restore_session_value(r, rows);
            }
            let Some(Value::Text(id)) = m.get("id").cloned() else {
                return;
            };
            if let Some(Value::Text(p)) = m.get("preview") {
                let restored = r.text(&id, p);
                m.insert("preview".into(), Value::Text(restored));
            }
        }
        _ => {}
    }
}

/// Insert a chat. Two chats of one person made in the same microsecond would meet the unique rule
/// of `(owner, recorded_at)` that finds a person's chats; the later one is stamped again.
fn insert_session(b: &dyn Backend, id: &str, f: &mut Fields) -> Result<(), String> {
    let mut last = String::new();
    for _ in 0..4 {
        match b.insert(SESSION, id, f) {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
        f.insert("recorded_at".into(), J::from(stamp()));
    }
    Err(last)
}

fn caller_id(input: &Value) -> Result<String, String> {
    let id = Actor::from_input(input).id;
    if id.is_empty() {
        return Err("sign in first".into());
    }
    Ok(id)
}

// A delegated reader gets exactly what the chat stores, including placeholders.
fn owner_ring(d: &Dispatcher, input: &Value) -> Option<obop_keys::KeyRing> {
    if Actor::from_input(input).agent {
        None
    } else {
        ring_of(d)
    }
}

fn chat_access(id: &'static str) -> Box<Around> {
    Box::new(move |p, input, inner| {
        if !p.is_person() && !p.delegated_chat(id) {
            return Err(
                "this AI command requires a personal session or an explicit chat grant".into(),
            );
        }
        inner(input)
    })
}

pub(crate) fn title_of(text: &str) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let t: String = one.chars().take(60).collect();
    if one.chars().count() > 60 {
        format!("{t}...")
    } else {
        t
    }
}

pub(crate) fn preview_of(text: &str) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    one.chars().take(120).collect()
}

/// `order` newest first (or by `field` ascending) unless the caller orders.
fn with_default_order(x: &mut M, field: &str, dir: &str) {
    // An aggregate takes a filter only: an order beside it would make the query refuse (API7).
    if !x.contains_key("order") && !x.contains_key("aggregate") {
        x.insert(
            "order".into(),
            Value::List(vec![Value::map([
                ("field", Value::text(field)),
                ("dir", Value::text(dir)),
            ])]),
        );
    }
}

/// The rules of the stored settings for every agent call of the dispatcher (D124).
struct Gate {
    b: Arc<dyn Backend>,
    agent: Arc<Agent>,
}

impl AgentGate for Gate {
    fn rules(&self, p: &Principal) -> Result<Rules, NoRules> {
        let stored = settings::stored(&*self.b).map_err(NoRules::Unread)?;
        let s = settings::parsed(&stored, &self.agent.cfg).map_err(NoRules::Refused)?;
        // The groups the person holds, not what a token's scopes leave of them: who may use AI is
        // said about the person the agent acts for.
        if !s.may_use(p.groups.iter().map(String::as_str)) {
            return Err(NoRules::Refused(NO_ACCESS.into()));
        }
        if p.id.ends_with(ASSISTANT_OF) {
            Ok(s.assistant_rules())
        } else {
            s.external_rules().map_err(NoRules::Refused)
        }
    }
}

/// Whether the caller, a person, may use AI as the settings stand now.
fn may_use(s: &AiSettings, who: &Actor) -> bool {
    who.admin || s.may_use(who.groups.iter().map(String::as_str))
}

/// The same, read now: what a chat command asks before it starts or changes a chat.
fn check_access(b: &dyn Backend, cfg: &Config, input: &Value) -> Result<(), String> {
    let s = settings::read(b, cfg)?;
    if may_use(&s, &Actor::from_input(input)) {
        Ok(())
    } else {
        Err(errors::coded(errors::code::DENIED, NO_ACCESS))
    }
}

/// Bind the commands of the module. `store` is the record store; the dispatcher is held weakly.
pub fn register(d: &Arc<Dispatcher>, store: &Store, agent: &Arc<Agent>) {
    let m = module();
    let backend = store.backend();
    d.set_agent_gate(Arc::new(Gate {
        b: backend.clone(),
        agent: agent.clone(),
    }));
    let defs: BTreeMap<&str, ModelDef> = m.models.iter().map(|x| (x.name, x.clone())).collect();
    // The two indexes that find a chat's rows and a person's chats (the unique rules above).
    chat::ensure_indexes(&*backend, &m.models);

    // ---- sessions ------------------------------------------------------------------------
    let (b, w) = (backend.clone(), Arc::downgrade(d));
    d.register_with_actor(
        &m,
        SESSION,
        "get",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            let owner = caller_id(input)?;
            let id = txt(map(input)?, "id").to_string();
            let mut row = owned(&*b, SESSION, &id, &owner)?;
            restore_session_fields(
                &mut Restorer::new(&*b, owner_ring(&d, input), &owner),
                &id,
                &mut row,
            );
            Ok(with_id(&id, &row))
        }),
    );
    for cmd in ["list", "search"] {
        let (b, dd, st, w) = (
            backend.clone(),
            defs[SESSION].clone(),
            store.clone(),
            Arc::downgrade(d),
        );
        d.register_with_actor(
            &m,
            SESSION,
            cmd,
            Box::new(move |input| {
                let d = w.upgrade().ok_or("the dispatcher is gone")?;
                let owner = caller_id(input)?;
                let mut x = map(input)?.clone();
                // Full text over the history: `q` keeps the chats whose title or any message
                // contains the words (case does not matter).
                let q = match x.remove("q") {
                    Some(Value::Text(q)) => q.trim().to_lowercase(),
                    _ => String::new(),
                };
                // `archived` is a short way to write the filter on it.
                if let Some(a @ Value::Bool(_)) = x.remove("archived") {
                    sugar_filter(&mut x, "archived", "eq", a);
                }
                // This person's chats, found by their owner; the messages are read only for `q`.
                let mut rows = chat::sessions_of(&*b, &owner)?;
                if !q.is_empty() {
                    let mut kept = Vec::new();
                    for (id, f) in rows {
                        let titled = f
                            .get("title")
                            .and_then(J::as_str)
                            .is_some_and(|t| t.to_lowercase().contains(&q));
                        if titled
                            || chat::messages_of(&*b, &id)?.iter().any(|(_, m)| {
                                m.get("role").and_then(J::as_str) != Some("tool")
                                    && m.get("content")
                                        .and_then(J::as_str)
                                        .is_some_and(|c| c.to_lowercase().contains(&q))
                            })
                        {
                            kept.push((id, f));
                        }
                    }
                    rows = kept;
                }
                with_default_order(&mut x, "modified_at", "desc");
                let input = Value::Map(x);
                let mut answer = if cmd == "list" {
                    Value::List(d.list_rows(&st, &dd, &input, rows)?)
                } else {
                    d.search_rows(&st, &dd, &input, rows)?
                };
                // The values behind the tokens go back after the query has chosen its page, and
                // only into the previews of the page.
                restore_session_value(
                    &mut Restorer::new(&*b, owner_ring(&d, &input), &owner),
                    &mut answer,
                );
                Ok(answer)
            }),
        );
    }
    let (b, a) = (backend.clone(), agent.clone());
    d.register_with_actor(
        &m,
        SESSION,
        "create",
        Box::new(move |input| {
            let owner = caller_id(input)?;
            check_access(&*b, &a.cfg, input)?;
            let x = map(input)?;
            if !matches!(x.get("title"), None | Some(Value::Null | Value::Text(_))) {
                return Err(format!(
                    "ai_session.title is a text of at most {MAX_TITLE_CHARS} characters"
                ));
            }
            let title = txt(x, "title");
            if title.chars().count() > MAX_TITLE_CHARS {
                return Err(format!(
                    "ai_session.title is at most {MAX_TITLE_CHARS} characters"
                ));
            }
            let id = uuid::Uuid::now_v7().to_string();
            let mut f = Fields::new();
            f.insert("title".into(), J::from(title));
            f.insert("owner".into(), J::from(owner.as_str()));
            f.insert("archived".into(), J::from(false));
            f.insert("message_count".into(), J::from(0));
            f.insert("recorded_at".into(), J::from(stamp()));
            f.insert("modified_at".into(), J::from(stamp()));
            insert_session(&*b, &id, &mut f)?;
            Ok(with_id(&id, &f))
        }),
    );
    let (b, w, a) = (backend.clone(), Arc::downgrade(d), agent.clone());
    d.register_with_actor(
        &m,
        SESSION,
        "update",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            let owner = caller_id(input)?;
            check_access(&*b, &a.cfg, input)?;
            let x = map(input)?;
            let id = txt(x, "id").to_string();
            owned(&*b, SESSION, &id, &owner)?;
            let mut patch = Fields::new();
            for (k, v) in x {
                match (k.as_str(), v) {
                    ("id", _) => {}
                    (k, _) if k.starts_with('_') => {}
                    ("title", Value::Text(t)) => {
                        let t = t.trim();
                        if t.is_empty() || t.chars().count() > MAX_TITLE_CHARS {
                            return Err(format!(
                                "ai_session.title has 1 to {MAX_TITLE_CHARS} characters"
                            ));
                        }
                        patch.insert("title".into(), J::from(t));
                    }
                    ("title", _) => {
                        return Err(format!(
                            "ai_session.title is a text of 1 to {MAX_TITLE_CHARS} characters"
                        ));
                    }
                    ("archived", Value::Bool(a)) => {
                        patch.insert("archived".into(), J::from(*a));
                    }
                    ("archived", _) => {
                        return Err("ai_session.archived is true or false".into());
                    }
                    (k, _) => {
                        return Err(format!(
                            "ai_session.{k} cannot be changed: only title and archived can"
                        ));
                    }
                }
            }
            if !patch.is_empty() {
                b.update(SESSION, &id, &patch)?;
            }
            let mut row = owned(&*b, SESSION, &id, &owner)?;
            restore_session_fields(
                &mut Restorer::new(&*b, owner_ring(&d, input), &owner),
                &id,
                &mut row,
            );
            Ok(with_id(&id, &row))
        }),
    );
    let b = backend.clone();
    d.register_with_actor(
        &m,
        SESSION,
        "delete",
        Box::new(move |input| {
            let owner = caller_id(input)?;
            let id = txt(map(input)?, "id").to_string();
            owned(&*b, SESSION, &id, &owner)?;
            // Real deletion, under the chat's lock: the messages first, then the sealed table of
            // the chat's mask tokens, then the chat, so a failure leaves a chat that can be deleted
            // again and never messages with no chat or tokens with no table. A turn that is
            // writing to the chat finds it gone at its next write and stops.
            let gone = chat::delete_chat(&*b, &id)?;
            Ok(Value::map([
                ("id", Value::text(&id)),
                (
                    "deleted_messages",
                    Value::Int(i64::try_from(gone.messages).unwrap_or(i64::MAX)),
                ),
                ("turn_stopped", Value::Bool(gone.turn_stopped)),
            ]))
        }),
    );

    // ---- messages ------------------------------------------------------------------------
    let (b, w) = (backend.clone(), Arc::downgrade(d));
    d.register_with_actor(
        &m,
        MESSAGE,
        "get",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            let owner = caller_id(input)?;
            let id = txt(map(input)?, "id").to_string();
            let mut row = owned(&*b, MESSAGE, &id, &owner)?;
            restore_message_fields(
                &mut Restorer::new(&*b, owner_ring(&d, input), &owner),
                &mut row,
            );
            Ok(with_id(&id, &row))
        }),
    );
    for cmd in ["list", "search"] {
        let (b, dd, st, w) = (
            backend.clone(),
            defs[MESSAGE].clone(),
            store.clone(),
            Arc::downgrade(d),
        );
        d.register_with_actor(
            &m,
            MESSAGE,
            cmd,
            Box::new(move |input| {
                let d = w.upgrade().ok_or("the dispatcher is gone")?;
                let owner = caller_id(input)?;
                let mut x = map(input)?.clone();
                // `session` and `before` are short ways to write a filter: the messages of one
                // chat, and the ones before a place in it (to page back from the newest).
                if let Some(Value::Text(s)) = x.remove("session") {
                    sugar_filter(&mut x, "session", "eq", Value::Text(s));
                }
                if let Some(n @ Value::Int(_)) = x.remove("before") {
                    sugar_filter(&mut x, "seq", "lt", n);
                }
                // The rows of the one chat the query names, or of the person's chats: found by
                // index, so the cost is that of the chat and not that of the instance.
                let mut rows = match session_in_filter(&x) {
                    // A chat that is not the caller's, or does not exist, has no rows to them.
                    Some(sid) => match b.get(SESSION, &sid)? {
                        Some(row)
                            if chat::ours(&row)
                                && row.get("owner").and_then(J::as_str) == Some(owner.as_str()) =>
                        {
                            chat::messages_of(&*b, &sid)?
                        }
                        _ => Vec::new(),
                    },
                    None => {
                        let mut all = Vec::new();
                        for (sid, _) in chat::sessions_of(&*b, &owner)? {
                            all.extend(chat::messages_of(&*b, &sid)?);
                        }
                        all
                    }
                };
                rows.retain(|(_, f)| f.get("owner").and_then(J::as_str) == Some(owner.as_str()));
                with_default_order(&mut x, "seq", "asc");
                let input = Value::Map(x);
                // The values behind the tokens go back after the query has chosen its rows, and
                // only into the rows it chose: a chat's vault is opened for those alone.
                let mut answer = if cmd == "list" {
                    Value::List(d.list_rows(&st, &dd, &input, rows)?)
                } else {
                    d.search_rows(&st, &dd, &input, rows)?
                };
                restore_message_value(
                    &mut Restorer::new(&*b, owner_ring(&d, &input), &owner),
                    &mut answer,
                );
                Ok(answer)
            }),
        );
    }

    // ---- the agent -----------------------------------------------------------------------
    let (b, a, w) = (backend.clone(), agent.clone(), Arc::downgrade(d));
    d.register_with_actor(
        &m,
        AI,
        "status",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            status(&d, &*b, &a, &Actor::from_input(input))
        }),
    );
    for cmd in ["connect", "disconnect", "refresh_models"] {
        let (b, a, w) = (backend.clone(), agent.clone(), Arc::downgrade(d));
        d.register_with_actor(
            &m,
            AI,
            cmd,
            Box::new(move |input| {
                let d = w.upgrade().ok_or("the dispatcher is gone")?;
                let who = Actor::from_input(input);
                let input = map(input)?;
                let name = match input.get("proxy") {
                    None => "",
                    Some(Value::Text(name)) if provider::valid(name) => name.as_str(),
                    _ => return Err("Use a lowercase proxy name starting with a letter, up to 32 letters, digits or hyphens. The name primary is reserved.".into()),
                };
                let guard = b.lock("settings.ai.providers")?;
                let said = match cmd {
                    "connect" => connect(&d, &*b, &a, input, name)?,
                    "disconnect" => disconnect(&*b, &a, name)?,
                    _ => refresh_models(&d, &*b, &a, name)?,
                };
                drop(guard);
                if let Some((event, detail)) = said {
                    audit::record_event(&*b, now_secs(), "(instance)", event, &who.caller, &detail);
                }
                status(&d, &*b, &a, &who)
            }),
        );
    }
    let w = Arc::downgrade(d);
    d.register_with_actor(
        &m,
        AI,
        "reach",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            Ok(reach(&d, &Actor::from_input(input)))
        }),
    );
    let (b, a) = (backend.clone(), agent.clone());
    d.register_with_actor(
        &m,
        AI,
        "autonomy_get",
        Box::new(move |_| {
            let s = settings::read(&*b, &a.cfg)?;
            let mut v = level_json(s.level);
            v["stored"] = J::from(s.level_stored);
            v["autonomy"] = J::from(s.level);
            v["levels"] = levels_json();
            Ok(Value::from_json(&v))
        }),
    );
    let (b, a) = (backend.clone(), agent.clone());
    d.register_with_actor(
        &m,
        AI,
        "autonomy_set",
        Box::new(move |input| {
            let who = Actor::from_input(input);
            let x = map(input)?;
            let level = match x.get("level") {
                Some(Value::Int(n)) if (0..=3).contains(n) => *n as u8,
                _ => return Err("level is a whole number from 0 (Read only) to 3 (Full)".into()),
            };
            let patch = serde_json::Map::from_iter([("autonomy".to_string(), J::from(level))]);
            let done = settings::update(&*b, &a.cfg, &patch)?;
            audit::record_event(
                &*b,
                now_secs(),
                "(instance)",
                "ai_autonomy_set",
                &who.caller,
                &format!("from {} to {level}", done.before.level),
            );
            let mut v = level_json(level);
            v["stored"] = J::from(true);
            Ok(Value::from_json(&v))
        }),
    );
    let (b, a, w) = (backend.clone(), agent.clone(), Arc::downgrade(d));
    d.register_with_actor(
        &m,
        AI,
        "configure",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            let who = Actor::from_input(input);
            // What can be read of the settings: a stored name that is gone from the instance may
            // stay, also while another setting is being set right.
            let now = settings::read_for_admin(&*b, &a.cfg).ok().map(|(s, _)| s);
            let may_name = may_name(&*b, &a, now.as_ref())?;
            let patch = asked_for(&d, &may_name, now.as_ref(), map(input)?)?;
            if let Some(choices) = patch.get("transcription").and_then(J::as_object) {
                let allowed = speech_models(&*b)?;
                for id in choices.values().filter_map(J::as_str) {
                    if id.contains('#') && !allowed.iter().any(|m| m == id) {
                        return Err(settings::MODEL_UNAVAILABLE.into());
                    }
                }
            }
            let done = settings::update(&*b, &a.cfg, &patch)?;
            let said = done.said();
            if !said.is_empty() {
                audit::record_event(
                    &*b,
                    now_secs(),
                    "(instance)",
                    "ai_configured",
                    &who.caller,
                    &said,
                );
            }
            status(&d, &*b, &a, &who)
        }),
    );
    let b = backend.clone();
    d.around(
        "setting.update",
        Box::new(move |_, input, inner| {
            keep_apart(&*b, input)?;
            inner(input)
        }),
    );
    let (b, a, w) = (backend.clone(), agent.clone(), Arc::downgrade(d));
    d.register_with_actor(
        &m,
        AI,
        "send",
        Box::new(move |input| {
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            send(&d, &*b, &a, input, None)
        }),
    );
    let b = backend.clone();
    d.register_with_actor(
        &m,
        AI,
        "stop",
        Box::new(move |input| {
            let owner = caller_id(input)?;
            let id = txt(map(input)?, "session").to_string();
            owned(&*b, SESSION, &id, &owner)?;
            let stopping = stop::ask(&*b, &id)?;
            Ok(Value::map([
                ("session", Value::text(&id)),
                ("stopping", Value::Bool(stopping)),
            ]))
        }),
    );

    for id in [
        "ai_session.get",
        "ai_session.list",
        "ai_session.search",
        "ai_session.create",
        "ai_session.update",
        "ai_session.delete",
        "ai_message.get",
        "ai_message.list",
        "ai_message.search",
        "ai.status",
        "ai.autonomy_get",
        "ai.autonomy_set",
        "ai.configure",
        "ai.connect",
        "ai.disconnect",
        "ai.refresh_models",
        "ai.reach",
        "ai.stop",
    ] {
        d.person_only(id);
        d.around(id, chat_access(id));
    }
    d.person_only("ai.send");
    // Eligibility is the owner's (as in Gate::rules), even for a token with no business
    // groups. Retain the actual narrowed principal for the turn and for the audit trail.
    let (b, a, w) = (backend.clone(), agent.clone(), Arc::downgrade(d));
    d.around(
        "ai.send",
        Box::new(move |p, input, inner| {
            if p.is_person() {
                return inner(input);
            }
            if !p.delegated_chat("ai.send") {
                return Err(NO_ACCESS.into());
            }
            let d = w.upgrade().ok_or("the dispatcher is gone")?;
            send(&d, &*b, &a, input, Some(p))
        }),
    );
    // A send waits for its place and for the model, for seconds and up to minutes: it does not wait
    // on the threads that everybody's ordinary requests are answered on (D118).
    d.mark_waits_outside("ai.send");
}

/// What `ai.configure` was asked to change, as the settings store it. `now` is what is stored (none
/// when it cannot be read): a group or app that is stored and gone from the instance may stay.
fn asked_for(
    d: &Dispatcher,
    may_name: &[String],
    now: Option<&AiSettings>,
    x: &M,
) -> Result<serde_json::Map<String, J>, String> {
    let mut patch = serde_json::Map::new();
    for (k, v) in x.iter().filter(|(k, _)| !k.starts_with('_')) {
        let to = match (k.as_str(), v) {
            ("enabled", Value::Bool(on)) => J::from(*on),
            ("enabled", _) => return Err("enabled is true or false".into()),
            ("model", Value::Null) => J::Null,
            ("model", Value::Text(m)) if m.trim().is_empty() => J::Null,
            ("model", Value::Text(m)) if may_name.iter().any(|x| x == m.trim()) => {
                J::from(m.trim())
            }
            ("model", _) => {
                return Err(format!(
                    "model is one of the models this instance may use: {}",
                    may_name.join(", ")
                ));
            }
            ("enabled_models", v) => models_named(may_name, &v.to_json())?,
            ("model_groups", v) => model_groups_named(d, may_name, now, &v.to_json())?,
            ("transcription", Value::Null) => J::Null,
            ("transcription", v) => json!(settings::speech_choices(&v.to_json())?),
            ("module_models", v) => module_models_named(d, may_name, now, &v.to_json())?,
            ("disabled_modules", v) => {
                let kept: Vec<&str> = now.map_or_else(Vec::new, |s| {
                    s.disabled_modules.iter().map(String::as_str).collect()
                });
                modules_named(d, &kept, v)?
            }
            ("allowed_groups", v) => groups_named(d, now, &v.to_json())?,
            ("module_levels", v) => levels_named(d, now, &v.to_json())?,
            ("external_level", v) => external_named(&v.to_json())?,
            _ => {
                return Err("ai.configure takes enabled, model, disabled_modules, allowed_groups, module_levels, external_level, enabled_models, model_groups, transcription and module_models; the level is set with ai.autonomy_set".into());
            }
        };
        patch.insert(k.clone(), to);
    }
    if patch.is_empty() {
        return Err(
            "say what to change: enabled, model, disabled_modules, allowed_groups, module_levels, external_level, enabled_models, model_groups, transcription or module_models"
                .into(),
        );
    }
    Ok(patch)
}

/// The model names that a change may use: what the service named, what is on, what the
/// environment lists and what is stored already.
fn may_name(b: &dyn Backend, a: &Agent, now: Option<&AiSettings>) -> Result<Vec<String>, String> {
    let stored = provider::read(b)?;
    let mut all: BTreeSet<String> = stored.catalogue.iter().cloned().collect();
    for (name, p) in provider::others(b)? {
        all.extend(p.catalogue.iter().map(|m| provider::qualified(&name, m)));
    }
    let env = a.env_config(b, now.is_some_and(|s| s.enabled));
    all.extend(a.default_models(&stored, env).iter().cloned());
    if let Some(s) = now {
        all.extend(s.enabled_models.iter().flatten().cloned());
        all.extend(s.model_groups.keys().cloned());
        all.extend(s.module_models.values().flatten().cloned());
    }
    Ok(all.into_iter().collect())
}

/// A list of model ids, each once, in the order given.
fn model_list(may_name: &[String], v: &J) -> Result<Vec<String>, String> {
    let wrong = || "a list of models, each a model of the service (ai.status)".to_string();
    let mut out: Vec<String> = Vec::new();
    for m in v.as_array().ok_or_else(wrong)? {
        let m = m.as_str().map(str::trim).ok_or_else(wrong)?;
        if !may_name.iter().any(|x| x == m) {
            return Err(format!("the AI service has no model {:?}", short(m)));
        }
        if !out.iter().any(|x| x == m) {
            out.push(m.to_string());
        }
    }
    if out.len() > settings::MAX_ENABLED {
        return Err(format!("at most {} models", settings::MAX_ENABLED));
    }
    Ok(out)
}

/// `enabled_models` as given: null for the server's own list.
fn models_named(may_name: &[String], v: &J) -> Result<J, String> {
    match v {
        J::Null => Ok(J::Null),
        v => model_list(may_name, v).map(|l| json!(l)),
    }
}

/// `model_groups` as given: model id to the groups that may use it.
fn model_groups_named(
    d: &Dispatcher,
    may_name: &[String],
    now: Option<&AiSettings>,
    v: &J,
) -> Result<J, String> {
    let wrong = || "model_groups is an object of model id to a list of groups, or null".to_string();
    let given = match v {
        J::Null => return Ok(J::Null),
        J::Object(o) => o,
        _ => return Err(wrong()),
    };
    let there = d.known_groups();
    let mut out = serde_json::Map::new();
    for (model, groups) in given {
        if !may_name.iter().any(|m| m == model) {
            return Err(format!("the AI service has no model {:?}", short(model)));
        }
        let kept = now.and_then(|s| s.model_groups.get(model));
        let mut list = BTreeSet::new();
        for g in groups.as_array().ok_or_else(wrong)? {
            let g = g.as_str().map(str::trim).ok_or_else(wrong)?;
            if !there.iter().any(|x| x == g) && !kept.is_some_and(|k| k.iter().any(|x| x == g)) {
                return Err(format!(
                    "this instance has no permission group {:?}",
                    short(g)
                ));
            }
            list.insert(g);
        }
        out.insert(model.clone(), json!(list));
    }
    Ok(if out.is_empty() {
        J::Null
    } else {
        J::Object(out)
    })
}

/// `module_models` as given: module id to the models that may work with it.
fn module_models_named(
    d: &Dispatcher,
    may_name: &[String],
    now: Option<&AiSettings>,
    v: &J,
) -> Result<J, String> {
    let wrong =
        || "module_models is an object of module id to a list of models, or null".to_string();
    let given = match v {
        J::Null => return Ok(J::Null),
        J::Object(o) => o,
        _ => return Err(wrong()),
    };
    let there = d.module_ids();
    let mut out = serde_json::Map::new();
    for (id, models) in given {
        if !there.iter().any(|m| m == id) && !now.is_some_and(|s| s.module_models.contains_key(id))
        {
            return Err(format!("this instance has no module {:?}", short(id)));
        }
        out.insert(id.clone(), json!(model_list(may_name, models)?));
    }
    Ok(if out.is_empty() {
        J::Null
    } else {
        J::Object(out)
    })
}

/// What a change of the provider says in the security log.
type Said = Option<(&'static str, String)>;

/// The endpoint may only be asked where the instance's data-flow policies let data go.
fn flows_allow(b: &dyn Backend, base_url: &str, in_eu: bool) -> Result<(), String> {
    let service = Service {
        host: Some(provider::host_of(base_url)),
        in_eu,
        on: true,
    };
    egress::check(b, &service)
}

/// Keep the models of `catalogue` as what the service has, and give the settings a list of models
/// that are on: the ones that were on (or the environment's) and are still there.
fn keep_models(
    b: &dyn Backend,
    a: &Agent,
    catalogue: &[String],
    on_before: &[String],
) -> Result<(), String> {
    let on: Vec<&String> = on_before
        .iter()
        .filter(|m| m.contains('#') || catalogue.contains(m))
        .collect();
    let patch = serde_json::Map::from_iter([("enabled_models".to_string(), json!(on))]);
    settings::update(b, &a.cfg, &patch)?;
    Ok(())
}

fn connect(d: &Dispatcher, b: &dyn Backend, a: &Agent, x: &M, name: &str) -> Result<Said, String> {
    let ring = ring_of(d).ok_or("the instance has no key ring, so no key can be kept")?;
    let base = provider::base_url(txt(x, "base_url"))?;
    let in_eu = matches!(x.get("in_eu"), Some(Value::Bool(true)));
    let mut stored = provider::get(b, name)?;
    if !name.is_empty() {
        if let Some(c) = &stored.connected {
            if c.base_url != base {
                return Err("Disconnect this proxy before changing its address.".into());
            }
        } else if provider::others(b)?.len() >= 16 {
            return Err("At most 16 additional proxies.".into());
        }
    }
    let given = txt(x, "api_key").trim();
    // The stored key goes to the address it was given for and to no other.
    let key = match &stored.connected {
        Some(c) if given.is_empty() && c.base_url == base => provider::open(&ring, &c.sealed_key)?,
        _ if given.is_empty() => return Err("give the key of this address".into()),
        _ => provider::key_text(given)?.to_string(),
    };
    flows_allow(b, &base, in_eu)?;
    let (catalogue, available) =
        provider::discover(&base, &key, a.loopback.load(Ordering::Relaxed))?;
    let on_before = settings::read(b, &a.cfg).ok().map_or_else(Vec::new, |s| {
        s.models_on(a.default_models(&stored, a.env_config(b, s.enabled)))
    });
    let host = provider::host_of(&base);
    stored.connected = Some(Connected {
        sealed_key: provider::seal(&ring, &key)?,
        base_url: base,
        in_eu,
    });
    stored.catalogue = catalogue;
    stored.available = available;
    stored.fetched_at = Some(stamp());
    // The list first: a server that stops in between has models switched off, never a model the
    // old service had asked of the new one.
    if name.is_empty() {
        keep_models(b, a, &stored.catalogue, &on_before)?;
    }
    provider::save(b, name, &stored)?;
    Ok(Some(("ai_provider_connected", format!("host {host}"))))
}

fn disconnect(b: &dyn Backend, a: &Agent, name: &str) -> Result<Said, String> {
    let stored = provider::get(b, name)?;
    let Some(c) = stored.connected else {
        return Ok(None);
    };
    let mut patch = serde_json::Map::new();
    let mut cfg = settings::read(b, &a.cfg)?;
    let speech_name = if name.is_empty() { "primary" } else { name };
    for id in cfg.transcription.values_mut() {
        if provider::route(id).0 == speech_name {
            *id = "off".into();
        }
    }
    patch.insert("transcription".into(), json!(cfg.transcription));
    if let Some(mut models) = cfg.enabled_models {
        models.retain(|m| provider::route(m).0 != name);
        if name.is_empty() && a.env_llm().is_some() {
            for m in &a.cfg.models {
                if !models.contains(m) {
                    models.push(m.clone())
                }
            }
        }
        patch.insert("enabled_models".into(), json!(models));
    }
    if cfg
        .model
        .as_deref()
        .is_some_and(|m| provider::route(m).0 == name)
    {
        patch.insert("model".into(), J::Null);
    }
    settings::update(b, &a.cfg, &patch)?;
    provider::save(b, name, &provider::Stored::default())?;
    Ok(Some((
        "ai_provider_disconnected",
        format!("host {}", provider::host_of(&c.base_url)),
    )))
}

fn refresh_models(d: &Dispatcher, b: &dyn Backend, a: &Agent, name: &str) -> Result<Said, String> {
    let mut stored = provider::get(b, name)?;
    if !name.is_empty() && stored.connected.is_none() {
        return Err("Connect this proxy first.".into());
    }
    let (base, key, in_eu) = match &stored.connected {
        Some(c) => {
            let ring = ring_of(d).ok_or("the instance has no key ring")?;
            let key = provider::open(&ring, &c.sealed_key)?;
            (c.base_url.clone(), key, c.in_eu)
        }
        None => match (&a.cfg.base_url, &a.cfg.key) {
            (Some(base), Some(key)) => (provider::base_url(base)?, key.clone(), a.cfg.in_eu),
            _ => return Err("connect an AI service first".into()),
        },
    };
    flows_allow(b, &base, in_eu)?;
    (stored.catalogue, stored.available) =
        provider::discover(&base, &key, a.loopback.load(Ordering::Relaxed))?;
    stored.fetched_at = Some(stamp());
    provider::save(b, name, &stored)?;
    Ok(None)
}

/// A name as it is echoed back in a refusal.
fn short(name: &str) -> String {
    name.chars().take(60).collect()
}

/// `allowed_groups` as given: nothing for everyone, else the groups, each once, sorted. A group no
/// app of the instance names is refused, or nobody could be given it.
fn groups_named(d: &Dispatcher, now: Option<&AiSettings>, v: &J) -> Result<J, String> {
    let not_groups = || "allowed_groups is a list of permission groups, or null for everyone";
    let given: Vec<&str> = match v {
        J::Null => return Ok(J::Null),
        J::String(t) if t.trim().is_empty() => return Ok(J::Null),
        J::String(t) => t.split(',').collect(),
        J::Array(l) => l
            .iter()
            .map(|x| x.as_str().ok_or_else(not_groups))
            .collect::<Result<_, _>>()?,
        _ => return Err(not_groups().into()),
    };
    let there = d.known_groups();
    let stored = now.and_then(|s| s.allowed_groups.as_ref());
    let mut groups = std::collections::BTreeSet::new();
    for g in given.into_iter().map(str::trim).filter(|s| !s.is_empty()) {
        if !there.iter().any(|x| x == g) && !stored.is_some_and(|s| s.iter().any(|x| x == g)) {
            return Err(format!(
                "this instance has no permission group {:?}",
                short(g)
            ));
        }
        groups.insert(g);
    }
    Ok(json!(groups))
}

/// `module_levels` as given: module id to a level, or nothing.
fn levels_named(d: &Dispatcher, now: Option<&AiSettings>, v: &J) -> Result<J, String> {
    let not_levels =
        || "module_levels is an object of module id to a level from 0 to 3, or null".to_string();
    let given = match v {
        J::Null => return Ok(J::Null),
        J::String(t) if t.trim().is_empty() => return Ok(J::Null),
        J::Object(o) => o,
        _ => return Err(not_levels()),
    };
    let there = d.module_ids();
    let mut out = serde_json::Map::new();
    for (id, level) in given {
        if !there.iter().any(|m| m == id) && !now.is_some_and(|s| s.module_levels.contains_key(id))
        {
            return Err(format!("this instance has no module {:?}", short(id)));
        }
        let n = level.as_u64().filter(|n| *n <= 3).ok_or_else(not_levels)?;
        out.insert(id.clone(), J::from(n));
    }
    Ok(if out.is_empty() {
        J::Null
    } else {
        J::Object(out)
    })
}

/// `external_level` as given: nothing or "token" for as each token allows, "off", or a level.
fn external_named(v: &J) -> Result<J, String> {
    let wrong = || {
        "external_level is null or \"token\" (as each token allows), \"off\", or a level from 0 to 3"
            .to_string()
    };
    let level = |n: u64| (n <= 3).then(|| J::from(n)).ok_or_else(wrong);
    match v {
        J::Null => Ok(J::Null),
        J::String(t) => match t.trim() {
            "" | "token" => Ok(J::Null),
            "off" => Ok(J::from("off")),
            n => n.parse().map_err(|_| wrong()).and_then(level),
        },
        J::Number(n) => n.as_u64().ok_or_else(wrong).and_then(level),
        _ => Err(wrong()),
    }
}

/// The ids of modules in a list or in a text with commas, each once. An id that no module of the
/// instance has is refused: a slip would leave the module that was meant open to the agent. One that
/// is stored (`kept`) may stay after its module is gone.
fn modules_named(d: &Dispatcher, kept: &[&str], v: &Value) -> Result<J, String> {
    let not_ids = || "disabled_modules is a list of module ids".to_string();
    let given: Vec<&str> = match v {
        Value::Null => Vec::new(),
        Value::Text(t) => t.split(',').collect(),
        Value::List(l) => l
            .iter()
            .map(|x| match x {
                Value::Text(t) => Ok(t.as_str()),
                _ => Err(not_ids()),
            })
            .collect::<Result<_, _>>()?,
        _ => return Err(not_ids()),
    };
    let there = d.module_ids();
    let mut ids: Vec<&str> = Vec::new();
    for id in given.into_iter().map(str::trim).filter(|s| !s.is_empty()) {
        if !there.iter().any(|m| m == id) && !kept.contains(&id) {
            return Err(format!("this instance has no module {:?}", short(id)));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(if ids.is_empty() { J::Null } else { json!(ids) })
}

/// Said when the assistant's settings are changed where they used to be.
const MOVED: &str = "the settings of the AI assistant are not part of the instance settings any more: change them with ai.configure and ai.autonomy_set, and send the ai key as it was or leave it out. Nothing was saved";

/// `setting.update` saves the instance settings as one object, and the assistant's have a row of
/// their own (D118). An `ai` key that would change is refused, because the change would do nothing
/// and nobody would know; one that is left out goes, after what it says was kept.
fn keep_apart(b: &dyn Backend, input: &Value) -> Result<(), String> {
    let Value::Map(x) = input else {
        return Ok(());
    };
    // What is no object is refused by the command itself.
    let Ok(J::Object(new)) = serde_json::from_str::<J>(txt(x, "value")) else {
        return Ok(());
    };
    match new.get("ai") {
        None => settings::adopt(b),
        Some(ai) if settings::in_the_shared_object(b)?.as_ref() == Some(ai) => Ok(()),
        Some(_) => Err(MOVED.into()),
    }
}

fn level_json(level: u8) -> J {
    let (label, what) = LEVELS[usize::from(level.min(3))];
    json!({"level": level, "label": label, "description": what})
}

fn levels_json() -> J {
    J::Array(
        LEVELS
            .iter()
            .enumerate()
            .map(|(i, (l, w))| json!({"level": i, "label": l, "description": w}))
            .collect(),
    )
}

fn usable(a: &Agent, s: &settings::AiSettings, set_up: bool) -> (bool, &'static str) {
    if a.cfg.off || !s.enabled {
        return (false, "The AI assistant is switched off on this instance.");
    }
    if !set_up {
        return (
            false,
            "AI is not set up on this instance: an administrator connects a model service in Customize, AI agents.",
        );
    }
    (true, "")
}

/// Said when the models that are on are none, or none for this person.
const NO_MODEL: &str =
    "No AI model is available to your account. An administrator sets this in Customize, AI agents.";

fn speech_models(b: &dyn Backend) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    if settings::env("OBOP_TRANSCRIPTION_KEY").is_some() {
        out.extend(settings::LIVE_MODELS.map(String::from));
    }
    let mut services = provider::others(b)?;
    let primary = provider::read(b)?;
    if primary.connected.is_some() {
        services.insert(0, ("primary".into(), primary))
    }
    for (name, p) in services {
        for id in p.available {
            if settings::LIVE_MODELS.contains(&id.as_str()) {
                out.push(provider::qualified(&name, &id));
            }
        }
    }
    Ok(out)
}

fn status(d: &Dispatcher, b: &dyn Backend, a: &Agent, who: &Actor) -> Result<Value, String> {
    let ring = ring_of(d);

    let (s, unread) = if who.admin {
        settings::read_for_admin(b, &a.cfg)?
    } else {
        (settings::read(b, &a.cfg)?, None)
    };
    if !may_use(&s, who) {
        // Nothing of the model, the plan or the spending is for someone who may not use it.
        let mut v = level_json(s.level);
        v["stored"] = J::from(s.level_stored);
        v["enabled"] = J::from(false);
        v["configured"] = J::from(
            a.llm(b, ring.as_ref(), s.model.as_deref().unwrap_or(""))
                .is_some(),
        );
        v["reason"] = J::from(NO_ACCESS);
        return Ok(Value::from_json(&v));
    }
    let held: Vec<&str> = who.groups.iter().map(String::as_str).collect();
    let models = a.models_for(b, &s, (!who.admin).then_some(held.as_slice()));
    let fallback = &a.env_config(b, s.enabled).model;
    let choice = settings::choose(&models, s.model.as_deref(), fallback);
    let llm = a.llm(b, ring.as_ref(), &choice.model);
    let (mut ok, mut reason) = usable(a, &s, llm.is_some());
    if ok && models.is_empty() {
        (ok, reason) = (false, NO_MODEL);
    }
    let mut v = level_json(s.level);
    v["stored"] = J::from(s.level_stored);
    v["enabled"] = J::from(!a.cfg.off && s.enabled);
    v["switched_on"] = J::from(s.enabled);
    v["configured"] = J::from(llm.is_some() && !models.is_empty());
    v["reason"] = if ok { J::Null } else { J::from(reason) };
    v["model"] = J::from(choice.model.as_str());
    v["models"] = json!(models);
    let live = settings::env("OBOP_TRANSCRIPTION_KEY").is_some();
    let default = settings::env("OBOP_TRANSCRIPTION_MODEL")
        .filter(|m| live && settings::LIVE_MODELS.contains(&m.as_str()));
    let mut speech = json!({});
    for usage in settings::SPEECH_USES {
        let model = s
            .transcription
            .get(usage)
            .or(default.as_ref())
            .map(String::as_str)
            .unwrap_or(if usage == "assistant" {
                "browser"
            } else {
                "off"
            });
        speech[usage] = json!(model);
    }
    v["transcription"] = speech;
    v["transcription_models"] = json!(
        speech_models(b)?
            .into_iter()
            .filter(|id| who.admin || s.may_use_model(id, held.iter().copied()))
            .collect::<Vec<_>>()
    );
    if let Some((id, kind)) = crate::recommendations::best(&models) {
        v["recommendation"] = json!({"model":id,"kind":kind});
    }
    v["model_note"] = choice.note.map_or(J::Null, J::from);
    v["running"] = json!(chat::running_sessions(b, &who.id)?);
    v["plan"] = a.cfg.plan.clone().map_or(J::Null, J::from);
    v["disabled_modules"] = json!(s.disabled_modules);
    if who.admin {
        v["allowed_groups"] = json!(s.allowed_groups);
        v["module_levels"] = json!(s.module_levels);
        v["external_level"] = s.external.stored().unwrap_or(J::Null);
        let stored = provider::read(b)?;
        v["enabled_models"] = json!(models);
        v["model_groups"] = json!(s.model_groups);
        v["module_models"] = json!(s.module_models);
        let mut info = provider_json(a, &stored);
        let mut proxies = Vec::new();
        for (name, p) in provider::others(b)? {
            let mut item = provider_json(a, &p);
            item["name"] = json!(name);
            proxies.push(item);
        }
        info["proxies"] = json!(proxies);
        v["provider"] = info;
        // A restriction that cannot be read: no agent does anything until it is set again.
        if let Some(why) = unread {
            v["settings_error"] = J::from(why);
        }
    }
    // What the proxy says of the key's allowance. Asked only when the agent is usable and the
    // instance's data-flow policy lets a call go to the proxy; the answer is kept for a minute, and
    // a proxy that does not answer gives null, never an error (ABU5).
    v["allowance"] = llm
        .filter(|_| ok)
        .filter(|(_, svc)| authorise(b, svc).is_ok())
        .and_then(|(l, _)| l.allowance())
        .map_or(J::Null, |al| al.to_json());
    Ok(Value::from_json(&v))
}

/// Where the model is asked, for an administrator. Never the key.
fn provider_json(a: &Agent, stored: &provider::Stored) -> J {
    let (source, base_url, key_set, in_eu) = match &stored.connected {
        Some(c) => ("screen", Some(c.base_url.clone()), true, c.in_eu),
        None => match &a.cfg.base_url {
            Some(b) => (
                "environment",
                Some(b.clone()),
                a.cfg.key.is_some(),
                a.cfg.in_eu,
            ),
            None => ("none", None, false, false),
        },
    };
    json!({
        "source": source,
        "base_url": base_url,
        "key_set": key_set,
        "in_eu": in_eu,
        "catalogue": stored.catalogue,
        "available":stored.available,
        "fetched_at": stored.fetched_at,
    })
}

/// What agents could do in each app (before any level or setting), for the page that sets them.
fn reach(d: &Dispatcher, who: &Actor) -> Value {
    let admin = Principal::user(&who.id, &[ADMIN_GROUP]);
    // Read, edit, act: for the assistant and for agent tokens (which reach what their scopes name).
    let mut apps: BTreeMap<String, [[bool; 3]; 2]> = BTreeMap::new();
    for c in d.catalog(Surface::Mcp, &admin) {
        let Some((model, _)) = c.id.split_once('.') else {
            continue;
        };
        if model == obop_commands::plans::MODEL || d.is_person_only(&c.id) {
            continue;
        }
        let module = d.model_owner(model).unwrap_or_default();
        let proposal = catalogue::asset_proposal(&c.id, &module, c.permission_group);
        let kind = match effect_of(&c.id, c.needs_approval || proposal) {
            Effect::Read => 0,
            Effect::Draft => 1,
            Effect::Commit => 2,
        };
        let assistant = proposal || !catalogue::excluded(model, &module, c.permission_group, &[]);
        let row = apps.entry(module).or_default();
        row[0][kind] |= assistant;
        row[1][kind] = true;
    }
    let kinds = |k: [bool; 3]| json!({"read": k[0], "edit": k[1], "act": k[2]});
    let apps: Vec<J> = apps
        .into_iter()
        .map(|(id, [assistant, agents])| {
            json!({"id": id, "assistant": kinds(assistant), "agents": kinds(agents)})
        })
        .collect();
    Value::from_json(&json!({"apps": apps, "never": catalogue::never()}))
}

fn notice_answer(status: &str, notice: &str) -> Value {
    Value::from_json(&json!({
        "status": status, "notice": notice, "messages": [], "plan_ids": [], "tool_calls": [], "changed": []
    }))
}

/// The first of the apps of `closed` that a tool of the chat's earlier turns worked with.
fn read_of(d: &Dispatcher, rows: &[(String, Fields)], closed: &[String]) -> Option<String> {
    if closed.is_empty() {
        return None;
    }
    rows.iter()
        .filter_map(|(_, f)| f.get("tool_calls").and_then(J::as_array))
        .flatten()
        .filter_map(|c| {
            let name = turn::tool_label(c["name"].as_str()?);
            if name == crate::time_review::NAME {
                return Some("timesheets".to_string());
            }
            // A tool of a command is named `model__command`.
            d.model_owner(name.split_once("__")?.0)
        })
        .find(|app| closed.contains(app))
}

fn model_closed(app: &str) -> String {
    format!(
        "This chat has read data of the app {app}, which the chosen model may not see. Choose another model or start a new chat."
    )
}

/// The row that says how a turn ended when it did not end in an answer: what happened, and what
/// the turn had already changed (audit AGT5, ABU12).
fn note_row(outcome: &turn::Outcome) -> NewMessage {
    let mut content = outcome
        .notice
        .clone()
        .unwrap_or_else(|| "The turn did not finish.".into());
    let named = |status: &str| -> Vec<&str> {
        outcome
            .tool_calls
            .iter()
            .filter(|c| c.changes && c.status == status)
            .map(|c| c.name.as_str())
            .collect()
    };
    let (done, waiting, failed) = (named("ok"), named("proposed"), named("error"));
    if done.is_empty() && waiting.is_empty() && failed.is_empty() {
        content.push_str(" Nothing was changed.");
    }
    if !done.is_empty() {
        content.push_str(&format!(" Changed before it stopped: {}.", done.join(", ")));
    }
    if !waiting.is_empty() {
        content.push_str(&format!(" Waiting for approval: {}.", waiting.join(", ")));
    }
    if !failed.is_empty() {
        content.push_str(&format!(
            " A change that ended in an error may or may not have been made ({}); look at the record before you ask again.",
            failed.join(", ")
        ));
    }
    NewMessage {
        role: "assistant",
        content,
        tool_calls: vec![],
        plan_ids: vec![],
        usage: J::Null,
        note: Some(outcome.status.name().to_string()),
        questions: None,
    }
}

/// What a turn runs with: the settings and the model to ask.
type Ready = (AiSettings, Arc<dyn Llm>, Service, String);

/// Whether a turn may run now, or the answer that says why not.
fn ready(
    b: &dyn Backend,
    a: &Agent,
    ring: Option<&obop_keys::KeyRing>,
    who: &str,
    owner_groups: &[&str],
    requested: Option<&str>,
) -> Result<Result<Ready, Value>, String> {
    let s = settings::read(b, &a.cfg)?;
    if !s.may_use(owner_groups.iter().copied()) {
        return Ok(Err(notice_answer("disabled", NO_ACCESS)));
    }
    let offered = a.models_for(b, &s, Some(owner_groups));
    if requested.is_some_and(|id| id.contains('#') && !offered.iter().any(|m| m == id)) {
        return Ok(Err(notice_answer(
            "model_not_allowed",
            settings::MODEL_UNAVAILABLE,
        )));
    }
    let fallback = &a.env_config(b, s.enabled).model;
    let model = requested
        .filter(|m| offered.iter().any(|id| id == m))
        .map(str::to_owned)
        .unwrap_or_else(|| settings::choose(&offered, s.model.as_deref(), fallback).model);
    let llm = a.llm(b, ring, &model);
    let (ok, reason) = usable(a, &s, llm.is_some());
    let Some((llm, service)) = llm.filter(|_| ok) else {
        let status = if a.cfg.off || !s.enabled {
            "disabled"
        } else {
            "not_configured"
        };
        return Ok(Err(notice_answer(status, reason)));
    };
    // The instance's data-flow policies are read before anything is created or sent, and again
    // before each call of the turn (PRV1, D117): one that is unreadable or does not let the call go
    // answers like a switched-off agent, with the reason.
    if offered.is_empty() {
        return Ok(Err(notice_answer("not_configured", NO_MODEL)));
    }
    let gate = egress::Flow::new(b, &*llm, service.clone(), who).gate();
    Ok(match gate {
        Ok(()) => Ok((s, llm, service, model)),
        Err(why) => Err(notice_answer("disabled", &why)),
    })
}

fn send(
    d: &Arc<Dispatcher>,
    b: &dyn Backend,
    a: &Agent,
    input: &Value,
    delegate: Option<&Principal>,
) -> Result<Value, String> {
    let who = Actor::from_input(input);
    if who.agent != delegate.is_some() {
        return Err(NO_ACCESS.into());
    }
    let groups: Vec<&str> = match delegate {
        Some(p) => p.groups.iter().map(String::as_str).collect(),
        None => who.groups.iter().map(String::as_str).collect(),
    };
    if who.id.is_empty() {
        return Err("sign in first".into());
    }
    let x = map(input)?;
    let text = txt(x, "text");
    if text.is_empty() || text.chars().count() > MAX_TEXT_CHARS {
        return Err(format!("text has 1 to {MAX_TEXT_CHARS} characters"));
    }
    if who.agent && (txt(x, "session").is_empty() || x.contains_key("model")) {
        return Err("a delegated turn needs an existing session and keeps its model".into());
    }
    // The model the person picks for the chat, from the models that are on for them only.
    let offered = a.models_for(b, &settings::read(b, &a.cfg)?, Some(&groups));
    let picked = match x.get("model") {
        None | Some(Value::Null) => None,
        Some(Value::Text(m)) if offered.iter().any(|x| x == m.trim()) => Some(m.trim().to_string()),
        Some(_) => return Err(settings::MODEL_UNAVAILABLE.into()),
    };
    let ring_now = ring_of(d);
    // The chat's mask vault is sealed under the instance's key ring: without one there is no chat.
    let ring =
        ring_of(d).ok_or("the instance has no key ring, so a chat cannot keep its mask tokens")?;
    // The chat: the one named (it must be the caller's), or a new one titled from the text.
    let sid = txt(x, "session");
    let is_new = sid.is_empty();
    // The chat's id, and the model the person gave it earlier.
    let (session, chats_model) = if is_new {
        (uuid::Uuid::now_v7().to_string(), None)
    } else {
        let row = owned(b, SESSION, sid, &who.id)?;
        let model = row.get("model").and_then(J::as_str).map(String::from);
        (sid.to_string(), model)
    };
    let requested = picked.as_deref().or(chats_model.as_deref());
    if let Err(answer) = ready(b, a, ring_now.as_ref(), &who.id, &groups, requested)? {
        return Ok(answer);
    }
    // One turn at a time in a chat, a few chats at once for a person and at most so many sends a
    // minute (audit AGT7, API5, ABU3). Refused sends run nothing and write nothing, and one that is
    // refused because another answer is still being written is not counted (Z50).
    let lease = match chat::admit(b, &who.id, &session)? {
        chat::Admit::Granted(l) => l,
        chat::Admit::ChatBusy => return Ok(notice_answer("busy", chat::BUSY_CHAT)),
        chat::Admit::TooMany => return Ok(notice_answer("busy", chat::BUSY_PERSON)),
    };
    if let Err(wait) = obop_storage::limit::hit(
        b,
        &format!("ai_send:{}", who.id),
        chat::SENDS_PER_MINUTE,
        60_000,
    ) {
        return Ok(notice_answer("rate_limited", &chat::rate_notice(wait)));
    }
    // One of the instance's places (D118). Nothing was stored yet, so a send that gets none in time
    // left nothing behind and the person sends it again.
    let Some(place) = a.places.take(b, &who.id)? else {
        return Ok(notice_answer("busy", words::BUSY_INSTANCE.now()));
    };
    // Read after the wait: what an administrator switched off or lowered meanwhile holds.
    let (s, llm, service, model) =
        match ready(b, a, ring_now.as_ref(), &who.id, &groups, requested)? {
            Ok(x) => x,
            Err(answer) => return Ok(answer),
        };
    // The apps this model may not work with are left alone, as the ones no agent reaches.
    let closed = s.apps_closed_to(&model);
    let mut disabled = s.disabled_modules.clone();
    disabled.extend(closed.iter().cloned());
    // Every call of the turn passes the policies and keeps the turn's one row in the data flow log.
    let mut flow = egress::Flow::new(b, &*llm, service, &who.id);
    let (history, earlier_plans, mut vault, said) = if is_new {
        let mut f = Fields::new();
        f.insert("title".into(), J::from(title_of(text)));
        f.insert("owner".into(), J::from(who.id.as_str()));
        f.insert("archived".into(), J::from(false));
        f.insert("message_count".into(), J::from(0));
        f.insert("recorded_at".into(), J::from(stamp()));
        f.insert("modified_at".into(), J::from(stamp()));
        if let Some(m) = &picked {
            f.insert("model".into(), J::from(m.as_str()));
        }
        insert_session(b, &session, &mut f)?;
        (Vec::new(), Vec::new(), Vault::new(), text.to_string())
    } else {
        // Before anything is written: a vault that cannot be opened ends the send, and the
        // person starts a new chat. It is never replaced by an empty one (the tokens would be
        // numbered again from 1 under the old ones).
        let vault = vault::load(b, &ring, &session, &who.id)?;
        let rows = chat::messages_of(b, &session)?;
        // A chat from before the vault existed that holds placeholders is read, never continued.
        if !vault::exists(b, &session)? && chat::holds_orphan_tokens(&rows) {
            return Ok(notice_answer("read_only", chat::LEGACY_NOTICE));
        }
        if vault::is_full(&vault) {
            return Ok(notice_answer("read_only", words::CHAT_FULL.now()));
        }
        // What the chat already read goes with its history, so a model that may not work with one
        // of those apps does not get the chat.
        if let Some(app) = read_of(d, &rows, &closed) {
            return Ok(notice_answer("model_not_allowed", &model_closed(&app)));
        }
        if let Some(m) = &picked {
            let patch = Fields::from_iter([("model".to_string(), J::from(m.as_str()))]);
            b.update(SESSION, &session, &patch)?;
        }
        // A value behind a token stays a token: in a message sent again, which goes as it went
        // before, and in an answer to questions of the assistant.
        let said = if who.agent {
            format!("[Agent] {text}")
        } else {
            chat::sent_before(&rows, &vault, text)
                .or_else(|| {
                    chat::open_questions(&rows).map(|q| ask::masked_answer(&vault, q, text))
                })
                .unwrap_or_else(|| text.to_string())
        };
        (chat::history_of(&rows), chat::plans_of(&rows), vault, said)
    };
    // What the chat keeps and the model reads from here on.
    let text = said.as_str();
    flow.history = !history.is_empty();
    // Asked before each call: the place of the turn is renewed, and the policies are read again.
    let gate = || {
        place.renew();
        // Taken away while the turn runs: no further call to the model.
        let now = settings::read(b, &a.cfg)?;
        if !now.may_use(groups.iter().copied()) {
            return Err(NO_ACCESS.to_string());
        }
        if !a.models_for(b, &now, Some(&groups)).contains(&model)
            || now
                .apps_closed_to(&model)
                .iter()
                .any(|m| !closed.contains(m))
        {
            return Err(settings::MODEL_UNAVAILABLE.to_string());
        }
        flow.gate()
    };
    let shown = chat::Shown::default();
    let now = stamp;
    let record = |rows: &[NewMessage], vault: &mut Vault| {
        chat::record(b, &ring, &session, &who.id, text, rows, vault, &shown, &now)
    };
    // The person's message is kept first, so it is there when the model cannot be reached; each
    // step of the turn is kept as it ends, so a turn that stops leaves a true record.
    let user = NewMessage {
        role: "user",
        content: text.to_string(),
        tool_calls: vec![],
        plan_ids: vec![],
        usage: J::Null,
        note: None,
        questions: None,
    };
    match record(&[user], &mut vault) {
        Ok(()) => {}
        Err(RecordError::Gone) => return Ok(notice_answer("gone", turn::GONE_NOTICE)),
        Err(RecordError::Store(e)) => {
            // Nothing stays of a chat that could not keep its first message: neither its row nor
            // the record of its placeholders. The fault that stopped the write does not stop this.
            if is_new {
                let _ = obop_storage::fault::allow(|| chat::delete_chat(b, &session));
            }
            return Err(e);
        }
    }

    let person;
    let principal = match delegate {
        Some(p) => p,
        None => {
            person = Principal::user(&who.id, &groups);
            &person
        }
    };
    let stopped = || stop::asked(b, &session, &lease.turn);
    let level = if who.agent { 0 } else { s.level };
    let outcome = turn::run_turn(
        &TurnInput {
            dispatcher: d,
            person: principal,
            level,
            disabled: &disabled,
            app_levels: Some(&s.module_levels),
            history,
            earlier_plans: &earlier_plans,
            user_text: text,
            llm: &Stoppable {
                model: &flow,
                stopped: &stopped,
            },
            model: provider::route(&model).1,
            caps: a.caps,
            business: "this business",
            gate: &gate,
            record: &record,
            now: &std::time::Instant::now,
        },
        &mut vault,
    );
    // A turn that did not end in an answer says so in the chat, with what it had changed.
    if !matches!(outcome.status, Status::Ok | Status::Gone) {
        let _ = record(&[note_row(&outcome)], &mut vault);
    }
    obop_storage::fault::allow(|| {
        audit::record_event(
            b,
            now_secs(),
            &who.id,
            "ai_turn",
            &who.caller,
            &format!(
                "session {session}: level {}, model {model}, {} steps, {} tool calls, {} proposals, status {}",
                level,
                outcome.steps,
                outcome.tool_calls.len(),
                outcome.plan_ids.len(),
                outcome.status.name()
            ),
        );
    });
    let title = b
        .get(SESSION, &session)
        .ok()
        .flatten()
        .and_then(|f| f.get("title").and_then(J::as_str).map(String::from))
        .unwrap_or_else(|| title_of(text));
    // The person gets the values behind the tokens, as `ai_message.list` gives them later; the chat
    // and the model keep the tokens.
    let mut shown_rows = shown.take();
    if !who.agent {
        for row in &mut shown_rows {
            if let Some(J::String(c)) = row.get("content") {
                row["content"] = J::from(restore_text(&vault, c));
            }
            for key in JSON_WITH_TEXT {
                if let Some(value) = row.get_mut(key) {
                    restore_json(&vault, value);
                }
            }
        }
    }
    let changed: Vec<J> = outcome
        .tool_calls
        .iter()
        .filter(|c| c.changes && (c.status == "ok" || c.status == "proposed"))
        .map(|c| json!({"name": c.name, "status": c.status, "plan_id": c.plan_id}))
        .collect();
    let mut v = json!({
        "session": session,
        "title": title,
        "status": outcome.status.name(),
        "notice": outcome.notice,
        "display": if who.agent { &outcome.text } else { &outcome.display },
        "messages": shown_rows,
        "plan_ids": outcome.plan_ids,
        "changed": changed,
        "tool_calls": outcome.tool_calls.iter().map(|c| {
            let mut input = c.input.clone();
            if !who.agent { restore_json(&vault, &mut input); }
            json!({"id": c.id, "name": c.name, "input": input, "status": c.status, "plan_id": c.plan_id})
        }).collect::<Vec<_>>(),
        "usage": {
            "input_tokens": outcome.input_tokens,
            "output_tokens": outcome.output_tokens,
            "steps": outcome.steps,
        },
        "model": model,
    });
    // Questions without a text are an answer: the person reads and answers them.
    if outcome.status == Status::Ok && outcome.display.is_empty() && !outcome.asked {
        v["display"] = J::from("(no answer)");
    }
    Ok(Value::from_json(&v))
}
