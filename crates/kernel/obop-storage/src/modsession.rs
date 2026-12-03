//! What a module's SQL runs under besides its role and its schema (D99 Decision 5): the session
//! settings that change what a statement returns or means, and the database locale a module asks
//! for.
//!
//! A module declares them once, in code ([`SqlSession`]). Every call of its pool, and every
//! statement of its migration steps, sets them itself, so what a server, a database or a role is
//! configured with does not change what a module's statement does. The locale of a database cannot
//! be set per session: it is fixed when the database is created, so a module that declares one is
//! refused on a database of another locale or encoding ([`DatabaseLocale`]).

/// The longest name taken for a time zone, a part of a locale or an encoding.
const LONGEST: usize = 64;

/// The settings that are PostgreSQL's own defaults and that every module's statement runs under,
/// whatever it declares: the text of an interval, of a float and of a `bytea`, and the reading of
/// a backslash in a string literal.
const FIXED: [(&str, &str); 4] = [
    ("IntervalStyle", "'postgres'"),
    ("extra_float_digits", "1"),
    ("bytea_output", "'hex'"),
    ("standard_conforming_strings", "on"),
];

/// What the SQL of one module runs under (D99 Decision 5): what `NativeModule::sql_session`
/// returns. The default is the time zone `UTC`, the date style `ISO, MDY` and no demand on the
/// database's locale.
///
/// ```ignore
/// SqlSession::new()
///     .time_zone("Europe/Stockholm")
///     .database_locale(DatabaseLocale::libc("en_US.utf8"))
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqlSession {
    time_zone: &'static str,
    date_style: &'static str,
    database_locale: Option<DatabaseLocale>,
}

impl Default for SqlSession {
    fn default() -> Self {
        Self::new()
    }
}

impl SqlSession {
    /// `UTC`, `ISO, MDY`, any database locale.
    pub const fn new() -> Self {
        Self {
            time_zone: "UTC",
            date_style: "ISO, MDY",
            database_locale: None,
        }
    }

    /// The `TimeZone` of the module's statements: a name the server lists in `pg_timezone_names`,
    /// for example `UTC` or `Europe/Stockholm`. Not an offset: PostgreSQL reads the sign of one
    /// the other way round from ISO 8601.
    pub const fn time_zone(mut self, name: &'static str) -> Self {
        self.time_zone = name;
        self
    }

    /// The `DateStyle` of the module's statements, both halves of it: an output style (`ISO`,
    /// `SQL`, `Postgres` or `German`), a comma, and a field order (`MDY`, `DMY` or `YMD`). A style
    /// alone would leave the order to the server's configuration.
    pub const fn date_style(mut self, style: &'static str) -> Self {
        self.date_style = style;
        self
    }

    /// The locale the database must have been created with. The module pool refuses to open on a
    /// database of another, so text is never ordered or folded by other rules than these.
    pub const fn database_locale(mut self, locale: DatabaseLocale) -> Self {
        self.database_locale = Some(locale);
        self
    }

    /// The declared time zone.
    pub(crate) fn zone(&self) -> &'static str {
        self.time_zone
    }

    /// Whether the session declares a database locale.
    pub(crate) fn has_locale(&self) -> bool {
        self.database_locale.is_some()
    }

    /// The declared database locale, when there is one.
    pub(crate) fn locale(&self) -> Option<DatabaseLocale> {
        self.database_locale
    }

    /// What can be said without a database: the names are of the right shape, so that they may
    /// stand between quotes in a statement. Whether the server knows the time zone is asked when
    /// the pool is opened.
    pub fn check(&self) -> Result<(), String> {
        let zone = self.time_zone;
        let zone_ok = zone.len() <= LONGEST
            && zone.starts_with(|c: char| c.is_ascii_alphabetic())
            && zone
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_+-/".contains(c))
            && !zone.eq_ignore_ascii_case("localtime");
        if !zone_ok {
            return Err(format!(
                "the time zone {zone:?} is not a time zone name such as \"UTC\" or \"Europe/Stockholm\" (and \"localtime\" would be the server's own zone)"
            ));
        }
        let style_ok = self
            .date_style
            .split_once(", ")
            .is_some_and(|(out, order)| {
                ["ISO", "SQL", "Postgres", "German"]
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(out))
                    && ["MDY", "DMY", "YMD"]
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case(order))
            });
        if !style_ok {
            return Err(format!(
                "the date style {:?} is not an output style and a field order such as \"ISO, MDY\" (ISO, SQL, Postgres or German, then MDY, DMY or YMD)",
                self.date_style
            ));
        }
        if let Some(l) = &self.database_locale {
            for name in [Some(l.collate), Some(l.ctype), l.locale, Some(l.encoding)]
                .into_iter()
                .flatten()
            {
                if name.is_empty() || name.len() > LONGEST || name.chars().any(char::is_control) {
                    return Err(format!("the database locale name {name:?} is not a name"));
                }
            }
        }
        Ok(())
    }

    /// The `SET` statements, `SET LOCAL` for one transaction or `SET` for a session of its own,
    /// joined by `"; "` (no value holds that). [`check`](Self::check) runs first, so a value is
    /// never one that could end its quotes.
    pub(crate) fn statements(&self, local: bool) -> Result<String, String> {
        self.check()?;
        let set = if local { "SET LOCAL" } else { "SET" };
        let mut v = vec![
            format!("{set} TimeZone = '{}'", self.time_zone),
            format!("{set} DateStyle = '{}'", self.date_style),
        ];
        v.extend(
            FIXED
                .iter()
                .map(|(name, value)| format!("{set} {name} = {value}")),
        );
        Ok(v.join("; "))
    }
}

/// What a module declares, in one line: what the operator reads before making the database.
impl std::fmt::Display for SqlSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "time zone {:?}, date style {:?}, ",
            self.time_zone, self.date_style
        )?;
        match &self.database_locale {
            Some(l) => write!(f, "database locale ({l})"),
            None => write!(f, "any database locale"),
        }
    }
}

/// Which of PostgreSQL's locale providers a database was created with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    Libc,
    Icu,
    Builtin,
}

impl Provider {
    /// The letter of `pg_database.datlocprovider`.
    fn letter(self) -> &'static str {
        match self {
            Provider::Libc => "c",
            Provider::Icu => "i",
            Provider::Builtin => "b",
        }
    }
}

/// The locale a database was created with, as `CREATE DATABASE` fixes it and `pg_database` records
/// it: the provider, `LC_COLLATE`, `LC_CTYPE`, for ICU and the builtin provider the locale of the
/// provider, and the encoding (`UTF8` unless [`encoding`](Self::encoding) says another). It decides
/// the order of text, what is upper and lower case, what `ILIKE` and the character classes of a
/// regular expression match, and what counts as one character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DatabaseLocale {
    provider: Provider,
    locale: Option<&'static str>,
    collate: &'static str,
    ctype: &'static str,
    encoding: &'static str,
}

impl DatabaseLocale {
    /// A database of the provider `libc`, with `name` for both `LC_COLLATE` and `LC_CTYPE`, for
    /// example `en_US.utf8` or `C`.
    pub const fn libc(name: &'static str) -> Self {
        Self {
            provider: Provider::Libc,
            locale: None,
            collate: name,
            ctype: name,
            encoding: "UTF8",
        }
    }

    /// A database of the provider `icu` with the ICU locale `locale` (as the database records it,
    /// for example `sv-SE`), created with `libc` for `LC_COLLATE` and `LC_CTYPE`. A database with
    /// ICU rules of its own (`ICU_RULES`) is not this one.
    pub const fn icu(locale: &'static str, libc: &'static str) -> Self {
        Self {
            provider: Provider::Icu,
            locale: Some(locale),
            collate: libc,
            ctype: libc,
            encoding: "UTF8",
        }
    }

    /// A database of the provider `builtin` (PostgreSQL 17 and later) with the builtin locale
    /// `locale` (`C`, `C.UTF-8`), created with `libc` for `LC_COLLATE` and `LC_CTYPE`.
    pub const fn builtin(locale: &'static str, libc: &'static str) -> Self {
        Self {
            provider: Provider::Builtin,
            locale: Some(locale),
            collate: libc,
            ctype: libc,
            encoding: "UTF8",
        }
    }

    /// A `LC_CTYPE` that differs from the `LC_COLLATE`.
    pub const fn ctype(mut self, name: &'static str) -> Self {
        self.ctype = name;
        self
    }

    /// An encoding other than `UTF8`, as `pg_encoding_to_char` names it (`SQL_ASCII`,
    /// `LATIN1`). One locale name under two encodings does not count characters or fold case
    /// alike, so the encoding is compared with the locale.
    pub const fn encoding(mut self, name: &'static str) -> Self {
        self.encoding = name;
        self
    }

    /// Whether a database with these values of `pg_database` is the one declared. A `libc` name
    /// is compared as the C library finds it: the codeset after the point in any case and with or
    /// without hyphens (`en_US.UTF-8` and `en_US.utf8` are one locale), and the encoding in any
    /// case and with or without hyphens and underscores (`UTF-8` is `UTF8`). Everything else is
    /// compared as written.
    pub(crate) fn is(&self, found: &FoundLocale) -> bool {
        found.provider == self.provider.letter()
            && found.rules.is_none()
            && same_libc_name(self.collate, &found.collate)
            && same_libc_name(self.ctype, &found.ctype)
            && same_encoding(self.encoding, &found.encoding)
            && match self.provider {
                Provider::Libc => true,
                Provider::Icu | Provider::Builtin => found.locale.as_deref() == self.locale,
            }
    }
}

impl std::fmt::Display for DatabaseLocale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        FoundLocale {
            provider: self.provider.letter().into(),
            locale: self.locale.map(String::from),
            collate: self.collate.into(),
            ctype: self.ctype.into(),
            encoding: self.encoding.into(),
            rules: None,
        }
        .fmt(f)
    }
}

/// What `pg_database` says of the database the module pool is connected to.
#[derive(Debug, Clone)]
pub(crate) struct FoundLocale {
    /// `datlocprovider`: `c`, `i` or `b`.
    pub(crate) provider: String,
    /// `datlocale`: the ICU or builtin locale.
    pub(crate) locale: Option<String>,
    pub(crate) collate: String,
    pub(crate) ctype: String,
    /// `pg_encoding_to_char(encoding)`.
    pub(crate) encoding: String,
    /// `daticurules`.
    pub(crate) rules: Option<String>,
}

impl std::fmt::Display for FoundLocale {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let provider = match self.provider.as_str() {
            "c" => "libc",
            "i" => "icu",
            "b" => "builtin",
            other => other,
        };
        write!(f, "provider {provider}")?;
        if let Some(l) = &self.locale {
            write!(f, ", locale {l}")?;
        }
        write!(
            f,
            ", collate {}, ctype {}, encoding {}",
            self.collate, self.ctype, self.encoding
        )?;
        if self.rules.is_some() {
            write!(f, ", with ICU rules of its own")?;
        }
        Ok(())
    }
}

fn same_libc_name(a: &str, b: &str) -> bool {
    fn normal(name: &str) -> String {
        let Some((language, rest)) = name.split_once('.') else {
            return name.to_string();
        };
        let (codeset, modifier) = match rest.find('@') {
            Some(i) => rest.split_at(i),
            None => (rest, ""),
        };
        let codeset: String = codeset
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect();
        format!("{language}.{codeset}{modifier}")
    }
    normal(a) == normal(b)
}

fn same_encoding(a: &str, b: &str) -> bool {
    fn normal(name: &str) -> String {
        name.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    }
    normal(a) == normal(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_session_is_utc_and_iso_and_asks_for_no_locale() {
        let s = SqlSession::default();
        assert_eq!(s, SqlSession::new());
        assert_eq!(s.locale(), None);
        assert_eq!(
            s.statements(true).unwrap(),
            "SET LOCAL TimeZone = 'UTC'; SET LOCAL DateStyle = 'ISO, MDY'; \
             SET LOCAL IntervalStyle = 'postgres'; SET LOCAL extra_float_digits = 1; \
             SET LOCAL bytea_output = 'hex'; SET LOCAL standard_conforming_strings = on"
        );
        let session = s.statements(false).unwrap();
        assert!(
            session.starts_with("SET TimeZone = 'UTC'; SET DateStyle = 'ISO, MDY'; ")
                && !session.contains("LOCAL"),
            "{session}"
        );
    }

    #[test]
    fn a_value_that_is_not_a_name_is_refused_before_any_statement_is_written() {
        for ok in [
            "UTC",
            "Europe/Stockholm",
            "Etc/GMT+2",
            "America/Port-au-Prince",
        ] {
            SqlSession::new().time_zone(ok).check().unwrap();
        }
        let long: &'static str = Box::leak("a".repeat(65).into_boxed_str());
        for bad in [
            "",
            "+02",
            "UTC'; RESET ROLE; --",
            "Europe/Stockholm; ",
            "a b",
            "localtime",
            "LocalTime",
            long,
        ] {
            let s = SqlSession::new().time_zone(bad);
            let e = s.check().unwrap_err();
            assert!(e.contains("time zone"), "{bad:?}: {e}");
            assert!(s.statements(true).is_err(), "{bad:?}");
        }
        for ok in ["ISO, DMY", "SQL, MDY", "german, ymd", "Postgres, DMY"] {
            SqlSession::new().date_style(ok).check().unwrap();
        }
        for bad in [
            "",
            "ISO",
            "DMY",
            "ISO,DMY",
            "ISO, DMY, x",
            "Euro, DMY",
            "ISO, DMY'; --",
        ] {
            let s = SqlSession::new().date_style(bad);
            let e = s.check().unwrap_err();
            assert!(e.contains("date style"), "{bad:?}: {e}");
            assert!(s.statements(true).is_err(), "{bad:?}");
        }
        for bad in [
            DatabaseLocale::libc(""),
            DatabaseLocale::libc("C").ctype(""),
            DatabaseLocale::icu("", "C"),
            DatabaseLocale::builtin("C\n", "C"),
            DatabaseLocale::libc("C").encoding(""),
        ] {
            let e = SqlSession::new().database_locale(bad).check().unwrap_err();
            assert!(e.contains("database locale"), "{e}");
        }
    }

    fn found(provider: &str, locale: Option<&str>, collate: &str, ctype: &str) -> FoundLocale {
        FoundLocale {
            provider: provider.into(),
            locale: locale.map(String::from),
            collate: collate.into(),
            ctype: ctype.into(),
            encoding: "UTF8".into(),
            rules: None,
        }
    }

    #[test]
    fn a_declared_locale_is_of_one_encoding() {
        let ascii = FoundLocale {
            encoding: "SQL_ASCII".into(),
            ..found("c", None, "C", "C")
        };
        assert!(DatabaseLocale::libc("C").is(&found("c", None, "C", "C")));
        assert!(
            DatabaseLocale::libc("C")
                .encoding("utf-8")
                .is(&found("c", None, "C", "C"))
        );
        assert!(!DatabaseLocale::libc("C").is(&ascii));
        assert!(DatabaseLocale::libc("C").encoding("SQL_ASCII").is(&ascii));
        assert!(
            !DatabaseLocale::libc("C")
                .encoding("SQL_ASCII")
                .is(&found("c", None, "C", "C"))
        );
        assert_eq!(
            ascii.to_string(),
            "provider libc, collate C, ctype C, encoding SQL_ASCII"
        );
    }

    #[test]
    fn a_session_says_what_it_declares_in_one_line() {
        assert_eq!(
            SqlSession::new().to_string(),
            "time zone \"UTC\", date style \"ISO, MDY\", any database locale"
        );
        assert_eq!(
            SqlSession::new()
                .time_zone("Europe/Stockholm")
                .database_locale(DatabaseLocale::libc("C"))
                .to_string(),
            "time zone \"Europe/Stockholm\", date style \"ISO, MDY\", \
             database locale (provider libc, collate C, ctype C, encoding UTF8)"
        );
    }

    #[test]
    fn a_declared_locale_is_that_locale_and_no_other() {
        let libc = DatabaseLocale::libc("en_US.utf8");
        let there = found("c", None, "en_US.utf8", "en_US.utf8");
        assert!(libc.is(&there));
        // One locale in the two spellings of its codeset.
        assert!(libc.is(&found("c", None, "en_US.UTF-8", "en_US.UTF-8")));
        assert!(DatabaseLocale::libc("en_US.UTF-8").is(&there));
        for other in [
            found("c", None, "C", "en_US.utf8"),
            found("c", None, "en_US.utf8", "C"),
            found("c", None, "en_us.utf8", "en_us.utf8"),
            found("c", None, "en_US", "en_US"),
            found("c", None, "sv_SE.utf8", "sv_SE.utf8"),
            found("c", None, "en_US.utf8@euro", "en_US.utf8@euro"),
            found("i", Some("en-US"), "en_US.utf8", "en_US.utf8"),
            found("b", Some("C.UTF-8"), "en_US.utf8", "en_US.utf8"),
        ] {
            assert!(!libc.is(&other), "{other}");
        }
        assert!(DatabaseLocale::libc("sv_SE.utf8").ctype("C").is(&found(
            "c",
            None,
            "sv_SE.utf8",
            "C"
        )));
        assert!(!DatabaseLocale::libc("C").is(&found("c", None, "C.UTF-8", "C.UTF-8")));

        let icu = DatabaseLocale::icu("sv-SE", "en_US.utf8");
        let there = found("i", Some("sv-SE"), "en_US.utf8", "en_US.utf8");
        assert!(icu.is(&there));
        assert!(!icu.is(&found("i", Some("sv"), "en_US.utf8", "en_US.utf8")));
        assert!(!icu.is(&found("i", Some("sv-SE"), "C", "C")));
        assert!(!icu.is(&found("c", None, "en_US.utf8", "en_US.utf8")));
        let tailored = FoundLocale {
            rules: Some("&a < g".into()),
            ..there
        };
        assert!(!icu.is(&tailored), "rules of its own change the order");
        assert!(tailored.to_string().contains("ICU rules"));

        let builtin = DatabaseLocale::builtin("C.UTF-8", "C");
        assert!(builtin.is(&found("b", Some("C.UTF-8"), "C", "C")));
        assert!(!builtin.is(&found("b", Some("C"), "C", "C")));
        assert_eq!(
            builtin.to_string(),
            "provider builtin, locale C.UTF-8, collate C, ctype C, encoding UTF8"
        );
        assert_eq!(
            libc.to_string(),
            "provider libc, collate en_US.utf8, ctype en_US.utf8, encoding UTF8"
        );
    }
}
