//! A shared drive on a loopback port that keeps what it is given. Only what the store uses, and
//! with the rule that matters: a request that does not say it supports shared drives is told the
//! file does not exist, as Google does.

use serde_json::{Value as J, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

pub const SHARED: &str = "0ATeamDrive";

#[derive(Clone)]
pub struct File {
    pub id: String,
    pub meta: J,
    pub data: Vec<u8>,
}

#[derive(Clone, Default)]
pub struct Drive(pub Arc<Mutex<Vec<File>>>);

impl Drive {
    /// Start it; returns it with its address.
    pub fn start() -> (Self, String) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let me = Self::default();
        let d = me.clone();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let d = d.clone();
                std::thread::spawn(move || d.serve(s));
            }
        });
        (me, base)
    }

    pub fn files(&self) -> Vec<File> {
        self.0.lock().unwrap().clone()
    }

    fn serve(&self, mut s: TcpStream) {
        let Some((method, target, body)) = request(&mut s) else {
            return;
        };
        if target == "/token" {
            let t = json!({"access_token": "at", "expires_in": 3600});
            return reply(&mut s, 200, t.to_string().as_bytes());
        }
        let url = url::Url::parse(&format!("http://x{target}")).unwrap();
        let q = |k: &str| {
            url.query_pairs()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.into_owned())
        };
        if q("supportsAllDrives").as_deref() != Some("true") {
            return reply(&mut s, 404, b"{}");
        }
        let path = url.path().to_string();
        let mut files = self.0.lock().unwrap();
        let id = path.rsplit('/').next().unwrap_or("").to_string();
        let at = files.iter().position(|f| f.id == id);
        match (method.as_str(), path.as_str(), at) {
            ("POST", "/upload/drive/v3/files", _) => {
                let (meta, data) = parts(&body);
                let id = format!("file{}", files.len());
                files.push(File {
                    id: id.clone(),
                    meta,
                    data,
                });
                reply(&mut s, 200, json!({ "id": id }).to_string().as_bytes());
            }
            ("POST", "/drive/v3/files", _) => {
                let id = format!("folder{}", files.len());
                files.push(File {
                    id: id.clone(),
                    meta: serde_json::from_slice(&body).unwrap(),
                    data: vec![],
                });
                reply(&mut s, 200, json!({ "id": id }).to_string().as_bytes());
            }
            ("GET", "/drive/v3/files", _) => {
                assert_eq!(q("driveId").as_deref(), Some(SHARED));
                let asked = q("q").unwrap_or_default();
                let found: Vec<J> = files
                    .iter()
                    .filter(|f| {
                        let parent = f.meta["parents"][0].as_str().unwrap_or("");
                        let key = f.meta["properties"]["obop_blob"].as_str();
                        asked.contains(&format!("'{parent}' in parents"))
                            && (!asked.contains("value='")
                                || key.is_some_and(|k| asked.contains(&format!("value='{k}'"))))
                    })
                    .map(|f| json!({"id": f.id, "name": f.meta["name"], "properties": f.meta["properties"]}))
                    .collect();
                reply(
                    &mut s,
                    200,
                    json!({ "files": found }).to_string().as_bytes(),
                );
            }
            ("GET", _, Some(i)) => {
                let data = files[i].data.clone();
                reply(&mut s, 200, &data);
            }
            ("DELETE", _, Some(i)) => {
                files.remove(i);
                reply(&mut s, 204, b"");
            }
            _ => reply(&mut s, 404, b"{}"),
        }
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn request(s: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = s.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        let Some(end) = find(&buf, b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        let len: usize = head
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, v)| v.trim().parse().unwrap_or(0));
        if buf.len() < end + 4 + len {
            continue;
        }
        let mut first = head.lines().next()?.split(' ');
        return Some((
            first.next()?.into(),
            first.next()?.into(),
            buf[end + 4..end + 4 + len].to_vec(),
        ));
    }
}

/// The metadata and the bytes of a `multipart/related` upload.
fn parts(body: &[u8]) -> (J, Vec<u8>) {
    let line = find(body, b"\r\n").unwrap();
    let mark = [b"\r\n", &body[..line]].concat();
    let rest = &body[line + 2..];
    let meta_end = find(rest, &mark).unwrap();
    let part = |p: &[u8]| p[find(p, b"\r\n\r\n").unwrap() + 4..].to_vec();
    let meta = serde_json::from_slice(&part(&rest[..meta_end])).unwrap();
    let second = &rest[meta_end + mark.len() + 2..];
    let data_end = find(second, &mark).unwrap();
    (meta, part(&second[..data_end]))
}

fn reply(s: &mut TcpStream, status: u16, body: &[u8]) {
    let _ = write!(
        s,
        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(body);
}
