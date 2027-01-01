//! Personal Google grants. The key comes only from the authenticated account.
//! Credentials are never fields of a registry model, even for an administrator.
use crate::{
    Runtime, drive,
    model::InstancePolicy,
    oauth::{self, OAuthConfig, Tokens},
    util::{now, sha256_hex},
};
use obop_storage::Fields;
use serde_json::{Value as J, json};
mod mail;

const TABLE: &str = "connector_personal_google";
const MAIL: &str = "https://www.googleapis.com/auth/gmail.readonly";
const CAL: &str = "https://www.googleapis.com/auth/calendar.events.readonly";
const RECONNECT: &str = "Connect your Google account in Customize > Security, then try again.";
fn key(owner: &str) -> String {
    format!("personal-google-{}", sha256_hex(owner.as_bytes()))
}
fn hosts(endpoint: &str) -> Vec<String> {
    // Only the compiled-in Google endpoints and drive's loopback test endpoints.
    vec![
        url::Url::parse(endpoint)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default(),
    ]
}
fn config(rt: &Runtime) -> Result<OAuthConfig, String> {
    let env = |name: &str| {
        std::env::var(name)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| {
                format!("Ask the operator to set {name} for personal Google connections.")
            })
    };
    let base = rt
        .cfg
        .public_url
        .as_ref()
        .ok_or("Set OBOP_PUBLIC_URL for personal Google connections.")?;
    let origin = url::Url::parse(base).map_err(|_| "Invalid public URL")?;
    if origin.scheme() != "https"
        && !(rt.cfg.allow_loopback
            && matches!(origin.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
    {
        return Err("Use an HTTPS public URL.".into());
    }
    if rt.secrets.source() != crate::secretbox::KeySource::Environment {
        return Err("Set OBOP_SECRET_KEY for personal Google connections.".into());
    }
    let e = drive::endpoints();
    Ok(OAuthConfig {
        auth_url: e.auth_url,
        token_url: e.token_url,
        client_id: env("OBOP_PERSONAL_GOOGLE_CLIENT_ID")?,
        client_secret: env("OBOP_PERSONAL_GOOGLE_CLIENT_SECRET")?,
        scopes: format!("{MAIL} {CAL}"),
        redirect_uri: format!("{base}/oauth/personal-google"),
        extra: vec![
            ("access_type".into(), "offline".into()),
            ("prompt".into(), "consent select_account".into()),
        ],
    })
}

fn enabled(rt: &Runtime) -> Result<(), String> {
    if let Some(why) = rt.cfg.outbound.refusal() {
        return Err(why.into());
    }
    let policy = InstancePolicy::try_load(&*rt.backend)?;
    if policy.eu_only {
        return Err("Personal Google connections are unavailable under the EU-only policy.".into());
    }
    if policy.require_dpa && std::env::var("OBOP_PERSONAL_GOOGLE_DPA").as_deref() != Ok("1") {
        return Err("Ask the operator to confirm the Google data processing agreement.".into());
    }
    if !policy.flows_enabled {
        return Err("Data flows are disabled for this instance.".into());
    }
    Ok(())
}
fn granted(t: &Tokens, scope: &str) -> bool {
    t.scope.split_whitespace().any(|s| s == scope)
}
fn credentials(rt: &Runtime, k: &str, f: &Fields) -> Result<Tokens, String> {
    let sealed = f.get("tokens").and_then(J::as_str).ok_or(RECONNECT)?;
    let raw = rt.secrets.open(k, sealed).map_err(|_| RECONNECT)?;
    Tokens::from_json(&serde_json::from_str(&raw).map_err(|_| RECONNECT)?)
        .ok_or_else(|| RECONNECT.into())
}
fn save(rt: &Runtime, k: &str, t: &Tokens, completing_consent: bool) -> Result<(), String> {
    let mut f = Fields::new();
    f.insert(
        "tokens".into(),
        rt.secrets.seal(k, &t.to_json().to_string()).into(),
    );
    // A background refresh must not cancel an in-progress reconnect.
    if completing_consent {
        f.insert("pending".into(), J::Null);
    }
    if !rt.backend.update(TABLE, k, &f)? {
        return Err(RECONNECT.into());
    }
    Ok(())
}
fn audit(rt: &Runtime, owner: &str, event: &str) {
    obop_commands::audit::record_event(&*rt.backend, now(), owner, event, owner, "personal Google");
}
impl Runtime {
    pub fn personal_callback(&self, state: &str, code: &str) -> Result<(), String> {
        enabled(self)?;
        let cfg = config(self)?;
        let (p, v) = oauth::take_state(&*self.backend, &self.secrets, state)?;
        let k = key(&p.actor);
        if p.connection != k {
            return Err(RECONNECT.into());
        }
        let _lock = self.backend.lock(&k)?;
        let f = self.backend.get(TABLE, &k)?.ok_or(RECONNECT)?;
        if f.get("pending").and_then(J::as_str) != Some(&sha256_hex(state.as_bytes())) {
            return Err(RECONNECT.into());
        }
        let t = oauth::exchange_code(&self.client, &cfg, code, &v, &hosts(&cfg.token_url))
            .map_err(|_| RECONNECT)?;
        if (!granted(&t, MAIL) && !granted(&t, CAL))
            || t.refresh_token.as_deref().is_none_or(str::is_empty)
        {
            return Err(RECONNECT.into());
        }
        save(self, &k, &t, true)?;
        audit(self, &p.actor, "personal_google_connected");
        Ok(())
    }

    pub fn personal_google(&self, owner: &str, cmd: &str, args: &J) -> Result<J, String> {
        if owner.is_empty() {
            return Err("Sign in first".into());
        }
        let k = key(owner);
        let lock = self.backend.lock(&k)?;
        let f = self.backend.get(TABLE, &k)?;
        if cmd == "disconnect" {
            self.backend.delete(TABLE, &k)?;
            oauth::end_flows(&*self.backend, &k)?;
            audit(self, owner, "personal_google_disconnected");
            return Ok(json!({"connected":false}));
        }
        let cfg = config(self);
        if cmd == "calendar_status" {
            // A sealed but unreadable grant is not the same as no connection.
            let t = f
                .as_ref()
                .filter(|row| row.contains_key("tokens"))
                .map(|row| credentials(self, &k, row))
                .transpose()?;
            return Ok(json!({"calendar":t.is_some_and(|tokens|granted(&tokens,CAL))}));
        }
        if cmd == "status" {
            let t = f.as_ref().and_then(|f| credentials(self, &k, f).ok());
            return Ok(
                json!({"setup":cfg.err().or_else(||enabled(self).err()),"connected":t.is_some(),
                "gmail":t.as_ref().is_some_and(|t|granted(t,MAIL)),"calendar":t.as_ref().is_some_and(|t|granted(t,CAL))}),
            );
        }
        enabled(self)?;
        let mut cfg = cfg?;
        if cmd == "connect" {
            if args["calendar_only"] == true {
                cfg.scopes = CAL.to_owned();
            }
            oauth::end_flows(&*self.backend, &k)?;
            let link = oauth::begin(&*self.backend, &self.secrets, &cfg, &k, owner)?;
            let state = url::Url::parse(&link)
                .map_err(|_| RECONNECT)?
                .query_pairs()
                .find(|(n, _)| n == "state")
                .ok_or(RECONNECT)?
                .1
                .into_owned();
            let mut fields = Fields::new();
            fields.insert("pending".into(), sha256_hex(state.as_bytes()).into());
            if !self.backend.update(TABLE, &k, &fields)? {
                self.backend.insert(TABLE, &k, &fields)?
            }
            return Ok(json!({"url":link}));
        }
        let mut t = credentials(self, &k, &f.ok_or(RECONNECT)?)?;
        let scope = if cmd.starts_with("calendar_") {
            CAL
        } else {
            MAIL
        };
        if !granted(&t, scope) {
            return Err(RECONNECT.into());
        }
        if t.expires_at <= now() + 60 {
            let mut fresh = oauth::refresh(
                &self.client,
                &cfg,
                t.refresh_token.as_deref().ok_or(RECONNECT)?,
                &hosts(&cfg.token_url),
            )
            .map_err(|_| RECONNECT)?;
            if fresh.scope.is_empty() {
                fresh.scope = t.scope
            }
            save(self, &k, &fresh, false)?;
            if !granted(&fresh, scope) {
                return Err(RECONNECT.into());
            }
            t = fresh;
        }
        drop(lock);
        audit(
            self,
            owner,
            match cmd {
                "calendar_events" | "calendar_window" | "calendar_busy" => "personal_calendar_read",
                "gmail_search" => "personal_gmail_search",
                _ => "personal_gmail_read",
            },
        );
        mail::read(self, &t.access_token, cmd, args)
    }
}
