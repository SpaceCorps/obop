//! Template values. In Markdown each `{{name}}` is swapped for a mark from the private use area
//! before the text is parsed, and the value takes the mark's place in the parsed tree.

use std::borrow::Cow;
use std::collections::BTreeMap;

const OPEN: char = '\u{E000}';
const CLOSE: char = '\u{E001}';

/// The values of a marked template, by the number in the mark. The default is for a text that is
/// not a template: it is left as it is.
#[derive(Default)]
pub(crate) struct Marks(Option<Vec<String>>);

fn without_marks(s: &str) -> String {
    s.replace([OPEN, CLOSE], "")
}

/// Call `put` for each placeholder of `template` and keep the rest. The errors are those the
/// queue gives for a template (`{{` without `}}`, a value that is missing).
fn substitute(
    template: &str,
    vars: &BTreeMap<String, String>,
    mut put: impl FnMut(&mut String, &str, &str),
) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after.find("}}").ok_or("the template has {{ without }}")?;
        let name = after[..end].trim();
        let value = vars
            .get(name)
            .ok_or_else(|| format!("the template needs a value for {name}"))?;
        put(&mut out, name, value);
        if out.len() > 4 * crate::MAX_PART_CHARS {
            return Err("the message is too long".into());
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// A plain template: the values as they are.
pub(crate) fn fill_plain(
    template: &str,
    vars: &BTreeMap<String, String>,
) -> Result<String, String> {
    substitute(template, vars, |out, _, value| out.push_str(value))
}

/// The template with a mark for each placeholder (the same mark for the same name, so that a
/// reference label still matches its definition), and what the marks stand for.
pub(crate) fn mark(
    template: &str,
    vars: &BTreeMap<String, String>,
) -> Result<(String, Marks), String> {
    let mut names: Vec<String> = Vec::new();
    let mut values: Vec<String> = Vec::new();
    let marked = substitute(&without_marks(template), vars, |out, name, value| {
        let n = names.iter().position(|x| x == name).unwrap_or_else(|| {
            names.push(name.to_string());
            values.push(without_marks(value));
            names.len() - 1
        });
        out.push(OPEN);
        out.push_str(&n.to_string());
        out.push(CLOSE);
    })?;
    Ok((marked, Marks(Some(values))))
}

impl Marks {
    /// `text` with each mark replaced by its value. What only looks like half a mark (an author
    /// can write one as a character reference) is dropped.
    pub(crate) fn fill<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let Some(values) = &self.0 else {
            return Cow::Borrowed(text);
        };
        if !text.contains([OPEN, CLOSE]) {
            return Cow::Borrowed(text);
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find(OPEN) {
            out.push_str(&without_marks(&rest[..start]));
            rest = &rest[start + OPEN.len_utf8()..];
            let value = rest.find(CLOSE).and_then(|end| {
                let n: usize = rest[..end].parse().ok()?;
                Some((values.get(n)?, end))
            });
            if let Some((value, end)) = value {
                out.push_str(value);
                rest = &rest[end + CLOSE.len_utf8()..];
            }
            if out.len() > 4 * crate::MAX_PART_CHARS {
                break;
            }
        }
        out.push_str(&without_marks(rest));
        Cow::Owned(out)
    }
}
