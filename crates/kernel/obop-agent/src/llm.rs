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
use std::sync::{Arc, Mutex};
use std::time::Duration;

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
}

/// What the model answered.
#[derive(Debug, Clone, Default)]
pub struct LlmReply {
    /// Content blocks: `{"type":"text","text"}` and `{"type":"tool_use","id","name","input"}`.
    pub content: Vec<J>,
    /// Why the model stopped: `end_turn`, `tool_use`, `max_tokens` (cut off), `refusal` ...
    pub stop_reason: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl LlmReply {
    pub fn text(s: &str) -> Self {
        Self {
            content: vec![json!({"type": "text", "text": s})],
            stop_reason: "end_turn".into(),
            input_tokens: 10,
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
}

pub trait Llm: Send + Sync {
    fn complete(&self, req: &LlmRequest) -> Result<LlmReply, LlmError>;

    /// The host this model's calls go to, when it sends them to one: the instance's egress policy
    /// is applied to it before every call (`crate::egress`). A model with no host that a policy
    /// could name answers `None`, and then an operator's list of allowed hosts cannot be applied.
    fn endpoint_host(&self) -> Option<String> {
        None
    }
}

/// What a person is told when the allowance is used.
pub fn allowance_notice() -> String {
    "This month's AI allowance is used. It starts again at the next renewal; until then everything else in obop keeps working."
        .into()
}

/// What a person is told when the provider or the proxy cannot answer, whoever's limit it is.
pub fn unavailable_notice() -> String {
    "The AI service is unavailable. Try again later.".into()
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
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_wait: MAX_RETRY_AFTER,
            default_wait: Duration::from_secs(1),
            jitter: true,
            sleeper: Arc::new(std::thread::sleep),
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

/// The Anthropic Messages client.
pub struct AnthropicLlm {
    base: String,
    key: String,
    host: String,
    client: Client,
    timeout: Duration,
    retry: RetryPolicy,
}

impl std::fmt::Debug for AnthropicLlm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnthropicLlm")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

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
        })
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
    fn attempt(&self, url: &str, body: &[u8], model: &str) -> Result<LlmReply, Failed> {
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
                timeout: Some(self.timeout),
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
        Ok(LlmReply {
            content: v["content"].as_array().cloned().unwrap_or_default(),
            stop_reason: v["stop_reason"].as_str().unwrap_or("").to_string(),
            input_tokens: v["usage"]["input_tokens"].as_u64().unwrap_or(0),
            output_tokens: v["usage"]["output_tokens"].as_u64().unwrap_or(0),
        })
    }

    /// A call that never got an answer. A timeout and a broken connection may pass; a refusal of the
    /// address (the scheme, the host, a private address) will not.
    fn transport_failure(&self, e: &NetError) -> Failed {
        eprintln!("ai: the model call failed before an answer: {e}");
        let passes = matches!(e, NetError::Timeout | NetError::Transport(_));
        Failed {
            error: LlmError::Unavailable(unavailable_notice()),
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
        let after = resp
            .header("retry-after")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .and_then(|s| Duration::try_from_secs_f64(s).ok());
        let may_pass = matches!(resp.status, 408 | 429 | 500..=599)
            && matches!(error, LlmError::Unavailable(_))
            && resp
                .header("x-should-retry")
                .is_none_or(|v| !v.trim().eq_ignore_ascii_case("false"))
            && !body.is_spend_cap();
        let retry_in = if !may_pass {
            None
        } else if let Some(a) = after {
            // A longer wait than a person should sit through is not waited for.
            (a <= self.retry.max_wait).then_some(a)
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

impl Llm for AnthropicLlm {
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
        let url = format!("{}/v1/messages", self.base);
        let bytes = body.to_string().into_bytes();
        match self.attempt(&url, &bytes, &req.model) {
            Ok(r) => Ok(r),
            Err(Failed {
                retry_in: Some(wait),
                ..
            }) => {
                (self.retry.sleeper)(wait);
                self.attempt(&url, &bytes, &req.model)
                    .map_err(|failed| failed.error)
            }
            Err(failed) => Err(failed.error),
        }
    }

    fn endpoint_host(&self) -> Option<String> {
        Some(self.host.clone())
    }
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
        402 | 408 | 429 | 500..=599 => LlmError::Unavailable(unavailable_notice()),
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
}

impl FakeLlm {
    pub fn new(script: Vec<Result<LlmReply, LlmError>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
            host: Mutex::new(None),
        })
    }

    pub fn replies(script: Vec<LlmReply>) -> Arc<Self> {
        Self::new(script.into_iter().map(Ok).collect())
    }

    /// The requests the agent made, oldest first.
    pub fn requests(&self) -> Vec<LlmRequest> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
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
}
