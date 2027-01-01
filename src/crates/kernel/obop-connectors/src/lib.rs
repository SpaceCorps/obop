//! Connectors: the compliant way data enters and leaves an instance (D54).
//!
//! This crate is the framework-neutral core. It knows nothing about HTTP servers or screens:
//!
//! - [`egress`]: the gate every outbound flow passes (legal basis, consent, minimisation,
//!   treatment by data class, caps, flow log).
//! - [`ingress`]: the matching gate for inbound records, written through the governed commands.
//! - [`policy`]: the per-field decision table.
//! - [`net`]: the one hardened outbound HTTP client (SSRF guard, pinned DNS, no redirects).
//! - [`webhook`]: signatures, replay protection.
//! - [`oauth`]: the authorization code flow with PKCE, and the client credentials grant.
//! - [`app_only`]: an application that signs in as itself to one pinned tenant (D101, N2).
//! - [`pull`]: paged and delta reads of a provider, with a checkpoint that resumes (D101, N3).
//! - [`fetch`]: byte fetch for photos and media, kept in the blob store (D101, N4).
//! - [`secretbox`]: sealing secrets at rest.
//! - [`catalog`]: the provider catalogue, with honest maturity.
//! - [`assistant`]: the in-app assistant, which has no connection, as a flow of the instance.
//! - [`runtime`]: the pieces wired together over the dispatcher and the store.
//!
//! It provides technical controls that support GDPR compliance. It is not legal advice and it is
//! not a certification: the controller still decides purposes and legal bases, concludes the
//! agreements with recipients and carries the accountability (see docs/CONNECTORS.md).

pub mod app_only;
pub mod catalog;
pub mod checklist;
pub mod drive;
pub mod egress;
pub mod fetch;
pub mod ingress;
/// The in-app assistant, which has no connection, as a flow of the instance (D117).
pub use obop_assistant_flow as assistant;
pub use obop_connector_core::{model, oauth, policy, queue, secretbox, util, webhook};
pub use obop_outbound::net;
pub mod personal;
pub mod pull;
pub mod register;
pub mod runtime;
pub mod session;

pub use catalog::{Engine, Maturity, Provider};
pub use egress::{Egress, Refusal};
pub use policy::{Policy, Treatment};
pub use runtime::{Config, Runtime};
pub use secretbox::SecretBox;
