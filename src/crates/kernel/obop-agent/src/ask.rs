//! The tool `ask_user`: when the person has to choose or to confirm something that has a few clear
//! options, the model calls it instead of writing the question as text, and the chat shows the
//! options to click, with a field for an answer in the person's own words. It is no command of the
//! registry and changes nothing. A good call ends the turn after its step, and the person answers
//! with their next message.

use obop_commands::Vault;
use obop_masking::restore_text;
use serde_json::{Value as J, json};

/// The tool's name. It is offered at every level, next to `obop__meta`.
pub const ASK: &str = "ask_user";

/// The most questions of one call.
pub const MAX_QUESTIONS: usize = 4;
/// The fewest and the most options of one question.
pub const MIN_OPTIONS: usize = 2;
pub const MAX_OPTIONS: usize = 4;
/// The longest header, question, label and description, in characters.
pub const HEADER_CHARS: usize = 32;
pub const QUESTION_CHARS: usize = 300;
pub const LABEL_CHARS: usize = 80;
pub const DESCRIPTION_CHARS: usize = 200;

/// What the model is answered for a good call. The turn ends with it.
pub(crate) const SHOWN: &str =
    "The questions are shown to the person, who answers with the next message.";
/// Said for a second call in one step: one set of questions is shown at a time.
pub(crate) const ONE_PER_STEP: &str =
    "only one ask_user call in one answer: put all the questions (at most 4) into one call";

/// The definition that the model reads.
pub(crate) fn definition() -> J {
    let option = json!({
        "type": "object",
        "properties": {
            "label": {"type": "string", "maxLength": LABEL_CHARS},
            "description": {"type": "string", "maxLength": DESCRIPTION_CHARS},
        },
        "required": ["label"],
    });
    let question = json!({
        "type": "object",
        "properties": {
            "header": {"type": "string", "maxLength": HEADER_CHARS, "description": "A short label for the question"},
            "question": {"type": "string", "maxLength": QUESTION_CHARS},
            "options": {"type": "array", "minItems": MIN_OPTIONS, "maxItems": MAX_OPTIONS, "items": option},
            "multiple": {"type": "boolean", "description": "More than one option may be chosen"},
        },
        "required": ["header", "question", "options"],
    });
    json!({
        "name": ASK,
        "description": "Ask the person to choose or to confirm when a few clear options fit: they click one or type their own answer. Use it instead of asking in text. Put the option you recommend first. Ask only what you cannot find out with the other tools. It ends your turn; their answer is the next message.",
        "input_schema": {
            "type": "object",
            "properties": {"questions": {"type": "array", "minItems": 1, "maxItems": MAX_QUESTIONS, "items": question}},
            "required": ["questions"],
        },
    })
}

/// The questions of a call as the chat keeps them, `[{header, question, options: [{label,
/// description}], multiple}]`: the texts trimmed (a header, a label and a description are one line),
/// `description` empty and `multiple` false where the model gave none, and nothing else of the
/// input. `Err` says what is wrong, in words the model can act on.
pub fn questions_of(input: &J) -> Result<J, String> {
    let wrong = || format!("questions is a list of 1 to {MAX_QUESTIONS} questions");
    let list = input["questions"].as_array().ok_or_else(wrong)?;
    if list.is_empty() || list.len() > MAX_QUESTIONS {
        return Err(wrong());
    }
    let mut out = Vec::with_capacity(list.len());
    for (i, q) in list.iter().enumerate() {
        out.push(question(q, &format!("question {}", i + 1))?);
    }
    Ok(J::Array(out))
}

fn question(q: &J, at: &str) -> Result<J, String> {
    if !q.is_object() {
        return Err(format!(
            "{at} is an object with header, question and options"
        ));
    }
    let header = needed(q, "header", at, HEADER_CHARS, one_line)?;
    let asked = needed(q, "question", at, QUESTION_CHARS, |s| s.trim().to_string())?;
    let multiple = match &q["multiple"] {
        J::Null => false,
        J::Bool(b) => *b,
        _ => return Err(format!("{at}: multiple is true or false")),
    };
    let options = q["options"]
        .as_array()
        .filter(|o| (MIN_OPTIONS..=MAX_OPTIONS).contains(&o.len()))
        .ok_or_else(|| {
            format!("{at}: options is a list of {MIN_OPTIONS} to {MAX_OPTIONS} options")
        })?;
    let mut kept = Vec::with_capacity(options.len());
    for (i, o) in options.iter().enumerate() {
        let at = format!("option {} of {at}", i + 1);
        if !o.is_object() {
            return Err(format!("{at} is an object with a label"));
        }
        let label = needed(o, "label", &at, LABEL_CHARS, one_line)?;
        let description = match &o["description"] {
            J::Null => String::new(),
            J::String(d) => within(one_line(d), "description", &at, DESCRIPTION_CHARS)?,
            _ => return Err(format!("{at}: description is a text")),
        };
        kept.push(json!({"label": label, "description": description}));
    }
    Ok(json!({"header": header, "question": asked, "options": kept, "multiple": multiple}))
}

/// The text at `key` of `o`, which must be there, shaped by `clean` and of at most `max`
/// characters.
fn needed(
    o: &J,
    key: &str,
    at: &str,
    max: usize,
    clean: impl Fn(&str) -> String,
) -> Result<String, String> {
    let s = o[key]
        .as_str()
        .map(clean)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{at} needs a {key}, a text"))?;
    within(s, key, at, max)
}

fn within(s: String, key: &str, at: &str, max: usize) -> Result<String, String> {
    let n = s.chars().count();
    if n > max {
        return Err(format!(
            "{at}: the {key} has {n} characters, at most {max} are taken"
        ));
    }
    Ok(s)
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The questions as the next turn reads them in the history: what was asked and what could be
/// chosen, on one line. The person's answer is their next message.
pub(crate) fn history_line(questions: &J) -> String {
    let asked: Vec<String> = questions
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| {
            let text = |k: &str| one_line(q[k].as_str().unwrap_or(""));
            let options: Vec<String> = q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|o| o["label"].as_str().map(one_line))
                .collect();
            let many = if q["multiple"] == true {
                "; more than one may be chosen"
            } else {
                ""
            };
            format!(
                "{}: {} (options: {}{many})",
                text("header"),
                text("question"),
                options.join(" | ")
            )
        })
        .collect();
    format!("[Asked the person with {ASK}: {}]", asked.join(" / "))
}

/// The first question of a message, for the preview of a chat whose step wrote no text.
pub(crate) fn first_question(questions: &J) -> Option<&str> {
    questions.get(0)?["question"].as_str()
}

/// The person's answer to `questions` as the chat keeps it and the model reads it. What the card
/// composes from a value behind a token (an option's label, a question's header) is written with
/// that token again: a click on an option would else send the model the value that masking kept
/// from it (D40, D110). What the person typed of their own stays as typed, also where a value
/// stands inside their words. The person sees the values all the same: they are put back for them
/// as in every message.
///
/// The card composes, for one question, the chosen labels (joined by ", ") or the typed words; for
/// several, a line "header: answer" for each of them.
pub(crate) fn masked_answer(vault: &Vault, questions: &J, text: &str) -> String {
    let asked: Vec<Asked> = questions
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| Asked::of(vault, q))
        .collect();
    match asked.as_slice() {
        [one] => one.answer(text),
        several => lines(several, text).unwrap_or_else(|| {
            // Not the card's lines: one label alone is still a chosen option.
            several
                .iter()
                .find_map(|q| q.label(text))
                .unwrap_or(text)
                .to_string()
        }),
    }
}

/// A question as the person sees it and as the chat keeps it.
struct Asked {
    /// The header, shown and kept.
    header: (String, String),
    /// The labels that hold a token, shown and kept, the longest shown first.
    labels: Vec<(String, String)>,
    multiple: bool,
}

impl Asked {
    fn of(vault: &Vault, q: &J) -> Self {
        let pair = |v: &J| {
            let kept = v.as_str().unwrap_or("").to_string();
            (restore_text(vault, &kept).trim().to_string(), kept)
        };
        let mut labels: Vec<(String, String)> = q["options"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|o| pair(&o["label"]))
            .filter(|(shown, kept)| shown != kept && !shown.is_empty())
            .collect();
        // The longest first, so that a label that holds another is taken whole.
        labels.sort_by_key(|(shown, _)| std::cmp::Reverse(shown.len()));
        Asked {
            header: pair(&q["header"]),
            labels,
            multiple: q["multiple"] == true,
        }
    }

    /// The kept form of the label that `said` is.
    fn label(&self, said: &str) -> Option<&str> {
        let found = self.labels.iter().find(|(shown, _)| shown == said);
        found.map(|(_, kept)| kept.as_str())
    }

    /// The answer to this question: one label whole, or, where several may be chosen, each part
    /// between ", " that is one.
    fn answer(&self, said: &str) -> String {
        if let Some(kept) = self.label(said) {
            return kept.to_string();
        }
        if !self.multiple {
            return said.to_string();
        }
        self.labels
            .iter()
            .fold(said.to_string(), |said, (shown, kept)| {
                replace_parts(&said, shown, kept)
            })
    }
}

/// The card's answer to several questions, a "header: answer" for each in their order (an answer
/// may run over lines), with its labels and headers as the chat keeps them. None when `text` is not
/// that.
fn lines(asked: &[Asked], text: &str) -> Option<String> {
    let first = asked.first()?;
    let mut rest = text.strip_prefix(&format!("{}: ", first.header.0))?;
    let mut out = Vec::with_capacity(asked.len());
    for (i, q) in asked.iter().enumerate() {
        let said = match asked.get(i + 1) {
            Some(next) => {
                let (said, after) = rest.split_once(&format!("\n{}: ", next.header.0))?;
                rest = after;
                said
            }
            None => rest,
        };
        out.push(format!("{}: {}", q.header.1, q.answer(said)));
    }
    Some(out.join("\n"))
}

/// `said` with `shown` written as `kept` where it is a whole part between ", ".
fn replace_parts(said: &str, shown: &str, kept: &str) -> String {
    let mut out = String::with_capacity(said.len());
    let mut done = 0;
    for (at, found) in said.match_indices(shown) {
        let end = at + found.len();
        let begins = at == 0 || said[..at].ends_with(", ");
        let ends = end == said.len() || said[end..].starts_with(", ");
        if begins && ends {
            out.push_str(&said[done..at]);
            out.push_str(kept);
            done = end;
        }
    }
    out.push_str(&said[done..]);
    out
}
