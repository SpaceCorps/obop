//! What an agent may do with a command (D110, D124). The autonomy levels are one rule for the
//! assistant in the app and for agents outside it (tokens and connected apps), and this is that rule,
//! as pure values: the settings are read elsewhere (`obop-agent`), the rule is applied by the one
//! dispatcher (`obop-commands`).
//!
//! The four levels are **not** strictly ordered: level 1 ("Read and draft") applies an edit at once,
//! level 2 ("Assistant") proposes it. A cap per app is therefore never the smaller number but the
//! stricter answer for each kind of action ([`Verdict::meet`]).

use std::collections::{BTreeMap, BTreeSet};

/// The highest level, "Full".
pub const FULL: u8 = 3;

/// What a command does to the business, as far as the levels care.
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
    if matches!(
        id,
        "personal_google.gmail_search"
            | "personal_google.gmail_read"
            | "personal_google.calendar_events"
    ) {
        return Effect::Read;
    }
    let cmd = id.split_once('.').map_or("", |(_, c)| c);
    match cmd {
        "get" | "list" | "search" | "history" => Effect::Read,
        "create" | "update" | "bulk_create" | "bulk_upsert" if !needs_approval => Effect::Draft,
        _ => Effect::Commit,
    }
}

/// What happens to one call. The order is the order of strictness: `Apply < Propose < Refuse`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    /// The call runs (a command that needs approval still waits for a person, as for any agent).
    Apply,
    /// The call is stored as a proposal that a person approves or rejects.
    Propose,
    /// The call is refused.
    Refuse,
}

impl Verdict {
    /// The stricter of two answers.
    pub fn meet(self, other: Verdict) -> Verdict {
        self.max(other)
    }
}

/// What the level does with a call of the effect. A number above [`FULL`] is read as "Read only":
/// no stored value gets past the check that reads it, and if one did it may change nothing.
pub fn verdict(level: u8, effect: Effect) -> Verdict {
    use Effect::{Commit, Draft, Read};
    use Verdict::{Apply, Propose, Refuse};
    match (level, effect) {
        (_, Read) => Apply,
        (1, Draft) => Apply,
        (1, Commit) => Refuse,
        (2, Draft | Commit) => Propose,
        (FULL, Draft) => Apply,
        (FULL, Commit) => Propose,
        _ => Refuse,
    }
}

/// The rules that hold for one agent, as the settings stand now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    /// The level of the whole instance for this kind of agent: the slider for the assistant in the
    /// app, the level of external agents for a token. `None`: nothing is added to what the agent's
    /// own groups and the command's approval say ("as each token allows").
    pub level: Option<u8>,
    /// A lower level for one app (module id). It can only restrict: [`FULL`] adds nothing, also
    /// where there is no level for the whole instance.
    pub app_levels: BTreeMap<String, u8>,
    /// The apps no agent reaches.
    pub apps_off: BTreeSet<String>,
}

impl Rules {
    /// Only a level for the whole instance.
    pub fn at(level: u8) -> Self {
        Self {
            level: Some(level),
            ..Self::default()
        }
    }

    /// What happens to a call of `effect` on a command of the app `module`. An empty `module`
    /// (the commands of the approvals inbox) has no app: only the instance's level holds.
    pub fn verdict(&self, module: &str, effect: Effect) -> Verdict {
        if self.apps_off.contains(module) {
            return Verdict::Refuse;
        }
        let base = self.level.map_or(Verdict::Apply, |l| verdict(l, effect));
        self.app_levels
            .get(module)
            .filter(|&&l| l != FULL)
            .map_or(base, |&l| base.meet(verdict(l, effect)))
    }

    /// Whether some app is held tighter than the instance.
    pub fn restricts_apps(&self) -> bool {
        !self.apps_off.is_empty() || self.app_levels.values().any(|&l| l != FULL)
    }
}

/// Whether a person who holds the groups `held` may use AI, the assistant in the app and agents of
/// their own outside it. `allowed` is the stored list: `None` means everyone; a list means those who
/// hold one of its groups, and an administrator (`admin`) always may, so that nobody locks every
/// administrator out. An empty list means administrators only.
pub fn may_use<'a>(
    held: impl IntoIterator<Item = &'a str>,
    admin: &str,
    allowed: Option<&[String]>,
) -> bool {
    let Some(allowed) = allowed else {
        return true;
    };
    held.into_iter()
        .any(|g| g == admin || allowed.iter().any(|a| a == g))
}
