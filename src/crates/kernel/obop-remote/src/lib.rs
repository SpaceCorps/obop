//! `obop login`, `logout`, `whoami` and `obop remote`: the command line as a client of a running
//! instance. Sign-in uses the instance's own routes (`/api/auth/login`, the second factor, and
//! `/api/auth/agent-token`); commands go to `POST /api/{model}/{command}`, so the instance applies
//! the same permissions, masking and approvals as everywhere else.
//!
//! By default the stored token is a scoped agent token, so a change that needs approval is only
//! proposed. `--as-me` keeps the person's own 12 hour session instead. The password is read from
//! the terminal and never stored.

mod client;
mod session;

pub use client::{Client, instance_url};
pub use session::{Session, config_dir};

use serde_json::{Map, Value as J};
use std::io::{BufRead, IsTerminal, Write};

pub const USAGE: &str = "usage:
  obop login --url https://HOST [--user NAME] [--as-me | --token-stdin | --chat-access read|continue]
  obop logout
  obop whoami
  obop remote upload FILE... [--field MODEL.FIELD [--record ID]] [--content-type TYPE]
  obop remote commands [TEXT]
  obop remote call MODEL COMMAND [KEY=TEXT | KEY:=JSON | KEY=@FILE | KEY:=@FILE]... [--data JSON]";

/// Where the person's answers come from: the terminal, or a test.
pub trait Prompt {
    fn line(&mut self, question: &str) -> Result<String, String>;
    fn secret(&mut self, question: &str) -> Result<String, String>;
}

/// The terminal; a secret is not echoed. When standard input is not a terminal, lines are read
/// from it, so a script can pipe a token in.
pub struct Terminal;

impl Prompt for Terminal {
    fn line(&mut self, question: &str) -> Result<String, String> {
        eprint!("{question}: ");
        std::io::stderr().flush().ok();
        let mut s = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut s)
            .map_err(|e| format!("cannot read the answer: {e}"))?;
        Ok(s.trim_end_matches(['\r', '\n']).to_string())
    }

    fn secret(&mut self, question: &str) -> Result<String, String> {
        if std::io::stdin().is_terminal() {
            rpassword::prompt_password(format!("{question}: "))
                .map_err(|e| format!("cannot read the answer: {e}"))
        } else {
            self.line(question)
        }
    }
}

/// Run one of the remote commands; `args` starts with `login`, `logout`, `whoami` or `remote`.
/// The text to print on standard output, or the message of the refusal.
pub fn run(
    args: &[&str],
    dir: &std::path::Path,
    prompt: &mut dyn Prompt,
) -> Result<String, String> {
    match args {
        ["login", rest @ ..] => login(rest, dir, prompt),
        ["logout"] => Ok(if Session::remove(dir)? {
            "Signed out: the stored token is deleted. An agent token also stays valid on the instance until it expires or you revoke it in Customize, Security.".into()
        } else {
            "Not signed in.".into()
        }),
        ["whoami"] => whoami(dir),
        ["remote", "commands", text @ ..] if text.len() <= 1 => {
            commands(dir, text.first().copied())
        }
        ["remote", "call", model, command, rest @ ..] => call(dir, model, command, rest),
        _ => Err(USAGE.into()),
    }
}

fn login(args: &[&str], dir: &std::path::Path, prompt: &mut dyn Prompt) -> Result<String, String> {
    let (mut url, mut user, mut as_me, mut token_stdin) = (None, None, false, false);
    let mut chat_access = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match *a {
            "--chat-access" if chat_access.is_none() => {
                chat_access = Some(match it.next().copied() {
                    Some("read") => false,
                    Some("continue") => true,
                    _ => return Err(USAGE.into()),
                });
            }
            "--url" => url = it.next().copied(),
            "--user" => user = it.next().copied(),
            "--as-me" => as_me = true,
            "--token-stdin" => token_stdin = true,
            _ => return Err(USAGE.into()),
        }
    }
    if chat_access.is_some() && (as_me || token_stdin) {
        return Err(USAGE.into());
    }
    let url = instance_url(url.ok_or(USAGE)?)?;
    let client = Client::new(&url);
    let session = if token_stdin {
        let token = prompt.secret("Token")?.trim().to_string();
        if token.is_empty() {
            return Err("no token was given".into());
        }
        // Refused here rather than at the first command.
        client.commands(&token)?;
        Session {
            url,
            user: String::new(),
            kind: "token".into(),
            token,
        }
    } else {
        let user = match user {
            Some(u) => u.to_string(),
            None => prompt.line("User name")?,
        };
        let password = prompt.secret("Password")?;
        let own = client.sign_in(&user, &password, prompt)?;
        let (token, kind) = if as_me {
            (own, "session")
        } else if let Some(write) = chat_access {
            (client.chat_token(&own, write)?, "agent")
        } else {
            (client.agent_token(&own)?, "agent")
        };
        Session {
            url,
            user,
            kind: kind.into(),
            token,
        }
    };
    session.save(dir)?;
    Ok(format!(
        "Signed in to {}{}.\n{}",
        session.url,
        if session.user.is_empty() {
            String::new()
        } else {
            format!(" as {}", session.user)
        },
        match session.kind.as_str() {
            "agent" if chat_access == Some(true) =>
                "Stored an agent token to read all your chats and continue existing conversations without tools.",
            "agent" if chat_access == Some(false) =>
                "Stored an agent token to read all your chats.",
            "agent" =>
                "Stored an agent token with your groups: changes that need approval are only proposed.",
            "session" => "Stored your own session, which ends within 12 hours.",
            _ => "Stored the token you gave.",
        }
    ))
}

fn signed_in(dir: &std::path::Path) -> Result<(Session, Client), String> {
    let s = Session::load(dir)?.ok_or("not signed in: run `obop login --url https://HOST`")?;
    let client = Client::new(&instance_url(&s.url)?);
    Ok((s, client))
}

fn whoami(dir: &std::path::Path) -> Result<String, String> {
    let (s, client) = signed_in(dir)?;
    let commands = client.commands(&s.token)?;
    let mut models: Vec<&str> = commands
        .iter()
        .filter_map(|c| c["id"].as_str()?.split_once('.').map(|(m, _)| m))
        .collect();
    models.sort_unstable();
    models.dedup();
    Ok(format!(
        "instance: {}\nuser: {}\ntoken: {}\ncommands: {}\nmodels: {}",
        s.url,
        if s.user.is_empty() {
            "(unknown)"
        } else {
            &s.user
        },
        s.kind,
        commands.len(),
        models.join(", ")
    ))
}

fn commands(dir: &std::path::Path, text: Option<&str>) -> Result<String, String> {
    let (s, client) = signed_in(dir)?;
    let lines: Vec<String> = client
        .commands(&s.token)?
        .iter()
        .filter_map(|c| {
            let id = c["id"].as_str()?;
            let description = c["description"].as_str().unwrap_or("");
            if text.is_some_and(|t| !id.contains(t) && !description.contains(t)) {
                return None;
            }
            let approval = if c["needs_approval"] == true {
                " (needs approval)"
            } else {
                ""
            };
            Some(format!("{id}{approval}  {description}"))
        })
        .collect();
    Ok(lines.join("\n"))
}

fn call(
    dir: &std::path::Path,
    model: &str,
    command: &str,
    rest: &[&str],
) -> Result<String, String> {
    for part in [model, command] {
        if part.is_empty() || !part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("{part} is not a model or command name"));
        }
    }
    let input = input_of(rest)?;
    let (s, client) = signed_in(dir)?;
    let answer = client.call(&s.token, model, command, &input)?;
    serde_json::to_string_pretty(&answer).map_err(|e| e.to_string())
}

/// The JSON body of a call: `--data` first, then each `key=text`, `key:=json` or `key=@file`.
pub fn input_of(args: &[&str]) -> Result<J, String> {
    let mut out = Map::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if *a == "--data" {
            let text = it.next().ok_or(USAGE)?;
            match serde_json::from_str::<J>(text) {
                Ok(J::Object(o)) => out.extend(o),
                _ => return Err("--data takes a JSON object".into()),
            }
            continue;
        }
        let (key, value) = a
            .split_once('=')
            .ok_or_else(|| format!("{a} is not KEY=VALUE"))?;
        let (key, json) = match key.strip_suffix(':') {
            Some(key) => (key, true),
            None => (key, false),
        };
        let text = match value.strip_prefix('@') {
            Some(file) => {
                std::fs::read_to_string(file).map_err(|e| format!("cannot read {file}: {e}"))?
            }
            None => value.to_string(),
        };
        let value = if json {
            serde_json::from_str(&text).map_err(|e| format!("{key} is not JSON: {e}"))?
        } else {
            J::String(text)
        };
        if key.is_empty() {
            return Err(format!("{a} has no key"));
        }
        out.insert(key.to_string(), value);
    }
    Ok(J::Object(out))
}
