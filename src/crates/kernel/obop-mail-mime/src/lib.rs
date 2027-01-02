//! The message as it goes out: RFC 5322 headers and the MIME parts, every part in base64 (safe
//! for any content and any line length). A message of text alone is one `text/plain` part. With
//! HTML the text and the HTML are alternatives, a picture in the HTML is related to it, and
//! attached files make the whole `multipart/mixed`. Names and subjects that are not plain ASCII
//! are RFC 2047 encoded words, file names take the forms of RFC 2231, and a long header is folded
//! at spaces. Every address was checked before; the builder still refuses a line break in a
//! given value as a last guard.

mod names;
mod parts;

pub use names::attachment_name;
use parts::{Count, Data, Out, Part};

use base64::Engine as _;

pub(crate) const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// A picture inside the HTML part.
#[derive(Debug, Clone)]
pub struct Inline {
    /// The HTML names it as `cid:<content_id>`: letters, digits, `-`, `.`, `_` and `@`.
    pub content_id: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// An attached file. The name is cleaned as [`attachment_name`] says.
#[derive(Debug, Clone)]
pub struct Attachment {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// A file that will be attached, known by its size, to say how large the message will be before
/// the file is read.
#[derive(Debug, Clone, Copy)]
pub struct Planned<'a> {
    pub name: &'a str,
    pub content_type: &'a str,
    pub len: usize,
}

fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

/// A text part of the subtype `kind`.
fn text_part(kind: &str, text: &str) -> Part<'static> {
    Part::single(
        vec![
            format!("Content-Type: text/{kind}; charset=utf-8"),
            "Content-Transfer-Encoding: base64".into(),
        ],
        Data::Bytes(crlf(text).into_bytes().into()),
    )
}

fn inline_part(logo: &Inline) -> Result<Part<'_>, String> {
    let id = &logo.content_id;
    let fits = |c: char| c.is_ascii_alphanumeric() || "-._@".contains(c);
    if id.is_empty() || id.len() > 100 || !id.chars().all(fits) {
        return Err("the id of a picture is not a plain word".into());
    }
    let extension = names::extensions(&logo.content_type)?[0];
    if !logo.content_type.starts_with("image/") {
        return Err("only a picture can be shown inside a message".into());
    }
    Ok(Part::single(
        vec![
            format!("Content-Type: {}", logo.content_type),
            "Content-Transfer-Encoding: base64".into(),
            format!("Content-ID: <{id}>"),
            format!("Content-Disposition: inline; filename=\"logo.{extension}\""),
        ],
        Data::Bytes(logo.data.as_slice().into()),
    ))
}

fn file_part<'a>(name: &str, content_type: &str, data: Data<'a>) -> Result<Part<'a>, String> {
    let name = attachment_name(name, content_type)?;
    // Text files are valid UTF-8, or they were not stored.
    let charset = if content_type.starts_with("text/") {
        "; charset=utf-8"
    } else {
        ""
    };
    Ok(Part::single(
        vec![
            format!("Content-Type: {content_type}{charset}"),
            "Content-Transfer-Encoding: base64".into(),
            names::disposition(&name),
        ],
        data,
    ))
}

/// What one message holds. `bcc` goes to the envelope only, never into a header.
#[derive(Debug, Clone)]
pub struct Message {
    pub from_name: String,
    pub from: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub reply_to: Option<String>,
    pub subject: String,
    pub text: String,
    /// The same message as HTML; the text stays beside it.
    pub html: Option<String>,
    /// A picture the HTML shows by `cid:`.
    pub logo: Option<Inline>,
    pub files: Vec<Attachment>,
    /// Without the angle brackets.
    pub message_id: String,
    /// Seconds since the Unix epoch.
    pub date: u64,
}

impl Message {
    /// Everyone the envelope names.
    pub fn recipients(&self) -> Vec<String> {
        self.to
            .iter()
            .chain(&self.cc)
            .chain(&self.bcc)
            .cloned()
            .collect()
    }

    /// The text with line breaks normalised to CRLF.
    pub fn crlf_text(&self) -> String {
        crlf(&self.text)
    }

    /// The whole message, headers and body, with CRLF line ends.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        self.write(&[], &mut out)?;
        Ok(out)
    }

    /// The number of bytes of [`Message::to_bytes`], without encoding anything.
    pub fn encoded_len(&self) -> Result<usize, String> {
        self.encoded_len_with(&[])
    }

    /// The size this message will have with the `planned` files attached after its own.
    pub fn encoded_len_with(&self, planned: &[Planned<'_>]) -> Result<usize, String> {
        let mut count = Count(0);
        self.write(planned, &mut count)?;
        Ok(count.0)
    }

    fn write(&self, planned: &[Planned<'_>], out: &mut impl Out) -> Result<(), String> {
        // The last guard, on what a caller gave and before anything is encoded or folded: a line
        // break in a value could end a header and start another one.
        let given = [&self.from_name, &self.from, &self.subject, &self.message_id]
            .into_iter()
            .chain(&self.to)
            .chain(&self.cc)
            .chain(&self.bcc)
            .chain(self.reply_to.as_ref());
        if given.into_iter().any(|v| v.contains(['\r', '\n'])) {
            return Err("a header would hold a line break".into());
        }
        let root = self.root(planned)?;
        let mut h: Vec<String> = vec![
            format!("Date: {}", rfc5322_date(self.date)),
            format!("From: {}", mailbox(&self.from_name, &self.from)),
            format!("To: {}", self.to.join(", ")),
        ];
        if !self.cc.is_empty() {
            h.push(format!("Cc: {}", self.cc.join(", ")));
        }
        if let Some(r) = &self.reply_to {
            h.push(format!("Reply-To: {r}"));
        }
        h.push(format!("Subject: {}", encode_text(&self.subject)));
        h.push(format!("Message-ID: <{}>", self.message_id));
        h.push("MIME-Version: 1.0".into());
        for line in &h {
            out.text(&fold(line));
            out.text("\r\n");
        }
        parts::write(&root, out);
        Ok(())
    }

    /// The MIME tree under the message's headers.
    fn root<'a>(&'a self, planned: &[Planned<'_>]) -> Result<Part<'a>, String> {
        let text = text_part("plain", &self.text);
        let body = match (&self.html, &self.logo) {
            (None, None) => text,
            (None, Some(_)) => return Err("a picture in a message needs an HTML part".into()),
            (Some(html), logo) => {
                let mut rich = text_part("html", html);
                if let Some(logo) = logo {
                    let picture = inline_part(logo)?;
                    rich = Part::multi("related", Some("text/html"), vec![rich, picture])?;
                }
                Part::multi("alternative", None, vec![text, rich])?
            }
        };
        if self.files.is_empty() && planned.is_empty() {
            return Ok(body);
        }
        let mut all = vec![body];
        for f in &self.files {
            let data = Data::Bytes(f.data.as_slice().into());
            all.push(file_part(&f.name, &f.content_type, data)?);
        }
        for p in planned {
            all.push(file_part(p.name, p.content_type, Data::Len(p.len))?);
        }
        Part::multi("mixed", None, all)
    }
}

/// `Name <addr>`, `"Name, Inc." <addr>` or an encoded word, or the bare address without a name.
pub fn mailbox(name: &str, addr: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        return addr.to_string();
    }
    let plain = name.chars().all(|c| c.is_ascii_graphic() || c == ' ');
    let shown = if !plain {
        encode_words(name)
    } else if name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || " !#$%&'*+-/=?^_`{|}~".contains(c))
    {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    };
    format!("{shown} <{addr}>")
}

/// A header text: as it is when plain ASCII, else encoded words.
fn encode_text(s: &str) -> String {
    let plain = s.chars().all(|c| c.is_ascii_graphic() || c == ' ') && !s.contains("=?");
    if plain && s.len() <= 900 {
        s.to_string()
    } else {
        encode_words(s)
    }
}

/// One header folded (RFC 5322 2.2.3) at spaces onto continuation lines of at most 78
/// characters where a space allows it; a longer word stays whole (`encode_text` keeps the hard
/// limit of 998). Only a space is ever replaced, by CRLF and that space, so unfolding gives the
/// line back.
fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut len = 0usize;
    for (i, word) in line.split(' ').enumerate() {
        if i > 0 {
            if len + 1 + word.len() > 78 && len > 0 {
                out.push_str("\r\n ");
                len = 1;
            } else {
                out.push(' ');
                len += 1;
            }
        }
        out.push_str(word);
        len += word.len();
    }
    out
}

/// RFC 2047 `=?UTF-8?B?...?=` words of at most 39 source bytes each (64 characters encoded, so
/// one fits on a line after `Subject: `), split on character boundaries and separated by a
/// space where `fold` may break the line (the space between two encoded words is not part of the
/// text, RFC 2047 6.2).
pub fn encode_words(s: &str) -> String {
    let mut words = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if cur.len() + c.len_utf8() > 39 {
            words.push(std::mem::take(&mut cur));
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
        .iter()
        .map(|w| format!("=?UTF-8?B?{}?=", B64.encode(w.as_bytes())))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `Tue, 18 Nov 2026 09:05:00 +0000`.
pub fn rfc5322_date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (y, m, d) = civil(days);
    // 1970-01-01 was a Thursday.
    let wd = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][(days.rem_euclid(7)) as usize];
    let mon = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ][(m - 1) as usize];
    format!(
        "{wd}, {d:02} {mon} {y} {:02}:{:02}:{:02} +0000",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Year, month and day of a day count since 1970-01-01 (Howard Hinnant's algorithm).
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}
