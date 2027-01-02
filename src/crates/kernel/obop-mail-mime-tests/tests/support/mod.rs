//! A small reader of the messages the builder writes, so the tests look at the MIME tree and not
//! at one long string.

#![allow(dead_code)]

use base64::Engine as _;
use obop_mail_mime::Message;

pub struct Entity {
    /// Unfolded, in order.
    pub headers: Vec<(String, String)>,
    /// The decoded content of a single part; empty for a multipart.
    pub body: Vec<u8>,
    pub parts: Vec<Entity>,
}

impl Entity {
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map_or("", |(_, v)| v)
    }

    /// The type without its parameters.
    pub fn kind(&self) -> &str {
        self.header("Content-Type").split(';').next().unwrap_or("")
    }

    pub fn kinds(&self) -> Vec<&str> {
        self.parts.iter().map(Entity::kind).collect()
    }

    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.body).expect("a text part is UTF-8")
    }
}

pub fn parse(message: &[u8]) -> Entity {
    assert!(message.is_ascii(), "a message is ASCII");
    entity(std::str::from_utf8(message).expect("ASCII"))
}

fn entity(text: &str) -> Entity {
    let (head, body) = text
        .split_once("\r\n\r\n")
        .expect("the headers end with an empty line");
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in head.split("\r\n") {
        assert!(!line.contains(['\r', '\n']), "a bare line break: {line:?}");
        if line.starts_with(' ') {
            headers
                .last_mut()
                .expect("a folded header")
                .1
                .push_str(line);
        } else {
            let (name, value) = line.split_once(": ").expect("a header");
            headers.push((name.to_string(), value.to_string()));
        }
    }
    let mut out = Entity {
        headers,
        body: Vec::new(),
        parts: Vec::new(),
    };
    if out.kind().starts_with("multipart/") {
        let content_type = out.header("Content-Type");
        let boundary = content_type
            .split_once("boundary=\"")
            .and_then(|(_, rest)| rest.split_once('"'))
            .expect("a quoted boundary")
            .0
            .to_string();
        let inner = body
            .strip_prefix(&format!("--{boundary}\r\n"))
            .expect("a multipart starts with its boundary");
        // At the top the closing line ends with CRLF; inside another, that CRLF is the outer's.
        let inner = inner.strip_suffix("\r\n").unwrap_or(inner);
        let inner = inner
            .strip_suffix(&format!("\r\n--{boundary}--"))
            .expect("a multipart is closed");
        out.parts = inner
            .split(&format!("\r\n--{boundary}\r\n"))
            .map(entity)
            .collect();
    } else {
        assert_eq!(out.header("Content-Transfer-Encoding"), "base64");
        assert!(body.split("\r\n").all(|l| l.len() <= 76), "base64 lines");
        out.body = base64::engine::general_purpose::STANDARD
            .decode(body.replace("\r\n", ""))
            .expect("base64");
    }
    out
}

pub fn message() -> Message {
    Message {
        from_name: "Nordlicht".into(),
        from: "post@example.com".into(),
        to: vec!["kunde@example.org".into()],
        cc: vec![],
        bcc: vec![],
        reply_to: None,
        subject: "Hello".into(),
        text: "Hello,\nworld.".into(),
        html: None,
        logo: None,
        files: vec![],
        message_id: "1@example.com".into(),
        date: 1_795_000_000,
    }
}
