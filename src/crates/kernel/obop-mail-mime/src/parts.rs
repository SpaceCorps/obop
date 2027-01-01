//! The MIME tree of a message and how it is written, or only counted.

use std::borrow::Cow;
use std::fmt::Write as _;

use base64::Engine as _;

use crate::{B64, fold};

/// What a part holds: its bytes, or only how many there will be (a size is asked for before a
/// file is read).
pub(crate) enum Data<'a> {
    Bytes(Cow<'a, [u8]>),
    Len(usize),
}

impl Data<'_> {
    fn len(&self) -> usize {
        match self {
            Data::Bytes(b) => b.len(),
            Data::Len(n) => *n,
        }
    }
}

pub(crate) enum Body<'a> {
    Single(Data<'a>),
    Multi {
        boundary: String,
        parts: Vec<Part<'a>>,
    },
}

/// One MIME entity. The header lines are written as they are: short, or folded by their maker.
pub(crate) struct Part<'a> {
    pub headers: Vec<String>,
    pub body: Body<'a>,
}

impl<'a> Part<'a> {
    pub fn single(headers: Vec<String>, data: Data<'a>) -> Self {
        Self {
            headers,
            body: Body::Single(data),
        }
    }

    /// `multipart/<subtype>`; `root` names the type of its first part (`multipart/related`).
    pub fn multi(subtype: &str, root: Option<&str>, parts: Vec<Part<'a>>) -> Result<Self, String> {
        let boundary = boundary()?;
        let root = root.map_or_else(String::new, |t| format!(" type=\"{t}\";"));
        let content_type =
            format!("Content-Type: multipart/{subtype};{root} boundary=\"{boundary}\"");
        Ok(Self {
            headers: vec![fold(&content_type)],
            body: Body::Multi { boundary, parts },
        })
    }
}

/// `=_` is in no base64 line, so no content can hold the boundary.
fn boundary() -> Result<String, String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| "no random bytes for the message".to_string())?;
    let mut out = String::from("=_obop_");
    for b in random {
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

/// Where a message is written to.
pub(crate) trait Out {
    fn text(&mut self, s: &str);
    /// The data in base64, in lines of 76 characters, each with its CRLF.
    fn base64(&mut self, data: &Data<'_>);
}

impl Out for Vec<u8> {
    fn text(&mut self, s: &str) {
        self.extend_from_slice(s.as_bytes());
    }

    fn base64(&mut self, data: &Data<'_>) {
        let Data::Bytes(bytes) = data else {
            unreachable!("only a count has a part without bytes");
        };
        for line in B64.encode(bytes).as_bytes().chunks(76) {
            self.extend_from_slice(line);
            self.extend_from_slice(b"\r\n");
        }
    }
}

/// Only the number of bytes.
pub(crate) struct Count(pub usize);

impl Out for Count {
    fn text(&mut self, s: &str) {
        self.0 = self.0.saturating_add(s.len());
    }

    fn base64(&mut self, data: &Data<'_>) {
        let chars = data.len().div_ceil(3).saturating_mul(4);
        let lines = chars.div_ceil(76).saturating_mul(2);
        self.0 = self.0.saturating_add(chars).saturating_add(lines);
    }
}

pub(crate) fn write(part: &Part<'_>, out: &mut impl Out) {
    for header in &part.headers {
        out.text(header);
        out.text("\r\n");
    }
    out.text("\r\n");
    match &part.body {
        Body::Single(data) => out.base64(data),
        Body::Multi { boundary, parts } => {
            for child in parts {
                out.text("--");
                out.text(boundary);
                out.text("\r\n");
                write(child, out);
                // The line break before a boundary belongs to the boundary: an empty part
                // needs one of its own to keep the blank line after its headers.
                if matches!(&child.body, Body::Single(data) if data.len() == 0) {
                    out.text("\r\n");
                }
            }
            out.text("--");
            out.text(boundary);
            out.text("--\r\n");
        }
    }
}
