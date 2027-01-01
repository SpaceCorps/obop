use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::post,
};
use obop_messaging_bridge::{
    Event, LIMIT, Provider, challenge, envelope,
    handoff::{self, Handoff},
    hash,
    inbound::{self, Incoming, Sources},
    key, metric, now, provider, provider_ok, standard, standard_ok,
    state::Ledger,
    strict_json,
};
use obop_outbound::net::{Client, ClientConfig, Outbound, Request, Response};
use serde_json::{Value as J, json};
use std::{
    collections::{BTreeSet, HashMap},
    env,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use url::Url;

struct App {
    p: Provider,
    account: String,
    version: String,
    token: String,
    provider_secret: String,
    verify: String,
    sources: Sources,
    destinations: BTreeSet<String>,
    base: String,
    host: String,
    route_token: String,
    in_url: String,
    in_secret: String,
    participant: Option<(String, String)>,
    observation: Option<(String, String)>,
    helpdesk_token: Option<String>,
    crm_token: Option<String>,
    handoff_secret: Option<String>,
    handoff_receipt: Option<(String, String)>,
    out_secret: String,
    ledger: Ledger,
    net: Client,
}
fn env_required(k: &str) -> Result<String, String> {
    env::var(k).map_err(|_| format!("required setting: {k}"))
}
fn https(s: &str) -> Result<Url, String> {
    let u = Url::parse(s).map_err(|_| "invalid HTTPS destination".to_string())?;
    if u.scheme() != "https"
        || u.host_str().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
        || u.query().is_some()
        || u.fragment().is_some()
    {
        return Err("exact HTTPS destination required".into());
    }
    Ok(u)
}
impl App {
    fn load() -> Result<Self, String> {
        if env::var("OBOP_MESSAGING_ENABLED").as_deref() != Ok("true") {
            return Err("explicit OBOP_MESSAGING_ENABLED=true required".into());
        }
        let p = Provider::parse(&env_required("PROVIDER")?).ok_or("unknown provider")?;
        let account = env_required("PROVIDER_ACCOUNT_ID")?;
        if !Provider::Instagram.destination(&account) {
            return Err("exact provider account identifier required".into());
        }
        let version = env::var("PROVIDER_GRAPH_VERSION").unwrap_or_default();
        let token = env_required("PROVIDER_TOKEN")?;
        if p == Provider::Telegram && token.split_once(':').map(|x| x.0) != Some(account.as_str()) {
            return Err("Telegram account ID does not match configured bot".into());
        }
        let provider_secret = if p == Provider::Discord {
            String::new()
        } else {
            env_required("PROVIDER_WEBHOOK_SECRET")?
        };
        let verify = env::var("PROVIDER_VERIFY_TOKEN").unwrap_or_default();
        if p != Provider::Discord && provider_secret.len() < 16 || p.private() && verify.len() < 16
        {
            return Err("dedicated secrets required".into());
        }
        let sources: Sources = serde_json::from_str(&env_required("PROVIDER_ALLOWED_SOURCES")?)
            .map_err(|_| "invalid source list")?;
        let destinations: BTreeSet<_> = env_required("PROVIDER_ALLOWED_DESTINATIONS")?
            .split(',')
            .map(str::to_owned)
            .collect();
        if sources.is_empty()
            || destinations.is_empty()
            || sources
                .iter()
                .any(|(id, s)| !p.destination(id) || !key(&s.scope) || !key(&s.channel))
            || destinations
                .iter()
                .any(|d| !p.destination(d) || !sources.contains_key(d))
        {
            return Err("exact approved source/destination list required".into());
        }
        let base = env_required("OBOP_BASE_URL")?;
        let u = https(&base)?;
        if u.path() != "/" {
            return Err("OBOP_BASE_URL must be an origin".into());
        }
        let host = u.host_str().ok_or("host missing")?.to_string();
        let route_token = env_required("OBOP_ROUTE_READ_TOKEN")?;
        let in_url = env_required("OBOP_MESSAGE_WEBHOOK_URL")?;
        let iu = https(&in_url)?;
        if iu.origin() != u.origin() || !iu.path().strip_prefix("/hooks/in/").is_some_and(key) {
            return Err("native webhook on exact OBOP origin required".into());
        }
        let in_secret = env_required("OBOP_MESSAGE_SIGNING_SECRET")?;
        let out_secret = env_required("OBOP_OUTBOUND_SIGNING_SECRET")?;
        if standard(&in_secret, "test", 1, b"").is_none()
            || standard(&out_secret, "test", 1, b"").is_none()
        {
            return Err("invalid signing secrets".into());
        }
        let participant = match env::var("OBOP_PARTICIPANT_WEBHOOK_URL") {
            Ok(url) => {
                let secret = env_required("OBOP_PARTICIPANT_SIGNING_SECRET")?;
                let parsed = https(&url)?;
                if parsed.origin() != u.origin()
                    || !parsed.path().strip_prefix("/hooks/in/").is_some_and(key)
                    || standard(&secret, "test", 1, b"").is_none()
                {
                    return Err("invalid participant connector".into());
                }
                Some((url, secret))
            }
            Err(_) => None,
        };
        let observation = match env::var("OBOP_OBSERVATION_ENDPOINT") {
            Ok(endpoint) => {
                let parsed = https(&endpoint)?;
                if parsed.origin() != u.origin()
                    || !parsed
                        .path()
                        .strip_prefix("/hooks/observe/")
                        .is_some_and(key)
                {
                    return Err("native observation endpoint on OBOP origin required".into());
                }
                Some((endpoint, env_required("OBOP_OBSERVATION_WRITE_KEY")?))
            }
            Err(_) => None,
        };
        let helpdesk_token = env::var("OBOP_HELPDESK_HANDOFF_TOKEN").ok();
        let crm_token = env::var("OBOP_CRM_LINK_READ_TOKEN").ok();
        let (handoff_secret, handoff_receipt) = if helpdesk_token.is_some() || crm_token.is_some() {
            let secret = env_required("OBOP_HANDOFF_SIGNING_SECRET")?;
            let url = env_required("OBOP_HANDOFF_RECEIPT_WEBHOOK_URL")?;
            let receipt_secret = env_required("OBOP_HANDOFF_RECEIPT_SIGNING_SECRET")?;
            let parsed = https(&url)?;
            if parsed.origin() != u.origin()
                || url == in_url
                || secret == out_secret
                || receipt_secret == in_secret
                || receipt_secret == secret
                || !parsed.path().strip_prefix("/hooks/in/").is_some_and(key)
                || standard(&secret, "test", 1, b"").is_none()
                || standard(&receipt_secret, "test", 1, b"").is_none()
                || [&helpdesk_token, &crm_token]
                    .into_iter()
                    .flatten()
                    .any(|t| t.is_empty() || t.chars().any(|c| c.is_whitespace() || c.is_control()))
            {
                return Err("dedicated native handoff and receipt credentials required".into());
            }
            (Some(secret), Some((url, receipt_secret)))
        } else {
            (None, None)
        };
        let ledger = Ledger::new(PathBuf::from(env_required("OBOP_MESSAGING_STATE_DB")?))
            .map_err(|_| "cannot open private bridge state")?;
        ledger
            .bind(p.id(), &account)
            .map_err(|_| "state DB belongs to a different provider/account")?;
        let net = Client::new(ClientConfig {
            outbound: Outbound::parse(env::var("OBOP_CONNECTORS_OUTBOUND").ok().as_deref()),
            timeout: Duration::from_secs(10),
            max_request: LIMIT,
            max_response: 256 * 1024,
            ..Default::default()
        });
        Ok(Self {
            p,
            account,
            version,
            token,
            provider_secret,
            verify,
            sources,
            destinations,
            base,
            host,
            route_token,
            in_url,
            in_secret,
            participant,
            observation,
            helpdesk_token,
            crm_token,
            handoff_secret,
            handoff_receipt,
            out_secret,
            ledger,
            net,
        })
    }
    fn call(
        &self,
        url: &str,
        headers: Vec<(String, String)>,
        body: Option<Vec<u8>>,
        host: &str,
        method: &str,
    ) -> Result<Response, ()> {
        self.net
            .send(Request {
                method,
                url,
                headers,
                body,
                allowed_hosts: &[host.to_owned()],
            })
            .map_err(|_| ())
    }
    fn api(&self, model: &str, method: &str, data: J) -> Result<J, ()> {
        let url = format!("{}/api/{model}/{method}", self.base.trim_end_matches('/'));
        let r = self.call(
            &url,
            vec![
                ("Content-Type".into(), "application/json".into()),
                (
                    "Authorization".into(),
                    format!("Bearer {}", self.route_token),
                ),
            ],
            Some(data.to_string().into_bytes()),
            &self.host,
            "POST",
        )?;
        if r.status != 200 {
            return Err(());
        }
        let d: J = serde_json::from_slice(&r.body).map_err(|_| ())?;
        if d["denied"] == true || d.get("value").is_none() {
            return Err(());
        }
        Ok(d["value"].clone())
    }
    fn native_call(&self, token: &str, model: &str, method: &str, data: J) -> Result<Response, ()> {
        let url = format!("{}/api/{model}/{method}", self.base.trim_end_matches('/'));
        self.call(
            &url,
            vec![
                ("Content-Type".into(), "application/json".into()),
                ("Authorization".into(), format!("Bearer {token}")),
            ],
            Some(data.to_string().into_bytes()),
            &self.host,
            "POST",
        )
    }
    fn native_available(&self, token: &str, model: &str, create: bool) -> bool {
        let url = format!("{}/api/meta", self.base.trim_end_matches('/'));
        self.call(
            &url,
            vec![("Authorization".into(), format!("Bearer {token}"))],
            None,
            &self.host,
            "GET",
        )
        .ok()
        .filter(|r| r.status == 200)
        .and_then(|r| serde_json::from_slice::<J>(&r.body).ok())
        .is_some_and(|doc| handoff::model_available(&doc, model, create))
    }
    fn accept_handoff(&self, h: &Handoff) -> Result<(u16, &'static str), ()> {
        if self.handoff_receipt.is_none() {
            return Ok((409, "handoff_not_configured"));
        }
        let target = if h.target == "helpdesk" {
            "helpdesk_ticket"
        } else {
            "lead"
        };
        let Some(token) = (if h.target == "helpdesk" {
            self.helpdesk_token.as_deref()
        } else {
            self.crm_token.as_deref()
        }) else {
            return Ok((409, "optional_module_not_configured"));
        };
        if !self.native_available(token, target, h.target == "helpdesk") {
            return Ok((409, "optional_module_unavailable_or_forbidden"));
        }
        let id = h.stable(self.p, &self.account);
        let digest = h.digest();
        let (state, mut record, mut reference) =
            self.ledger.claim_handoff(&id, &digest).map_err(|_| ())?;
        match state.as_str() {
            "linked" => {}
            "conflict" => return Ok((409, "handoff_conflict")),
            "review" => return Ok((202, "handoff_needs_review")),
            "failed" => return Ok((422, "handoff_rejected")),
            "create" => {
                if let Some(payload) = h.helpdesk_payload() {
                    let result = self.native_call(token, target, "create", payload);
                    match result {
                        Ok(r) if matches!(r.status, 200 | 201) => {
                            let doc: J = serde_json::from_slice(&r.body).unwrap_or_default();
                            record = doc["value"]["id"].as_str().unwrap_or("").into();
                            reference = doc["value"]["number"].as_str().unwrap_or("").into();
                            if !key(&record) || !key(&reference) {
                                self.ledger
                                    .finish_handoff(&id, "review", "", "")
                                    .map_err(|_| ())?;
                                return Ok((202, "handoff_needs_review"));
                            }
                        }
                        Ok(r) if matches!(r.status, 400 | 401 | 403 | 404 | 409) => {
                            self.ledger
                                .finish_handoff(&id, "failed", "", "")
                                .map_err(|_| ())?;
                            return Ok((422, "handoff_rejected"));
                        }
                        _ => {
                            self.ledger
                                .finish_handoff(&id, "review", "", "")
                                .map_err(|_| ())?;
                            return Ok((202, "handoff_needs_review"));
                        }
                    }
                } else if let Some(lead) = h.crm_record() {
                    // Typed scoped lookup only: no lead update, contact creation or CRM data copied.
                    let result = self.native_call(token, target, "get", json!({"id":lead}));
                    let verified = result
                        .ok()
                        .filter(|r| r.status == 200)
                        .and_then(|r| serde_json::from_slice::<J>(&r.body).ok())
                        .is_some_and(|r| r["value"]["id"].as_str() == Some(lead));
                    if !verified {
                        self.ledger
                            .finish_handoff(&id, "failed", "", "")
                            .map_err(|_| ())?;
                        return Ok((403, "crm_lead_unavailable_or_forbidden"));
                    }
                    record = lead.into();
                    reference = lead.into();
                } else {
                    return Ok((400, "invalid_handoff"));
                }
                self.ledger
                    .finish_handoff(&id, "linked", &record, &reference)
                    .map_err(|_| ())?;
            }
            _ => return Ok((202, "handoff_needs_review")),
        }
        let receipt = h
            .receipt(self.p, &self.account, &record, &reference)
            .ok_or(())?;
        if !self
            .ledger
            .insert(&id, &hash(&[&receipt.to_string()]), &receipt)
            .map_err(|_| ())?
        {
            return Ok((503, "receipt_queue_unavailable"));
        }
        Ok((200, "native_record_linked"))
    }
    fn observe(&self, outcome: &str) {
        if let Some((endpoint, secret)) = &self.observation
            && let Some(data) = metric(self.p, outcome)
        {
            let _ = self.call(
                endpoint,
                vec![
                    ("Content-Type".into(), "application/json".into()),
                    ("Authorization".into(), format!("Bearer {secret}")),
                ],
                Some(data.to_string().into_bytes()),
                &self.host,
                "POST",
            );
        }
    }
    fn deliver(&self, e: &Event) -> Result<(u16, &'static str), ()> {
        if e.mode == "mirror" {
            let c = self.api(&self.p.model("channel"), "get", json!({"id":e.source}))?;
            if c["id"] != e.source
                || c["provider"] != e.origin
                || c["visibility"] != "public"
                || c["enabled"] != true
                || c["allow_public_mirror"] != true
                || !matches!(c["direction"].as_str(), Some("inbound" | "both"))
            {
                return Ok((200, "no_public_opt_in"));
            }
        }
        let r = self.api(
            &self.p.model("route"),
            "list",
            json!({"filter":[{"field":"enabled","op":"eq","value":true}],"limit":100}),
        )?;
        let rows = r.as_array().filter(|r| r.len() < 100).ok_or(())?;
        let selected: Vec<_> = rows
            .iter()
            .filter(|r| {
                r["enabled"] == true
                    && r["mode"] == e.mode
                    && r["destination_provider"] == self.p.id()
                    && if e.mode == "mirror" {
                        r["source_channel"] == e.source
                    } else {
                        r["route_key"] == e.source
                    }
            })
            .collect();
        if selected.len() > 10 {
            return Ok((422, "invalid_route_configuration"));
        }
        let mut retry = false;
        let mut review = false;
        let mut failed = false;
        for r in selected {
            let to = r["destination_channel"].as_str().ok_or(())?;
            if !self.destinations.contains(to) || !r["route_key"].as_str().is_some_and(key) {
                return Ok((422, "destination_not_allowed"));
            }
            if e.mode == "mirror"
                && !self.sources.get(to).is_some_and(|s| {
                    s.public_mirror
                        && (self.p == Provider::Discord
                            || matches!(s.chat_type.as_str(), "group" | "supergroup"))
                })
            {
                return Ok((403, "destination_not_opted_in"));
            }
            if self.p.private() && !self.ledger.reply(to, now()).map_err(|_| ())? {
                return Ok((403, "reply_window_closed"));
            }
            let id = hash(&[self.p.id(), &self.account, e.mode, &e.id, to]);
            let digest = hash(&[to, &e.body]);
            let claim = self.ledger.claim(&id, &digest, now()).map_err(|_| ())?;
            let result = if claim == "send" {
                let Some(req) = provider::request(
                    self.p,
                    &self.token,
                    &self.account,
                    &self.version,
                    to,
                    &e.body,
                    &id[..24],
                ) else {
                    self.ledger.finish(&id, "failed", 0).map_err(|_| ())?;
                    return Ok((422, "invalid_message"));
                };
                let mut h = vec![("Content-Type".into(), "application/json".into())];
                if let Some(auth) = req.auth {
                    h.push(("Authorization".into(), auth))
                }
                let reply = self.call(
                    &req.url,
                    h,
                    Some(req.data.to_string().into_bytes()),
                    req.host,
                    "POST",
                );
                let (state, retry) = match reply {
                    Ok(x)
                        if (200..300).contains(&x.status)
                            && serde_json::from_slice(&x.body)
                                .ok()
                                .is_some_and(|d| provider::accepted(self.p, &d)) =>
                    {
                        ("sent", 0)
                    }
                    Ok(x) if x.status == 429 => {
                        let d: J = serde_json::from_slice(&x.body).unwrap_or_default();
                        let delay = d["retry_after"]
                            .as_f64()
                            .or_else(|| d["parameters"]["retry_after"].as_f64())
                            .or_else(|| x.header("retry-after").and_then(|v| v.parse().ok()))
                            .unwrap_or(60.0);
                        ("retry", now() + delay.clamp(1.0, 3600.0) as u64 + 1)
                    }
                    Ok(x) if matches!(x.status, 400 | 401 | 403 | 404) => ("failed", 0),
                    _ => ("review", 0),
                };
                self.ledger.finish(&id, state, retry).map_err(|_| ())?;
                self.observe(match state {
                    "sent" => "delivered",
                    "retry" => "rate_limited",
                    "review" => "review",
                    _ => "rejected",
                });
                state.to_owned()
            } else {
                claim
            };
            match result.as_str() {
                "sent" => {}
                "retry" => retry = true,
                "review" => review = true,
                "conflict" => return Ok((409, "event_conflict")),
                _ => failed = true,
            }
        }
        Ok(if retry {
            (503, "rate_limited")
        } else if review {
            (202, "needs_review")
        } else if failed {
            (422, "delivery_rejected")
        } else {
            (200, "delivered")
        })
    }
    fn enqueue(&self, event: Incoming) -> Result<(), ()> {
        let id = event.record["event_key"].as_str().ok_or(())?;
        if !self
            .ledger
            .insert(id, &hash(&[&event.record.to_string()]), &event.record)
            .map_err(|_| ())?
        {
            return Err(());
        }
        if self.participant.is_some() {
            let scope = &self.sources.get(&event.peer).ok_or(())?.scope;
            let sender = event.record["sender_id"].as_str().ok_or(())?;
            let identity = hash(&[self.p.id(), scope, sender]);
            let at = jiff::Timestamp::from_second(event.at as i64)
                .map_err(|_| ())?
                .to_string();
            let row = json!({"identity_key":identity,"origin":self.p.id(),"source_scope":scope,"external_author_id":sender,"display_name":event.record["sender_name"],"first_seen_on":at});
            // First observed only: subsequent observations never overwrite an identity.
            if !self
                .ledger
                .insert(&identity, &identity, &row)
                .map_err(|_| ())?
            {
                return Err(());
            }
        }
        if self.p.private() {
            self.ledger
                .window(&event.peer, event.at, now())
                .map_err(|_| ())?
        }
        Ok(())
    }
    fn drain(&self) {
        if let Ok(Some((id, payload))) = self.ledger.next() {
            let body_kind = serde_json::from_str::<J>(&payload).unwrap_or_default();
            let (endpoint, secret) = if body_kind.get("receipt_key").is_some() {
                match &self.handoff_receipt {
                    Some((url, secret)) => (url.as_str(), secret.as_str()),
                    None => {
                        let _ = self.ledger.inbox_finish(&id, "review");
                        return;
                    }
                }
            } else if body_kind.get("identity_key").is_some() {
                match &self.participant {
                    Some((url, secret)) => (url.as_str(), secret.as_str()),
                    None => {
                        let _ = self.ledger.inbox_finish(&id, "review");
                        return;
                    }
                }
            } else {
                (self.in_url.as_str(), self.in_secret.as_str())
            };
            let bytes = payload.into_bytes();
            let clock = now();
            let Some(sig) = standard(secret, &id, clock, &bytes) else {
                return;
            };
            let h = vec![
                ("Content-Type".into(), "application/json".into()),
                ("webhook-id".into(), id.clone()),
                ("webhook-timestamp".into(), clock.to_string()),
                ("webhook-signature".into(), sig),
            ];
            let result = match self.call(endpoint, h, Some(bytes), &self.host, "POST") {
                Ok(r) if r.status == 202 => "accepted",
                Ok(r) if r.status == 429 || r.status >= 500 => "retry",
                Err(_) => "retry",
                _ => "review",
            };
            let _ = self.ledger.inbox_finish(&id, result);
            if result == "accepted" {
                self.observe("received");
            }
        }
    }
    fn discord_poll(&self) {
        if self.p != Provider::Discord
            || env::var("DISCORD_MESSAGE_CONTENT_OPT_IN").as_deref() != Ok("true")
        {
            return;
        }
        for (peer, src) in &self.sources {
            if src.chat_type != "guild"
                || !self.p.destination(&src.after)
                || !self.p.destination(&src.guild_id)
            {
                continue;
            }
            let h = || vec![("Authorization".into(), format!("Bot {}", self.token))];
            let url = format!("https://discord.com/api/v10/channels/{peer}");
            let Ok(r) = self.call(&url, h(), None, "discord.com", "GET") else {
                continue;
            };
            let Ok(c) = serde_json::from_slice::<J>(&r.body) else {
                continue;
            };
            if r.status != 200
                || c["guild_id"] != src.guild_id
                || !matches!(c["type"].as_u64(), Some(0 | 5))
            {
                continue;
            }
            let Ok(cursor) = self.ledger.cursor(peer, &src.after) else {
                continue;
            };
            let url = format!("{url}/messages?after={cursor}&limit=100");
            let Ok(r) = self.call(&url, h(), None, "discord.com", "GET") else {
                continue;
            };
            let Ok(mut rows) = serde_json::from_slice::<Vec<J>>(&r.body) else {
                continue;
            };
            if r.status != 200 || rows.len() >= 100 {
                continue;
            }
            rows.sort_by_key(|r| {
                r["id"]
                    .as_str()
                    .and_then(|x| x.parse::<u64>().ok())
                    .unwrap_or_default()
            });
            for row in rows {
                let Some(id) = row["id"].as_str().filter(|v| self.p.destination(v)) else {
                    break;
                };
                if let Some(event) = inbound::discord_message(&row, peer, &self.sources, now())
                    && self.enqueue(event).is_err()
                {
                    break;
                }
                if self.ledger.save_cursor(peer, id).is_err() {
                    break;
                }
            }
        }
    }
}
fn hdr(h: &HeaderMap, k: &str) -> String {
    h.get(k)
        .and_then(|x| x.to_str().ok())
        .unwrap_or("")
        .to_owned()
}
fn reply(code: u16, s: &'static str) -> impl IntoResponse {
    (
        StatusCode::from_u16(code).unwrap_or(StatusCode::SERVICE_UNAVAILABLE),
        s,
    )
}
async fn egress(State(app): State<Arc<App>>, h: HeaderMap, b: Bytes) -> impl IntoResponse {
    let id = hdr(&h, "webhook-id");
    let ts = hdr(&h, "webhook-timestamp").parse().unwrap_or_default();
    if !standard_ok(
        &app.out_secret,
        &id,
        ts,
        &hdr(&h, "webhook-signature"),
        &b,
        now(),
    ) {
        return reply(401, "unauthorized");
    }
    let Some(e) = envelope(app.p, &id, &b) else {
        return reply(400, "invalid_event");
    };
    let (code, msg) = tokio::task::spawn_blocking(move || app.deliver(&e))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or((503, "unavailable"));
    reply(code, msg)
}
async fn native_handoff(State(app): State<Arc<App>>, h: HeaderMap, b: Bytes) -> impl IntoResponse {
    let Some(secret) = app.handoff_secret.as_deref() else {
        return reply(409, "handoff_not_configured");
    };
    let id = hdr(&h, "webhook-id");
    let ts = hdr(&h, "webhook-timestamp").parse().unwrap_or_default();
    if !standard_ok(secret, &id, ts, &hdr(&h, "webhook-signature"), &b, now()) {
        return reply(401, "unauthorized");
    }
    let Some(event) = handoff::envelope(app.p, &id, &b) else {
        return reply(400, "invalid_handoff");
    };
    let (code, msg) = tokio::task::spawn_blocking(move || app.accept_handoff(&event))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or((503, "unavailable"));
    reply(code, msg)
}
async fn incoming(State(app): State<Arc<App>>, h: HeaderMap, b: Bytes) -> impl IntoResponse {
    let sig = if app.p == Provider::Telegram {
        hdr(&h, "x-telegram-bot-api-secret-token")
    } else {
        hdr(&h, "x-hub-signature-256")
    };
    if !provider_ok(app.p, &app.provider_secret, &sig, &b) {
        return reply(401, "unauthorized");
    }
    let Some(d) = strict_json(&b) else {
        return reply(400, "invalid_event");
    };
    let events = inbound::parse(app.p, &d, &app.account, &app.sources, now());
    let good =
        tokio::task::spawn_blocking(move || events.into_iter().all(|e| app.enqueue(e).is_ok()))
            .await
            .unwrap_or(false);
    if good {
        reply(200, "accepted")
    } else {
        reply(503, "backlog_unavailable")
    }
}
async fn verify(
    State(app): State<Arc<App>>,
    Query(q): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let v = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    if app.p.private()
        && challenge(
            v("hub.mode"),
            v("hub.verify_token"),
            &app.verify,
            v("hub.challenge"),
        )
    {
        (StatusCode::OK, v("hub.challenge").to_owned())
    } else {
        (StatusCode::FORBIDDEN, String::new())
    }
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app = Arc::new(App::load()?);
    let worker = app.clone();
    tokio::spawn(async move {
        loop {
            let worker = worker.clone();
            let _ = tokio::task::spawn_blocking(move || {
                worker.drain();
                worker.discord_poll()
            })
            .await;
            tokio::time::sleep(Duration::from_secs(5)).await
        }
    });
    let port = env::var("OBOP_MESSAGING_PORT")
        .unwrap_or_else(|_| "8790".into())
        .parse::<u16>()?;
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let router = Router::new()
        .route("/obop/out", post(egress))
        .route("/obop/handoff", post(native_handoff))
        .route("/provider/in", post(incoming).get(verify))
        .layer(DefaultBodyLimit::max(LIMIT))
        .with_state(app);
    axum::serve(listener, router).await?;
    Ok(())
}
