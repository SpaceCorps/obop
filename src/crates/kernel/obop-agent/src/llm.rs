//! The model behind the agent: the `Llm` trait, the Anthropic Messages client that talks to the
//! SpaceCorps llmproxy (or any compatible endpoint), and a scripted fake for tests.
//!
//! Messages and tools are JSON in the Anthropic shape, so a turn's blocks (`text`, `tool_use`,
//! `tool_result`) pass through unchanged. The client never puts the key, a header or a request body
//! in an error: what a person may be shown is one of the fixed notices below, never a sentence of
//! the provider's.
//!
//! **What an error means** is decided by the body first and by the status second, because the same
//! status carries different faults on the two systems in a row (the proxy and the provider behind it):
//!
//! - LiteLLM (the llmproxy) answers a key whose budget is spent with a body that says so, at the status
//!   `budget_exceeded_status_code` names (422 by default since v1.104.0, a setting can make it 429).
//!   On its Anthropic route the body is `{"type":"error","error":{"type":"invalid_request_error",
//!   "message":"Budget has been exceeded! ...","litellm_error_type":"budget_exceeded"}}`, on its
//!   OpenAI-shaped routes `{"error":{"message":"Budget has been exceeded! ...","type":"budget_exceeded",
//!   "param":null,"code":"422"}}` (docs.litellm.ai, "Error reference": budget exceeded errors). Those
//!   markers, and only those, are "this month's allowance is used" ([`LlmError::AllowanceUsed`]).
//! - Anthropic's own limits are the operator's: a spend limit that the account set is a 400
//!   `invalid_request_error` ("You have reached your specified workspace API usage limits"), the usage
//!   tier's monthly cap is a 429 `rate_limit_error` with `details.error_code`
//!   `enforced_spend_limit_reached` and no `retry-after`, an empty credit balance is a 400 and an
//!   overloaded service a 529 `overloaded_error` (platform.claude.com/docs/en/api/errors and
//!   /api/rate-limits). None of them is the customer's allowance: they are told the service is
//!   unavailable, whoever's limit it is.
//! - A model name the endpoint does not know is a 404 `not_found_error` (Anthropic) or a 400
//!   `invalid_request_error` for `param` `model` (LiteLLM); a key the endpoint refuses is a 401 or 403.
//!   Both are the operator's to fix and are said so, with the model's name.
//!
//! **Retries.** A call that failed in a way that may pass (HTTP 408, 429, 5xx, 529, a timeout or a
//! broken connection) is tried once more, after the `Retry-After` the answer names when that is at most
//! five seconds, and without a retry when it names more or when the answer says it is not worth it
//! (`x-should-retry: false`, a spend cap). Nothing else is retried. See [`RetryPolicy`] for what a
//! retry costs a turn.

use obop_connectors::net::{CallLimits, Client, ClientConfig, NetError, Request, Response};
use serde_json::{Value as J, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

/// One call to the model.
#[derive(Debug, Clone)]
pub struct LlmRequest {
    pub model: String,
    pub system: String,
    /// Anthropic messages: `{"role": "user"|"assistant", "content": [blocks] | text}`.
    pub messages: Vec<J>,
    /// Anthropic tools: `{"name", "description", "input_schema"}`.
    pub tools: Vec<J>,
    pub max_tokens: u32,
    /// The most this call, a retry of it included, may take: the turn's time left. `None` leaves
    /// it to the client's own limit.
    pub timeout: Option<Duration>,
}

/// What the model answered.
#[derive(Debug, Clone, Default)]
pub struct LlmReply {
    /// Content blocks: `{"type":"text","text"}` and `{"type":"tool_use","id","name","input"}`.
    pub content: Vec<J>,
    /// Why the model stopped: `end_turn`, `tool_use`, `max_tokens` (cut off), `refusal` ...
    pub stop_reason: String,
    /// Every token that was sent, the ones that were read from the provider's cache included.
    /// 0 when the endpoint did not say.
    pub input_tokens: u64,
    /// Those of `input_tokens` that the provider read from its cache.
    pub cached_tokens: u64,
    pub output_tokens: u64,
}

impl LlmReply {
    pub fn text(s: &str) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": s})],
            stop_reason: "end_turn".into(),
            input_tokens: 10,
            cached_tokens: 0,
            output_tokens: 5,
        }
    }

    /// A reply that calls tools: `(tool_use id, tool name, input)`.
    pub fn tools(calls: &[(&str, &str, J)]) -> Self {
        Self {
            content: calls
                .iter()
                .map(|(id, name, input)| {
                    json!({"type": "tool_use", "id": id, "name": name, "input": input})
                })
                .collect(),
            stop_reason: "tool_use".into(),
            input_tokens: 10,
            cached_tokens: 0,
            output_tokens: 5,
        }
    }

    /// The same reply, stopped for `reason` (`max_tokens`, `refusal` ...).
    pub fn stopped(mut self, reason: &str) -> Self {
        self.stop_reason = reason.into();
        self
    }

    /// The same reply with these token counts.
    pub fn with_usage(mut self, input_tokens: u64, output_tokens: u64) -> Self {
        self.input_tokens = input_tokens;
        self.output_tokens = output_tokens;
        self
    }
}

/// Why a model call failed, in the words that may be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlmError {
    /// The allowance of the key (its budget) is used up until it resets.
    AllowanceUsed(String),
    /// The model could not be reached or answered with an error: try again later.
    Unavailable(String),
    /// The endpoint refused the key or the request: an operator problem, not the person's.
    Rejected(String),
    /// The person stopped the turn: the answer, if one comes, is not waited for and not used.
    Stopped,
}

pub trait Llm: Send + Sync {
    fn complete(&self, req: &LlmRequest) -> Result<LlmReply, LlmError>;

    /// Model ids available to this key, if the service provides discovery.
    fn advertised_models(&self) -> Option<Vec<String>> {
        None
    }

    /// [`Llm::complete`], given up as soon as `stopped` says that the person stopped the turn: then
    /// the error is [`LlmError::Stopped`] and an answer that still comes is not used. As it stands
    /// it asks before and after the call; a model that takes long asks during it too.
    fn complete_unless(
        &self,
        req: &LlmRequest,
        stopped: &dyn Fn() -> bool,
    ) -> Result<LlmReply, LlmError> {
        if stopped() {
            return Err(LlmError::Stopped);
        }
        let reply = self.complete(req);
        if stopped() {
            return Err(LlmError::Stopped);
        }
        reply
    }

    /// The host this model's calls go to, when it sends them to one: the instance's egress policy
    /// is applied to it before every call (`crate::egress`). A model with no host that a policy
    /// could name answers `None`, and then an operator's list of allowed hosts cannot be applied.
    fn endpoint_host(&self) -> Option<String> {
        None
    }

    /// What the proxy says of the key's allowance (spent, limit and the next reset), when it is
    /// asked and answers. Never an error: a model that cannot say, or a proxy that is slow or
    /// refuses, gives `None`, and nothing else depends on it (D110, audit ABU5, UI15).
    fn allowance(&self) -> Option<Allowance> {
        None
    }
}

/// What the llmproxy knows of an instance key's budget, in US dollars (LiteLLM `GET /key/info`:
/// `info.spend`, `info.max_budget`, `info.budget_reset_at`). Any part is `None` when the proxy
/// does not say it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Allowance {
    pub spent_usd: Option<f64>,
    pub limit_usd: Option<f64>,
    /// When the budget starts again, as the proxy writes it (an ISO 8601 time).
    pub resets_at: Option<String>,
}

impl Allowance {
    /// The reading in the shape of `ai.status`: `{spent_usd, limit_usd, resets_at}`, each null
    /// when unknown.
    pub fn to_json(&self) -> J {
        let num = |v: Option<f64>| {
            v.and_then(serde_json::Number::from_f64)
                .map_or(J::Null, J::Number)
        };
        json!({
            "spent_usd": num(self.spent_usd),
            "limit_usd": num(self.limit_usd),
            "resets_at": self.resets_at.clone().map_or(J::Null, J::from),
        })
    }

    /// Read the answer of `/key/info`. `None` when the body holds no `info` object, or one that says
    /// none of the three: an allowance of three unknowns is no reading (Z49).
    pub fn from_key_info(body: &J) -> Option<Self> {
        let info = body.get("info")?.as_object()?;
        let num = |k: &str| info.get(k).and_then(J::as_f64).filter(|n| n.is_finite());
        let resets_at = info
            .get("budget_reset_at")
            .and_then(J::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 64)
            .map(String::from);
        let read = Self {
            spent_usd: num("spend"),
            limit_usd: num("max_budget"),
            resets_at,
        };
        (read != Self::default()).then_some(read)
    }
}

/// What a person is told when the allowance is used.
pub fn allowance_notice() -> String {
    "This month's AI allowance is used. It starts again on the first of the month; until then everything else in obop keeps working."
        .into()
}

/// What a person is told when the provider or the proxy cannot answer, whoever's limit it is.
pub fn unavailable_notice() -> String {
    "The AI service is unavailable. Try again later.".into()
}

/// What a person is told when the call ran out of time, whoever's clock it was: the proxy's own
/// ceiling (HTTP 408 or 504), the client's, or what was left of the turn.
pub fn timeout_notice() -> String {
    "The AI service took too long to answer. Try again, or ask for something smaller.".into()
}

/// What is said when the endpoint refuses the key.
pub fn key_refused_notice() -> String {
    "The AI key was refused. An administrator must check it.".into()
}

/// What is said when the endpoint does not know the configured model.
pub fn unknown_model_notice(model: &str) -> String {
    // The name is the operator's own setting, but it is text from the environment: keep it short
    // and plain before it goes into a sentence.
    let name: String = model
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | ':' | '/' | '@'))
        .take(80)
        .collect();
    format!("The AI service does not know the model {name}. An administrator must set it.")
}

/// What is said for an answer that is none of the above.
pub fn not_accepted_notice() -> String {
    "The AI service did not accept the request.".into()
}

/// The longest `Retry-After` that is waited for.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(5);

/// How a failed call is tried again.
///
/// **What a retry costs a turn.** A turn's call budget counts the answers the model gave: `steps` in
/// [`crate::turn::Outcome`] and the cap of 8 count one per answer. A call that is tried twice is one
/// step, and the failed attempt adds no tokens, because a failed answer carries no usage. The retry
/// does cost wall-clock time, which the turn's time cap sees: at most one wait of five seconds and one
/// more attempt per model call. The proxy meters the key in money, so an attempt that the provider
/// bills is in the allowance whatever this counts.
#[derive(Clone)]
pub struct RetryPolicy {
    /// The longest `Retry-After` that is waited for; a longer one ends the call.
    pub max_wait: Duration,
    /// The wait when the answer names none (and none for a timeout or a broken connection).
    pub default_wait: Duration,
    /// Adds up to a quarter second to a wait that the answer did not name.
    pub jitter: bool,
    /// How to wait. Tests record the waits instead of sleeping.
    pub sleeper: Arc<dyn Fn(Duration) + Send + Sync>,
    /// The clock that the time of a call (and its retry) is read from. Tests give their own, so
    /// that a call's time budget is tried without waiting for it.
    pub now: Arc<dyn Fn() -> Instant + Send + Sync>,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_wait: MAX_RETRY_AFTER,
            default_wait: Duration::from_secs(1),
            jitter: true,
            sleeper: Arc::new(std::thread::sleep),
            now: Arc::new(Instant::now),
        }
    }
}

impl std::fmt::Debug for RetryPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetryPolicy")
            .field("max_wait", &self.max_wait)
            .field("default_wait", &self.default_wait)
            .finish_non_exhaustive()
    }
}

/// The Anthropic Messages client. A clone shares the readings of the allowance and the count of
/// the calls that were given up.
#[derive(Clone)]
pub struct AnthropicLlm {
    base: String,
    key: String,
    host: String,
    client: Client,
    timeout: Duration,
    retry: RetryPolicy,
    /// Mark what the provider may keep for the next call (see [`mark_for_the_cache`]).
    prompt_cache: bool,
    allowance: Arc<Readings>,
    allowance_timeout: Duration,
    allowance_wait: Duration,
    /// The calls to the model that have not returned yet, the ones that were given up included.
    running: Arc<AtomicUsize>,
}

/// One call to the model on a thread of its own, counted until it returns.
struct Running(Arc<AtomicUsize>);

impl Running {
    fn start(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count.clone())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What is known of the key's allowance. One question at a time goes to the proxy, on a thread of its
/// own, so that nobody who asks for the status waits for a slow proxy (Z51).
#[derive(Default)]
struct Readings {
    state: Mutex<Reading>,
    told: Condvar,
}

#[derive(Default)]
struct Reading {
    /// When the last question was answered, and what it said.
    last: Option<(Instant, Option<Allowance>)>,
    asking: bool,
}

/// How long a reading of the allowance is kept (a status poll must not ask the proxy each time).
pub const ALLOWANCE_TTL: Duration = Duration::from_secs(60);
/// How old a reading may be to be shown while a new one is asked for.
pub const ALLOWANCE_SHOWN_FOR: Duration = Duration::from_secs(10 * 60);
/// How long a status waits for the first reading (or one to replace an old one). With a reading to
/// show it does not wait at all.
pub const ALLOWANCE_WAIT: Duration = Duration::from_secs(1);
/// How long a reading that failed is kept: a proxy that is down is not asked again at once.
pub const ALLOWANCE_FAILED_TTL: Duration = Duration::from_secs(15);
/// The whole time one question about the allowance may take, a connection included.
pub const ALLOWANCE_TIMEOUT: Duration = Duration::from_secs(3);
/// The least time left in a call for a retry to be worth making.
const MIN_RETRY_BUDGET: Duration = Duration::from_secs(2);

impl std::fmt::Debug for AnthropicLlm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnthropicLlm")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

/// How often a call that is running asks whether the person stopped the turn.
const STOP_POLL: Duration = Duration::from_millis(250);
/// A call that is given up still holds a thread and a connection until the proxy answers or its time
/// is over. With more calls than this running, a stop waits for the answer instead of leaving one more.
const MAX_CALLS_TO_LEAVE_ONE: usize = 32;

/// The version header the Messages API wants.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";

/// One failed attempt: what to say, and how long to wait before the one retry (`None`: no retry).
struct Failed {
    error: LlmError,
    retry_in: Option<Duration>,
}

impl AnthropicLlm {
    /// `base` is `OBOP_AI_BASE_URL` (https, or plain http to a literal loopback address when
    /// `allow_loopback`), `key` is `OBOP_AI_KEY`. Only the host of `base` may be reached.
    pub fn new(base: &str, key: &str, allow_loopback: bool) -> Result<Self, String> {
        let base = base.trim().trim_end_matches('/').to_string();
        let url = base
            .split_once("://")
            .map(|(_, rest)| rest)
            .ok_or("OBOP_AI_BASE_URL must be a URL")?;
        let host = url
            .split(['/', '?'])
            .next()
            .unwrap_or("")
            .rsplit('@')
            .next()
            .unwrap_or("")
            .to_string();
        let host = if host.starts_with('[') {
            host
        } else {
            host.split(':').next().unwrap_or("").to_string()
        };
        if host.is_empty() || key.trim().is_empty() {
            return Err("OBOP_AI_BASE_URL and OBOP_AI_KEY must both be set".into());
        }
        let timeout = Duration::from_secs(60);
        let cfg = ClientConfig {
            allow_loopback,
            timeout,
            max_request: 4 * 1024 * 1024,
            max_response: 4 * 1024 * 1024,
            ..ClientConfig::default()
        };
        Ok(Self {
            base,
            key: key.trim().to_string(),
            host,
            client: Client::new(cfg),
            timeout,
            retry: RetryPolicy::default(),
            prompt_cache: true,
            allowance: Arc::new(Readings::default()),
            allowance_timeout: ALLOWANCE_TIMEOUT,
            allowance_wait: ALLOWANCE_WAIT,
            running: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// A shorter (or longer) time for the one question about the allowance (tests).
    pub fn with_allowance_timeout(mut self, t: Duration) -> Self {
        self.allowance_timeout = t;
        self
    }

    /// The same client with the marks for the provider's cache on (the default) or off
    /// (`OBOP_AI_PROMPT_CACHE`).
    pub fn with_prompt_cache(mut self, on: bool) -> Self {
        self.prompt_cache = on;
        self
    }

    /// Another time to wait for the first reading of the allowance (tests).
    pub fn with_allowance_wait(mut self, t: Duration) -> Self {
        self.allowance_wait = t;
        self
    }

    /// The same client with its own retry policy (tests).
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// The same client with its own timeout for one attempt (tests).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// One attempt: the reply, or what went wrong and whether it is worth another.
    fn attempt(
        &self,
        url: &str,
        body: &[u8],
        model: &str,
        timeout: Duration,
    ) -> Result<LlmReply, Failed> {
        let hosts = [self.host.clone()];
        let sent = self.client.send_with(
            Request {
                method: "POST",
                url,
                headers: vec![
                    ("x-api-key".into(), self.key.clone()),
                    ("anthropic-version".into(), ANTHROPIC_VERSION.into()),
                    ("content-type".into(), "application/json".into()),
                ],
                body: Some(body.to_vec()),
                allowed_hosts: &hosts,
            },
            CallLimits {
                timeout: Some(timeout),
                max_response: None,
            },
        );
        let resp = match sent {
            Ok(r) => r,
            Err(e) => return Err(self.transport_failure(&e)),
        };
        if resp.status >= 400 {
            return Err(self.http_failure(&resp, model));
        }
        let text = String::from_utf8_lossy(&resp.body);
        let v: J = serde_json::from_str(&text).map_err(|_| Failed {
            error: LlmError::Unavailable(unavailable_notice()),
            retry_in: None,
        })?;
        let used = |k: &str| v["usage"][k].as_u64().unwrap_or(0);
        // With a cache, `input_tokens` is only what came after the last mark: what was read from the
        // cache and what was written to it are counted apart, and all three were sent.
        let cached_tokens = used("cache_read_input_tokens");
        Ok(LlmReply {
            content: v["content"].as_array().cloned().unwrap_or_default(),
            stop_reason: v["stop_reason"].as_str().unwrap_or("").to_string(),
            input_tokens: used("input_tokens")
                + used("cache_creation_input_tokens")
                + cached_tokens,
            cached_tokens,
            output_tokens: used("output_tokens"),
        })
    }

    /// A call that never got an answer. A timeout and a broken connection may pass; a refusal of the
    /// address (the scheme, the host, a private address) will not.
    fn transport_failure(&self, e: &NetError) -> Failed {
        eprintln!("ai: the model call failed before an answer: {e}");
        let passes = matches!(e, NetError::Timeout | NetError::Transport(_));
        let said = if matches!(e, NetError::Timeout) {
            timeout_notice()
        } else {
            unavailable_notice()
        };
        Failed {
            error: LlmError::Unavailable(said),
            retry_in: passes.then(|| self.default_wait()),
        }
    }

    /// An answer with an error status.
    fn http_failure(&self, resp: &Response, model: &str) -> Failed {
        let text = String::from_utf8_lossy(&resp.body);
        let body = ErrorBody::parse(&text);
        let error = classify(resp.status, &body, model);
        // A line for the operator, who sees nothing else of it: the status and the error's kind,
        // never the body, a header or the key.
        eprintln!(
            "ai: the model endpoint answered {} ({})",
            resp.status,
            body.kind_for_log()
        );
        // A `Retry-After` that is there but cannot be read as a number of seconds (an HTTP date, a
        // negative or a huge number, text) is not a wait this client knows how to keep: no retry,
        // never the default wait. Only a header that is absent means "no wait named".
        let after = resp.header("retry-after").map(|v| {
            v.trim()
                .parse::<f64>()
                .ok()
                .and_then(|s| Duration::try_from_secs_f64(s).ok())
        });
        let may_pass = matches!(resp.status, 408 | 429 | 500..=599)
            && matches!(error, LlmError::Unavailable(_))
            && resp
                .header("x-should-retry")
                .is_none_or(|v| !v.trim().eq_ignore_ascii_case("false"))
            && !body.is_spend_cap();
        let retry_in = if !may_pass {
            None
        } else if let Some(named) = after {
            // A longer wait than a person should sit through is not waited for, and one that
            // cannot be read is not guessed.
            named.filter(|a| *a <= self.retry.max_wait)
        } else {
            Some(self.default_wait())
        };
        Failed { error, retry_in }
    }

    /// The wait for a failure that named none: the policy's own, with a little jitter so that the
    /// retries of many turns that failed together do not arrive together.
    fn default_wait(&self) -> Duration {
        let extra = if self.retry.jitter {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            Duration::from_millis(u64::from(nanos % 250))
        } else {
            Duration::ZERO
        };
        self.retry.default_wait + extra
    }
}

/// Mark what the provider may keep for the next call (its "prompt caching": `cache_control` on a
/// content block, kept five minutes and again five after each use). A prompt is read in the order
/// tools, system, messages, and what is kept is the part of it up to a mark. Two are set: at the end
/// of the system prompt, which covers the tools and is the same for every chat of people with the same
/// tools, and at the end of the last message, because the next call of the turn begins with all of this
/// one. A part that is too short to be kept is not, and that is no error.
fn mark_for_the_cache(body: &mut J) {
    let mark = json!({"type": "ephemeral"});
    // Only a block can carry a mark, so a text is written as the block it is short for: everywhere,
    // because the last message of this call is in the middle of the next one, and what was kept is
    // found again only when it is sent in the same form.
    for m in body["messages"].as_array_mut().into_iter().flatten() {
        if let Some(text) = m["content"].as_str().map(String::from) {
            m["content"] = json!([{"type": "text", "text": text}]);
        }
    }
    let last = body["messages"]
        .as_array_mut()
        .and_then(|m| m.last_mut())
        .and_then(|m| m["content"].as_array_mut())
        .and_then(|blocks| blocks.last_mut())
        .and_then(J::as_object_mut);
    if let Some(block) = last {
        block.insert("cache_control".into(), mark.clone());
    }
    if let Some(text) = body["system"].as_str().map(String::from) {
        body["system"] = json!([{"type": "text", "text": text, "cache_control": mark}]);
    }
}

impl Llm for AnthropicLlm {
    fn advertised_models(&self) -> Option<Vec<String>> {
        let url = format!("{}/v1/models", self.base);
        let response = self
            .client
            .send_within(
                Request {
                    method: "GET",
                    url: &url,
                    headers: vec![
                        ("authorization".into(), format!("Bearer {}", self.key)),
                        ("x-api-key".into(), self.key.clone()),
                        ("anthropic-version".into(), ANTHROPIC_VERSION.into()),
                    ],
                    body: None,
                    allowed_hosts: std::slice::from_ref(&self.host),
                },
                Duration::from_secs(5),
            )
            .ok()?;
        if response.status != 200 {
            return None;
        }
        let data: J = serde_json::from_slice(&response.body).ok()?;
        Some(
            data["data"]
                .as_array()?
                .iter()
                .filter_map(|m| m["id"].as_str().map(String::from))
                .collect(),
        )
    }

    fn complete(&self, req: &LlmRequest) -> Result<LlmReply, LlmError> {
        let mut body = json!({
            "model": req.model,
            "max_tokens": req.max_tokens,
            "system": req.system,
            "messages": req.messages,
        });
        if !req.tools.is_empty() {
            body["tools"] = J::from(req.tools.clone());
        }
        if self.prompt_cache {
            mark_for_the_cache(&mut body);
        }
        let url = format!("{}/v1/messages", self.base);
        let bytes = body.to_string().into_bytes();
        // One call, a retry of it included, takes at most the least of the client's own limit and
        // the time the turn has left: the first attempt gets all of it, the retry what is left after
        // the first and the wait (audit AGT10, ABU3).
        let first = req.timeout.map_or(self.timeout, |t| t.min(self.timeout));
        let started = (self.retry.now)();
        match self.attempt(&url, &bytes, &req.model, first) {
            Ok(r) => Ok(r),
            Err(Failed {
                retry_in: Some(wait),
                error,
            }) => {
                // A call with no budget of its own (the client's limit alone) tries again with
                // the same limit. One with a budget tries again only with what the first try and
                // the wait left of it, and not at all when that is too little to be worth it.
                let second = match req.timeout {
                    None => self.timeout,
                    Some(budget) => {
                        let spent = (self.retry.now)().saturating_duration_since(started);
                        match retry_budget(budget, spent, wait) {
                            Some(left) => left.min(self.timeout),
                            None => return Err(error),
                        }
                    }
                };
                (self.retry.sleeper)(wait);
                self.attempt(&url, &bytes, &req.model, second)
                    .map_err(|failed| failed.error)
            }
            Err(failed) => Err(failed.error),
        }
    }

    fn endpoint_host(&self) -> Option<String> {
        Some(self.host.clone())
    }

    /// What the proxy last said. A reading that is older than a minute is asked for again behind the
    /// answer, not inside it; only a server that has nothing to show waits, for a moment.
    fn allowance(&self) -> Option<Allowance> {
        let now = (self.retry.now)();
        let known = &*self.allowance;
        let mut state = known.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, reading)) = &state.last {
            let kept_for = if reading.is_some() {
                ALLOWANCE_TTL
            } else {
                ALLOWANCE_FAILED_TTL
            };
            if now.saturating_duration_since(*at) < kept_for {
                return reading.clone();
            }
        }
        if !state.asking {
            state.asking = true;
            let (client, readings) = (self.clone(), self.allowance.clone());
            let asked = std::thread::Builder::new()
                .name("ai-allowance".into())
                .spawn(move || {
                    let reading = client.ask_allowance();
                    let mut state = readings.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.last = Some(((client.retry.now)(), reading));
                    state.asking = false;
                    readings.told.notify_all();
                });
            if asked.is_err() {
                state.asking = false;
                return None;
            }
        }
        if let Some((at, reading)) = &state.last
            && now.saturating_duration_since(*at) < ALLOWANCE_SHOWN_FOR
        {
            return reading.clone();
        }
        let (state, _) = known
            .told
            .wait_timeout_while(state, self.allowance_wait, |s| s.asking)
            .unwrap_or_else(|e| e.into_inner());
        if state.asking {
            return None;
        }
        state.last.as_ref().and_then(|(_, a)| a.clone())
    }

    /// The call runs on a thread of its own, so that the turn can give it up: the answer is then
    /// dropped when it comes (what it cost is spent either way).
    fn complete_unless(
        &self,
        req: &LlmRequest,
        stopped: &dyn Fn() -> bool,
    ) -> Result<LlmReply, LlmError> {
        if stopped() {
            return Err(LlmError::Stopped);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let (client, asked, counted) = (self.clone(), req.clone(), Running::start(&self.running));
        let call = std::thread::Builder::new()
            .name("ai-call".into())
            .spawn(move || {
                let _counted = counted;
                let _ = tx.send(client.complete(&asked));
            });
        let Ok(call) = call else {
            return self.complete(req);
        };
        loop {
            match rx.recv_timeout(STOP_POLL) {
                Ok(reply) => {
                    return if stopped() {
                        Err(LlmError::Stopped)
                    } else {
                        reply
                    };
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if stopped() && self.running.load(Ordering::SeqCst) <= MAX_CALLS_TO_LEAVE_ONE {
                        return Err(LlmError::Stopped);
                    }
                }
                // The call ended with no answer: it panicked, and so does the turn, as before.
                Err(mpsc::RecvTimeoutError::Disconnected) => match call.join() {
                    Err(panic) => std::panic::resume_unwind(panic),
                    Ok(()) => return Err(LlmError::Unavailable(unavailable_notice())),
                },
            }
        }
    }
}

impl AnthropicLlm {
    /// One question to the proxy: `GET /key/info`, answered for the key in the `Authorization`
    /// header (LiteLLM reads the key it was called with when no `key` parameter is given). Short
    /// timeout, no retry, only the model's host, and nothing of it but the three numbers is kept:
    /// neither the key nor the body is ever logged.
    fn ask_allowance(&self) -> Option<Allowance> {
        let hosts = [self.host.clone()];
        let url = format!("{}/key/info", self.base);
        let sent = self.client.send_within(
            Request {
                method: "GET",
                url: &url,
                headers: vec![
                    ("authorization".into(), format!("Bearer {}", self.key)),
                    ("accept".into(), "application/json".into()),
                ],
                body: None,
                allowed_hosts: &hosts,
            },
            self.allowance_timeout,
        );
        match sent {
            Ok(r) if r.status == 200 => {
                let v: J = serde_json::from_slice(&r.body).ok()?;
                Allowance::from_key_info(&v)
            }
            Ok(r) => {
                eprintln!(
                    "ai: the allowance could not be read (the proxy answered {})",
                    r.status
                );
                None
            }
            Err(e) => {
                eprintln!("ai: the allowance could not be read: {e}");
                None
            }
        }
    }
}

/// What a retry has to spend: the time left of `budget` after `spent` and the `wait`, or `None`
/// when that is less than a retry is worth.
pub(crate) fn retry_budget(budget: Duration, spent: Duration, wait: Duration) -> Option<Duration> {
    let left = budget.checked_sub(spent)?.checked_sub(wait)?;
    (left >= MIN_RETRY_BUDGET).then_some(left)
}

/// The error body of an answer, as far as it says what went wrong. Both shapes of both systems are
/// read: `{"type":"error","error":{...}}` (Anthropic, and LiteLLM's Anthropic route) and
/// `{"error":{...}}` (LiteLLM's OpenAI-shaped routes), and a plain text. Nothing of it is ever shown.
#[derive(Debug, Default)]
pub(crate) struct ErrorBody {
    /// `error.type`
    kind: String,
    /// `error.litellm_error_type`
    litellm: String,
    /// `error.details.error_code` (Anthropic) or `error.code`
    code: String,
    /// `error.param`
    param: String,
    /// The message: `error.message`, or the whole text when the body is not JSON.
    message: String,
    /// The whole body, lower case, for the marker that can stand anywhere in it.
    all: String,
}

impl ErrorBody {
    pub(crate) fn parse(text: &str) -> Self {
        let all = text.to_ascii_lowercase();
        let Ok(v) = serde_json::from_str::<J>(text) else {
            return Self {
                message: text.trim().to_string(),
                all,
                ..Self::default()
            };
        };
        // `{"error": {...}}`, `{"error": "text"}` and FastAPI's `{"detail": ...}`.
        let e = match &v["error"] {
            J::Object(_) => &v["error"],
            _ => match &v["detail"] {
                J::Object(_) => &v["detail"],
                _ => &v,
            },
        };
        let text_of = |x: &J| x.as_str().unwrap_or("").to_string();
        let message = [
            &e["message"],
            &e["error"],
            &v["error"],
            &v["detail"],
            &v["message"],
        ]
        .into_iter()
        .map(text_of)
        .find(|m| !m.is_empty())
        .unwrap_or_default();
        let code = [&e["details"]["error_code"], &e["code"]]
            .into_iter()
            .map(|c| c.as_str().map_or_else(|| c.to_string(), String::from))
            .find(|c| !c.is_empty() && c != "null")
            .unwrap_or_default();
        Self {
            kind: text_of(&e["type"]),
            litellm: text_of(&e["litellm_error_type"]),
            code,
            param: text_of(&e["param"]),
            message,
            all,
        }
    }

    /// LiteLLM's own words for a key whose budget is spent, at any status: the type markers, a
    /// message that starts `Budget has been exceeded` (a tag's budget, whose type is `api_error`, too),
    /// and `ExceededBudget` anywhere (the older wording, `ExceededTokenBudget` and `ExceededBudget: User=`).
    fn is_budget_exceeded(&self) -> bool {
        self.litellm == "budget_exceeded"
            || self.kind == "budget_exceeded"
            || self
                .message
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("budget has been exceeded")
            || self.all.contains("exceededbudget")
            || self.all.contains("exceededtokenbudget")
    }

    /// Anthropic's usage tier cap: it keeps failing until the month turns, so it is not tried again.
    fn is_spend_cap(&self) -> bool {
        self.code == "enforced_spend_limit_reached"
    }

    /// Anthropic's words for the account's own limits and balance, which arrive as a 400
    /// (`You have reached your specified ... API usage limits`, `Your credit balance is too low`)
    /// beside the types of its billing, rate limit and load errors.
    fn is_provider_limit(&self) -> bool {
        let m = self.message.to_ascii_lowercase();
        m.starts_with("you have reached your")
            || m.contains("credit balance is too low")
            || matches!(
                self.kind.as_str(),
                "billing_error" | "rate_limit_error" | "overloaded_error"
            )
    }

    /// The error's own words about the model: LiteLLM's `Invalid model name passed in model=...`
    /// (`param` is `model`) and Anthropic's `model: claude-...` of a `not_found_error`.
    fn names_the_model(&self) -> bool {
        let m = self.message.to_ascii_lowercase();
        self.param == "model" || m.contains("invalid model name") || m.starts_with("model:")
    }

    /// What the log may say about it: the kind of error, no words of the provider's.
    fn kind_for_log(&self) -> String {
        let pick = [&self.litellm, &self.kind, &self.code]
            .into_iter()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| "no error type".into());
        // Only what looks like an identifier: the log never carries a sentence of the body.
        pick.chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(48)
            .collect()
    }
}

/// What an error answer means, and the one notice that is said for it.
pub(crate) fn classify(status: u16, body: &ErrorBody, model: &str) -> LlmError {
    // The key's own allowance, whatever the status: LiteLLM says so in the body.
    if body.is_budget_exceeded() {
        return LlmError::AllowanceUsed(allowance_notice());
    }
    match status {
        // Anthropic: `not_found_error` for `model: ...`; a 404 that is no error of an API (a page of
        // a proxy, a wrong base address) is not about the model.
        404 if body.kind == "not_found_error" || body.names_the_model() => {
            LlmError::Rejected(unknown_model_notice(model))
        }
        400 if body.names_the_model() => LlmError::Rejected(unknown_model_notice(model)),
        401 | 403 => LlmError::Rejected(key_refused_notice()),
        // The provider's limits, its billing, its load and its faults are the operator's and
        // pass, by themselves or by their hand; none of them is the customer's allowance.
        // The proxy's own ceiling (408) and a gateway's (504) are about time, and are said so.
        408 | 504 => LlmError::Unavailable(timeout_notice()),
        402 | 429 | 500..=599 => LlmError::Unavailable(unavailable_notice()),
        // Anthropic reports a spend limit that the account set as a 400.
        400 if body.is_provider_limit() => LlmError::Unavailable(unavailable_notice()),
        _ => LlmError::Rejected(not_accepted_notice()),
    }
}

/// A scripted model for tests: each call takes the next reply (or a closure's), and every request
/// is kept for inspection.
#[derive(Default)]
pub struct FakeLlm {
    script: Mutex<VecDeque<Result<LlmReply, LlmError>>>,
    seen: Mutex<Vec<LlmRequest>>,
    host: Mutex<Option<String>>,
    allowance: Mutex<Option<Allowance>>,
}

impl FakeLlm {
    pub fn new(script: Vec<Result<LlmReply, LlmError>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
            host: Mutex::new(None),
            allowance: Mutex::new(None),
        })
    }

    pub fn replies(script: Vec<LlmReply>) -> Arc<Self> {
        Self::new(script.into_iter().map(Ok).collect())
    }

    /// The requests the agent made, oldest first.
    pub fn requests(&self) -> Vec<LlmRequest> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// What this stand-in says of the key's allowance from now on.
    pub fn set_allowance(&self, a: Option<Allowance>) {
        *self.allowance.lock().unwrap_or_else(|e| e.into_inner()) = a;
    }

    /// Say which host this stand-in answers for, as the egress policy sees it.
    pub fn set_host(&self, host: &str) {
        *self.host.lock().unwrap_or_else(|e| e.into_inner()) = Some(host.to_string());
    }
}

impl Llm for FakeLlm {
    fn complete(&self, req: &LlmRequest) -> Result<LlmReply, LlmError> {
        self.seen
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(req.clone());
        self.script
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or_else(|| Ok(LlmReply::text("(the script ended)")))
    }

    fn endpoint_host(&self) -> Option<String> {
        self.host.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn allowance(&self) -> Option<Allowance> {
        self.allowance
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}
