//! What an instance lets agents do (D124), at the one point every call passes. The assistant in the
//! app (`<person>/assistant`) and agents outside it (`<person>/agent`: agent tokens and connected AI
//! apps) are asked about here, whatever the surface (REST, MCP, the command line); the commands they
//! may never run are also left out of what they are shown. A person, a phone app and a service
//! account are not agents and are not asked.
//!
//! The rules themselves are pure values of `obop-agent-policy`; the settings behind them are read by
//! whoever installs the gate (`obop-agent`).

use crate::{CallError, Dispatcher, Registered, errors};
use obop_agent_policy::{Effect, Rules, Verdict, effect_of};
use obop_command_api::{AGENT_OF, ASSISTANT_OF, Principal, PrincipalKind, Value};
use std::sync::{Arc, RwLock};

/// Why an agent may do nothing at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoRules {
    /// The settings say so: the person may not use AI, agents outside the app are switched off, or
    /// a stored setting cannot be read (fail closed). The call is denied with this sentence.
    Refused(String),
    /// The store did not answer. The call fails as any call whose read failed, and may be made
    /// again.
    Unread(String),
}

/// The rules an instance sets for agents.
pub trait AgentGate: Send + Sync {
    /// The rules for `agent` as the settings stand now, read once for a call or a listing.
    fn rules(&self, agent: &Principal) -> Result<Rules, NoRules>;
}

/// The rules of one agent, or why it may do nothing; `None` for a principal no rule is about.
pub(crate) type Ruled = Option<Result<Rules, NoRules>>;

/// Where the gate sits once it is installed. The dispatcher shares it with what reads for an agent
/// outside a command (`BlobService`, which the dispatcher owns and so cannot hold it).
#[derive(Clone, Default)]
pub(crate) struct GateSlot(Arc<RwLock<Option<Arc<dyn AgentGate>>>>);

impl GateSlot {
    pub(crate) fn rules(&self, p: &Principal) -> Ruled {
        if !governed_by_rules(p) {
            return None;
        }
        let gate = self.0.read().unwrap_or_else(|e| e.into_inner()).clone()?;
        Some(gate.rules(p))
    }

    /// Whether `p` may read in the app `module` outside a command, as the `get` of a model of
    /// that app would let it. `Err` is why not. Anyone who is no agent may.
    pub(crate) fn may_read(&self, p: &Principal, module: &str) -> Result<(), NoRules> {
        match self.rules(p).transpose()? {
            Some(rules) if rules.verdict(module, Effect::Read) == Verdict::Refuse => {
                Err(NoRules::Refused(NOT_ALLOWED_HERE.into()))
            }
            _ => Ok(()),
        }
    }
}

/// Whether the rules are about `p`. The principal of an inbound data flow (`connector:<id>`) is of
/// the agent kind, so that a change that needs approval waits, but it is no one's agent: the
/// connection's own policy governs it.
fn governed_by_rules(p: &Principal) -> bool {
    p.kind == PrincipalKind::Agent
        && (!p.id.starts_with("connector:")
            || p.id.ends_with(AGENT_OF)
            || p.id.ends_with(ASSISTANT_OF))
}

impl Dispatcher {
    /// Ask `gate` about every call of an agent from now on; a second one replaces the first.
    pub fn set_agent_gate(&self, gate: Arc<dyn AgentGate>) {
        *self.agent_gate.0.write().unwrap_or_else(|e| e.into_inner()) = Some(gate);
    }

    pub(crate) fn agent_rules(&self, p: &Principal) -> Ruled {
        self.agent_gate.rules(p)
    }

    /// Whether command `id` exists for a person at the keyboard only (`person_only`).
    pub fn is_person_only(&self, id: &str) -> bool {
        self.persons
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(id)
    }

    /// Whether `p` may change anything in the app `module` outside a command: an upload of a file
    /// puts bytes into the instance with no command. `Err` is why not. Anyone who is no agent may.
    pub fn agent_may_change(&self, p: &Principal, model: &str) -> Result<(), String> {
        match self.agent_rules(p) {
            None => Ok(()),
            Some(Err(NoRules::Refused(why) | NoRules::Unread(why))) => Err(why),
            Some(Ok(rules)) => {
                let module = self.model_owner(model).unwrap_or_default();
                match rules.verdict(&module, Effect::Draft) {
                    Verdict::Refuse => Err(NOT_ALLOWED_HERE.into()),
                    Verdict::Apply | Verdict::Propose => Ok(()),
                }
            }
        }
    }

    /// What the call does, as far as the levels care. An `update` that names a governed field is
    /// the action that moves it (D48), and so a commit, as the assistant's own list counts it.
    fn effect_of_call(&self, c: &Registered, input: Option<&Value>) -> Effect {
        // The plan commands an agent reaches only read (deciding is a person's).
        if !c.writes || c.native {
            return Effect::Read;
        }
        let effect = effect_of(&c.id, c.needs_approval);
        if effect == Effect::Draft
            && c.id.strip_prefix(c.model) == Some(".update")
            && let Some(Value::Map(sent)) = input
            && self
                .model_def(c.model)
                .is_some_and(|d| d.governed_fields().iter().any(|g| sent.contains_key(*g)))
        {
            return Effect::Commit;
        }
        effect
    }

    /// Whether the call of an agent is to be run, proposed or refused.
    pub(crate) fn gate_call(
        &self,
        c: &Registered,
        rules: Result<Rules, NoRules>,
        input: &Value,
    ) -> Result<Verdict, CallError> {
        let refused = |why: &str| CallError::Handler(errors::coded(errors::code::DENIED, why));
        let rules = rules.map_err(|no| match no {
            NoRules::Refused(why) => refused(&why),
            NoRules::Unread(why) => CallError::Handler(why),
        })?;
        // The approvals inbox is no app: only the level of the instance holds for it.
        let module = if c.native { "" } else { c.module.as_str() };
        match rules.verdict(module, self.effect_of_call(c, Some(input))) {
            Verdict::Refuse => Err(refused(NOT_ALLOWED_HERE)),
            verdict => Ok(verdict),
        }
    }

    /// Whether an agent under `ruled` is shown `c` at all: a command it could only be refused is
    /// left out of the catalogues and the metadata, as one its groups do not allow is.
    pub(crate) fn agent_sees(&self, ruled: &Ruled, c: &Registered) -> bool {
        match ruled {
            None => true,
            Some(Err(_)) => false,
            Some(Ok(rules)) => {
                let module = if c.native { "" } else { c.module.as_str() };
                rules.verdict(module, self.effect_of_call(c, None)) != Verdict::Refuse
            }
        }
    }
}

/// Said to an agent for a call that the settings of the instance do not allow it.
pub const NOT_ALLOWED_HERE: &str = "the settings for AI agents on this instance do not allow an agent to do this. An administrator sets them in Customize, AI agents";
