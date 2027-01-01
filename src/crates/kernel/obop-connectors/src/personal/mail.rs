//! Read a bounded page or one message. Follow MIME parts, never links in mail.
use super::{RECONNECT, hosts};
use crate::{
    Runtime, drive,
    net::{CallLimits, Request},
};
use base64::{
    Engine as _,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use serde_json::{Value as J, json};
use std::time::{Duration, Instant};

const MAX_FILE: usize = 5 * 1024 * 1024;
const MAX_CHARS: usize = 6000;
const UNREADABLE: &str =
    "No readable text (scan, encrypted, unsupported or damaged). Review manually.";
struct Google<'a> {
    rt: &'a Runtime,
    token: &'a str,
    deadline: Instant,
}
impl Google<'_> {
    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<J, String> {
        let base = drive::endpoints().api_base;
        let mut url =
            url::Url::parse(&format!("{base}/{path}")).map_err(|_| "Invalid Google endpoint")?;
        for (k, v) in query {
            if !v.is_empty() {
                url.query_pairs_mut().append_pair(k, v);
            }
        }
        let time = self
            .deadline
            .checked_duration_since(Instant::now())
            .ok_or("Google read timed out")?;
        let res = self
            .rt
            .client
            .send_with(
                Request {
                    method: "GET",
                    url: url.as_str(),
                    headers: vec![("authorization".into(), format!("Bearer {}", self.token))],
                    body: None,
                    allowed_hosts: &hosts(&base),
                },
                CallLimits {
                    timeout: Some(time.min(Duration::from_secs(12))),
                    max_response: Some(8 * 1024 * 1024),
                },
            )
            .map_err(|_| "Google request blocked, timed out or too large")?;
        match res.status {
            200 => {
                serde_json::from_slice(&res.body).map_err(|_| "Unreadable Google response".into())
            }
            401 | 403 => Err(RECONNECT.into()),
            429 => Err("Google is rate limiting requests. Retry later.".into()),
            _ => Err(format!("Google returned HTTP {}", res.status)),
        }
    }
}

fn id(s: &str) -> Result<&str, String> {
    if s.is_empty()
        || s.len() > 2048
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err("Invalid Gmail identifier".into());
    }
    Ok(s)
}
fn text<'a>(v: &'a J, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn headers(m: &J) -> J {
    let header = |name: &str| {
        m["payload"]["headers"]
            .as_array()
            .and_then(|a| {
                a.iter()
                    .find(|h| text(h, "name").eq_ignore_ascii_case(name))
            })
            .map(|h| text(h, "value").chars().take(180).collect::<String>())
    };
    json!({"id":m["id"],"subject":header("Subject"),"date":header("Date"),"from":header("From")})
}
pub(super) fn read(rt: &Runtime, token: &str, cmd: &str, args: &J) -> Result<J, String> {
    let api = Google {
        rt,
        token,
        deadline: Instant::now() + Duration::from_secs(30),
    };
    let after = text(args, "after");
    let limit = args["limit"].as_u64().unwrap_or(5).clamp(1, 10).to_string();
    let query = text(args, "query").trim();
    if query.len() > 512 || after.len() > 2048 {
        return Err("Query or page token too long".into());
    }
    match cmd {
        "gmail_search" => {
            let q = if query.is_empty() {
                "{invoice receipt faktura kvitto filename:pdf} -in:sent"
            } else {
                query
            };
            let page = api.get(
                "gmail/v1/users/me/messages",
                &[("q", q), ("maxResults", &limit), ("pageToken", after)],
            )?;
            let mut rows = Vec::new();
            for item in page["messages"].as_array().into_iter().flatten().take(10) {
                let mid = id(text(item, "id"))?;
                let m = api.get(
                    &format!("gmail/v1/users/me/messages/{mid}"),
                    &[
                        ("format", "metadata"),
                        ("metadataHeaders", "Date"),
                        ("metadataHeaders", "Subject"),
                        ("metadataHeaders", "From"),
                    ],
                )?;
                rows.push(headers(&m));
            }
            Ok(json!({"rows":rows,"next":page["nextPageToken"]}))
        }
        "gmail_read" => {
            let mid = id(text(args, "id"))?;
            let m = api.get(
                &format!("gmail/v1/users/me/messages/{mid}"),
                &[("format", "full")],
            )?;
            let mut out = headers(&m);
            let mut parts = Vec::new();
            collect(&m["payload"], &mut parts);
            let mut evidence = Vec::new();
            for part in parts.iter().take(8) {
                let kind = text(part, "mimeType").to_ascii_lowercase();
                let file = text(part, "filename");
                let pdf = kind == "application/pdf" || file.to_ascii_lowercase().ends_with(".pdf");
                if !pdf
                    && !matches!(
                        kind.as_str(),
                        "text/plain" | "text/html" | "text/csv" | "text/xml" | "application/xml"
                    )
                {
                    if !file.is_empty() {
                        evidence.push(json!({"file":file,"warning":UNREADABLE}))
                    }
                    continue;
                }
                let body = &part["body"];
                let load = || -> Result<String, String> {
                    if body["size"].as_u64().unwrap_or_default() > MAX_FILE as u64 {
                        return Err("Attachment exceeds 5 MiB. Review manually.".into());
                    }
                    let attachment;
                    let data = if let Some(a) = body["attachmentId"].as_str() {
                        attachment = api.get(
                            &format!("gmail/v1/users/me/messages/{mid}/attachments/{}", id(a)?),
                            &[],
                        )?;
                        text(&attachment, "data")
                    } else {
                        text(body, "data")
                    };
                    let bytes = URL_SAFE_NO_PAD
                        .decode(data)
                        .or_else(|_| URL_SAFE.decode(data))
                        .map_err(|_| UNREADABLE)?;
                    if bytes.len() > MAX_FILE {
                        return Err("Attachment exceeds 5 MiB. Review manually.".into());
                    }
                    extract(&bytes, &kind, pdf)
                };
                match load(){
                    Ok(s)=>evidence.push(json!({"file":file,"text":s.chars().take(MAX_CHARS).collect::<String>(),"truncated":s.chars().nth(MAX_CHARS).is_some()})),
                    Err(why)=>evidence.push(json!({"file":file,"warning":why}))
                }
            }
            out["parts"] = json!(evidence);
            out["parts_omitted"] = json!(parts.len().saturating_sub(8));
            Ok(out)
        }
        // Internal scheduling reads. Never ask for titles on another user's behalf.
        "calendar_busy" | "calendar_window" => {
            let fields = if cmd == "calendar_busy" {
                "nextPageToken,timeZone,items(start,end,status,transparency,attendees(self,responseStatus))"
            } else {
                "nextPageToken,timeZone,items(summary,start,end,status,transparency,attendees(self,responseStatus))"
            };
            api.get(
                "calendar/v3/calendars/primary/events",
                &[
                    ("singleEvents", "true"),
                    ("timeMin", text(args, "start")),
                    ("timeMax", text(args, "end")),
                    ("pageToken", after),
                    ("maxResults", "250"),
                    ("fields", fields),
                ],
            )
        }
        "calendar_events" => {
            let (start, end) = (text(args, "start"), text(args, "end"));
            if start.is_empty() || end.is_empty() || start.len() > 40 || end.len() > 40 {
                return Err("Supply start and end as RFC 3339 times with offsets.".into());
            }
            let page = api.get(
                "calendar/v3/calendars/primary/events",
                &[
                    ("singleEvents", "true"),
                    ("orderBy", "startTime"),
                    ("timeMin", start),
                    ("timeMax", end),
                    ("pageToken", after),
                    ("maxResults", &limit),
                    ("fields", "nextPageToken,items(summary,start,end)"),
                ],
            )?;
            Ok(json!({"events":page["items"],"next":page["nextPageToken"]}))
        }
        _ => Err("Unknown Google operation".into()),
    }
}
fn collect<'a>(p: &'a J, out: &mut Vec<&'a J>) {
    if let Some(children) = p["parts"].as_array() {
        for child in children {
            collect(child, out)
        }
    } else {
        out.push(p)
    }
}
fn extract(bytes: &[u8], kind: &str, pdf: bool) -> Result<String, String> {
    let extracted = if pdf {
        let doc = lopdf::Document::load_mem_with_options(
            bytes,
            lopdf::LoadOptions {
                max_decompressed_size: Some(8 * 1024 * 1024),
                ..Default::default()
            },
        )
        .map_err(|_| UNREADABLE)?;
        let pages: Vec<_> = doc.get_pages().into_keys().take(21).collect();
        if pages.len() > 20 {
            return Err("PDF exceeds 20 pages. Review manually.".into());
        }
        doc.extract_text_with_limit(&pages, 8 * 1024 * 1024)
            .map_err(|_| UNREADABLE)?
    } else {
        let s = String::from_utf8_lossy(bytes);
        if kind == "text/html" {
            let mut inside = false;
            s.chars()
                .filter_map(|c| match c {
                    '<' => {
                        inside = true;
                        None
                    }
                    '>' => {
                        inside = false;
                        Some(' ')
                    }
                    _ if inside => None,
                    _ => Some(c),
                })
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .replace("&nbsp;", " ")
                .replace("&amp;", "&")
        } else {
            s.into_owned()
        }
    };
    if extracted.trim().is_empty() {
        return Err(UNREADABLE.into());
    }
    Ok(extracted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{Document, Stream, dictionary};

    #[test]
    fn text_pdfs_and_unreadable_scans_are_distinguished() {
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let font =
            doc.add_object(dictionary! {"Type"=>"Font","Subtype"=>"Type1","BaseFont"=>"Helvetica"});
        let content = doc.add_object(Stream::new(
            dictionary! {},
            b"BT /F1 12 Tf 12 50 Td (Office monitor SN-17 1200 SEK) Tj ET".to_vec(),
        ));
        let page=doc.add_object(dictionary!{
            "Type"=>"Page","Parent"=>pages,"MediaBox"=>vec![0.into(),0.into(),400.into(),400.into()],
            "Resources"=>dictionary!{"Font"=>dictionary!{"F1"=>font}},"Contents"=>content
        });
        doc.objects.insert(
            pages,
            dictionary! {"Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1}.into(),
        );
        let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        doc.trailer.set("Root", root);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        assert!(
            extract(&bytes, "application/pdf", true)
                .unwrap()
                .contains("Office monitor SN-17 1200 SEK")
        );
        assert!(extract(b"invalid", "application/pdf", true).is_err());
        assert_eq!(
            extract(b"<p>Desk chair</p>", "text/html", false).unwrap(),
            "Desk chair"
        );
        for bad in ["", "../me", "a/b", "a?b", "a#b", "%2f"] {
            assert!(id(bad).is_err())
        }
    }
}
