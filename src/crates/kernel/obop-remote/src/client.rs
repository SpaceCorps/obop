use crate::Prompt;
use serde_json::{Value as J, json};

/// The longest answer read from an instance (a full page of records).
const MAX_ANSWER_BYTES: u64 = 32 * 1024 * 1024;

/// The address of an instance: `https`, or `http` to this machine only, with no query, fragment
/// or user name (the token must not leave for another place or in the clear).
pub fn instance_url(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    let lower = url.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("https://") {
        rest
    } else if let Some(rest) = lower.strip_prefix("http://") {
        let host = match rest.find(']') {
            Some(end)
                if rest.starts_with('[')
                    && matches!(rest.as_bytes().get(end + 1), None | Some(b':' | b'/')) =>
            {
                &rest[..=end]
            }
            _ => rest.split(['/', ':', '?', '#']).next().unwrap_or(""),
        };
        if !matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
            return Err(format!(
                "{url} is not https: the token is not sent over plain http, except to localhost"
            ));
        }
        rest
    } else {
        return Err(format!(
            "{url} is not the address of an instance: give it as https://HOST"
        ));
    };
    if rest.is_empty() || rest.contains(['?', '#', '@', ' ']) {
        return Err(format!(
            "{url} is not the address of an instance: give the address alone, without a query, a fragment or a user name"
        ));
    }
    Ok(url.to_string())
}

pub struct Client {
    base: String,
    http: ureq::Agent,
}

impl Client {
    pub fn new(base: &str) -> Self {
        let http = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(120)))
            .http_status_as_error(false)
            // A redirect would carry the token to another address.
            .max_redirects(0)
            .build()
            .into();
        Self {
            base: base.to_string(),
            http,
        }
    }

    pub fn sign_in(
        &self,
        user: &str,
        password: &str,
        prompt: &mut dyn Prompt,
    ) -> Result<String, String> {
        let body = json!({"username": user, "password": password});
        let mut answer = self.post("/api/auth/login", None, &body)?;
        if answer["mfa_required"] == true {
            let code = prompt.line("Two-factor code")?;
            let body = json!({"mfa_token": answer["mfa_token"], "code": code.trim()});
            answer = self.post("/api/auth/login/mfa", None, &body)?;
        }
        if answer["mfa_enrolment_required"] == true {
            return Err(
                "this account must set up two-factor sign-in first: do it in the browser".into(),
            );
        }
        answer["token"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| "the instance answered without a token".into())
    }

    /// A scoped agent token with every group the signed-in person may hand on.
    pub fn agent_token(&self, session: &str) -> Result<String, String> {
        let listed = self.get("/api/auth/agent-tokens", session)?;
        let scopes = listed["delegable"].clone();
        if scopes.as_array().is_none_or(Vec::is_empty) {
            return Err("this account has no group to put on an agent token".into());
        }
        self.issue_token(session, scopes, "obop-cli")
    }

    /// Keep a chat grant separate from the user's business permission groups.
    pub fn chat_token(&self, session: &str, write: bool) -> Result<String, String> {
        let scopes = if write {
            json!(["chat:read", "chat:continue"])
        } else {
            json!(["chat:read"])
        };
        self.issue_token(
            session,
            scopes,
            if write {
                "obop-cli chat continue"
            } else {
                "obop-cli chat read"
            },
        )
    }

    fn issue_token(&self, session: &str, scopes: J, label: &str) -> Result<String, String> {
        let body = json!({"scopes": scopes, "label": label});
        let answer = self.post("/api/auth/agent-token", Some(session), &body)?;
        answer["token"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| "the instance answered without a token".into())
    }

    /// The commands this token may run.
    pub fn commands(&self, token: &str) -> Result<Vec<J>, String> {
        match self
            .get("/api/commands", token)?
            .get_mut("commands")
            .map(J::take)
        {
            Some(J::Array(a)) => Ok(a),
            _ => Err("the instance answered without its command list".into()),
        }
    }

    pub fn call(&self, token: &str, model: &str, command: &str, input: &J) -> Result<J, String> {
        self.post(&format!("/api/{model}/{command}"), Some(token), input)
    }

    fn get(&self, path: &str, token: &str) -> Result<J, String> {
        let resp = self
            .http
            .get(format!("{}{path}", self.base))
            .header("User-Agent", "obop-cli")
            .header("Authorization", &format!("Bearer {token}"))
            .call()
            .map_err(|e| format!("cannot reach {}: {e}", self.base))?;
        answer(resp)
    }

    fn post(&self, path: &str, token: Option<&str>, body: &J) -> Result<J, String> {
        let mut req = self
            .http
            .post(format!("{}{path}", self.base))
            .header("User-Agent", "obop-cli")
            .header("Content-Type", "application/json");
        if let Some(token) = token {
            req = req.header("Authorization", &format!("Bearer {token}"));
        }
        let resp = req
            .send(body.to_string())
            .map_err(|e| format!("cannot reach {}: {e}", self.base))?;
        answer(resp)
    }
}

/// The JSON of a 2xx answer (a proposed change is one too); anything else is a refusal.
fn answer(mut resp: ureq::http::Response<ureq::Body>) -> Result<J, String> {
    let status = resp.status().as_u16();
    let text = resp
        .body_mut()
        .with_config()
        .limit(MAX_ANSWER_BYTES)
        .read_to_string()
        .map_err(|e| format!("the answer could not be read ({status}): {e}"))?;
    let body: J = serde_json::from_str(&text).unwrap_or(J::Null);
    if (200..300).contains(&status) {
        return Ok(body);
    }
    Err(match &body["error"] {
        J::String(s) => format!("{s} ({status})"),
        J::Null => format!("the instance answered {status}"),
        other => format!("{other} ({status})"),
    })
}
