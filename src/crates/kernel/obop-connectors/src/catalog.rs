//! The provider catalogue shipped in the binary.
//!
//! Every entry says how much of it exists: `working` (implemented and tested end to end against a
//! local counterpart), `generic_adapter` (a generic engine configured for the service; tested
//! against a local counterpart, not against the service itself) or `definition_only` (metadata,
//! setup instructions and sub-processor facts, nothing runs). Facts about a vendor that were not
//! checked are marked "verify with the provider" instead of being asserted.

use obop_types::DataClass;
use serde_json::{Value as J, json};

use crate::session::{Classifier, Flow, HostPin, SessionPurpose};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maturity {
    Working,
    GenericAdapter,
    DefinitionOnly,
}

impl Maturity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::GenericAdapter => "generic_adapter",
            Self::DefinitionOnly => "definition_only",
        }
    }
}

/// The generic engine behind a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    WebhookOut,
    WebhookIn,
    RestPull,
    CsvExport,
    /// The instance reads on demand through a connected account (a Drive browser): nothing is
    /// pushed or pulled on a schedule, and no record of obop leaves.
    Browse,
    /// Outbound mail through the provider's API: the `mail` module sends one message at a time
    /// through the connection; no record is sent on events (docs/spec/mail.md).
    Mail,
    /// A provider that a build contributes (D101): the instance runs no engine of its own for
    /// it. The build's native module opens a session (`Runtime::session`) and makes the calls.
    Native,
    /// A place for uploaded files (D113): the `files` module keeps them there when an administrator
    /// chooses it. No record is sent on events.
    Storage,
    /// The in-app assistant asks it (D110, D117). The server's settings name the service, so there
    /// is nothing to connect.
    Assistant,
    /// Nothing runs.
    None,
}

impl Engine {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WebhookOut => "webhook_out",
            Self::WebhookIn => "webhook_in",
            Self::RestPull => "rest_pull",
            Self::CsvExport => "csv_export",
            Self::Browse => "browse",
            Self::Mail => "mail",
            Self::Native => "native",
            Self::Storage => "storage",
            Self::Assistant => "assistant",
            Self::None => "none",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        [
            Self::WebhookOut,
            Self::WebhookIn,
            Self::RestPull,
            Self::CsvExport,
            Self::Browse,
            Self::Mail,
            Self::Native,
            Self::Storage,
            Self::Assistant,
            Self::None,
        ]
        .into_iter()
        .find(|e| e.as_str() == s)
    }

    /// Does this engine reach another service through the connectors? What only answers one (a
    /// webhook receiver) or makes a file here goes on where an instance may not call out (D117),
    /// and so does the assistant: a free trial may ask its model.
    pub fn calls_out(self) -> bool {
        !matches!(
            self,
            Self::WebhookIn | Self::CsvExport | Self::Assistant | Self::None
        )
    }
}

#[derive(Debug, Clone)]
pub struct ConfigField {
    pub key: &'static str,
    pub label: &'static str,
    /// Goes into the sealed credentials, never into the readable config.
    pub secret: bool,
    pub required: bool,
    pub help: &'static str,
}

#[derive(Debug, Clone)]
pub struct OAuthDef {
    pub auth_url: &'static str,
    pub token_url: &'static str,
    pub scopes: &'static str,
    /// Further query parameters of the authorization request (Google needs `access_type=offline`
    /// and `prompt=consent` to hand out a refresh token).
    pub extra: &'static [(&'static str, &'static str)],
}

/// How a provider with `auth_kind` `oauth2_app` signs the application in (D101, N2): the client
/// credentials grant against one tenant. The token address is `{authority}/{tenant}/oauth2/v2.0/token`,
/// where the tenant is the GUID of the connection's `tenant_id` setting and nothing else.
#[derive(Debug, Clone)]
pub struct AppOnlyDef {
    /// The sign-in service, `https://host` with no path. Its host must be one of the provider's
    /// `allowed_hosts`, and it is the only host a token request may reach.
    pub authority: &'static str,
    /// The scope asked for (Microsoft Graph: `https://graph.microsoft.com/.default`).
    pub scope: &'static str,
}

#[derive(Debug, Clone)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub maturity: Maturity,
    pub engine: Engine,
    /// api_key | bearer_token | basic | oauth2 | webhook_in | webhook_out | none
    pub auth_kind: &'static str,
    /// inbound | outbound | both
    pub direction: &'static str,
    /// The classes this provider may receive at most.
    pub max_classes: Vec<DataClass>,
    pub purpose: &'static str,
    pub description: &'static str,
    pub legal_name: &'static str,
    pub country: &'static str,
    pub dpa_url: &'static str,
    /// yes | no | verify
    pub eu_adequate: &'static str,
    pub verify_note: &'static str,
    /// Hosts the provider talks to; empty means the connection names its own.
    pub allowed_hosts: Vec<&'static str>,
    pub config: Vec<ConfigField>,
    pub setup: &'static str,
    /// standard | github | stripe | header, for inbound webhooks.
    pub webhook_scheme: &'static str,
    /// The header that carries `api_key` when the connection names none; empty means `Authorization: Bearer`.
    pub api_key_header: &'static str,
    /// json | form | slack | docuseal, how an outbound record is encoded.
    pub body_format: &'static str,
    pub oauth: Option<OAuthDef>,
    /// What a native provider may be used for (D101). Empty for every provider of the catalogue
    /// below: a core engine knows its own purpose.
    pub sessions: Vec<SessionPurpose>,
    /// For a native provider whose host depends on the connection (a tenant's own address): the
    /// one setting that names it, and the domains it must end in.
    pub pinned_host: Option<HostPin>,
    /// The provider's own reading of an answer (D101), asked before the standard one.
    pub classifier: Option<Classifier>,
    /// How the application signs in, for a provider whose `auth_kind` is `oauth2_app` (D101, N2).
    pub app_only: Option<AppOnlyDef>,
}

impl Provider {
    pub fn allows_class(&self, c: DataClass) -> bool {
        c != DataClass::Secret && self.max_classes.contains(&c)
    }

    pub fn config_json(&self) -> J {
        J::Array(
            self.config
                .iter()
                .map(|c| {
                    json!({"key": c.key, "label": c.label, "secret": c.secret,
                           "required": c.required, "help": c.help})
                })
                .collect(),
        )
    }

    pub fn max_classes_csv(&self) -> String {
        self.max_classes
            .iter()
            .map(|c| c.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn can_send(&self) -> bool {
        matches!(self.direction, "outbound" | "both")
    }

    pub fn can_receive(&self) -> bool {
        matches!(self.direction, "inbound" | "both")
    }

    /// A provider that a build contributes (D101), with nothing declared yet: the build sets the
    /// rest of the fields. It runs no engine of the catalogue (`Engine::Native`), receives only
    /// the data classes it names in `max_classes` (none by default: the build must say), and
    /// reaches the exact hosts in `allowed_hosts` and nothing else. `maturity` starts at
    /// `GenericAdapter`: a build that has tested the provider against a counterpart says
    /// `Working`. [`validate_contributed`] refuses it until the fields are consistent.
    pub fn native(id: &'static str, name: &'static str, allowed_hosts: Vec<&'static str>) -> Self {
        Self {
            id,
            name,
            maturity: Maturity::GenericAdapter,
            engine: Engine::Native,
            max_classes: vec![],
            allowed_hosts,
            ..base()
        }
    }

    /// The classes the sessions of this provider may carry, without duplicates, in class order.
    pub fn session_classes(&self) -> Vec<DataClass> {
        let mut c: Vec<DataClass> = self
            .sessions
            .iter()
            .flat_map(|s| s.classes.iter().copied())
            .collect();
        c.sort();
        c.dedup();
        c
    }

    pub fn session_purpose(&self, id: &str) -> Option<&SessionPurpose> {
        self.sessions.iter().find(|s| s.id == id)
    }
}

/// Why a provider that a build contributes is not accepted. Every message names the provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contributed(pub String);

impl std::fmt::Display for Contributed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// An exact, lower-case host name that is not an address.
pub(crate) fn exact_host(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.contains('.')
        && !h.starts_with(['.', '-'])
        && !h.ends_with(['.', '-'])
        && !h.contains("..")
        && h.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        // A literal address is not a name a provider can pin: the net client judges names.
        && h.parse::<std::net::IpAddr>().is_err()
}

fn contributed_id(id: &str) -> bool {
    let b = id.as_bytes();
    (2..=40).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// The rules for a provider that a build contributes (D101). Each is checked again where it
/// matters (at the gate, at the client):
///
/// - the id is new (`core` lists the ids already taken) and has the form `[a-z][a-z0-9_]{1,39}`;
/// - the engine is `Native`: a build cannot borrow a core engine for its own provider;
/// - the hosts are exact lower-case names (no wildcard, no address): where a credential may go is
///   a list a person read, not a pattern. A provider with no host of its own names a [`HostPin`]
///   instead; one with neither is refused;
/// - `max_classes` never holds `secret`, and every class a session purpose names is in it (a
///   purpose that could never pass the gate is a mistake to see at start-up, not at the first
///   call);
/// - at least one session purpose, each with a new id of the form `[a-z][a-z0-9._-]{1,63}`, and an
///   outbound purpose carries no personal data and no class above `none` (D101, Decision 4).
pub fn validate_contributed(p: &Provider, core: &[&str]) -> Result<(), Contributed> {
    let bad = |why: &str| Err(Contributed(format!("provider {}: {why}", p.id)));
    if !contributed_id(p.id) {
        return bad(
            "the id must be 2 to 40 characters of a to z, 0 to 9 and _, starting with a letter",
        );
    }
    if core.contains(&p.id) {
        return bad("the id is taken by another provider");
    }
    if p.engine != Engine::Native {
        return bad("a contributed provider has the engine `native`");
    }
    if p.name.trim().is_empty() {
        return bad("it has no name");
    }
    if p.allowed_hosts.iter().any(|h| !exact_host(h)) {
        return bad("hosts are exact lower-case names (no wildcard, no address)");
    }
    match &p.pinned_host {
        None if p.allowed_hosts.is_empty() => {
            return bad("it names no host and pins none: a credential would have nowhere to go");
        }
        Some(pin)
            if pin.config_key.is_empty()
                || pin.suffixes.is_empty()
                || pin.suffixes.iter().any(|s| !exact_host(s)) =>
        {
            return bad("a host pin names a setting and the exact domains the host must end in");
        }
        _ => {}
    }
    if p.auth_kind == "oauth2_app" {
        let Some(def) = &p.app_only else {
            return bad("`oauth2_app` needs the sign-in service of the application (`app_only`)");
        };
        let host = url::Url::parse(def.authority)
            .ok()
            .filter(|u| u.scheme() == "https" && u.path() == "/" && !def.authority.ends_with("//"))
            .and_then(|u| u.host_str().map(String::from));
        if !host
            .as_deref()
            .is_some_and(|h| exact_host(h) && p.allowed_hosts.contains(&h))
        {
            return bad(
                "the sign-in service is an https address with no path, on one of the provider's exact hosts",
            );
        }
        if def.scope.trim().is_empty() || def.scope.contains(char::is_control) {
            return bad("the sign-in scope is empty or not text");
        }
        let has =
            |key: &str, secret: bool| p.config.iter().any(|f| f.key == key && f.secret == secret);
        if !(has("tenant_id", false) && has("client_id", false) && has("client_secret", true)) {
            return bad(
                "an app-only provider has the settings tenant_id and client_id and the secret client_secret",
            );
        }
    } else if p.app_only.is_some() {
        return bad("a sign-in service of the application needs the auth kind `oauth2_app`");
    }
    if p.max_classes.contains(&DataClass::Secret) {
        return bad("`secret` is never a class a provider may receive");
    }
    if !matches!(p.eu_adequate, "yes" | "no" | "verify") {
        return bad("eu_adequate is yes, no or verify");
    }
    if !matches!(p.direction, "inbound" | "outbound" | "both") {
        return bad("direction is inbound, outbound or both");
    }
    if p.sessions.is_empty() {
        return bad("it declares no session purpose, so nothing could ever run");
    }
    let mut seen: Vec<&str> = Vec::new();
    for s in &p.sessions {
        let sid = s.id.as_bytes();
        let id_ok = (2..=64).contains(&sid.len())
            && sid[0].is_ascii_lowercase()
            && sid
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(c));
        if !id_ok {
            return bad("a session purpose id is 2 to 64 characters of a to z, 0 to 9, . _ -");
        }
        if seen.contains(&s.id) {
            return bad("two session purposes share an id");
        }
        seen.push(s.id);
        if s.description.trim().chars().count() < 10 {
            return bad("a session purpose says in words what it is for (10 characters or more)");
        }
        if s.classes.is_empty() {
            return bad(
                "a session purpose names the data classes it may carry (`none` if no data of a person)",
            );
        }
        if s.classes.contains(&DataClass::Secret) {
            return bad("`secret` is never a class a session may carry");
        }
        if let Some(c) = s.classes.iter().find(|c| !p.max_classes.contains(c)) {
            return bad(&format!(
                "a session purpose carries class {c}, which the provider's maximum does not allow"
            ));
        }
        if s.flow == Flow::Outbound
            && (s.personal_data || s.classes.iter().any(|c| *c != DataClass::None))
        {
            return bad(
                "an outbound session carries no personal data and no class above `none` yet",
            );
        }
        let direction_ok = match s.flow {
            Flow::Inbound => p.can_receive(),
            Flow::Outbound => p.can_send(),
        };
        if !direction_ok {
            return bad(
                "a session purpose runs in a direction the provider's direction does not allow",
            );
        }
    }
    Ok(())
}

/// The core catalogue and the providers of a build as one list, or the first reason a provider of
/// the build is refused. Core providers come first and keep their order; a build's follow in the
/// order the build gave them.
pub fn with_contributed(extra: Vec<Provider>) -> Result<Vec<Provider>, Contributed> {
    let mut all = providers();
    for p in extra {
        let taken: Vec<&str> = all.iter().map(|x| x.id).collect();
        validate_contributed(&p, &taken)?;
        all.push(p);
    }
    Ok(all)
}

const NOT_VERIFIED: &str = "verify with the provider";
const LINKS_NOTE: &str = "Links and entity names are starting points, not legal advice: confirm the current data processing agreement and the contracting entity with the provider before you rely on them.";

use DataClass::{Financial, Internal, None as NoClass, PublicDirectory};

fn all_but_secret() -> Vec<DataClass> {
    vec![
        NoClass,
        PublicDirectory,
        Internal,
        DataClass::ConfidentialHr,
        DataClass::SpecialCategory,
        Financial,
    ]
}

fn f(
    key: &'static str,
    label: &'static str,
    secret: bool,
    required: bool,
    help: &'static str,
) -> ConfigField {
    ConfigField {
        key,
        label,
        secret,
        required,
        help,
    }
}

#[allow(clippy::too_many_arguments)]
fn base() -> Provider {
    Provider {
        id: "",
        name: "",
        category: "generic",
        maturity: Maturity::DefinitionOnly,
        engine: Engine::None,
        auth_kind: "none",
        direction: "outbound",
        max_classes: vec![NoClass, PublicDirectory, Internal],
        purpose: "",
        description: "",
        legal_name: NOT_VERIFIED,
        country: NOT_VERIFIED,
        dpa_url: "",
        eu_adequate: "verify",
        verify_note: LINKS_NOTE,
        allowed_hosts: vec![],
        config: vec![],
        setup: "",
        webhook_scheme: "standard",
        api_key_header: "",
        body_format: "json",
        oauth: None,
        sessions: vec![],
        pinned_host: None,
        classifier: None,
        app_only: None,
    }
}

/// Every provider, in the order the catalogue shows them.
pub fn providers() -> Vec<Provider> {
    let recipient = "The recipient you configure. You are the controller; they are your processor or a recipient, and the agreement with them is yours to record.";
    vec![
        Provider {
            id: "webhook_out",
            name: "Webhook (send)",
            category: "generic",
            maturity: Maturity::Working,
            engine: Engine::WebhookOut,
            auth_kind: "webhook_out",
            direction: "outbound",
            max_classes: all_but_secret(),
            purpose: "Send selected, minimised records to an HTTPS endpoint you operate or contract with, when the events you choose happen.",
            description: "Posts a signed JSON document (Standard Webhooks signature) per event or per manual send. Only the fields on the allowlist leave, and each one is treated by its data class.",
            legal_name: recipient,
            country: "Set by you: the country of the recipient",
            eu_adequate: "verify",
            config: vec![
                f(
                    "url",
                    "Endpoint URL",
                    false,
                    true,
                    "An https:// address. Plain http is refused.",
                ),
                f(
                    "signing_secret",
                    "Signing secret",
                    true,
                    true,
                    "Shared with the receiver so it can verify each delivery. At least 16 characters. It is stored encrypted and never shown again.",
                ),
                f(
                    "events",
                    "Events",
                    false,
                    false,
                    "Command ids that trigger a delivery, comma separated, for example lead.mark_won. Empty means you send by hand.",
                ),
            ],
            setup: "1. Create an endpoint at the receiver and note its URL. 2. Choose a signing secret and give it to the receiver. 3. Pick the fields to send and review the privacy preview. 4. Record the legal basis and the agreement with the receiver. 5. Test, then connect.",
            ..base()
        },
        Provider {
            id: "webhook_in",
            name: "Webhook (receive)",
            category: "generic",
            maturity: Maturity::Working,
            engine: Engine::WebhookIn,
            auth_kind: "webhook_in",
            direction: "inbound",
            max_classes: all_but_secret(),
            purpose: "Receive events from a system you operate or contract with and turn them into records of one model.",
            description: "Accepts signed POSTs at a per-connection URL. The signature, the timestamp and the event id are checked before anything is read; the payload is mapped to the fields on the allowlist and created through the same governed commands as any other write.",
            legal_name: recipient,
            country: "Set by you: the country of the sender",
            config: vec![
                f(
                    "signing_secret",
                    "Signing secret",
                    true,
                    true,
                    "The sender signs each request with it. At least 16 characters. Stored encrypted, never shown again.",
                ),
                f(
                    "target_model",
                    "Target model",
                    false,
                    true,
                    "The model that receives records, for example lead.",
                ),
                f(
                    "mapping",
                    "Field mapping",
                    false,
                    false,
                    "JSON object: payload path to field, for example {\"data.title\": \"title\"}. Empty maps matching names.",
                ),
            ],
            setup: "1. Choose a signing secret. 2. Create the connection; its address is shown on the connection. 3. Configure the sender to POST there and sign with the secret (Standard Webhooks headers). 4. Review the mapping and the allowlist, then connect.",
            ..base()
        },
        Provider {
            id: "rest_api_pull",
            name: "REST API (pull)",
            category: "generic",
            maturity: Maturity::Working,
            engine: Engine::RestPull,
            auth_kind: "api_key",
            direction: "inbound",
            max_classes: all_but_secret(),
            purpose: "Periodically read records from a JSON API into one model.",
            description: "Fetches a JSON document over https, finds the list of records, maps each to model fields and creates or updates records through the governed commands. Records are matched again on later runs by an external id.",
            legal_name: recipient,
            country: "Set by you: the country of the API operator",
            config: vec![
                f(
                    "url",
                    "API URL",
                    false,
                    true,
                    "An https:// address that answers JSON.",
                ),
                f(
                    "api_key",
                    "API key or token",
                    true,
                    false,
                    "Sent in the header named below. Stored encrypted, never shown again.",
                ),
                f(
                    "header_name",
                    "Header name",
                    false,
                    false,
                    "Defaults to Authorization with the Bearer scheme.",
                ),
                f(
                    "target_model",
                    "Target model",
                    false,
                    true,
                    "The model that receives records.",
                ),
                f(
                    "records_path",
                    "Records path",
                    false,
                    false,
                    "Dotted path to the list inside the document, for example data.items. Empty means the document is the list.",
                ),
                f(
                    "mapping",
                    "Field mapping",
                    false,
                    false,
                    "JSON object: payload path to field.",
                ),
                f(
                    "external_id_key",
                    "External id key",
                    false,
                    false,
                    "Payload key that identifies a record, so the next run updates it instead of adding it again.",
                ),
                f(
                    "interval_minutes",
                    "Interval (minutes)",
                    false,
                    false,
                    "0 or empty means you pull by hand.",
                ),
            ],
            setup: "1. Create an API key with read access at the other system. 2. Enter its URL and key. 3. Map the payload to fields and set an external id. 4. Record the legal basis, test, connect and run once by hand.",
            ..base()
        },
        Provider {
            id: "csv_export",
            name: "CSV export",
            category: "generic",
            maturity: Maturity::Working,
            engine: Engine::CsvExport,
            auth_kind: "none",
            direction: "outbound",
            max_classes: all_but_secret(),
            purpose: "Produce a CSV file of selected fields for the person who downloads it.",
            description: "Writes the fields on the allowlist through the same policy as every other flow (pseudonyms instead of personal data by default) and hands the file to the person who asked. Nothing is sent to a third party by obop; what happens to the file afterwards is the recipient's responsibility.",
            legal_name: "The person who downloads the file, then whoever they pass it to.",
            country: "Set by you",
            eu_adequate: "verify",
            config: vec![f(
                "filename",
                "File name",
                false,
                false,
                "Defaults to the model name.",
            )],
            setup: "1. Pick the model and fields. 2. Review the privacy preview: this is what the file will contain. 3. Record the purpose, connect and download.",
            ..base()
        },
        Provider {
            id: "slack_webhook",
            name: "Slack (incoming webhook)",
            category: "messaging",
            maturity: Maturity::GenericAdapter,
            engine: Engine::WebhookOut,
            auth_kind: "webhook_out",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Post a short text notification to a Slack channel when an event happens.",
            description: "Uses Slack's incoming webhook: a text message listing the allowed fields. Not tested against Slack itself; the generic webhook engine is tested against a local receiver.",
            legal_name: "Slack Technologies, an entity of Salesforce (confirm the contracting entity of your workspace)",
            country: NOT_VERIFIED,
            dpa_url: "",
            eu_adequate: "verify",
            allowed_hosts: vec!["hooks.slack.com"],
            body_format: "slack",
            config: vec![
                f(
                    "url",
                    "Incoming webhook URL",
                    true,
                    true,
                    "Starts with https://hooks.slack.com/services/. The URL itself is the secret, so it is stored encrypted.",
                ),
                f(
                    "events",
                    "Events",
                    false,
                    false,
                    "Command ids that post a message, comma separated.",
                ),
            ],
            setup: "1. In Slack create an app with an incoming webhook for one channel. 2. Paste the webhook URL. 3. Choose events and the few fields a notification needs; personal data is pseudonymised unless you change that. 4. Record the agreement with Slack, test, connect.",
            ..base()
        },
        Provider {
            id: "stripe",
            name: "Stripe",
            category: "payments",
            maturity: Maturity::GenericAdapter,
            engine: Engine::WebhookOut,
            auth_kind: "api_key",
            direction: "both",
            max_classes: vec![NoClass, PublicDirectory, Internal, Financial],
            purpose: "Create a Stripe customer from a minimised contact record, receive Stripe events, and take card payments for the web shop through Stripe Checkout.",
            description: "Outbound: a form-encoded POST to the Stripe API with a restricted API key (customer name and email only if your policy allows them in clear). Inbound: events signed with the Stripe webhook secret. The web shop (eCommerce) uses this connection, when it is connected and owned by the instance, to create Checkout Sessions and refunds with the same key and to verify the payment webhook at /hooks/pay/stripe with the signing secret; it sends Stripe only the order total and number, no customer data. Not tested against Stripe itself; the encodings, the signature scheme and the Checkout flow are tested against a local stand-in.",
            legal_name: "Stripe Payments Europe, Ltd. for customers in the EEA (confirm for your account)",
            country: "Ireland (confirm for your account)",
            dpa_url: "https://stripe.com/legal/dpa",
            eu_adequate: "verify",
            allowed_hosts: vec!["api.stripe.com"],
            webhook_scheme: "stripe",
            body_format: "form",
            config: vec![
                f(
                    "url",
                    "API URL",
                    false,
                    true,
                    "For customers: https://api.stripe.com/v1/customers (the shop's card payments use the key and the signing secret, not this URL)",
                ),
                f(
                    "api_key",
                    "Restricted API key",
                    true,
                    true,
                    "A restricted key. For customers it needs write access to customers; for the web shop it needs write access to Checkout Sessions and Refunds. Stored encrypted, never shown again.",
                ),
                f(
                    "signing_secret",
                    "Webhook signing secret",
                    true,
                    false,
                    "From the Stripe dashboard, for inbound events. For the web shop add a webhook endpoint https://YOUR-SHOP/hooks/pay/stripe with the events checkout.session.completed, checkout.session.async_payment_succeeded, checkout.session.async_payment_failed and checkout.session.expired.",
                ),
                f(
                    "events",
                    "Events",
                    false,
                    false,
                    "Command ids that create or update a Stripe customer.",
                ),
                f(
                    "target_model",
                    "Model for inbound events",
                    false,
                    false,
                    "The model that receives Stripe events. Leave empty to only send.",
                ),
                f(
                    "mapping",
                    "Field mapping for events",
                    false,
                    false,
                    "JSON object: payload path to field, for example {\"data.object.name\": \"contact_name\"}.",
                ),
            ],
            setup: "1. Create a restricted key in Stripe. 2. Enter it with the customers URL. 3. Allow only the fields Stripe needs, and decide per field whether they leave as a pseudonym or in clear (not needed for shop payments, which send no customer data). 4. Record the Stripe DPA and your legal basis (contract is typical). 5. For the web shop, enter the webhook signing secret, connect, and add stripe to the site setting payment_methods.",
            ..base()
        },
        Provider {
            id: "docuseal",
            name: "DocuSeal (e-signature)",
            category: "documents",
            maturity: Maturity::GenericAdapter,
            engine: Engine::WebhookOut,
            auth_kind: "api_key",
            direction: "both",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Send a document for signature from a DocuSeal template, and receive the result when the signer has signed, declined or the request has expired.",
            description: "Outbound: one DocuSeal submission per record (POST /api/submissions, X-Auth-Token) for the template you name; the signer's name and email must leave in clear, which the default policy does not allow, so you allow those two fields and record the agreement. The record's reference travels as the submitter's external_id. Inbound: DocuSeal's webhook with a shared secret in the x-docuseal-secret header (DocuSeal cannot sign deliveries, so the body is not integrity-protected) is mapped into the model you name; the signed document stays in DocuSeal and obop keeps the link. Self-hosted DocuSeal is AGPL software that runs as its own service next to obop; obop talks to it over HTTPS only and bundles none of it. Use only DocuSeal's free features. Not tested against DocuSeal itself; the request body, the header and the webhook are tested against a local stand-in.",
            legal_name: "Your own DocuSeal server (you are the controller and operate it) or DocuSeal's cloud service (confirm the contracting entity)",
            country: "Set by you: where your DocuSeal runs",
            dpa_url: "",
            eu_adequate: "verify",
            webhook_scheme: "header",
            api_key_header: "X-Auth-Token",
            body_format: "docuseal",
            config: vec![
                f(
                    "url",
                    "Submissions URL",
                    false,
                    true,
                    "Your DocuSeal address plus /api/submissions, for example https://sign.example.com/api/submissions. An https:// address; plain http is refused.",
                ),
                f(
                    "api_key",
                    "DocuSeal API key",
                    true,
                    true,
                    "From DocuSeal, Settings, API. Sent as X-Auth-Token. Stored encrypted and never shown again.",
                ),
                f(
                    "signing_secret",
                    "Webhook secret",
                    true,
                    true,
                    "A long random value you choose. Put the same value in DocuSeal's webhook settings as a custom header named x-docuseal-secret. At least 16 characters.",
                ),
                f(
                    "template_id",
                    "DocuSeal template id",
                    false,
                    true,
                    "The number in the template's address in DocuSeal. Its signing party must be named as in the role below.",
                ),
                f(
                    "role",
                    "Signing party role",
                    false,
                    false,
                    "The role name of the signer in the template. Defaults to First Party.",
                ),
                f(
                    "send_email",
                    "Let DocuSeal email the signer",
                    false,
                    false,
                    "true (default) or false. With false nothing is emailed and you share the link yourself.",
                ),
                f(
                    "events",
                    "Events",
                    false,
                    false,
                    "Command ids that start a signature, comma separated, for example sign_request.send.",
                ),
                f(
                    "target_model",
                    "Model for inbound events",
                    false,
                    false,
                    "The model that receives DocuSeal events, for example docuseal_event. Leave empty to only send.",
                ),
                f(
                    "resolve_refs",
                    "Resolve references",
                    false,
                    false,
                    "true to turn the reference DocuSeal sends back (the submitter's external_id) into the id of the record it was sent for. Without it the event holds the pseudonym, which cannot be matched to a record.",
                ),
                f(
                    "mapping",
                    "Field mapping for events",
                    false,
                    false,
                    "JSON object: payload path to field, for example {\"event_type\": \"event\", \"data.submission.id\": \"submission_id\"}.",
                ),
            ],
            setup: "1. Run DocuSeal (see docs/DEPLOY.md) and create the NDA or contract as a template with one signing party. 2. Create an API key. 3. Enter the submissions URL, key, template id and a webhook secret; set resolve_refs to true so events name their record. 4. Allow the signer's name and email to leave in clear and record the agreement with whoever runs DocuSeal. 5. In DocuSeal add a webhook to this connection's address with the header x-docuseal-secret. 6. Test, then connect.",
            ..base()
        },
        Provider {
            id: "github_webhook",
            name: "GitHub (webhook)",
            category: "developer",
            maturity: Maturity::GenericAdapter,
            engine: Engine::WebhookIn,
            auth_kind: "webhook_in",
            direction: "inbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Turn GitHub events (issues, pull requests) into records.",
            description: "Accepts GitHub's signed deliveries (X-Hub-Signature-256) and maps the JSON payload to the fields you allow. Not tested against GitHub itself; the signature scheme is tested with GitHub's published example.",
            legal_name: "GitHub, Inc. (confirm the contracting entity of your organisation)",
            country: NOT_VERIFIED,
            dpa_url: "https://github.com/customer-terms/github-data-protection-agreement",
            eu_adequate: "verify",
            webhook_scheme: "github",
            config: vec![
                f(
                    "signing_secret",
                    "Webhook secret",
                    true,
                    true,
                    "The secret you set on the GitHub webhook.",
                ),
                f(
                    "target_model",
                    "Target model",
                    false,
                    true,
                    "The model that receives records.",
                ),
                f(
                    "mapping",
                    "Field mapping",
                    false,
                    false,
                    "For example {\"issue.title\": \"title\"}.",
                ),
                f(
                    "event_types",
                    "Event types",
                    false,
                    false,
                    "Comma separated values of X-GitHub-Event to accept; empty accepts all.",
                ),
            ],
            setup: "1. In the GitHub repository add a webhook with content type application/json and a secret. 2. Use the address shown on the connection as the payload URL. 3. Map the payload and connect.",
            ..base()
        },
        Provider {
            id: "google_drive",
            name: "Google Drive (browse and add documents)",
            category: "generic",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Browse,
            auth_kind: "oauth2",
            direction: "inbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Work in one Google Drive (a shared drive or My Drive) from the Documents app: browse it, add a file (a Google Doc, Sheet or Slides file as PDF) to obop as a document, and make folders, Google Docs and uploads in it.",
            description: "obop asks Drive for a folder listing, a name search or one file, and, for the people allowed to write, creates a folder, an empty Google Doc or an uploaded file in the workspace drive; it never changes or deletes what is already there. Files you add are copied into obop. Needs your own OAuth client (a Google Cloud project with the consent screen configured); obop ships none. Works through the Drive browser in the Documents app, for the people allowed to browse. Tested against a fake Drive on a local port, not against Google itself.",
            legal_name: "Google (confirm: Google Ireland Limited or Google LLC, depending on your agreement)",
            country: NOT_VERIFIED,
            dpa_url: "https://cloud.google.com/terms/data-processing-addendum",
            eu_adequate: "verify",
            allowed_hosts: vec![
                "accounts.google.com",
                "oauth2.googleapis.com",
                "www.googleapis.com",
            ],
            oauth: Some(OAuthDef {
                auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
                token_url: "https://oauth2.googleapis.com/token",
                // Read to browse; drive.file to make folders, Docs and uploads the app creates.
                scopes: "https://www.googleapis.com/auth/drive.readonly https://www.googleapis.com/auth/drive.file",
                extra: &[("access_type", "offline"), ("prompt", "consent")],
            }),
            config: vec![],
            setup: "1. In Google Cloud Console create a project and enable the Google Drive API. 2. Configure the OAuth consent screen and publish it (a project left in testing makes Google expire the sign-in after 7 days). 3. Add the scopes drive.readonly and drive.file under Data Access. 4. Create an OAuth client of type Web application and add the redirect address shown on the Google Drive page. 5. Enter its client id and secret there, press Connect, then choose the workspace drive.",
            ..base()
        },
        Provider {
            id: "s3_storage",
            name: "S3 storage (uploaded files)",
            category: "generic",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Storage,
            auth_kind: "api_key",
            direction: "both",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Keep the pictures and files that people upload to obop in a bucket of your own.",
            description: "Works with S3-compatible object storage such as Sliplane Object Storage. obop encrypts every file before it leaves the server, so the storage provider sees only names made of hashes, sizes and times. Connecting does not move anything: choose the bucket under File storage. Tested against SeaweedFS and a Sliplane bucket.",
            legal_name: "The company that runs the storage",
            country: NOT_VERIFIED,
            dpa_url: "",
            eu_adequate: "verify",
            config: vec![
                f(
                    "endpoint",
                    "Endpoint",
                    false,
                    true,
                    "The https address of the storage without the bucket name, for example https://eu-central-2.storage.impossibleapi.net.",
                ),
                f(
                    "bucket",
                    "Bucket",
                    false,
                    true,
                    "One bucket for this obop instance, with versioning and object locking off.",
                ),
                f(
                    "prefix",
                    "Folder in the bucket",
                    false,
                    false,
                    "Leave empty to use the whole bucket.",
                ),
                f(
                    "region",
                    "Region",
                    false,
                    false,
                    "The region requests are signed for. Leave empty for auto, which Sliplane uses.",
                ),
                f(
                    "access_key_id",
                    "Access key ID",
                    true,
                    true,
                    "The ID of a key that opens this bucket only.",
                ),
                f(
                    "secret_access_key",
                    "Secret access key",
                    true,
                    true,
                    "The secret of that key. It is sealed and never shown again.",
                ),
            ],
            setup: "1. Create a bucket for this instance and an access key for it. 2. Enter the endpoint, the bucket and the key here, record the legal basis and connect. 3. Open File storage, check the bucket and choose it.",
            ..base()
        },
        Provider {
            id: "microsoft_files",
            name: "Microsoft 365 storage (uploaded files)",
            category: "generic",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Storage,
            auth_kind: "oauth2_app",
            direction: "both",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Keep the pictures and files that people upload to obop in a SharePoint site or a OneDrive for Business of your own.",
            description: "obop signs in as an application of your tenant and keeps the files in the folder \"obop files\" of the site's document library, with their names. Everybody who can open that library can read them. Connecting does not move anything: choose the site under File storage. Not yet run against Microsoft itself, only against a stand-in.",
            legal_name: "Microsoft (confirm the contracting entity of your tenant)",
            country: NOT_VERIFIED,
            dpa_url: "https://www.microsoft.com/licensing/docs/view/Microsoft-Products-and-Services-Data-Protection-Addendum-DPA",
            eu_adequate: "verify",
            allowed_hosts: vec!["login.microsoftonline.com", "graph.microsoft.com"],
            app_only: Some(AppOnlyDef {
                authority: "https://login.microsoftonline.com",
                scope: "https://graph.microsoft.com/.default",
            }),
            config: vec![
                f(
                    "site",
                    "Address of the site",
                    false,
                    true,
                    "The SharePoint site as the browser shows it, for example https://contoso.sharepoint.com/sites/Team, or a person's OneDrive: https://contoso-my.sharepoint.com/personal/ada_contoso_com.",
                ),
                f(
                    "tenant_id",
                    "Tenant ID",
                    false,
                    true,
                    "The directory (tenant) ID of your Microsoft 365, a GUID shown on the overview page of the app registration.",
                ),
                f(
                    "client_id",
                    "Application (client) ID",
                    false,
                    true,
                    "The application ID of your app registration in Microsoft Entra.",
                ),
                f(
                    "client_secret",
                    "Client secret",
                    true,
                    true,
                    "A client secret of that app registration. It is sealed and never shown again. When it expires, uploads fail until you enter a new one.",
                ),
            ],
            setup: "1. In Microsoft Entra register an app and create a client secret. 2. Give it the application permission Sites.Selected with the role write on this one site, or Files.ReadWrite.All, which opens every site of the tenant; an administrator of the tenant must grant it. 3. Enter the site, the IDs and the secret here, record the legal basis and connect. 4. Open File storage, check the site and choose it.",
            ..base()
        },
        Provider {
            id: obop_assistant_flow::PROVIDER,
            name: obop_assistant_flow::NAME,
            category: "generic",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Assistant,
            auth_kind: "none",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Answer what people ask the assistant, and do for them what they may do themselves.",
            description: "The model service that the assistant asks. Whoever runs the server sets its address and key, so there is nothing to connect here. What a person writes goes there as it is; personal fields of the records that the assistant reads are masked, and sensitive ones never go. Every turn is written to the data flow log without its content. Under Policy you record the agreement with the service, or switch it off. Tested against a scripted model on a local port, not against a real one.",
            legal_name: "The company that runs the model service this server is set to (ask whoever runs the server)",
            country: NOT_VERIFIED,
            eu_adequate: "verify",
            setup: "1. Whoever runs the server sets OBOP_AI_BASE_URL and OBOP_AI_KEY. 2. Record the agreement with the service under Policy. 3. If the service keeps the data in the EU, whoever runs the server says so with OBOP_AI_EU=1; an instance that sends personal data only inside the EU needs it.",
            ..base()
        },
        Provider {
            id: "google_oauth",
            name: "Google (calendar and contacts, read)",
            category: "calendar_contacts",
            maturity: Maturity::DefinitionOnly,
            engine: Engine::None,
            auth_kind: "oauth2",
            direction: "inbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Read calendar events or contacts of a Google account you own.",
            description: "Needs your own OAuth client (a Google Cloud project with the consent screen configured); obop ships none. The OAuth 2.0 flow with PKCE is implemented and tested against a local fake provider, but no Google-specific mapping or call exists yet: this entry is a definition.",
            legal_name: "Google (confirm: Google Ireland Limited or Google LLC, depending on your agreement)",
            country: NOT_VERIFIED,
            dpa_url: "https://cloud.google.com/terms/data-processing-addendum",
            eu_adequate: "verify",
            allowed_hosts: vec![
                "accounts.google.com",
                "oauth2.googleapis.com",
                "www.googleapis.com",
                "people.googleapis.com",
            ],
            oauth: Some(OAuthDef {
                auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
                token_url: "https://oauth2.googleapis.com/token",
                scopes: "https://www.googleapis.com/auth/calendar.readonly https://www.googleapis.com/auth/contacts.readonly",
                extra: &[],
            }),
            config: vec![],
            setup: "Needs your own OAuth client. Create one in Google Cloud, add the redirect address shown in the connectors settings, and enter its client id and secret under the provider policy. Nothing runs until an adapter exists.",
            ..base()
        },
        Provider {
            id: "microsoft_oauth",
            name: "Microsoft (calendar and contacts, read)",
            category: "calendar_contacts",
            maturity: Maturity::DefinitionOnly,
            engine: Engine::None,
            auth_kind: "oauth2",
            direction: "inbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Read calendar events or contacts of a Microsoft 365 account you own.",
            description: "Needs your own OAuth client (an app registration in Microsoft Entra); obop ships none. The OAuth 2.0 flow with PKCE is implemented and tested locally; no Microsoft-specific mapping or call exists yet: this entry is a definition.",
            legal_name: "Microsoft (confirm the contracting entity of your tenant)",
            country: NOT_VERIFIED,
            dpa_url: "https://www.microsoft.com/licensing/docs/view/Microsoft-Products-and-Services-Data-Protection-Addendum-DPA",
            eu_adequate: "verify",
            allowed_hosts: vec!["login.microsoftonline.com", "graph.microsoft.com"],
            oauth: Some(OAuthDef {
                auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
                scopes: "offline_access Calendars.Read Contacts.Read",
                extra: &[],
            }),
            config: vec![],
            setup: "Needs your own OAuth client. Register an app in Microsoft Entra, add the redirect address shown in the connectors settings, and enter its client id and secret under the provider policy. Nothing runs until an adapter exists.",
            ..base()
        },
        Provider {
            id: "postmark",
            name: "Postmark (send mail)",
            category: "messaging",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Mail,
            auth_kind: "api_key",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Send the instance's outbound mail (invoices, replies, notices) through Postmark.",
            description: "A mail server of the Mail settings in Customize sends each message as one request to the Postmark email API with the server token. Tested against a local stand-in, not against Postmark itself.",
            legal_name: "Postmark (ActiveCampaign, LLC; confirm the contracting entity)",
            country: NOT_VERIFIED,
            dpa_url: "https://postmarkapp.com/dpa",
            eu_adequate: "verify",
            allowed_hosts: vec!["api.postmarkapp.com"],
            api_key_header: "X-Postmark-Server-Token",
            config: vec![
                f(
                    "api_key",
                    "Server API token",
                    true,
                    true,
                    "From the server's API Tokens page in Postmark.",
                ),
                f(
                    "message_stream",
                    "Message stream",
                    false,
                    false,
                    "Empty means the default transactional stream (outbound).",
                ),
            ],
            setup: "1. In Postmark verify the sender domain or address. 2. Copy the server API token. 3. Connect here with the token, allow the fields to, subject and body of outbound_mail, and cc, bcc and reply_to when messages have them, with the treatment allow (they leave as they are; a message whose copy, blind copy or reply-to field is not allowed is not sent), record the legal basis and connect. 4. In Customize, Mail add a mail server of the kind Provider and choose this connection.",
            ..base()
        },
        Provider {
            id: "sendgrid",
            name: "SendGrid (send mail)",
            category: "messaging",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Mail,
            auth_kind: "api_key",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Send the instance's outbound mail through Twilio SendGrid.",
            description: "A mail server of the Mail settings in Customize sends each message as one request to the SendGrid v3 mail send API with a bearer API key. Tested against a local stand-in, not against SendGrid itself.",
            legal_name: "Twilio Inc. (confirm the contracting entity)",
            country: NOT_VERIFIED,
            dpa_url: "https://www.twilio.com/en-us/legal/data-protection-addendum",
            eu_adequate: "verify",
            allowed_hosts: vec!["api.sendgrid.com"],
            config: vec![f(
                "api_key",
                "API key",
                true,
                true,
                "An API key with the Mail Send permission.",
            )],
            setup: "1. In SendGrid authenticate the sender domain. 2. Create an API key with Mail Send. 3. Connect here with the key, allow the fields to, subject and body of outbound_mail, and cc, bcc and reply_to when messages have them, with the treatment allow (they leave as they are; a message whose copy, blind copy or reply-to field is not allowed is not sent), record the legal basis and connect. 4. In Customize, Mail add a mail server of the kind Provider and choose this connection.",
            ..base()
        },
        Provider {
            id: "mailgun",
            name: "Mailgun (send mail)",
            category: "messaging",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Mail,
            auth_kind: "basic",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Send the instance's outbound mail through Mailgun.",
            description: "A mail server of the Mail settings in Customize sends each message as one form request to the Mailgun messages API of the sending domain (US or EU region). Tested against a local stand-in, not against Mailgun itself.",
            legal_name: "Mailgun Technologies, Inc. (confirm the contracting entity)",
            country: NOT_VERIFIED,
            dpa_url: "https://www.mailgun.com/legal/dpa/",
            eu_adequate: "verify",
            allowed_hosts: vec!["api.mailgun.net", "api.eu.mailgun.net"],
            config: vec![
                f(
                    "api_key",
                    "API key",
                    true,
                    true,
                    "A sending or private API key.",
                ),
                f(
                    "domain",
                    "Sending domain",
                    false,
                    true,
                    "The domain as Mailgun lists it, such as mg.example.com.",
                ),
                f("region", "Region", false, false, "us (default) or eu."),
            ],
            setup: "1. In Mailgun add and verify the sending domain. 2. Create a sending API key. 3. Connect here with the key, the domain and the region, allow the fields to, subject and body of outbound_mail, and cc, bcc and reply_to when messages have them, with the treatment allow (they leave as they are; a message whose copy, blind copy or reply-to field is not allowed is not sent), record the legal basis and connect. 4. In Customize, Mail add a mail server of the kind Provider and choose this connection.",
            ..base()
        },
        Provider {
            id: "microsoft_graph_mail",
            name: "Microsoft 365 (send mail through Graph)",
            category: "messaging",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Mail,
            auth_kind: "oauth2",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Send the instance's outbound mail as a Microsoft 365 mailbox, without SMTP AUTH.",
            description: "A mail server of the Mail settings in Customize sends each message with Microsoft Graph sendMail as the mailbox that signed in. Needs your own app registration in Microsoft Entra; obop ships none. Tested against a local stand-in, not against Microsoft.",
            legal_name: "Microsoft (confirm the contracting entity of your tenant)",
            country: NOT_VERIFIED,
            dpa_url: "https://www.microsoft.com/licensing/docs/view/Microsoft-Products-and-Services-Data-Protection-Addendum-DPA",
            eu_adequate: "verify",
            allowed_hosts: vec!["login.microsoftonline.com", "graph.microsoft.com"],
            oauth: Some(OAuthDef {
                auth_url: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
                token_url: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
                scopes: "offline_access Mail.Send",
                extra: &[],
            }),
            config: vec![],
            setup: "1. Register an app in Microsoft Entra with the delegated permission Mail.Send and the redirect address shown in the connectors settings. 2. Enter its client id and secret under the provider policy. 3. Create a connection, allow the fields to, subject and body of outbound_mail, and cc, bcc and reply_to when messages have them, with the treatment allow (they leave as they are; a message whose copy, blind copy or reply-to field is not allowed is not sent), record the legal basis, authorise as the mailbox that sends and connect. 4. In Customize, Mail add a mail server of the kind Provider and choose this connection; its from address must be that mailbox or one it may send as.",
            ..base()
        },
        Provider {
            id: crate::app_only::GRAPH_APP,
            name: "Microsoft 365 (read through Graph as the application)",
            category: "calendar_contacts",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Native,
            auth_kind: "oauth2_app",
            direction: "inbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Read data of one Microsoft 365 tenant through Microsoft Graph with the permissions of the application itself, with no person signed in. For the native module of a build.",
            description: "A native module of the build signs the application in with the client credentials grant against one tenant and reads Graph through a session. The tenant is one GUID that you enter (common, organizations, consumers and domain names are refused), the token is kept sealed and renewed 60 seconds before it ends, and only the sign-in host and the Graph host can be reached. No module of obop itself uses it. Needs your own app registration in Microsoft Entra with application permissions that an administrator of the tenant has granted; obop ships none. Tested against a local stand-in, not against Microsoft.",
            legal_name: "Microsoft (confirm the contracting entity of your tenant)",
            country: NOT_VERIFIED,
            dpa_url: "https://www.microsoft.com/licensing/docs/view/Microsoft-Products-and-Services-Data-Protection-Addendum-DPA",
            eu_adequate: "verify",
            allowed_hosts: vec!["login.microsoftonline.com", "graph.microsoft.com"],
            app_only: Some(AppOnlyDef {
                authority: "https://login.microsoftonline.com",
                scope: "https://graph.microsoft.com/.default",
            }),
            config: vec![
                f(
                    "tenant_id",
                    "Tenant ID",
                    false,
                    true,
                    "The directory (tenant) ID of the Microsoft 365 tenant, a GUID such as 11111111-2222-3333-4444-555555555555. The words common, organizations and consumers, and domain names, are refused.",
                ),
                f(
                    "client_id",
                    "Application (client) ID",
                    false,
                    true,
                    "The application ID of your app registration in Microsoft Entra.",
                ),
                f(
                    "client_secret",
                    "Client secret",
                    true,
                    true,
                    "A client secret of that app registration. It is sealed and only read when a token is needed.",
                ),
            ],
            sessions: vec![
                SessionPurpose::inbound(
                    "graph.check",
                    "Check that the application can sign in to its tenant and reach Graph",
                    &[NoClass],
                    false,
                ),
                SessionPurpose::inbound(
                    "graph.read",
                    "Read directory, file or site data of the tenant through Graph as the application",
                    &[PublicDirectory, Internal],
                    true,
                ),
            ],
            setup: "1. In Microsoft Entra register an app, add the application permissions the build needs and let an administrator of the tenant grant them. 2. Create a client secret. 3. Create a connection here with the tenant ID, the application ID and the client secret, record the legal basis and connect. The native module of the build signs in and calls Graph; this check sends nothing.",
            ..base()
        },
        Provider {
            id: "gmail_send",
            name: "Gmail or Google Workspace (send mail through the Gmail API)",
            category: "messaging",
            maturity: Maturity::GenericAdapter,
            engine: Engine::Mail,
            auth_kind: "oauth2",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Send the instance's outbound mail as a Gmail or Google Workspace account, without an app password.",
            description: "A mail server of the Mail settings in Customize sends each message with the Gmail API (messages.send) as the account that signed in. Needs your own OAuth client (a Google Cloud project with the consent screen configured); obop ships none. Tested against a local stand-in, not against Google.",
            legal_name: "Google (confirm: Google Ireland Limited or Google LLC, depending on your agreement)",
            country: NOT_VERIFIED,
            dpa_url: "https://cloud.google.com/terms/data-processing-addendum",
            eu_adequate: "verify",
            allowed_hosts: vec![
                "accounts.google.com",
                "oauth2.googleapis.com",
                "gmail.googleapis.com",
            ],
            oauth: Some(OAuthDef {
                auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
                token_url: "https://oauth2.googleapis.com/token",
                scopes: "https://www.googleapis.com/auth/gmail.send",
                extra: &[("access_type", "offline"), ("prompt", "consent")],
            }),
            config: vec![],
            setup: "1. In Google Cloud Console enable the Gmail API, configure and publish the OAuth consent screen with the scope gmail.send, and create an OAuth client of type Web application with the redirect address shown in the connectors settings. 2. Enter its client id and secret under the provider policy. 3. Create a connection, allow the fields to, subject and body of outbound_mail, and cc, bcc and reply_to when messages have them, with the treatment allow (they leave as they are; a message whose copy, blind copy or reply-to field is not allowed is not sent), record the legal basis, authorise as the account that sends and connect. 4. In Customize, Mail add a mail server of the kind Provider and choose this connection.",
            ..base()
        },
        Provider {
            id: "zapier",
            name: "Zapier",
            category: "automation",
            maturity: Maturity::GenericAdapter,
            engine: Engine::WebhookOut,
            auth_kind: "webhook_out",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Start a Zap with a minimised record when an event happens.",
            description: "A Zapier catch hook is a webhook URL: the generic webhook engine sends to it. Not tested against Zapier itself.",
            legal_name: "Zapier, Inc. (confirm the contracting entity)",
            country: NOT_VERIFIED,
            eu_adequate: "verify",
            allowed_hosts: vec!["hooks.zapier.com"],
            config: vec![
                f(
                    "url",
                    "Catch hook URL",
                    true,
                    true,
                    "Starts with https://hooks.zapier.com/hooks/catch/. Stored encrypted.",
                ),
                f(
                    "signing_secret",
                    "Signing secret",
                    true,
                    true,
                    "Used to sign deliveries; Zapier does not check it, a filter step can.",
                ),
                f(
                    "events",
                    "Events",
                    false,
                    false,
                    "Command ids that trigger the Zap.",
                ),
            ],
            setup: "1. Create a Zap with a Catch Hook trigger. 2. Paste its URL. 3. Pick fields and events, review the preview, record the agreement with Zapier, connect.",
            ..base()
        },
        Provider {
            id: "make",
            name: "Make",
            category: "automation",
            maturity: Maturity::GenericAdapter,
            engine: Engine::WebhookOut,
            auth_kind: "webhook_out",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Start a Make scenario with a minimised record when an event happens.",
            description: "A Make custom webhook is an https URL: the generic webhook engine sends to it. Not tested against Make itself.",
            legal_name: "Celonis (Make) (confirm the contracting entity)",
            country: NOT_VERIFIED,
            eu_adequate: "verify",
            allowed_hosts: vec![
                "hook.eu1.make.com",
                "hook.eu2.make.com",
                "hook.us1.make.com",
                "hook.us2.make.com",
                "hook.make.com",
            ],
            config: vec![
                f(
                    "url",
                    "Webhook URL",
                    true,
                    true,
                    "The custom webhook address of the scenario. Stored encrypted.",
                ),
                f(
                    "signing_secret",
                    "Signing secret",
                    true,
                    true,
                    "Used to sign deliveries.",
                ),
                f(
                    "events",
                    "Events",
                    false,
                    false,
                    "Command ids that trigger the scenario.",
                ),
            ],
            setup: "1. Add a Custom webhook module to a scenario. 2. Paste its address. 3. Pick fields and events, review the preview, record the agreement, connect.",
            ..base()
        },
        Provider {
            id: "n8n",
            name: "n8n",
            category: "automation",
            maturity: Maturity::GenericAdapter,
            engine: Engine::WebhookOut,
            auth_kind: "webhook_out",
            direction: "outbound",
            max_classes: vec![NoClass, PublicDirectory, Internal],
            purpose: "Start an n8n workflow with a minimised record when an event happens.",
            description: "An n8n webhook node is an https URL on your own or n8n's cloud host: name the host in the connection. The generic webhook engine sends to it. Not tested against n8n itself.",
            legal_name: "n8n GmbH if you use n8n cloud, otherwise your own organisation (confirm)",
            country: NOT_VERIFIED,
            eu_adequate: "verify",
            config: vec![
                f(
                    "url",
                    "Webhook URL",
                    false,
                    true,
                    "The production URL of the webhook node.",
                ),
                f(
                    "signing_secret",
                    "Signing secret",
                    true,
                    true,
                    "Used to sign deliveries.",
                ),
                f(
                    "events",
                    "Events",
                    false,
                    false,
                    "Command ids that trigger the workflow.",
                ),
            ],
            setup: "1. Add a Webhook node to a workflow and activate it. 2. Paste its production URL. 3. Pick fields and events, review the preview, record the agreement, connect.",
            ..base()
        },
    ]
}

pub fn provider(id: &str) -> Option<Provider> {
    providers().into_iter().find(|p| p.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_entries_are_complete() {
        let all = providers();
        let mut ids: Vec<_> = all.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
        for p in &all {
            assert!(
                !p.name.is_empty() && !p.purpose.is_empty() && !p.description.is_empty(),
                "{}",
                p.id
            );
            assert!(
                !p.max_classes.contains(&DataClass::Secret),
                "{}: secret may never be a maximum",
                p.id
            );
            assert!(matches!(p.direction, "inbound" | "outbound" | "both"));
            assert!(matches!(p.eu_adequate, "yes" | "no" | "verify"));
            assert!(matches!(
                p.auth_kind,
                "api_key"
                    | "bearer_token"
                    | "basic"
                    | "oauth2"
                    | "oauth2_app"
                    | "webhook_in"
                    | "webhook_out"
                    | "none"
            ));
            // Only entries that run name an engine; a definition runs nothing.
            assert_eq!(
                p.maturity == Maturity::DefinitionOnly,
                p.engine == Engine::None,
                "{}",
                p.id
            );
            assert!(p.oauth.is_some() == (p.auth_kind == "oauth2"), "{}", p.id);
        }
    }

    #[test]
    fn maturity_is_stated_honestly() {
        let by = |id: &str| provider(id).unwrap().maturity;
        for id in ["webhook_out", "webhook_in", "rest_api_pull", "csv_export"] {
            assert_eq!(by(id), Maturity::Working, "{id}");
        }
        for id in [
            "slack_webhook",
            "stripe",
            "docuseal",
            "github_webhook",
            "zapier",
            "make",
            "n8n",
            "google_drive",
            "postmark",
            "sendgrid",
            "mailgun",
            "microsoft_graph_mail",
            "gmail_send",
            "s3_storage",
            "microsoft_files",
            "ai_model",
        ] {
            assert_eq!(by(id), Maturity::GenericAdapter, "{id}");
        }
        for id in ["google_oauth", "microsoft_oauth"] {
            assert_eq!(by(id), Maturity::DefinitionOnly, "{id}");
        }
    }

    #[test]
    fn unverified_facts_say_so() {
        // Every entry whose adequacy is not established carries the verification note.
        for p in providers() {
            if p.eu_adequate == "verify" {
                assert!(p.verify_note.contains("not legal advice"), "{}", p.id);
            }
        }
    }

    #[test]
    fn engines_round_trip() {
        for e in [
            Engine::WebhookOut,
            Engine::WebhookIn,
            Engine::RestPull,
            Engine::CsvExport,
            Engine::Browse,
            Engine::Mail,
            Engine::Storage,
            Engine::Assistant,
            Engine::None,
        ] {
            assert_eq!(Engine::parse(e.as_str()), Some(e));
        }
    }
}
