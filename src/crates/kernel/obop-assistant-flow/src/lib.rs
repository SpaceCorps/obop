//! The calls of the in-app assistant to its model service, as a data flow of the instance (D54,
//! D110, D117).
//!
//! The assistant sends what a person writes, and what the commands it runs return, to the model
//! service that the server was started with. Nobody connects that service: there is no connection,
//! no credential in the records and no consent of its own, so the gate for connections (`Egress` in
//! `obop-connectors`) has nothing to ask about. This crate asks the questions of D54 that such a call
//! can meet, over the same records, in one place:
//!
//! - [`authorise`]: may a call leave now (the master switch, the list of hosts, the
//!   administrator's policy for the service, the agreement, an instance that is EU only);
//! - [`leaves`] and [`refused`]: the row of a turn in the data flow log, never with its content;
//! - [`register_row`]: the entry in the records of processing activities.

pub mod proxy;

use std::sync::Arc;

use obop_connector_core::model::{FLOW_LOG, InstancePolicy, provider_policy, try_provider_policy};
use obop_connector_core::util::{iso, now};
use obop_outbound::net::host_matches;
use obop_storage::{Backend, Fields};
use serde_json::{Map, Value as J, json};

/// The id of the model service in the connectors' catalogue. The `provider_policy` saved for it is
/// the administrator's word about it.
pub const PROVIDER: &str = "ai_model";
/// What the catalogue calls it.
pub const NAME: &str = "AI model service";

/// The model whose text goes to the service, in the log.
const MESSAGE: &str = "ai_message";

/// The model service this server is set to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Service {
    /// Where the calls go; `None` when the client has no host to name.
    pub host: Option<String>,
    /// Whoever runs the server says that the service keeps the data in the EU (`OBOP_AI_EU`).
    pub in_eu: bool,
    /// The assistant is switched on in this instance.
    pub on: bool,
}

/// Asks for the service now; `None` while the server is set to none.
pub type Source = Arc<dyn Fn() -> Option<Service> + Send + Sync>;

/// Why a call to the service may not leave now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The policies could not be read (D74): try again. The text is the store's, for the log.
    StoreBusy(String),
    /// The instance's master switch for data flows is off.
    FlowsOff,
    /// The operator's list of hosts does not name the service.
    HostNotAllowed,
    /// An administrator switched the service off.
    SwitchedOff,
    /// The instance requires an agreement, and the saved policy records none.
    NoAgreement,
    /// The instance is EU only, and nobody says that the service is in the EU.
    NotInEu,
}

/// The words of the data flow log and the checklist. The assistant has its own for a person.
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::StoreBusy(_) => "the policies could not be read, try again",
            Self::FlowsOff => "flows are switched off for this instance",
            Self::HostNotAllowed => {
                "the address of the AI service is not on the instance's list of allowed hosts"
            }
            Self::SwitchedOff => "an administrator switched the AI service off (provider policy)",
            Self::NoAgreement => {
                "no agreement with the AI service is recorded for personal data (provider policy)"
            }
            Self::NotInEu => {
                "the instance only allows services with an EU adequacy basis; the AI service is not marked as one"
            }
        })
    }
}

/// May a call to the service leave now? Every answer is read from the store now, and a store that
/// cannot be read is [`Refusal::StoreBusy`], never a yes.
///
/// While no policy is saved for the service the call is allowed without a recorded agreement, as it
/// was before there was one to save: whoever runs the server chose the service, and the checklist
/// says that the agreement is missing. A saved policy holds in full.
pub fn authorise(b: &dyn Backend, s: &Service) -> Result<(), Refusal> {
    let inst = InstancePolicy::try_load(b).map_err(Refusal::StoreBusy)?;
    if !inst.flows_enabled {
        return Err(Refusal::FlowsOff);
    }
    let listed = |h: &String| inst.hosts.iter().any(|p| host_matches(h, p));
    if !inst.hosts.is_empty() && !s.host.as_ref().is_some_and(listed) {
        return Err(Refusal::HostNotAllowed);
    }
    if let Some(own) = try_provider_policy(b, PROVIDER).map_err(Refusal::StoreBusy)? {
        if !own.enabled {
            return Err(Refusal::SwitchedOff);
        }
        if inst.require_dpa && !own.dpa_recorded {
            return Err(Refusal::NoAgreement);
        }
    }
    if inst.eu_only && !s.in_eu {
        return Err(Refusal::NotInEu);
    }
    Ok(())
}

/// What a turn has sent to the service so far. Never the content.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sent {
    /// `message`, `history` and the commands whose results went.
    pub what: Vec<String>,
    /// How many results of commands went.
    pub results: usize,
    /// SHA-256 of the messages as they were sent.
    pub hash: String,
}

/// Write down that a call of a turn of `who` leaves now, with all that the turn has sent by it.
/// A turn is one row: `row` is `None` for its first call and the id this gave for a later one. An
/// error means that nothing was written, and then the call must not be made (D74).
pub fn leaves(
    b: &dyn Backend,
    who: &str,
    row: Option<&str>,
    sent: &Sent,
) -> Result<String, String> {
    // What a person writes goes as it is; the personal fields of a result are masked (D40).
    let mode = match sent.results {
        0 => "allow=1".to_string(),
        n => format!("allow=1;mask={n}"),
    };
    let what = json!({
        "record_count": 1 + sent.results, "fields_sent": sent.what.join(","),
        "masking_mode": mode, "payload_hash": sent.hash,
    });
    let what = what.as_object().expect("an object");
    match row {
        Some(id) => {
            b.update(FLOW_LOG, id, what)?;
            Ok(id.to_string())
        }
        None => {
            let (id, mut f) = new_row(who, "released", "");
            f.extend(what.clone());
            b.insert(FLOW_LOG, &id, &f)?;
            Ok(id)
        }
    }
}

/// Write down that a call for `who` did not go, and why.
pub fn refused(b: &dyn Backend, who: &str, why: &Refusal) -> Result<(), String> {
    let (id, f) = new_row(who, "refused", &why.to_string());
    b.insert(FLOW_LOG, &id, &f)
}

fn new_row(who: &str, outcome: &str, reason: &str) -> (String, Fields) {
    let f = json!({
        "owner_user": who, "at": iso(now()), "direction": "outbound", "model": MESSAGE,
        "record_count": 0, "fields_sent": "", "fields_denied": "", "masking_mode": "",
        "payload_hash": "", "outcome": outcome, "reason": reason,
    });
    (
        uuid::Uuid::now_v7().to_string(),
        f.as_object().expect("an object").clone(),
    )
}

/// The assistant's row in the records of processing activities. It has the columns of a connection
/// (`register.rs` of `obop-connectors`) and no `connection`. `legal_name`, `country` and `purpose`
/// are the catalogue's.
pub fn register_row(
    b: &dyn Backend,
    s: &Service,
    legal_name: &str,
    country: &str,
    purpose: &str,
) -> Map<String, J> {
    let own = provider_policy(b, PROVIDER);
    let recorded = own.as_ref().is_some_and(|o| o.dpa_recorded);
    let runs = s.on && authorise(b, s).is_ok();
    let basis = own.map(|o| o.legal_basis).filter(|l| !l.is_empty());
    let recipient = match &s.host {
        Some(h) => format!("{legal_name} ({h})"),
        None => legal_name.to_string(),
    };
    let f = json!({
        "id": PROVIDER,
        "name": "AI assistant",
        "state": if runs { "connected" } else { "paused" },
        "owner_scope": "instance",
        "owner_user": "",
        "provider": PROVIDER,
        "recipient": recipient,
        "recipient_country": country,
        "purpose": purpose,
        "legal_basis": basis.unwrap_or_else(|| "not recorded".into()),
        "consent_recorded_at": "",
        "data_subjects": "the people who use the assistant, and people in the records it reads for them",
        "personal_data_categories": "ai_message: what a person writes and the earlier messages of the chat (internal, allow) | results of the commands the assistant runs: personal fields (mask), sensitive and secret fields (deny)",
        "transfer_basis": if s.in_eu {
            "EU or adequate country, as whoever runs the server states"
        } else {
            "not established: verify with the recipient"
        },
        "agreement_recorded": if recorded { "yes" } else { "no" },
        "retention_days": InstancePolicy::load(b).default_retention_days.to_string(),
        "safeguards": "the policies asked before every call; no more than the person may see; personal fields of records masked, sensitive and secret ones withheld; every turn logged without its content; WARNING: what a person writes goes as it is",
    });
    f.as_object().expect("an object").clone()
}

/// Whether an administrator recorded an agreement with the service. For a display only.
pub fn agreement_recorded(b: &dyn Backend) -> bool {
    provider_policy(b, PROVIDER).is_some_and(|p| p.dpa_recorded)
}
