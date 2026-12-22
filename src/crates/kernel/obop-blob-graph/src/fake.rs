//! A stand-in for Microsoft Graph on a loopback port: one site, one library, folders that must be
//! made before a file goes in, downloads through a redirect, and Office files that come back
//! changed.

use crate::{office, seg};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct World {
    /// path -> (content, content type); a folder has no content.
    pub files: BTreeMap<String, Option<(Vec<u8>, String)>>,
    /// Answers to send first: status and extra headers.
    pub first: Vec<(u16, &'static str)>,
    /// Requests seen: method, path, whether a token came along.
    pub log: Vec<(String, String, bool)>,
    /// The token it takes, and gives to an application that signs in.
    pub good_token: String,
}

pub type W = Arc<Mutex<World>>;

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

/// Start it; returns its address.
pub fn serve(world: W) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let b = base.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let _ = one(s, &world, &b);
        }
    });
    base
}

fn one(mut s: TcpStream, world: &W, base: &str) -> std::io::Result<()> {
    let mut r = BufReader::new(s.try_clone()?);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut it = line.split_whitespace();
    let (method, target) = (
        it.next().unwrap_or("").to_string(),
        it.next().unwrap_or("").to_string(),
    );
    let (mut len, mut auth, mut mime, mut chunked) = (0usize, None, String::new(), false);
    loop {
        let mut h = String::new();
        r.read_line(&mut h)?;
        let h = h.trim();
        if h.is_empty() {
            break;
        }
        let (k, v) = h.split_once(':').unwrap_or((h, ""));
        match k.to_ascii_lowercase().as_str() {
            "content-length" => len = v.trim().parse().unwrap(),
            "authorization" => auth = Some(v.trim().to_string()),
            "content-type" => mime = v.trim().to_string(),
            "transfer-encoding" => chunked = true,
            _ => {}
        }
    }
    assert!(!chunked, "uploads must say their length");
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    let (status, head, out) = answer(world, base, &method, &target, auth.as_deref(), &mime, body);
    write!(
        s,
        "HTTP/1.1 {status} X\r\n{head}content-length: {}\r\nconnection: close\r\n\r\n",
        out.len()
    )?;
    s.write_all(&out)
}

fn answer(
    world: &W,
    base: &str,
    method: &str,
    target: &str,
    auth: Option<&str>,
    mime: &str,
    body: Vec<u8>,
) -> (u16, String, Vec<u8>) {
    let mut w = world.lock().unwrap();
    let path = decode(target.split('?').next().unwrap());
    w.log.push((method.into(), path.clone(), auth.is_some()));
    let json = |s: u16, v: J| (s, String::new(), v.to_string().into_bytes());
    let gone = || {
        json(
            404,
            json!({"error": {"code": "itemNotFound", "message": "The resource could not be found."}}),
        )
    };
    if path.ends_with("/oauth2/v2.0/token") {
        let t = w.good_token.clone();
        return json(
            200,
            json!({"token_type": "Bearer", "expires_in": 3600, "access_token": t}),
        );
    }
    // A redirected download: its address is the permission.
    if let Some(p) = path.strip_prefix("/download/") {
        return match w.files.get(p) {
            Some(Some((c, _))) => {
                let mut c = c.clone();
                if office(p) {
                    c.extend_from_slice(b"<properties/>");
                }
                (200, String::new(), c)
            }
            _ => gone(),
        };
    }
    if auth != Some(&format!("Bearer {}", w.good_token)) {
        return json(
            401,
            json!({"error": {"code": "InvalidAuthenticationToken", "message": "expired"}}),
        );
    }
    if !w.first.is_empty() {
        let (s, h) = w.first.remove(0);
        return (s, h.into(), b"{}".to_vec());
    }
    match path.as_str() {
        "/v1.0/sites/contoso.sharepoint.com:/sites/Team" => {
            return json(200, json!({"id": "contoso,a,b"}));
        }
        "/v1.0/sites/contoso,a,b/drive" => return json(200, json!({"id": "b!lib"})),
        _ => {}
    }
    let Some(rest) = path.strip_prefix("/v1.0/drives/b!lib/") else {
        return gone();
    };
    if let Some(id) = rest
        .strip_prefix("items/")
        .and_then(|r| r.strip_suffix("/content"))
    {
        // The id of a file is its path here, with the slashes replaced.
        let p = id.replace('|', "/");
        let at = format!(
            "location: {base}/download/{}\r\n",
            p.split('/').map(seg).collect::<Vec<_>>().join("/")
        );
        return (302, at, vec![]);
    }
    if method == "POST" {
        let parent = rest
            .strip_prefix("root:/")
            .and_then(|r| r.strip_suffix(":/children"))
            .unwrap_or("");
        let v: J = serde_json::from_slice(&body).unwrap();
        let name = v["name"].as_str().unwrap();
        let full = if parent.is_empty() {
            name.to_string()
        } else {
            format!("{parent}/{name}")
        };
        if !parent.is_empty() && !w.files.contains_key(parent) {
            return gone();
        }
        if w.files.contains_key(&full) {
            return json(
                409,
                json!({"error": {"code": "nameAlreadyExists", "message": "exists"}}),
            );
        }
        w.files.insert(full, None);
        return json(201, json!({"id": "f"}));
    }
    let Some(p) = rest.strip_prefix("root:/") else {
        return gone();
    };
    if let Some(p) = p.strip_suffix(":/content") {
        let parent = p.rsplit_once('/').unwrap().0;
        if !w.files.contains_key(parent) {
            return gone();
        }
        w.files.insert(p.into(), Some((body, mime.into())));
        return json(201, json!({"id": "x"}));
    }
    if let Some(p) = p.strip_suffix(":/children") {
        if !w.files.contains_key(p) {
            return gone();
        }
        let pre = format!("{p}/");
        let all: Vec<J> = w
            .files
            .iter()
            .filter(|(k, _)| k.strip_prefix(&pre).is_some_and(|r| !r.contains('/')))
            .map(|(k, v)| {
                let mut i = json!({"id": k.replace('/', "|"), "name": &k[pre.len()..]});
                i[if v.is_none() { "folder" } else { "file" }] = json!({});
                i
            })
            .collect();
        // Two to a page.
        let from: usize = target
            .split("skip=")
            .nth(1)
            .map_or(0, |n| n.parse().unwrap());
        let mut v = json!({"value": all.iter().skip(from).take(2).collect::<Vec<_>>()});
        if all.len() > from + 2 {
            let here = target.split('?').next().unwrap();
            v["@odata.nextLink"] = json!(format!("{base}{here}?skip={}", from + 2));
        }
        return json(200, v);
    }
    if method == "DELETE" {
        if !w.files.contains_key(p) {
            return gone();
        }
        let pre = format!("{p}/");
        w.files.retain(|k, _| k != p && !k.starts_with(&pre));
        return (204, String::new(), vec![]);
    }
    gone()
}
