//! Read the primary calendar on demand. A partial response is never free time.
use super::*;
pub(super) struct Google<'a>(pub &'a Runtime);
fn instant(value: &J, tz: &TimeZone) -> Result<i64, String> {
    if let Some(s) = value["dateTime"].as_str() {
        return s
            .parse::<Timestamp>()
            .map(|t| t.as_second())
            .map_err(|_| "Invalid Google time.".into());
    }
    midnight(
        value["date"]
            .as_str()
            .unwrap_or("")
            .parse()
            .map_err(|_| "Invalid Google date.")?,
        tz,
    )
}
pub(super) fn parse(page: &J, personal: bool) -> Result<Vec<External>, String> {
    let tz = zone(
        page["timeZone"]
            .as_str()
            .ok_or("Missing calendar time zone.")?,
    )?;
    let mut out = vec![];
    for item in page["items"].as_array().ok_or("Incomplete calendar.")? {
        if item["status"] == "cancelled"
            || item["attendees"].as_array().is_some_and(|a| {
                a.iter()
                    .any(|p| p["self"] == true && p["responseStatus"] == "declined")
            })
        {
            continue;
        }
        let time = Span {
            start: instant(&item["start"], &tz)?,
            end: instant(&item["end"], &tz)?,
        };
        if time.end < time.start {
            return Err("Invalid Google event.".into());
        }
        if time.end == time.start {
            continue;
        }
        let title = personal.then(|| {
            item["summary"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(240)
                .collect()
        });
        out.push(External {
            time,
            title,
            busy: item["transparency"] != "transparent",
        });
    }
    Ok(out)
}
impl CalendarProvider for Google<'_> {
    fn name(&self) -> &'static str {
        "Google"
    }
    fn events(&self, account: &str, window: Span, personal: bool) -> Result<Vec<External>, String> {
        let status = self
            .0
            .personal_google(account, "calendar_status", &J::Null)?;
        if status["calendar"] != true {
            return Ok(vec![]);
        }
        let cmd = if personal {
            "calendar_window"
        } else {
            "calendar_busy"
        };
        let mut args =
            json!({"start":stamp(window.start)?.to_string(),"end":stamp(window.end)?.to_string()});
        let mut events = vec![];
        for _ in 0..8 {
            let page = self.0.personal_google(account, cmd, &args)?;
            events.extend(parse(&page, personal)?);
            match page["nextPageToken"].as_str() {
                Some(token) if !token.is_empty() => args["after"] = json!(token),
                _ => return Ok(events),
            }
        }
        Err("Too many calendar entries.".into())
    }
}
