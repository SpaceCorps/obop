//! The allow-list of a body: a tree of the keys it may hold.

use obop_types::DataClass;
use serde_json::Value;

use crate::number::read_decimal;
use crate::refusal::{Refusal, Why};

/// A value the declaration states itself: the other side gets this one and no other, and the
/// hash covers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Constant {
    Boolean(bool),
    Number(u64),
    /// A short word, as [`Kind::Code`] takes one.
    Word(String),
}

/// What one value of a body is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// One line of text, with no control character and none that is not drawn.
    Line {
        max_chars: usize,
    },
    /// Text that may have line breaks and tabs, and otherwise is as a line.
    Text {
        max_chars: usize,
    },
    Integer {
        min: i64,
        max: i64,
    },
    /// A number with at most `decimals` decimals; the bounds are in units of the last one.
    Decimal {
        decimals: u8,
        min: i64,
        max: i64,
    },
    Boolean,
    /// A calendar date, `YYYY-MM-DD`.
    Date,
    /// A value from the other side's own list: a whole number from zero, or a short word.
    Code,
    /// The one value the declaration states.
    Fixed(Constant),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    Value {
        kind: Kind,
        /// The class of what leaves in this place.
        class: DataClass,
    },
    Object(Vec<Field>),
    List {
        min_items: usize,
        max_items: usize,
        item: Box<Shape>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    /// A required key is always there. An optional one is left out, never null.
    pub required: bool,
    pub shape: Shape,
}

const MAX_DEPTH: usize = 8;
const MAX_ITEMS: usize = 1000;

impl Field {
    pub fn new(name: &str, shape: Shape) -> Self {
        Self {
            name: name.to_owned(),
            required: true,
            shape,
        }
    }

    pub fn value(name: &str, kind: Kind, class: DataClass) -> Self {
        Self::new(name, Shape::Value { kind, class })
    }

    pub fn object(name: &str, fields: Vec<Field>) -> Self {
        Self::new(name, Shape::Object(fields))
    }

    /// A list of `item`. The name is not `list`: the scan of the tables the program names stops
    /// reading the store's four-argument `list` as a read once another function shares that.
    pub fn list_of(name: &str, min_items: usize, max_items: usize, item: Shape) -> Self {
        Self::new(
            name,
            Shape::List {
                min_items,
                max_items,
                item: Box::new(item),
            },
        )
    }

    pub fn optional(mut self) -> Self {
        self.required = false;
        self
    }
}

/// Whether these fields are ones a declaration may hold.
pub(crate) fn well_formed(fields: &[Field], depth: usize) -> bool {
    depth <= MAX_DEPTH
        && fields.iter().enumerate().all(|(index, field)| {
            !field.name.is_empty()
                && field
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && fields[..index].iter().all(|other| other.name != field.name)
                && shape_well_formed(&field.shape, depth)
        })
}

fn shape_well_formed(shape: &Shape, depth: usize) -> bool {
    match shape {
        Shape::Value { kind, .. } => match kind {
            Kind::Line { max_chars } | Kind::Text { max_chars } => *max_chars > 0,
            Kind::Integer { min, max } => min <= max,
            Kind::Decimal { decimals, min, max } => *decimals <= 6 && min <= max,
            Kind::Fixed(Constant::Word(word)) => is_word(word),
            Kind::Boolean | Kind::Date | Kind::Code | Kind::Fixed(_) => true,
        },
        Shape::Object(fields) => !fields.is_empty() && well_formed(fields, depth + 1),
        Shape::List {
            min_items,
            max_items,
            item,
        } => {
            min_items <= max_items
                && (1..=MAX_ITEMS).contains(max_items)
                && depth < MAX_DEPTH
                && shape_well_formed(item, depth + 1)
        }
    }
}

/// Every value place with its class, as paths: `Rows[].UnitPrice`.
pub(crate) fn paths(fields: &[Field]) -> Vec<(String, DataClass)> {
    fn walk(shape: &Shape, path: String, into: &mut Vec<(String, DataClass)>) {
        match shape {
            Shape::Value { class, .. } => into.push((path, *class)),
            Shape::Object(fields) => {
                for field in fields {
                    walk(&field.shape, format!("{path}.{}", field.name), into);
                }
            }
            Shape::List { item, .. } => walk(item, format!("{path}[]"), into),
        }
    }
    let mut into = Vec::new();
    for field in fields {
        walk(&field.shape, field.name.clone(), &mut into);
    }
    into
}

/// Checks an object against its fields. `path` is where it sits, empty for the body itself.
pub(crate) fn check_object(fields: &[Field], value: &Value, path: &str) -> Result<(), Refusal> {
    let place = |name: &str| {
        if path.is_empty() {
            name.to_owned()
        } else {
            format!("{path}.{name}")
        }
    };
    let Some(object) = value.as_object() else {
        let at = if path.is_empty() { "body" } else { path };
        return Err(Refusal::new(at, Why::WrongType));
    };
    for key in object.keys() {
        if !fields.iter().any(|field| field.name == *key) {
            // The key is not repeated: whatever built the body chose it.
            let at = if path.is_empty() { "body" } else { path };
            return Err(Refusal::new(at, Why::Undeclared));
        }
    }
    for field in fields {
        match object.get(&field.name) {
            Some(value) => check_shape(&field.shape, value, &place(&field.name))?,
            None if field.required => {
                return Err(Refusal::new(place(&field.name), Why::Missing));
            }
            None => {}
        }
    }
    Ok(())
}

fn check_shape(shape: &Shape, value: &Value, path: &str) -> Result<(), Refusal> {
    match shape {
        Shape::Value { kind, .. } => check_value(kind, value, path),
        Shape::Object(fields) => check_object(fields, value, path),
        Shape::List {
            min_items,
            max_items,
            item,
        } => {
            let Some(items) = value.as_array() else {
                return Err(Refusal::new(path, Why::WrongType));
            };
            if items.len() < *min_items {
                return Err(Refusal::new(path, Why::TooFew));
            }
            if items.len() > *max_items {
                return Err(Refusal::new(path, Why::TooMany));
            }
            let inside = format!("{path}[]");
            items
                .iter()
                .try_for_each(|value| check_shape(item, value, &inside))
        }
    }
}

fn check_value(kind: &Kind, value: &Value, path: &str) -> Result<(), Refusal> {
    let refuse = |why| Err(Refusal::new(path, why));
    match kind {
        Kind::Line { max_chars } | Kind::Text { max_chars } => {
            let Some(text) = value.as_str() else {
                return refuse(Why::WrongType);
            };
            if text.chars().count() > *max_chars {
                return refuse(Why::TooLong);
            }
            let lines = matches!(kind, Kind::Text { .. });
            if text.chars().any(|c| {
                is_not_drawn(c) || (c.is_control() && !(lines && matches!(c, '\n' | '\r' | '\t')))
            }) {
                return refuse(Why::OutOfRange);
            }
        }
        Kind::Integer { min, max } => {
            if !(value.is_i64() || value.is_u64()) {
                return refuse(Why::WrongType);
            }
            if !value.as_i64().is_some_and(|n| (*min..=*max).contains(&n)) {
                return refuse(Why::OutOfRange);
            }
        }
        Kind::Decimal { decimals, min, max } => {
            let Value::Number(number) = value else {
                return refuse(Why::WrongType);
            };
            if !read_decimal(number, *decimals).is_some_and(|n| (*min..=*max).contains(&n)) {
                return refuse(Why::OutOfRange);
            }
        }
        Kind::Boolean => {
            if !value.is_boolean() {
                return refuse(Why::WrongType);
            }
        }
        Kind::Date => {
            let Some(text) = value.as_str() else {
                return refuse(Why::WrongType);
            };
            if !is_date(text) {
                return refuse(Why::OutOfRange);
            }
        }
        Kind::Code => {
            let number = value.as_u64().is_some();
            if !number && !value.as_str().is_some_and(is_word) {
                return refuse(Why::WrongType);
            }
        }
        Kind::Fixed(constant) => {
            let stated = match constant {
                Constant::Boolean(stated) => value.as_bool() == Some(*stated),
                Constant::Number(stated) => value.as_u64() == Some(*stated),
                Constant::Word(stated) => value.as_str() == Some(stated),
            };
            if !stated {
                return refuse(Why::NotStated);
            }
        }
    }
    Ok(())
}

fn is_word(word: &str) -> bool {
    (1..=32).contains(&word.len())
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Characters that are not seen, or that turn the order of what is seen. A person who confirms a
/// text has to read what is sent.
///
/// These are the ones Unicode calls default-ignorable (`Default_Ignorable_Code_Point`: among
/// them zero-width and direction characters, invisible operators, fillers, tags, variation
/// selectors and the places kept for more of them), with the line and paragraph separators and
/// the interlinear annotation marks. U+FE0F, which asks for an emoji in colour, is one of them.
fn is_not_drawn(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

/// `YYYY-MM-DD` naming a day that exists.
pub fn is_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let number = |range: std::ops::Range<usize>| -> Option<u32> {
        bytes[range].iter().try_fold(0, |n, b| {
            b.is_ascii_digit().then(|| n * 10 + u32::from(b - b'0'))
        })
    };
    let (Some(year), Some(month), Some(day)) = (number(0..4), number(5..7), number(8..10)) else {
        return false;
    };
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=days).contains(&day)
}
