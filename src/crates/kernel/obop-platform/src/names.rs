//! The rule for an instance name: one function, so the server and the sign-up app agree on what
//! a name becomes (D110, audit SGN9). `web/apps/platform/src/names.ts` repeats it and both are
//! tested against `web/apps/platform/src/names.fixtures.json`.
//!
//! A name becomes the address `<slug>.<domain>`: lowercase letters a to z, digits and single
//! hyphens, 3 to 30 characters. Accented Latin letters are folded to plain ones (ä to a, ß to
//! ss). Spaces and punctuation of ASCII become a hyphen. Any other character (Cyrillic, Greek,
//! CJK, symbols) is refused with a message, because turning it into a hyphen silently would
//! hand the person an address that looks nothing like what they typed.

/// Shortest and longest address part.
pub const SLUG_MIN: usize = 3;
pub const SLUG_MAX: usize = 30;
/// The longest name as typed (it is shown in the list of instances).
pub const NAME_MAX: usize = 80;

/// Names no instance may take: the control plane's own addresses and the ones that mail,
/// certificates and users expect to belong to the operator.
pub const RESERVED: [&str; 40] = [
    "www",
    "app",
    "api",
    "admin",
    "administrator",
    "root",
    "status",
    "community",
    "forum",
    "docs",
    "blog",
    "help",
    "support",
    "billing",
    "login",
    "signin",
    "signup",
    "register",
    "account",
    "accounts",
    "auth",
    "oauth",
    "mail",
    "smtp",
    "imap",
    "pop",
    "ftp",
    "ns1",
    "ns2",
    "mx",
    "cdn",
    "static",
    "assets",
    "dashboard",
    "console",
    "platform",
    "control",
    "obop",
    "spacecorps",
    "security",
];

/// Why a name is not accepted. `message` is the English text the server answers with; the
/// sign-up app translates it (`serverMessage.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    /// The address part is shorter than 3 or longer than 30 characters.
    Length,
    /// A character that is not a Latin letter, a digit, a space or ASCII punctuation.
    Characters,
    /// The address belongs to the operator.
    Reserved,
    /// More than 80 characters as typed.
    TooLong,
}

impl NameError {
    pub fn message(self) -> &'static str {
        match self {
            NameError::Length => "name must be 3 to 30 letters, digits or hyphens",
            NameError::Characters => {
                "name can only use the letters a to z (accents such as ä and é are fine), digits and hyphens"
            }
            NameError::Reserved => "that name is reserved, choose another",
            NameError::TooLong => "the name is too long (80 characters at most)",
        }
    }
}

impl std::fmt::Display for NameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

/// The plain letters an accented Latin letter stands for; `None` for any other character.
fn fold(c: char) -> Option<&'static str> {
    Some(match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å'
        | 'Ā' | 'Ă' | 'Ą' => "a",
        'æ' | 'Æ' => "ae",
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' | 'Ç' | 'Ć' | 'Ĉ' | 'Ċ' | 'Č' => "c",
        'ď' | 'đ' | 'Ď' | 'Đ' => "d",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ĕ'
        | 'Ė' | 'Ę' | 'Ě' => "e",
        'ĝ' | 'ğ' | 'ġ' | 'ģ' | 'Ĝ' | 'Ğ' | 'Ġ' | 'Ģ' => "g",
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ĭ' | 'į' | 'ı' | 'Ì' | 'Í' | 'Î' | 'Ï' | 'Ī' | 'Ĭ' | 'Į'
        | 'İ' => "i",
        'ķ' | 'Ķ' => "k",
        'ĺ' | 'ļ' | 'ľ' | 'ł' | 'Ĺ' | 'Ļ' | 'Ľ' | 'Ł' => "l",
        'ñ' | 'ń' | 'ņ' | 'ň' | 'Ñ' | 'Ń' | 'Ņ' | 'Ň' => "n",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø'
        | 'Ō' | 'Ŏ' | 'Ő' => "o",
        'œ' | 'Œ' => "oe",
        'ŕ' | 'ř' | 'Ŕ' | 'Ř' => "r",
        'ś' | 'ŝ' | 'ş' | 'š' | 'Ś' | 'Ŝ' | 'Ş' | 'Š' => "s",
        'ß' | 'ẞ' => "ss",
        'ţ' | 'ť' | 'Ţ' | 'Ť' => "t",
        'þ' | 'Þ' => "th",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' | 'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ū' | 'Ŭ'
        | 'Ů' | 'Ű' | 'Ų' => "u",
        'ý' | 'ÿ' | 'Ý' | 'Ÿ' => "y",
        'ź' | 'ż' | 'ž' | 'Ź' | 'Ż' | 'Ž' => "z",
        _ => return None,
    })
}

/// Whether `c` is a combining accent of the block that Latin letters use (U+0300 to U+036F:
/// the grave, the acute, the diaeresis, the ring, the caron and the rest). Combining marks of
/// other blocks are not Latin accents and are refused like any other foreign character.
fn is_combining_accent(c: char) -> bool {
    ('\u{300}'..='\u{36f}').contains(&c)
}

/// The address part of `name`, or why there is none. Does not look at the reserved list. An
/// accented letter written as two characters (the letter and a combining accent, which is how a
/// copy from some documents and some keyboards delivers it) folds to the same plain letter as
/// the one-character form; an accent with no letter before it is refused.
pub fn slug_of(name: &str) -> Result<String, NameError> {
    let mut out = String::new();
    // The last character was a letter that a combining accent may sit on.
    let mut base = false;
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            base = c.is_ascii_alphabetic();
        } else if let Some(f) = fold(c) {
            out.push_str(f);
            base = true;
        } else if base && is_combining_accent(c) {
            // The letter before it is already in, plain: the accent adds nothing.
        } else if c.is_ascii() || c.is_whitespace() {
            out.push('-');
            base = false;
        } else {
            return Err(NameError::Characters);
        }
    }
    let slug = out
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if (SLUG_MIN..=SLUG_MAX).contains(&slug.len()) {
        Ok(slug)
    } else {
        Err(NameError::Length)
    }
}

/// The address part of a name a person may take for a new instance: `slug_of`, the longest
/// name as typed, and the reserved names.
pub fn check(name: &str) -> Result<String, NameError> {
    if name.trim().chars().count() > NAME_MAX {
        return Err(NameError::TooLong);
    }
    let slug = slug_of(name)?;
    if RESERVED.contains(&slug.as_str()) {
        return Err(NameError::Reserved);
    }
    Ok(slug)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cases the sign-up app's `names.ts` is held to as well.
    #[test]
    fn the_shared_fixtures_hold() {
        let fixtures: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../web/apps/platform/src/names.fixtures.json"
        ))
        .unwrap();
        let cases = fixtures["cases"].as_array().unwrap();
        assert!(cases.len() >= 12, "the fixtures are not empty");
        for c in cases {
            let name = c["name"].as_str().unwrap();
            let got = check(name);
            match (c["slug"].as_str(), c["error"].as_str()) {
                (Some(slug), None) => assert_eq!(got.as_deref(), Ok(slug), "{name:?}"),
                (None, Some(code)) => {
                    let want = match code {
                        "length" => NameError::Length,
                        "characters" => NameError::Characters,
                        "reserved" => NameError::Reserved,
                        "too_long" => NameError::TooLong,
                        other => panic!("unknown error code {other}"),
                    };
                    assert_eq!(got, Err(want), "{name:?}");
                }
                _ => panic!("a case has a slug or an error: {name:?}"),
            }
        }
        let reserved: Vec<&str> = fixtures["reserved"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(
            reserved, RESERVED,
            "the reserved list is the same on both sides"
        );
    }

    #[test]
    fn accents_fold_and_foreign_scripts_are_refused_not_hyphenated() {
        assert_eq!(slug_of("Müller GmbH").as_deref(), Ok("muller-gmbh"));
        assert_eq!(slug_of("Größe & Ärger").as_deref(), Ok("grosse-arger"));
        assert_eq!(slug_of("Łódź żółw").as_deref(), Ok("lodz-zolw"));
        assert_eq!(slug_of("Café Crème").as_deref(), Ok("cafe-creme"));
        assert_eq!(slug_of("日本語の会社"), Err(NameError::Characters));
        assert_eq!(slug_of("Москва"), Err(NameError::Characters));
        assert_eq!(slug_of("acme 🚀 trading"), Err(NameError::Characters));
    }

    #[test]
    fn an_accent_written_as_a_second_character_folds_like_the_one_character_form() {
        // Each pair is the same name, composed and decomposed (the letter and its accent).
        for (composed, decomposed) in [
            ("Caf\u{e9}", "Cafe\u{301}"),
            ("M\u{fc}ller GmbH", "Mu\u{308}ller GmbH"),
            ("Pe\u{f1}a", "Pen\u{303}a"),
            ("\u{17d}i\u{17e}ek", "Z\u{30c}iz\u{30c}ek"),
            ("\u{c5}ngstr\u{f6}m", "A\u{30a}ngstro\u{308}m"),
            (
                "Cr\u{e8}me br\u{fb}l\u{e9}e",
                "Cre\u{300}me bru\u{302}le\u{301}e",
            ),
        ] {
            let plain = slug_of(composed).unwrap();
            assert_eq!(
                slug_of(decomposed).as_deref(),
                Ok(plain.as_str()),
                "{composed}"
            );
            assert_eq!(check(decomposed), check(composed), "{composed}");
        }
        assert_eq!(
            slug_of("Cafe\u{301} Cre\u{300}me").as_deref(),
            Ok("cafe-creme")
        );
        // Two accents on one letter are both folded.
        assert_eq!(slug_of("e\u{301}\u{302}cole").as_deref(), Ok("ecole"));
        // An accent that sits on nothing, or on a digit or a space, is refused, and so is a
        // combining mark of another block.
        for odd in [
            "\u{301}abc",
            "ab \u{301}cd",
            "ab1\u{301}cd",
            "ab-\u{301}cd",
            "a\u{20dd}bc",
        ] {
            assert_eq!(slug_of(odd), Err(NameError::Characters), "{odd:?}");
        }
        // A foreign letter with its accent is still foreign.
        assert_eq!(slug_of("\u{438}\u{306}abc"), Err(NameError::Characters));
    }

    #[test]
    fn long_names_and_reserved_names_are_refused() {
        assert_eq!(check("www"), Err(NameError::Reserved));
        assert_eq!(check("  API  "), Err(NameError::Reserved));
        assert_eq!(
            check(&format!("a{}b", " ".repeat(100))),
            Err(NameError::TooLong)
        );
        assert_eq!(check("ab"), Err(NameError::Length));
        assert_eq!(check("acme trading").as_deref(), Ok("acme-trading"));
        // `slug_of` alone does not know the reserved list: an existing instance keeps working.
        assert_eq!(slug_of("www").as_deref(), Ok("www"));
    }
}
