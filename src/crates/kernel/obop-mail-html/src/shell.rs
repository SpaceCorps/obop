//! What goes around a body: the layout's header, logo, accent colour and footer in a fixed
//! table that mail programs understand, and the mail server's own footer under both parts.

/// The place in the HTML where the mail server's footer goes. Everything a caller gives is
/// escaped, so the last one is always the shell's own.
const FOOTER_SLOT: &str = "<!--server-footer-->";
const DEFAULT_ACCENT: &str = "#333333";
const FONT: &str = "font-family:Arial,Helvetica,sans-serif";

/// A picture above the header.
#[derive(Debug, Clone, Copy)]
pub struct Logo<'a> {
    /// `cid:<content id>` for a part of the message, or a PNG, JPEG or GIF `data:` address
    /// for a preview. No other address is taken.
    pub src: &'a str,
    /// In pixels, held between 40 and 400.
    pub width: u32,
}

/// The parts of a layout. All texts are plain text.
#[derive(Debug, Clone, Copy, Default)]
pub struct Layout<'a> {
    pub header: &'a str,
    pub logo: Option<Logo<'a>>,
    /// `#rrggbb`, or empty for the default.
    pub accent: &'a str,
    pub footer: &'a str,
}

pub(crate) fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// Text as HTML: escaped, with its line breaks kept.
pub(crate) fn text_as_html(s: &str) -> String {
    escape(&s.replace("\r\n", "\n").replace('\r', "\n")).replace('\n', "<br>\n")
}

pub(crate) fn accent(value: &str) -> Result<&str, String> {
    if value.is_empty() {
        return Ok(DEFAULT_ACCENT);
    }
    match value.strip_prefix('#') {
        Some(hex) if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(value),
        _ => Err("a colour is written #rrggbb".into()),
    }
}

fn logo(l: &Logo<'_>, alt: &str) -> Result<String, String> {
    let known = [
        "cid:",
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/gif;base64,",
    ];
    let plain = |c: char| c.is_ascii_alphanumeric() || "-._@+/=:;,".contains(c);
    if !known.iter().any(|k| l.src.starts_with(k)) || !l.src.chars().all(plain) {
        return Err("a logo is a part of the message".into());
    }
    let width = l.width.clamp(40, 400);
    Ok(format!(
        "<img src=\"{}\" width=\"{width}\" alt=\"{}\" \
         style=\"display:block;border:0;max-width:100%;height:auto;margin:0 0 12px\">",
        l.src,
        escape(alt)
    ))
}

/// A body without a layout.
pub(crate) fn bare(inner: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head>\
         <body style=\"{FONT};font-size:15px;line-height:1.5\">\n{inner}{FOOTER_SLOT}</body></html>\n"
    )
}

/// A body inside a layout.
pub(crate) fn around(l: &Layout<'_>, inner: &str) -> Result<String, String> {
    let colour = accent(l.accent)?;
    let mut head = String::new();
    if let Some(picture) = &l.logo {
        head.push_str(&logo(picture, l.header)?);
    }
    if !l.header.trim().is_empty() {
        head.push_str(&format!(
            "<div style=\"{FONT};font-size:18px;font-weight:bold;color:{colour}\">{}</div>",
            text_as_html(l.header.trim())
        ));
    }
    let mut foot = String::new();
    if !l.footer.trim().is_empty() {
        foot = format!(
            "<tr><td style=\"padding:16px 24px;border-top:1px solid #e5e5e5;{FONT};\
             font-size:12px;line-height:1.5;color:#6b6b6b\">{}</td></tr>\n",
            text_as_html(l.footer.trim())
        );
    }
    Ok(format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"></head>\n\
         <body style=\"margin:0;padding:0;background:#f4f4f4\">\n\
         <table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" \
         style=\"background:#f4f4f4\"><tr><td align=\"center\" style=\"padding:24px 12px\">\n\
         <table role=\"presentation\" width=\"600\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\" \
         style=\"width:100%;max-width:600px;background:#ffffff;text-align:left\">\n\
         <tr><td style=\"padding:24px 24px 0;border-top:4px solid {colour}\">{head}</td></tr>\n\
         <tr><td style=\"padding:16px 24px;{FONT};font-size:15px;line-height:1.5;color:#1f1f1f\">\n\
         {inner}</td></tr>\n\
         {foot}{FOOTER_SLOT}</table>\n</td></tr></table>\n</body></html>\n"
    ))
}

/// The plain text inside a layout: header, body, footer.
pub(crate) fn text_around(l: &Layout<'_>, body: &str) -> String {
    [l.header.trim(), body, l.footer.trim()]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The plain text with the mail server's footer under it, as a plain message has it.
pub fn footed_text(text: &str, footer: &str) -> String {
    let footer = footer.trim();
    if footer.is_empty() {
        text.to_string()
    } else {
        format!("{text}\n\n-- \n{footer}")
    }
}

/// The HTML of [`crate::render`] with the mail server's footer in its place.
pub fn footed_html(html: &str, footer: &str) -> String {
    let Some(at) = html.rfind(FOOTER_SLOT) else {
        return html.to_string();
    };
    let footer = footer.trim();
    let mut add = String::new();
    if !footer.is_empty() {
        let text = format!("-- <br>\n{}", text_as_html(footer));
        let style = format!("{FONT};font-size:12px;line-height:1.5;color:#6b6b6b");
        add = if html[..at].trim_end().ends_with("</tr>") {
            format!("<tr><td style=\"padding:0 24px 24px;{style}\">{text}</td></tr>\n")
        } else {
            format!("<div style=\"margin-top:16px;{style}\">{text}</div>\n")
        };
    }
    format!("{}{add}{}", &html[..at], &html[at + FOOTER_SLOT.len()..])
}
