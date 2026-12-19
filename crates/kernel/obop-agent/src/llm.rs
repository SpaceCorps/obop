//! The model behind the agent: the `Llm` trait, the Anthropic Messages client that talks to the
//! SpaceCorps llmproxy (or any compatible endpoint), and a scripted fake for tests.
//!
//! Messages and tools are JSON in the Anthropic shape, so a turn's blocks (`text`, `tool_use`,
//! `tool_result`) pass through unchanged. The client never puts the key, a header or a request body
//! in an error: what a person may be shown is the `AllowanceUsed` notice or a short reason.

use obop_connectors::net::{CallLimits, Client, ClientConfig, Request};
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
}

/// The Anthropic Messages client.
pub struct AnthropicLlm {
    base: String,
    key: String,
    host: String,
    client: Client,
    timeout: Duration,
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
        let cfg = ClientConfig {
            allow_loopback,
            timeout: Duration::from_secs(60),
            max_request: 4 * 1024 * 1024,
            max_response: 4 * 1024 * 1024,
            ..ClientConfig::default()
        };
        Ok(Self {
            base,
            key: key.trim().to_string(),
            host,
            client: Client::new(cfg),
            timeout: Duration::from_secs(60),
        })
    }

    /// Whether the text of an error answer says the key's budget is spent (LiteLLM:
    /// `ExceededBudget`, "Budget has been exceeded", "max budget"; the Anthropic API: rate or
    /// credit wording).
    fn is_budget(status: u16, body: &str) -> bool {
        let b = body.to_ascii_lowercase();
        let words = b.contains("budget")
            || b.contains("exceededbudget")
            || b.contains("credit balance")
            || b.contains("quota");
        words && matches!(status, 400 | 402 | 429)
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
        let hosts = [self.host.clone()];
        let resp = self
            .client
            .send_with(
                Request {
                    method: "POST",
                    url: &url,
                    headers: vec![
                        ("x-api-key".into(), self.key.clone()),
                        ("anthropic-version".into(), ANTHROPIC_VERSION.into()),
                        ("content-type".into(), "application/json".into()),
                    ],
                    body: Some(body.to_string().into_bytes()),
                    allowed_hosts: &hosts,
                },
                CallLimits {
                    timeout: Some(self.timeout),
                    max_response: None,
                },
            )
            .map_err(|e| {
                LlmError::Unavailable(format!("the AI service could not be reached ({e})"))
            })?;
        let text = String::from_utf8_lossy(&resp.body).to_string();
        if resp.status >= 400 {
            if Self::is_budget(resp.status, &text) {
                return Err(LlmError::AllowanceUsed(allowance_notice()));
            }
            return Err(match resp.status {
                401 | 403 => LlmError::Rejected(
                    "the AI service refused this instance's key; the operator must check it".into(),
                ),
                429 => LlmError::Unavailable(
                    "the AI service is busy right now; try again in a minute".into(),
                ),
                s if s >= 500 => LlmError::Unavailable(
                    "the AI service had a problem; try again in a minute".into(),
                ),
                _ => LlmError::Rejected("the AI service did not accept the request".into()),
            });
        }
        let v: J = serde_json::from_str(&text).map_err(|_| {
            LlmError::Unavailable("the AI service answered in an unknown form".into())
        })?;
        Ok(LlmReply {
            content: v["content"].as_array().cloned().unwrap_or_default(),
            stop_reason: v["stop_reason"].as_str().unwrap_or("").to_string(),
            input_tokens: v["usage"]["input_tokens"].as_u64().unwrap_or(0),
            output_tokens: v["usage"]["output_tokens"].as_u64().unwrap_or(0),
        })
    }
}

/// What a person is told when the allowance is used.
pub fn allowance_notice() -> String {
    "This month's AI allowance is used. It starts again at the next renewal; until then everything else in obop keeps working."
        .into()
}

/// A scripted model for tests: each call takes the next reply (or a closure's), and every request
/// is kept for inspection.
#[derive(Default)]
pub struct FakeLlm {
    script: Mutex<VecDeque<Result<LlmReply, LlmError>>>,
    seen: Mutex<Vec<LlmRequest>>,
}

impl FakeLlm {
    pub fn new(script: Vec<Result<LlmReply, LlmError>>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            seen: Mutex::new(Vec::new()),
        })
    }

    pub fn replies(script: Vec<LlmReply>) -> Arc<Self> {
        Self::new(script.into_iter().map(Ok).collect())
    }

    /// The requests the agent made, oldest first.
    pub fn requests(&self) -> Vec<LlmRequest> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner()).clone()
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
}
