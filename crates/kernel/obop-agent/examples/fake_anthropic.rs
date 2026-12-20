//! A stand-in for the llmproxy, for trying the agent by hand: `cargo run -p obop-agent --example
//! fake_anthropic -- 4010`, then start obop with `OBOP_AI_BASE_URL=http://127.0.0.1:4010`,
//! `OBOP_AI_KEY=anything`, `OBOP_CONNECTORS_ALLOW_LOOPBACK=1`. It answers the Messages shape with
//! a fixed script and calls no real model:
//!
//! - a user text with "create" asks for `lead__create`, with "list" or "leads" for `lead__list`;
//! - "budget" answers what the llmproxy answers for a key whose budget is spent: HTTP 422 (the
//!   status of the pinned LiteLLM, v1.106.2) with the body of its Anthropic route;
//! - "workspace limit" answers Anthropic's own spend limit of an account (HTTP 400), which is the
//!   operator's and never the customer's allowance; "unknown model" answers HTTP 404
//!   `not_found_error` for the model the instance asked; "long answer" a reply that ran into the
//!   length limit (`max_tokens`); "cut off call" one that ran into it inside a tool call, which the
//!   agent must not run; "refuse" a refusal (`stop_reason` `refusal`);
//! - after a tool result it says what the tool answered;
//! - anything else gets a greeting.
//!
//! The error bodies are the shapes of the real systems (docs.litellm.ai "Error reference";
//! platform.claude.com/docs/en/api/errors), so that what the panel shows for them is what a customer
//! of the hosted service would see.

use serde_json::{Value as J, json};
use std::io::{Read, Write};
use std::net::TcpListener;

fn reply_for(body: &J) -> (u16, J) {
    let last = body["messages"]
        .as_array()
        .and_then(|m| m.last())
        .cloned()
        .unwrap_or(J::Null);
    // A tool result: summarise it.
    if let Some(blocks) = last["content"].as_array() {
        let said: String = blocks
            .iter()
            .filter(|b| b["type"] == "tool_result")
            .filter_map(|b| b["content"].as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let short: String = said.chars().take(160).collect();
        return (
            200,
            json!({"content": [{"type": "text", "text": format!("The tool answered: {short}")}],
                   "stop_reason": "end_turn", "usage": {"input_tokens": 40, "output_tokens": 12}}),
        );
    }
    let said = last["content"].as_str().unwrap_or("").to_lowercase();
    if said.contains("budget") {
        return (
            422,
            json!({"type": "error", "error": {
                "type": "invalid_request_error",
                "message": "Budget has been exceeded! Key=sk-...x1z Current cost: 20.4, Max budget: 20.0",
                "litellm_error_type": "budget_exceeded"}}),
        );
    }
    if said.contains("workspace limit") {
        return (
            400,
            json!({"type": "error", "error": {
                "type": "invalid_request_error",
                "message": "You have reached your specified workspace API usage limits. You will regain access on 2027-01-01 at 00:00 UTC."},
                "request_id": "req_fake"}),
        );
    }
    if said.contains("unknown model") {
        let model = body["model"].as_str().unwrap_or("");
        return (
            404,
            json!({"type": "error", "error": {
                "type": "not_found_error", "message": format!("model: {model}")},
                "request_id": "req_fake"}),
        );
    }
    if said.contains("long answer") {
        return (
            200,
            json!({"content": [{"type": "text", "text": "This answer is cut off by the length limit and"}],
                   "stop_reason": "max_tokens", "usage": {"input_tokens": 20, "output_tokens": 2048}}),
        );
    }
    if said.contains("cut off call") {
        return (
            200,
            json!({"content": [
                       {"type": "text", "text": "I will create the lead."},
                       {"type": "tool_use", "id": "toolu_fake_cut", "name": "lead__create", "input": {}}],
                   "stop_reason": "max_tokens", "usage": {"input_tokens": 20, "output_tokens": 2048}}),
        );
    }
    if said.contains("refuse") {
        return (
            200,
            json!({"content": [], "stop_reason": "refusal",
                   "usage": {"input_tokens": 20, "output_tokens": 0}}),
        );
    }
    let tool = if said.contains("create") {
        Some((
            "lead__create",
            json!({"title": "Created by the fake agent"}),
        ))
    } else if said.contains("list") || said.contains("leads") {
        Some(("lead__list", json!({})))
    } else {
        None
    };
    // With many tools the agent offers only search_tools and call_tool: go through call_tool.
    let names: Vec<&str> = body["tools"]
        .as_array()
        .map(|t| t.iter().filter_map(|x| x["name"].as_str()).collect())
        .unwrap_or_default();
    let tool = tool.map(|(name, input)| {
        if !names.contains(&name) && names.contains(&"call_tool") {
            ("call_tool", json!({"name": name, "arguments": input}))
        } else {
            (name, input)
        }
    });
    match tool {
        Some((name, input)) => (
            200,
            json!({"content": [{"type": "tool_use", "id": "toolu_fake_1", "name": name, "input": input}],
                   "stop_reason": "tool_use", "usage": {"input_tokens": 30, "output_tokens": 8}}),
        ),
        None => (
            200,
            json!({"content": [{"type": "text", "text": "Hello from the fake model."}],
                   "stop_reason": "end_turn", "usage": {"input_tokens": 20, "output_tokens": 6}}),
        ),
    }
}

fn main() {
    let port = std::env::args().nth(1).unwrap_or_else(|| "4010".into());
    let listener = TcpListener::bind(format!("127.0.0.1:{port}")).expect("bind");
    eprintln!("fake anthropic on http://127.0.0.1:{port}");
    for stream in listener.incoming() {
        let Ok(mut s) = stream else { continue };
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let n = s.read(&mut chunk).unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buf).to_string();
            if let Some(h) = text.find("\r\n\r\n") {
                let len = text[..h]
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if buf.len() >= h + 4 + len {
                    break;
                }
            }
        }
        let text = String::from_utf8_lossy(&buf).to_string();
        // The proxy's key information (LiteLLM `GET /key/info`, answered for the key in the
        // Authorization header): what the real proxy sends for a key with a monthly budget.
        let first = text.lines().next().unwrap_or("");
        if first.starts_with("GET /key/info") {
            let out = json!({"key": "sk-fake", "info": {"spend": 1.25, "max_budget": 4.0,
                             "budget_reset_at": "2027-01-01T00:00:00Z"}})
            .to_string();
            eprintln!("request: key info");
            let reply = format!(
                "HTTP/1.1 200 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                out.len()
            );
            let _ = s.write_all(reply.as_bytes());
            continue;
        }
        let body: J = text
            .split_once("\r\n\r\n")
            .and_then(|(_, b)| serde_json::from_str(b).ok())
            .unwrap_or(J::Null);
        let tools = body["tools"].as_array().map_or(0, Vec::len);
        let (status, out) = reply_for(&body);
        eprintln!("request: {} tools offered, answering {status}", tools);
        let out = out.to_string();
        let reply = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
            out.len()
        );
        let _ = s.write_all(reply.as_bytes());
    }
}
