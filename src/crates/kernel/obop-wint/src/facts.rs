use obop_operation::Constant;
use serde_json::Value;

/// The host of Wint's public API.
pub const HOST: &str = "superkollapi.wint.se";

/// A value from one of Wint's own lists: a number or a short word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Code {
    Number(u64),
    Word(String),
}

impl Code {
    pub(crate) fn read(value: &Value) -> Option<Self> {
        if let Some(number) = value.as_u64() {
            return Some(Self::Number(number));
        }
        let word = value.as_str()?;
        let plain = (1..=32).contains(&word.len())
            && word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        plain.then(|| Self::Word(word.to_owned()))
    }

    pub(crate) fn value(&self) -> Value {
        match self {
            Self::Number(number) => Value::from(*number),
            Self::Word(word) => Value::from(word.as_str()),
        }
    }

    /// The value as a declaration states it.
    pub(crate) fn constant(&self) -> Constant {
        match self {
            Self::Number(number) => Constant::Number(*number),
            Self::Word(word) => Constant::Word(word.clone()),
        }
    }
}

/// The values of Wint's lists that the adapter acts on. One that is unknown refuses what
/// depends on it, so nothing is sent on a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The status of a cancelled invoice. While it is unknown no invoice is set aside as
    /// cancelled when one that may be there already is looked for.
    pub cancelled: Option<Code>,
    /// The status of an invoice that has not been sent.
    pub not_sent: Option<Code>,
    /// The status of an invoice that has been sent.
    pub sent: Option<Code>,
    /// The send method that means e-mail.
    pub email: Option<Code>,
}

impl Facts {
    /// What is known today: none of them. Sending is refused until a test company has shown
    /// the status of an invoice that is not sent, that of a sent one and the method that means
    /// e-mail (Q275). It does not wait for the status of a cancelled one.
    pub fn assumed() -> Self {
        Self {
            cancelled: None,
            not_sent: None,
            sent: None,
            email: None,
        }
    }
}
