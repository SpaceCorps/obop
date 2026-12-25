//! What is kept of a tool's answer that is too long: for the model, for the chat and for the line
//! that a later turn replays (docs/ISSUES.md Z24, D118).
//!
//! A list is cut after a whole record, and the mark at its end says how many records are there and
//! how many there are in all, so that a part is never taken for the whole. Every other answer is cut
//! after a number of characters.

use serde_json::Value as J;

/// The most of a tool's answer that the model reads.
pub const FOR_THE_MODEL: usize = 20_000;
/// The most of it that the chat keeps.
pub const FOR_THE_CHAT: usize = 4_000;
/// The most of it in the line that a later turn replays.
pub const FOR_A_LATER_TURN: usize = 240;

/// How the mark of the chat's copy begins; what follows is `N of ALL.]`.
const KEPT: &str = "\n[Cut: the chat keeps the first ";

fn length(s: &str) -> usize {
    s.chars().count()
}

/// The records of an answer: `{"status": "ok", "value": ...}`, where the value is a page
/// `{rows, total}` or a plain list.
fn records(answer: &J) -> Option<&Vec<J>> {
    let value = &answer["value"];
    value["rows"].as_array().or_else(|| value.as_array())
}

/// How many records there are, in words. A page says how many match in all; a plain list knows only
/// what it holds, which may be as many as the call asked for and not all there are.
fn how_many(answer: &J) -> Option<String> {
    let rows = records(answer)?;
    Some(match answer["value"]["total"].as_u64() {
        Some(all) => format!("{all} records"),
        None => format!("the {} records of this answer", rows.len()),
    })
}

/// A list with fewer records than it had.
struct Shorter {
    text: String,
    shown: usize,
    /// How many there are ([`how_many`]).
    of: String,
    /// It is a page of a search, which can go on from a record and can add up.
    page: bool,
}

/// The list answer `body` with the records that fit in `max` characters. `None` when it is not a
/// list, or when not even its first record fits.
fn fewer_records(body: &str, max: usize) -> Option<Shorter> {
    let mut answer: J = serde_json::from_str(body).ok()?;
    let of = how_many(&answer)?;
    let lengths: Vec<usize> = records(&answer)?
        .iter()
        .map(|r| length(&r.to_string()) + 1)
        .collect();
    let mut used = length(body).saturating_sub(lengths.iter().sum());
    let mut shown = 0;
    for l in lengths {
        if used + l > max {
            break;
        }
        used += l;
        shown += 1;
    }
    if shown == 0 {
        return None;
    }
    let value = &mut answer["value"];
    let page = value.is_object();
    if let Some(o) = value.as_object_mut() {
        o.get_mut("rows")?.as_array_mut()?.truncate(shown);
        // It goes on after the last record of the page, and so would pass over the ones cut here.
        o.remove("next");
    } else {
        value.as_array_mut()?.truncate(shown);
    }
    Some(Shorter {
        text: answer.to_string(),
        shown,
        of,
        page,
    })
}

/// `body` as the model reads it.
pub fn for_the_model(body: &str) -> String {
    let long = length(body);
    if long <= FOR_THE_MODEL {
        return body.to_string();
    }
    let Some(s) = fewer_records(body, FOR_THE_MODEL) else {
        let kept: String = body.chars().take(FOR_THE_MODEL).collect();
        return format!(
            "{kept}\n[Result cut: showing the first {FOR_THE_MODEL} of {long} characters. Ask for a narrower query.]"
        );
    };
    let ask = if s.page {
        format!(
            "Ask for a narrower query (a filter, or a limit of {} and then after), or send aggregate to count or add up all of them.",
            s.shown
        )
    } else {
        "Ask for a narrower query (a filter, or a smaller limit).".to_string()
    };
    format!(
        "{}\n[Result cut: showing the first {} of {}. {ask}]",
        s.text, s.shown, s.of
    )
}

/// `body` as the chat keeps it.
pub fn for_the_chat(body: &str) -> String {
    let long = length(body);
    if long <= FOR_THE_CHAT {
        return body.to_string();
    }
    match fewer_records(body, FOR_THE_CHAT) {
        Some(s) => format!("{}{KEPT}{} of {}.]", s.text, s.shown, s.of),
        None => {
            let kept: String = body.chars().take(FOR_THE_CHAT).collect();
            format!("{kept}{KEPT}{FOR_THE_CHAT} of {long} characters.]")
        }
    }
}

/// What a later turn is told of an answer that the chat kept (`kept`): its beginning, and of how much
/// that is the beginning.
pub fn for_a_later_turn(kept: &str) -> String {
    let one = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if length(&one) <= FOR_A_LATER_TURN {
        return one;
    }
    let begins: String = one.chars().take(FOR_A_LATER_TURN).collect();
    // The chat's own mark, when the copy was cut, else what the answer itself says.
    let of = match kept.rsplit_once(KEPT) {
        Some((_, mark)) => mark
            .strip_suffix(".]")
            .and_then(|m| m.split_once(" of "))
            .map(|(_, of)| of.to_string()),
        None => serde_json::from_str(kept).ok().and_then(|a| how_many(&a)),
    };
    match of {
        Some(of) => format!("{begins}... (the beginning of {of})"),
        None => format!("{begins}..."),
    }
}
