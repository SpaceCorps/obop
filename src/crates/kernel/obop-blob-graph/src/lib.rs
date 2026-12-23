//! Uploaded files in Microsoft 365: one more implementation of
//! [`obop_storage::blob::BlobBytes`] (D60, D113), over Microsoft Graph, for the document library of
//! a SharePoint site or a person's OneDrive for Business (which is a site too).
//!
//! Every file has a folder of its own, named by its key, inside the folder `obop files`; in it the
//! file has the name it was uploaded with. A key is therefore found by its path, with no search
//! index to wait for, and a file somebody renames is still found.
//!
//! **Office files are kept twice.** SharePoint writes library properties into Word, Excel and
//! PowerPoint files it is given, so what comes back is not what was sent, and obop refuses content
//! that does not match its SHA-256. Beside such a file lies an exact copy with the ending
//! `.obop-original`, and that is the one obop reads.
//!
//! The access token comes from the caller, which signs the application in. No token is put in a
//! URL or an error, and none is sent to the address a download is redirected to. Nothing here has
//! been run against Microsoft: the tests use a stand-in on a loopback port.

#[cfg(any(test, feature = "test-support"))]
pub mod fake;
#[cfg(test)]
mod tests;

use obop_storage::Result;
use obop_storage::blob::{BlobBytes, Named, valid_key};
use serde_json::{Value as J, json};
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Microsoft Graph.
pub const API: &str = "https://graph.microsoft.com";
const FOLDER: &str = "obop files";
const ORIGINAL: &str = ".obop-original";
/// Endings of the files SharePoint writes properties into.
const OFFICE: [&str; 18] = [
    "doc", "docx", "docm", "dot", "dotx", "dotm", "xls", "xlsx", "xlsm", "xlsb", "xltx", "xltm",
    "ppt", "pptx", "pptm", "potx", "potm", "ppsx",
];

/// Gives an access token. The argument is a token Graph just refused, which must not come back.
pub type TokenSource = Arc<dyn Fn(Option<&str>) -> Result<String> + Send + Sync>;

#[derive(Clone)]
pub struct Config {
    pub site: Site,
    pub token: TokenSource,
    /// [`API`] (a loopback address in tests).
    pub api_base: String,
    /// The first pause between two attempts; it doubles each time.
    pub retry_pause: Duration,
    /// Attempts per request, the first included.
    pub max_attempts: u32,
}

/// A SharePoint site: its host and its path (`/sites/Team`; empty for the root site).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Site {
    pub host: String,
    pub path: String,
}

impl Site {
    /// Read the address of a site as the browser shows it. Only the site counts: an address of a
    /// page or a library inside it is cut back to the site.
    pub fn parse(text: &str) -> Result<Self> {
        const HELP: &str = "enter the address of the site, for example https://contoso.sharepoint.com/sites/Team (or of a person's OneDrive: https://contoso-my.sharepoint.com/personal/ada_contoso_com)";
        let u = url::Url::parse(text.trim()).map_err(|_| HELP)?;
        let host = u.host_str().unwrap_or("").to_ascii_lowercase();
        if u.scheme() != "https"
            || !host.ends_with(".sharepoint.com")
            || u.port().is_some()
            || !u.username().is_empty()
        {
            return Err(HELP.into());
        }
        let parts: Vec<&str> = u
            .path_segments()
            .map(|s| s.filter(|p| !p.is_empty()).collect())
            .unwrap_or_default();
        let path = match parts.as_slice() {
            [kind, name, ..]
                if ["sites", "teams", "personal"].contains(&kind.to_ascii_lowercase().as_str()) =>
            {
                format!("/{kind}/{name}")
            }
            [] => String::new(),
            _ => return Err(HELP.into()),
        };
        Ok(Self { host, path })
    }
}

type Response = ureq::http::Response<ureq::Body>;
type Sent = std::result::Result<Response, ureq::Error>;

pub struct GraphBytes {
    cfg: Config,
    agent: ureq::Agent,
    /// The id of the site's default library, asked for once.
    drive: Mutex<Option<String>>,
}

struct Item {
    id: String,
    name: String,
    folder: bool,
}

impl GraphBytes {
    pub fn new(cfg: Config) -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(300)))
            .build()
            .into();
        Self {
            cfg,
            agent,
            drive: Mutex::new(None),
        }
    }

    /// Send one request with a token, retrying what is worth retrying. The caller decides what a
    /// 404 or another 4xx means.
    fn call(&self, send: &dyn Fn(&ureq::Agent, &str) -> Sent) -> Result<Response> {
        let mut token = (self.cfg.token)(None)?;
        let mut renewed = false;
        let mut pause = self.cfg.retry_pause;
        let mut last = String::new();
        let attempts = self.cfg.max_attempts.max(1);
        let mut attempt = 1;
        while attempt <= attempts {
            let mut wait = pause;
            match send(&self.agent, &format!("Bearer {token}")) {
                Err(e) => last = format!("Microsoft Graph unreachable: {}", transport(&e)),
                Ok(r) => {
                    let status = r.status().as_u16();
                    if status == 401 && !renewed {
                        renewed = true;
                        token = (self.cfg.token)(Some(&token))?;
                        continue;
                    }
                    if status != 429 && status < 500 {
                        return Ok(r);
                    }
                    last = format!("Microsoft Graph answered HTTP {status}");
                    // What Graph asks for, within reason: somebody is waiting for the file.
                    let asked = r
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok());
                    if let Some(s) = asked {
                        wait = wait.max(Duration::from_secs(s.min(20)));
                    }
                }
            }
            if attempt < attempts {
                std::thread::sleep(wait);
                pause = pause.saturating_mul(2);
            }
            attempt += 1;
        }
        Err(format!("{last}; gave up after {attempts} attempts"))
    }

    fn get(&self, url: &str) -> Result<Response> {
        self.call(&|a, auth| a.get(url).header("Authorization", auth).call())
    }

    fn json(&self, url: &str) -> Result<J> {
        json_of(ok(self.get(url)?)?)
    }

    fn drive(&self) -> Result<String> {
        if let Some(d) = self.drive.lock().map_err(|_| "lock poisoned")?.as_ref() {
            return Ok(d.clone());
        }
        let s = &self.cfg.site;
        let base = &self.cfg.api_base;
        let site = if s.path.is_empty() {
            format!("{base}/v1.0/sites/{}", s.host)
        } else {
            format!("{base}/v1.0/sites/{}:{}", s.host, s.path)
        };
        let site = id_in(&self.json(&site)?)?;
        let drive = id_in(&self.json(&format!("{base}/v1.0/sites/{}/drive", seg(&site)))?)?;
        *self.drive.lock().map_err(|_| "lock poisoned")? = Some(drive.clone());
        Ok(drive)
    }

    /// The address of a path below `obop files`; the empty path is that folder.
    fn at(&self, path: &[&str]) -> Result<String> {
        let mut p = seg(FOLDER);
        for x in path {
            p.push('/');
            p.push_str(&seg(x));
        }
        Ok(format!(
            "{}/v1.0/drives/{}/root:/{p}",
            self.cfg.api_base,
            seg(&self.drive()?)
        ))
    }

    /// The entries of a folder, or nothing when there is no such folder.
    fn children(&self, path: &[&str]) -> Result<Option<Vec<Item>>> {
        let mut url = format!(
            "{}:/children?$select=id,name,folder&$top=200",
            self.at(path)?
        );
        let mut out = Vec::new();
        loop {
            let r = self.get(&url)?;
            if r.status().as_u16() == 404 {
                return Ok(None);
            }
            let v = json_of(ok(r)?)?;
            for i in v["value"].as_array().into_iter().flatten() {
                out.push(Item {
                    id: i["id"].as_str().unwrap_or("").into(),
                    name: i["name"].as_str().unwrap_or("").into(),
                    folder: i["folder"].is_object(),
                });
            }
            match v["@odata.nextLink"].as_str() {
                None => return Ok(Some(out)),
                // The token goes along, so the next page must be at Graph as well.
                Some(n) if n.starts_with(&format!("{}/", self.cfg.api_base)) => url = n.into(),
                Some(_) => return Err("Microsoft Graph sent a page at another address".into()),
            }
        }
    }

    /// Make a folder below the root of the library or below `obop files`; one that is there is fine.
    fn make_folder(&self, inside_ours: bool, name: &str) -> Result<()> {
        let url = if inside_ours {
            format!("{}:/children", self.at(&[])?)
        } else {
            format!(
                "{}/v1.0/drives/{}/root/children",
                self.cfg.api_base,
                seg(&self.drive()?)
            )
        };
        let body = json!({"name": name, "folder": {}, "@microsoft.graph.conflictBehavior": "fail"})
            .to_string();
        let r = self.call(&|a, auth| {
            a.post(&url)
                .header("Authorization", auth)
                .header("Content-Type", "application/json")
                .send(body.as_bytes())
        })?;
        if r.status().as_u16() == 409 {
            return Ok(());
        }
        ok(r).map(|_| ())
    }

    fn upload(&self, key: &str, name: &str, bytes: &[u8], mime: &str) -> Result<()> {
        let url = format!("{}:/content", self.at(&[key, name])?);
        let r = self.call(&|a, auth| {
            a.put(&url)
                .header("Authorization", auth)
                .header("Content-Type", mime)
                .send(bytes)
        })?;
        ok(r).map(|_| ())
    }
}

impl BlobBytes for GraphBytes {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<()> {
        self.put_named(key, bytes, Named::default())
    }

    fn put_named(&self, key: &str, bytes: &[u8], named: Named<'_>) -> Result<()> {
        check(key)?;
        // Stored before, perhaps under another name: the content is the same by definition.
        let there = self.children(&[key])?;
        if there.is_none() {
            self.make_folder(false, FOLDER)?;
            self.make_folder(true, key)?;
        }
        let name = there
            .and_then(|c| {
                c.into_iter()
                    .find(|i| !i.folder && !i.name.ends_with(ORIGINAL))
            })
            .map_or_else(|| file_name(named.name, key), |i| i.name);
        // The exact copy first: a stop between the two leaves a file that reads right.
        if office(&name) {
            self.upload(key, &format!("{name}{ORIGINAL}"), bytes, OCTETS)?;
        }
        self.upload(key, &name, bytes, mime_of(named.content_type))
    }

    fn open(&self, key: &str) -> Result<Option<Box<dyn Read + Send>>> {
        check(key)?;
        let Some(files) = self.children(&[key])? else {
            return Ok(None);
        };
        let files: Vec<Item> = files.into_iter().filter(|i| !i.folder).collect();
        let Some(f) = files
            .iter()
            .find(|i| i.name.ends_with(ORIGINAL))
            .or_else(|| files.first())
        else {
            return Ok(None);
        };
        let url = format!(
            "{}/v1.0/drives/{}/items/{}/content",
            self.cfg.api_base,
            seg(&self.drive()?),
            seg(&f.id)
        );
        let r = self.get(&url)?;
        match r.status().as_u16() {
            404 => Ok(None),
            301 | 302 | 303 | 307 | 308 => {
                let to = r
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| url::Url::parse(v).ok())
                    .filter(|u| {
                        u.scheme() == "https" || self.cfg.api_base.starts_with("http://127.")
                    })
                    .ok_or("Microsoft Graph sent no usable download address")?;
                // That address carries its own short-lived permission: the token stays here.
                let r = self
                    .agent
                    .get(to.as_str())
                    .call()
                    .map_err(|e| format!("the download failed: {}", transport(&e)))?;
                Ok(Some(Box::new(ok(r)?.into_body().into_reader())))
            }
            _ => Ok(Some(Box::new(ok(r)?.into_body().into_reader()))),
        }
    }

    fn delete(&self, key: &str) -> Result<bool> {
        check(key)?;
        let url = self.at(&[key])?;
        let r = self.call(&|a, auth| a.delete(&url).header("Authorization", auth).call())?;
        if r.status().as_u16() == 404 {
            return Ok(false);
        }
        ok(r).map(|_| true)
    }

    fn keys(&self) -> Result<Vec<String>> {
        Ok(self
            .children(&[])?
            .unwrap_or_default()
            .into_iter()
            .filter(|i| i.folder && valid_key(&i.name))
            .map(|i| i.name)
            .collect())
    }
}

const OCTETS: &str = "application/octet-stream";

fn check(key: &str) -> Result<()> {
    if valid_key(key) {
        Ok(())
    } else {
        Err("invalid blob key".into())
    }
}

/// One path segment, percent-encoded.
fn seg(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.!,".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// A name SharePoint takes: without the characters and the names it refuses, and short enough
/// that the whole path stays under its limit of 400.
fn file_name(name: &str, key: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "\"*:<>?/\\|#%".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let safe = safe.trim().trim_end_matches('.').trim();
    let (stem, ext) = match safe.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && e.chars().count() <= 10 => (s, Some(e)),
        _ => (safe, None),
    };
    let mut stem: String = stem.chars().take(100).collect();
    let device = |s: &str| {
        let s = s.to_ascii_uppercase();
        ["CON", "PRN", "AUX", "NUL", "DESKTOP"].contains(&s.as_str())
            || (s.len() == 4 && (s.starts_with("COM") || s.starts_with("LPT")))
    };
    if stem.is_empty() {
        stem = format!("file {}", &key[..12]);
    } else if stem.starts_with(['~', '.', ' ']) || stem.contains("_vti_") || device(&stem) {
        stem = format!(
            "file {}",
            stem.trim_start_matches(['~', '.', ' '])
                .replace("_vti_", "_")
        );
    }
    match ext {
        Some(e) => format!("{stem}.{e}"),
        None => stem,
    }
}

fn office(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, e)| OFFICE.contains(&e.to_ascii_lowercase().as_str()))
}

fn mime_of(s: &str) -> &str {
    let ok = s.len() <= 120
        && s.split('/').count() == 2
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/.+-_".contains(&c));
    if ok { s } else { OCTETS }
}

fn id_in(v: &J) -> Result<String> {
    v["id"]
        .as_str()
        .filter(|i| !i.is_empty())
        .map(str::to_string)
        .ok_or_else(|| "Microsoft Graph sent an answer without an id".into())
}

fn json_of(mut r: Response) -> Result<J> {
    let body = r.body_mut().read_to_string().map_err(|e| transport(&e))?;
    serde_json::from_str(&body)
        .map_err(|_| "Microsoft Graph sent an answer that is not JSON".into())
}

/// Fail with Graph's own code and message unless the reply is a success.
fn ok(mut r: Response) -> Result<Response> {
    let status = r.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(r);
    }
    let body = r.body_mut().read_to_string().unwrap_or_default();
    let v: J = serde_json::from_str(&body).unwrap_or(J::Null);
    let said: String = v["error"]["message"]
        .as_str()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect();
    let hint = match status {
        401 | 403 => {
            " (the application needs an application permission that may write to this site, granted by an administrator)"
        }
        404 => " (is the address of the site right, and may the application see it?)",
        _ => "",
    };
    let sep = if said.is_empty() { "" } else { ": " };
    Err(format!(
        "Microsoft Graph answered HTTP {status}{sep}{said}{hint}"
    ))
}

/// What went wrong on the wire, without the address.
fn transport(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(_) => "timed out".into(),
        ureq::Error::HostNotFound => "host not found".into(),
        ureq::Error::ConnectionFailed => "connection failed".into(),
        _ => "network error".into(),
    }
}
