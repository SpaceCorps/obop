//! What a file is called in a message.

use std::fmt::Write as _;

/// The longest name, in characters, extension included.
const MAX_NAME: usize = 120;

/// The content types a file is sent as (those a file field takes), each with the extensions that
/// fit it; the first is added to a name that has none of them.
const TYPES: [(&str, &[&str]); 14] = [
    ("application/pdf", &["pdf"]),
    ("image/png", &["png"]),
    ("image/jpeg", &["jpg", "jpeg"]),
    ("image/gif", &["gif"]),
    ("image/webp", &["webp"]),
    ("text/plain", &["txt"]),
    ("text/csv", &["csv"]),
    ("application/zip", &["zip"]),
    (
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        &["docx"],
    ),
    (
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        &["xlsx"],
    ),
    (
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        &["pptx"],
    ),
    ("application/vnd.oasis.opendocument.text", &["odt"]),
    ("application/vnd.oasis.opendocument.spreadsheet", &["ods"]),
    ("application/vnd.oasis.opendocument.presentation", &["odp"]),
];

pub(crate) fn extensions(content_type: &str) -> Result<&'static [&'static str], String> {
    TYPES
        .iter()
        .find(|(t, _)| *t == content_type)
        .map(|(_, e)| *e)
        .ok_or_else(|| "a file of this type cannot be sent".to_string())
}

/// Characters that are not seen but change how a name reads: Unicode format characters (the
/// direction marks and overrides among them), the line and paragraph separators and the
/// fillers that print as nothing.
fn unseen(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2
        | 0x115F..=0x1160 | 0x180E | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x2064
        | 0x2066..=0x206F | 0x3164 | 0xFEFF | 0xFFA0 | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD
        | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001
        | 0xE0020..=0xE007F)
}

/// The name a file of `content_type` is sent under: the last path component of `raw` without
/// unseen characters and without `"<>:|?*;`, ending in an extension of the content type, at most
/// 120 characters. A control character is an error.
pub fn attachment_name(raw: &str, content_type: &str) -> Result<String, String> {
    let fitting = extensions(content_type)?;
    if raw.chars().any(char::is_control) {
        return Err("a file name would hold a control character".into());
    }
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let shown: String = last
        .chars()
        .filter(|c| !unseen(*c) && !"\"<>:|?*;".contains(*c))
        .collect();
    let edge = |c: char| c == '.' || c.is_whitespace();
    let shown = shown.trim_matches(edge);
    let (stem, extension) = match shown.rsplit_once('.') {
        Some((stem, e)) if fitting.iter().any(|f| f.eq_ignore_ascii_case(e)) => (stem, e),
        _ => (shown, fitting[0]),
    };
    let stem: String = stem.chars().take(MAX_NAME - 1 - extension.len()).collect();
    let stem = stem.trim_end_matches(edge);
    let stem = if stem.is_empty() { "file" } else { stem };
    Ok(format!("{stem}.{extension}"))
}

/// The `Content-Disposition` header of an attached file named `name` (already cleaned): quoted
/// when short and plain, else in the encoded and continued form of RFC 2231.
pub(crate) fn disposition(name: &str) -> String {
    let plain = name.chars().all(|c| c.is_ascii_graphic() || c == ' ');
    if plain && name.len() <= 60 && !name.contains(['"', '\\']) {
        return format!("Content-Disposition: attachment;\r\n filename=\"{name}\"");
    }
    // Lines of at most 78 characters, never cut inside one character's bytes.
    let mut pieces = vec![String::new()];
    for c in name.chars() {
        let mut encoded = String::new();
        if c.is_ascii_alphanumeric() || "-._~".contains(c) {
            encoded.push(c);
        } else {
            for b in c.encode_utf8(&mut [0u8; 4]).bytes() {
                let _ = write!(encoded, "%{b:02X}");
            }
        }
        if pieces.last().is_some_and(|p| p.len() + encoded.len() > 54) {
            pieces.push(String::new());
        }
        if let Some(piece) = pieces.last_mut() {
            piece.push_str(&encoded);
        }
    }
    let mut out = String::from("Content-Disposition: attachment;");
    if let [only] = pieces.as_slice() {
        let _ = write!(out, "\r\n filename*=UTF-8''{only}");
    } else {
        for (i, piece) in pieces.iter().enumerate() {
            let end = if i + 1 < pieces.len() { ";" } else { "" };
            let charset = if i == 0 { "UTF-8''" } else { "" };
            let _ = write!(out, "\r\n filename*{i}*={charset}{piece}{end}");
        }
    }
    out
}
