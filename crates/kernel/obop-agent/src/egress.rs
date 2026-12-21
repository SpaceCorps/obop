//! The instance's data-flow policy, read before every call to the model (D110, audit PRV1).
//!
//! The connectors module keeps one record of what may leave the instance (`egress_policy`): a
//! master switch (`flows_enabled`) and an operator's list of hosts (`host_allowlist`). Every flow
//! that obop makes to a provider goes through that policy. The agent's calls to the model are such a
//! flow: the chat, the records the tools read and the tool results (masked, but personal data
//! stays in what the person typed and in the fields that are not personal data) leave for the
//! model's endpoint. So before each of them, the first of a turn and every later step too, the agent
//! reads the policy and does not call when:
//!
//! - the policy cannot be read (a storage error is not "nothing set": the call waits),
//! - `flows_enabled` is off, or
//! - the list of hosts is not empty and the endpoint's host is not on it (an endpoint that has no
//!   host to compare is not on it either).
//!
//! What is not applied to the agent yet, and DEPLOY.md says so: the flow log and the record of
//! processing (Art. 30), the `eu_only` rule, and the check that an agreement with the provider is on
//! record. `OBOP_AI=off` and the setting `ai.enabled` stay the agent's own switches.

use obop_connectors::model::InstancePolicy;
use obop_connectors::net::host_matches;
use obop_storage::Backend;

/// Said when the operator switched every data flow off.
pub const FLOWS_OFF: &str = "Data flows are switched off for this instance.";
/// Said when the policy could not be read: nothing was sent.
pub const UNREADABLE: &str = "Data flows could not be checked just now, so nothing was sent to the AI service. This is temporary: try again in a minute.";
/// Said when the operator's list of hosts does not name the model's endpoint.
pub const HOST_NOT_ALLOWED: &str =
    "The AI service's address is not on this instance's list of allowed hosts.";

/// Whether a call to the model's endpoint (`host`) may be made now. `Err` is the sentence for the
/// person; the call is not made.
pub fn check(backend: &dyn Backend, host: Option<&str>) -> Result<(), String> {
    let policy = InstancePolicy::try_load(backend).map_err(|e| {
        // The reason stays in the log: a person is not shown the storage's words.
        eprintln!("ai: the data-flow policy could not be read: {e}");
        UNREADABLE.to_string()
    })?;
    if !policy.flows_enabled {
        return Err(FLOWS_OFF.to_string());
    }
    if !policy.hosts.is_empty() {
        let listed = host.is_some_and(|h| policy.hosts.iter().any(|p| host_matches(h, p)));
        if !listed {
            return Err(HOST_NOT_ALLOWED.to_string());
        }
    }
    Ok(())
}
