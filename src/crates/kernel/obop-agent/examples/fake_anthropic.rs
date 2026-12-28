//! A stand-in for the llmproxy, for trying the agent by hand: `cargo run -p obop-agent --example
//! fake_anthropic -- 4010`, then start obop with `OBOP_AI_BASE_URL=http://127.0.0.1:4010`,
//! `OBOP_AI_KEY=anything`, `OBOP_CONNECTORS_ALLOW_LOOPBACK=1`. It answers the Messages shape with
//! a fixed script and calls no real model. A second number is how many milliseconds each answer takes
//! (none by default), for a model that thinks; it answers many callers at once. The script:
//!
//! - a user text with "create" asks for `lead__create`, with "list" or "leads" for `lead__list`;
//! - "budget" answers what the llmproxy answers for a key whose budget is spent: HTTP 422 (the
//!   status of the pinned LiteLLM, v1.106.2) with the body of its Anthropic route;
//! - "workspace limit" answers Anthropic's own spend limit of an account (HTTP 400), which is the
//!   operator's and never the customer's allowance; "unknown model" answers HTTP 404
//!   `not_found_error` for the model the instance asked; "long answer" a reply that ran into the
//!   length limit (`max_tokens`); "cut off call" one that ran into it inside a tool call, which the
//!   agent must not run; "refuse" a refusal (`stop_reason` `refusal`);
//! - "wait 3 seconds" takes that long for the first answer, "then wait 3 seconds" for the one after a
//!   tool result, so that a person sees what a slow model looks like;
//! - "create two" asks for two leads at once; "as a table" answers with a wide Markdown table, "very
//!   long" with many paragraphs (each after the tool results, when the text asks for a tool too);
//! - "ask me" calls `ask_user` with two questions (`Colour`, one of "Blue" or "Green", and `Extras`,
//!   any of "A frame", "A light" or "A stand"); the message that answers them gets "Thanks, noted."
//!   and the answers back;
//! - "which model" says the model that the request asked for;
//! - after a tool result it says what the tool answered;
//! - anything else gets a greeting.
//!
//! The error bodies are the shapes of the real systems (docs.litellm.ai "Error reference";
//! platform.claude.com/docs/en/api/errors), so that what the panel shows for them is what a customer
//! of the hosted service would see.

use serde_json::{Value as J, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

/// The words of one message. A text may come as a string or as the blocks it is short for.
fn words_of(content: &J) -> Option<String> {
    if let Some(text) = content.as_str() {
        return Some(text.to_string());
    }
    let said: Vec<&str> = content
        .as_array()?
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect();
    (!said.is_empty()).then(|| said.join("\n"))
}

/// The words of the person's latest message, lower case. A message of tool results has none.
fn asked(body: &J) -> String {
    body["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .filter(|m| m["role"] == "user")
        .find_map(|m| words_of(&m["content"]))
        .unwrap_or_default()
        .to_lowercase()
}

/// How long this answer takes: "wait N seconds" for the first one, "then wait N seconds" for the
/// one after a tool result.
fn pause(body: &J) -> std::time::Duration {
    let said = asked(body);
    let after_tool = body["messages"]
        .as_array()
        .and_then(|m| m.last())
        .and_then(|m| m["content"].as_array())
        .is_some_and(|blocks| blocks.iter().any(|b| b["type"] == "tool_result"));
    let secs = said
        .match_indices("wait ")
        .filter(|(at, _)| said[..*at].ends_with("then ") == after_tool)
        .find_map(|(at, w)| {
            let rest = &said[at + w.len()..];
            let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
            n.parse::<u64>().ok()
        })
        .unwrap_or(0);
    std::time::Duration::from_secs(secs.min(60))
}

const TABLE: &str = "## Open leads\n\nYou have **three** open leads. The biggest is *Acme renewal*.\n\n| Lead | Contact | Stage | Expected value | Next step | Last activity |\n| --- | --- | --- | ---: | --- | --- |\n| Acme renewal | Erika Example | Qualified | 12,500.00 EUR | Send the quote | 21 December |\n| New office furniture | Jan Kowalski | New | 3,200.00 EUR | Call back after the holidays | 18 December |\n| Website relaunch | Maija Meikäläinen | Negotiation | 48,000.00 EUR | Agree the start date | 23 December |\n\nWhat I would do next:\n\n1. Send Acme the quote.\n2. Call Jan after the holidays.\n\n- `lead.list` found all of them\n- Nothing was changed";

/// The answer the person asked for by its look, if they did.
fn shaped(said: &str) -> Option<J> {
    let text = if said.contains("as a table") {
        TABLE.to_string()
    } else if said.contains("very long") {
        let mut text = String::from("This is the first line of a very long answer.");
        for n in 1..=40 {
            text.push_str(&format!(
                "\n\nParagraph {n}. The invoices of this month were compared with the orders they came from, and each difference was written down with the reason for it."
            ));
        }
        text
    } else {
        return None;
    };
    Some(json!({"content": [{"type": "text", "text": text}],
                "stop_reason": "end_turn", "usage": {"input_tokens": 40, "output_tokens": 400}}))
}

/// Whether `said` holds `words` as words of their own ("task me" does not hold "ask me").
fn mentions(said: &str, words: &str) -> bool {
    said.match_indices(words).any(|(at, _)| {
        let edge = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
        edge(said[..at].chars().next_back()) && edge(said[at + words.len()..].chars().next())
    })
}

/// Whether the message before the latest one is the assistant's and asked with `ask_user`: the
/// server writes what was asked into the history of the next turn.
fn after_questions(body: &J) -> bool {
    body["messages"]
        .as_array()
        .and_then(|m| m.len().checked_sub(2).and_then(|n| m.get(n)))
        .filter(|m| m["role"] == "assistant")
        .and_then(|m| words_of(&m["content"]))
        .is_some_and(|said| said.contains("[Asked the person with ask_user"))
}

/// The two questions of "ask me".
fn two_questions() -> J {
    json!({"content": [{"type": "tool_use", "id": "toolu_fake_ask", "name": "ask_user", "input": {"questions": [
               {"header": "Colour", "question": "Which colour should the new sign be?", "options": [
                   {"label": "Blue", "description": "The colour the shop already uses"},
                   {"label": "Green", "description": "A calmer look"}]},
               {"header": "Extras", "question": "What should come with the sign?", "multiple": true, "options": [
                   {"label": "A frame", "description": "Aluminium, silver"},
                   {"label": "A light", "description": "For the evenings"},
                   {"label": "A stand", "description": "To put it on the pavement"}]}]}}],
           "stop_reason": "tool_use", "usage": {"input_tokens": 30, "output_tokens": 60}})
}

fn text_reply(text: &str) -> J {
    json!({"content": [{"type": "text", "text": text}],
           "stop_reason": "end_turn", "usage": {"input_tokens": 20, "output_tokens": 12}})
}

fn reply_for(body: &J) -> (u16, J) {
    let person = asked(body);
    let last = body["messages"]
        .as_array()
        .and_then(|m| m.last())
        .cloned()
        .unwrap_or(J::Null);
    // What the blocks of one kind say. A text may come as a string or as the blocks it is short for.
    let blocks = last["content"].as_array().cloned().unwrap_or_default();
    let of_kind = |kind: &str, field: &str| -> Vec<String> {
        blocks
            .iter()
            .filter(|b| b["type"] == kind)
            .filter_map(|b| b[field].as_str().map(String::from))
            .collect()
    };
    // A tool result: summarise it.
    let results = of_kind("tool_result", "content");
    if !results.is_empty() {
        if let Some(answer) = shaped(&person) {
            return (200, answer);
        }
        let said = results.join(" ");
        let short: String = said.chars().take(160).collect();
        return (
            200,
            json!({"content": [{"type": "text", "text": format!("The tool answered: {short}")}],
                   "stop_reason": "end_turn", "usage": {"input_tokens": 40, "output_tokens": 12}}),
        );
    }
    let written = words_of(&last["content"]).unwrap_or_default();
    let said = written.to_lowercase();
    if mentions(&said, "ask me") {
        return (200, two_questions());
    }
    if after_questions(body) {
        return (200, text_reply(&format!("Thanks, noted.\n\n{written}")));
    }
    if mentions(&said, "which model") {
        let model = body["model"].as_str().unwrap_or("unknown");
        return (200, text_reply(&format!("You are talking to {model}.")));
    }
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
    let wants_a_tool = ["create", "list", "leads"].iter().any(|w| said.contains(w));
    if !wants_a_tool && let Some(answer) = shaped(&said) {
        return (200, answer);
    }
    let two = said.contains("create two");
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
        Some((name, input)) if two => (
            200,
            json!({"content": [
                       {"type": "text", "text": "I will create both leads."},
                       {"type": "tool_use", "id": "toolu_fake_1", "name": name, "input": input},
                       {"type": "tool_use", "id": "toolu_fake_2", "name": name, "input": input}],
                   "stop_reason": "tool_use", "usage": {"input_tokens": 30, "output_tokens": 16}}),
        ),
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

/// Answer every caller of `listener`, each on a thread of its own, `delay` after its question was
/// read. `said` is told what was asked and answered.
pub fn serve(listener: TcpListener, delay: Duration, said: fn(&str)) {
    for stream in listener.incoming() {
        let Ok(s) = stream else { continue };
        std::thread::spawn(move || answer(s, delay, said));
    }
}

fn answer(mut s: TcpStream, delay: Duration, said: fn(&str)) {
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
                         "budget_reset_at": "2027-01-01T00:00:00Z"}});
        said("request: key info");
        send(&mut s, 200, &out);
        return;
    }
    let body: J = text
        .split_once("\r\n\r\n")
        .and_then(|(_, b)| serde_json::from_str(b).ok())
        .unwrap_or(J::Null);
    let tools = body["tools"].as_array().map_or(0, Vec::len);
    let (status, out) = reply_for(&body);
    std::thread::sleep(delay + pause(&body));
    said(&format!(
        "request: {tools} tools offered, answering {status}"
    ));
    send(&mut s, status, &out);
}

fn send(s: &mut TcpStream, status: u16, body: &J) {
    let body = body.to_string();
    let reply = format!(
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = s.write_all(reply.as_bytes());
}

fn main() {
    let mut args = std::env::args().skip(1);
    let port = args.next().unwrap_or_else(|| "4010".into());
    let delay = args.next().and_then(|ms| ms.parse().ok()).unwrap_or(0);
    let listener = TcpListener::bind(format!("127.0.0.1:{port}")).expect("bind");
    eprintln!("fake anthropic on http://127.0.0.1:{port}");
    serve(listener, Duration::from_millis(delay), |line| {
        eprintln!("{line}");
    });
}
