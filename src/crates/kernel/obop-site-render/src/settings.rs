//! The `site` object of the instance settings: what the owner sets to brand the public site.
//! Every value is validated here, so nothing the owner (or someone with `setting.update`) types
//! can break out of an attribute, a URL or a stylesheet later.

use crate::i18n::Lang;
use crate::theme;
use obop_brand::{DEFAULT_SITE_TITLE, SITE_FAVICON_KEY};
use serde_json::{Map, Value as J};

/// The artwork of the instance brand, as the reader of the brand handed it over (docs/spec/branding.md,
/// section 5): the SVG it re-serialised and its version `v`, which is the `ETag` of the shop's tab
/// icon. It reaches the shop through one reserved key of the settings, which `PublicApi` fills and
/// which a stored setting cannot reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Favicon {
    pub svg: String,
    pub v: String,
}

impl Favicon {
    /// The reserved key's value, `{"svg": ..., "v": ...}`: both must be text, the artwork not
    /// empty and within the largest artwork the brand allows, the version hex digits (it becomes an
    /// `ETag`). Anything else is no artwork, and the shop keeps its own tile.
    fn from_value(v: &J) -> Option<Favicon> {
        let svg = v.get("svg")?.as_str()?;
        let version = v.get("v")?.as_str()?;
        let ok = !svg.is_empty()
            && svg.len() <= obop_brand::svg::MAX_BYTES
            && !version.is_empty()
            && version.len() <= 64
            && version
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        ok.then(|| Favicon {
            svg: svg.to_string(),
            v: version.to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// `site.enabled`: false answers every public page with 503 (the admin keeps working).
    pub enabled: bool,
    pub title: String,
    pub tagline: String,
    /// Shown next to or instead of a logo image.
    pub logo_text: String,
    /// `https://...` or a path on this site, shown as an image in the header.
    pub logo_url: Option<String>,
    pub accent: String,
    pub footer_text: String,
    /// (label, https URL), at most eight.
    pub social: Vec<(String, String)>,
    pub default_lang: Lang,
    /// Public origin without a trailing slash; empty means "from the request's Host".
    pub base_url: Option<String>,
    /// Ask search engines to stay away (a staging site).
    pub noindex: bool,
    /// `mailto:` or `https:` contact for `/.well-known/security.txt`.
    pub security_contact: Option<String>,
    pub shop_currency: String,
    pub shop_page_size: usize,
    /// Extra sentence under the checkout button, for example how you will ask for payment.
    pub checkout_note: String,
    /// `site.payment_methods`: the ways to pay the owner offers, in order: `manual`, `stripe`,
    /// `fake`. A method that is not configured on the instance is left out of checkout.
    pub payment_methods: Vec<String>,
    /// Shown to a buyer who chose to pay by bank transfer or invoice: bank details, due date.
    pub payment_instructions: String,
    /// Two-letter country preselected at checkout when tax rates are scoped by country.
    pub default_country: String,
    /// Days an order paid by bank transfer holds its stock before it is cancelled.
    pub payment_hold_days: u32,
    /// The terms and conditions, linked above the order button: `https://...` or a path here.
    pub terms_url: Option<String>,
    /// The privacy policy, linked above the order button.
    pub privacy_url: Option<String>,
    /// The right of withdrawal, linked above the order button.
    pub withdrawal_url: Option<String>,
    /// The artwork of the instance brand, when it has one: what `/favicon.svg` and `/favicon.ico`
    /// answer instead of the shop's own tile. Not a `site.*` key an owner can set.
    pub favicon: Option<Favicon>,
}

/// The payment methods a site can list.
pub const PAYMENT_METHODS: [&str; 3] = ["manual", "stripe", "fake"];

fn methods_from(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in raw
        .split([',', ' '])
        .map(str::trim)
        .filter(|m| !m.is_empty())
    {
        let m = m.to_ascii_lowercase();
        if PAYMENT_METHODS.contains(&m.as_str()) && !out.contains(&m) {
            out.push(m);
        }
    }
    out
}

fn country_ok(c: &str) -> bool {
    c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase())
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: true,
            title: DEFAULT_SITE_TITLE.into(),
            tagline: String::new(),
            logo_text: String::new(),
            logo_url: None,
            accent: theme::DEFAULT_ACCENT.into(),
            footer_text: String::new(),
            social: Vec::new(),
            default_lang: Lang::En,
            base_url: None,
            noindex: false,
            security_contact: None,
            shop_currency: "EUR".into(),
            shop_page_size: 12,
            checkout_note: String::new(),
            payment_methods: vec!["manual".into()],
            payment_instructions: String::new(),
            default_country: String::new(),
            payment_hold_days: 7,
            terms_url: None,
            privacy_url: None,
            withdrawal_url: None,
            favicon: None,
        }
    }
}

/// The text of a key as the shop reads it. `title`, `logo_url` and `accent` are also read by a copy of
/// this function, of `clean_url` and of the rules of `Settings::from_map` in `obop-commands`
/// (`brand/site.rs`: `site_text`, `clean_url`, `explicit_*`), which decides which keys the brand
/// fills and what `obop admin brand status` reports, because that crate cannot call this one. A
/// change to a limit or a step here is a change there, and
/// `tests_brand::the_door_and_the_settings_agree_on_which_keys_are_set_and_on_their_values` fails
/// until it is made.
fn text(m: &Map<String, J>, k: &str, max: usize) -> Option<String> {
    let s = m.get(k)?.as_str()?;
    let s: String = s
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    let s = s.trim();
    (!s.is_empty()).then(|| s.chars().take(max).collect())
}

fn flag(m: &Map<String, J>, k: &str) -> Option<bool> {
    match m.get(k)? {
        J::Bool(b) => Some(*b),
        J::String(s) => match s.as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// A URL that is safe to put into an attribute: no whitespace, quotes or angle brackets. (Copied in
/// `obop-commands`, `brand/site.rs`, for `logo_url`: see `text`.)
fn clean_url(u: &str) -> bool {
    !u.is_empty()
        && u.len() <= 500
        && !u
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "\"'<>`\\".contains(c))
}

/// A link the site may put on a page: an https URL without credentials, or a path on this site.
fn link_ok(u: &str) -> bool {
    clean_url(u)
        && ((u.starts_with("https://") && !u.contains('@'))
            || (u.starts_with('/') && !u.starts_with("//")))
}

/// An https origin such as `https://shop.example.com` (optionally with a port), no path.
pub fn origin_ok(u: &str) -> bool {
    let Some(rest) = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("http://"))
    else {
        return false;
    };
    clean_url(u)
        && !rest.is_empty()
        && !rest.contains(['/', '?', '#', '@'])
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
}

pub fn currency_ok(c: &str) -> bool {
    c.len() == 3 && c.chars().all(|c| c.is_ascii_uppercase())
}

/// The currency the settings name, if they name a usable one. A shop that names none sells in the
/// one its listings name, else in the instance's currency (the public site decides).
pub fn named_currency(m: &Map<String, J>) -> Option<String> {
    text(m, "shop_currency", 3)
        .map(|c| c.to_ascii_uppercase())
        .filter(|c| currency_ok(c))
}

impl Settings {
    pub fn from_map(m: &Map<String, J>) -> Settings {
        let d = Settings::default();
        let title = text(m, "title", 80).unwrap_or(d.title);
        let logo_url = text(m, "logo_url", 500).filter(|u| link_ok(u));
        let link = |k: &str| text(m, k, 500).filter(|u| link_ok(u));
        let social = match m.get("social") {
            Some(J::Object(o)) => {
                o.iter()
                    .filter_map(|(k, v)| {
                        let url = v.as_str()?.trim();
                        (clean_url(url) && url.starts_with("https://") && !k.trim().is_empty())
                            .then(|| {
                                (
                                    k.trim().chars().take(30).collect::<String>(),
                                    url.to_string(),
                                )
                            })
                    })
                    .take(8)
                    .collect()
            }
            _ => Vec::new(),
        };
        let security_contact = text(m, "security_contact", 200).and_then(|c| {
            if c.contains('@') && !c.contains(':') && clean_url(&c) {
                Some(format!("mailto:{c}"))
            } else if (c.starts_with("mailto:") || c.starts_with("https://")) && clean_url(&c) {
                Some(c)
            } else {
                None
            }
        });
        Settings {
            enabled: flag(m, "enabled").unwrap_or(d.enabled),
            logo_text: text(m, "logo_text", 40).unwrap_or_else(|| title.clone()),
            tagline: text(m, "tagline", 160).unwrap_or_default(),
            logo_url,
            accent: text(m, "accent", 9)
                .and_then(|a| theme::parse_hex(&a).map(theme::to_hex))
                .unwrap_or(d.accent),
            footer_text: text(m, "footer_text", 300).unwrap_or_default(),
            social,
            default_lang: text(m, "default_lang", 10)
                .and_then(|l| Lang::parse(&l))
                .unwrap_or(d.default_lang),
            base_url: text(m, "base_url", 200)
                .map(|u| u.trim_end_matches('/').to_string())
                .filter(|u| origin_ok(u)),
            noindex: flag(m, "noindex").unwrap_or(false),
            security_contact,
            shop_currency: named_currency(m).unwrap_or(d.shop_currency),
            shop_page_size: m
                .get("shop_page_size")
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
                .map_or(d.shop_page_size, |n| n.clamp(4, 48) as usize),
            checkout_note: text(m, "checkout_note", 300).unwrap_or_default(),
            payment_methods: text(m, "payment_methods", 60)
                .map(|r| methods_from(&r))
                .filter(|v| !v.is_empty())
                .unwrap_or(d.payment_methods),
            payment_instructions: text(m, "payment_instructions", 1000).unwrap_or_default(),
            default_country: text(m, "default_country", 2)
                .map(|c| c.to_ascii_uppercase())
                .filter(|c| country_ok(c))
                .unwrap_or_default(),
            payment_hold_days: m
                .get("payment_hold_days")
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
                .map_or(d.payment_hold_days, |n| n.clamp(1, 60) as u32),
            terms_url: link("terms_url"),
            privacy_url: link("privacy_url"),
            withdrawal_url: link("withdrawal_url"),
            favicon: m.get(SITE_FAVICON_KEY).and_then(Favicon::from_value),
            title,
        }
    }
}

/// Check and normalise one setting typed on the command line (`obop site set KEY VALUE`).
/// Empty text clears optional settings.
pub fn parse_value(key: &str, raw: &str) -> Result<J, String> {
    if !KEYS.iter().any(|(k, _)| *k == key) {
        let known: Vec<&str> = KEYS.iter().map(|(k, _)| *k).collect();
        return Err(format!(
            "unknown site setting {key:?}; the keys are {}",
            known.join(", ")
        ));
    }
    let raw = raw.trim();
    let text_max = |max: usize| {
        if raw.chars().count() > max {
            Err(format!("{key} is longer than {max} characters"))
        } else {
            Ok(J::String(raw.to_string()))
        }
    };
    match key {
        "enabled" | "noindex" => match raw {
            "true" | "1" | "yes" | "on" => Ok(J::Bool(true)),
            "false" | "0" | "no" | "off" => Ok(J::Bool(false)),
            _ => Err(format!("{key} must be true or false")),
        },
        "shop_page_size" => raw
            .parse::<u64>()
            .ok()
            .filter(|n| (4..=48).contains(n))
            .map(J::from)
            .ok_or_else(|| "shop_page_size must be a number from 4 to 48".into()),
        "accent" => theme::parse_hex(raw)
            .map(|c| J::String(theme::to_hex(c)))
            .ok_or_else(|| "accent must look like #2d6a4f".into()),
        "default_lang" => Lang::parse(raw)
            .map(|l| J::String(l.code().into()))
            .ok_or_else(|| "default_lang must be en, de, fr, pl, fi, sv or es".into()),
        "shop_currency" => {
            let c = raw.to_ascii_uppercase();
            if currency_ok(&c) {
                Ok(J::String(c))
            } else {
                Err("shop_currency must be a three-letter code such as EUR".into())
            }
        }
        "base_url" => {
            let u = raw.trim_end_matches('/');
            if origin_ok(u) {
                Ok(J::String(u.into()))
            } else {
                Err("base_url must be an origin such as https://shop.example.com (no path)".into())
            }
        }
        "logo_url" => {
            if link_ok(raw) {
                Ok(J::String(raw.into()))
            } else {
                Err("logo_url must be an https URL or a /path".into())
            }
        }
        "terms_url" | "privacy_url" | "withdrawal_url" => {
            if raw.is_empty() || link_ok(raw) {
                Ok(J::String(raw.into()))
            } else {
                Err(format!("{key} must be an https URL or a /path, or empty"))
            }
        }
        "security_contact" => {
            let s = Settings::from_map(&Map::from_iter([(key.to_string(), J::String(raw.into()))]));
            if s.security_contact.is_some() {
                Ok(J::String(raw.into()))
            } else {
                Err("security_contact must be an email address or an https URL".into())
            }
        }
        "social" => {
            let v: J = serde_json::from_str(raw)
                .map_err(|_| "social must be a JSON object of label to https URL".to_string())?;
            let s = Settings::from_map(&Map::from_iter([(key.to_string(), v.clone())]));
            let n = v.as_object().map_or(0, Map::len);
            if n == 0 || s.social.len() != n || n > 8 {
                Err("social needs 1 to 8 entries, each label mapped to an https URL".into())
            } else {
                Ok(v)
            }
        }
        "payment_methods" => {
            let v = methods_from(raw);
            if v.is_empty()
                || raw
                    .split([',', ' '])
                    .filter(|m| !m.trim().is_empty())
                    .count()
                    != v.len()
            {
                Err("payment_methods is a comma separated list of manual, stripe and fake".into())
            } else {
                Ok(J::String(v.join(",")))
            }
        }
        "payment_instructions" => text_max(1000),
        "default_country" => {
            let c = raw.to_ascii_uppercase();
            if raw.is_empty() || country_ok(&c) {
                Ok(J::String(c))
            } else {
                Err("default_country must be a two-letter code such as DE".into())
            }
        }
        "payment_hold_days" => raw
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=60).contains(n))
            .map(J::from)
            .ok_or_else(|| "payment_hold_days must be a number from 1 to 60".into()),
        "title" | "logo_text" => text_max(if key == "title" { 80 } else { 40 }),
        "tagline" => text_max(160),
        "footer_text" | "checkout_note" => text_max(300),
        _ => unreachable!("every key is handled above"),
    }
}

/// The keys the site understands, with a one-line description (for `obop site set` and the docs).
pub const KEYS: &[(&str, &str)] = &[
    (
        "terms_url",
        "https URL or /path of the terms and conditions, linked above the order button",
    ),
    (
        "privacy_url",
        "https URL or /path of the privacy policy, linked above the order button",
    ),
    (
        "withdrawal_url",
        "https URL or /path of the right of withdrawal, linked above the order button",
    ),
    (
        "enabled",
        "true or false; false takes the public site offline (503)",
    ),
    ("title", "site name, up to 80 characters"),
    ("tagline", "one line under the name, up to 160 characters"),
    ("logo_text", "text shown as the logo; defaults to the title"),
    (
        "logo_url",
        "https URL or /path of a logo image shown before the text",
    ),
    (
        "accent",
        "brand colour as #rrggbb; adjusted for contrast automatically",
    ),
    ("footer_text", "text in the footer, up to 300 characters"),
    (
        "social",
        "JSON object of label to https URL, for example {\"Mastodon\":\"https://...\"}",
    ),
    (
        "default_lang",
        "en, de, fr, pl, fi, sv or es: the language of the content and the default for visitors",
    ),
    (
        "base_url",
        "public origin such as https://shop.example.com; set it in production",
    ),
    ("noindex", "true keeps search engines away (a staging site)"),
    (
        "security_contact",
        "email or https URL published in /.well-known/security.txt",
    ),
    (
        "shop_currency",
        "ISO 4217 code used when a listing names none (default EUR)",
    ),
    ("shop_page_size", "products per page, 4 to 48 (default 12)"),
    (
        "checkout_note",
        "sentence shown at checkout, for example how you will ask for payment",
    ),
    (
        "payment_methods",
        "comma separated ways to pay, in order: manual (bank transfer), stripe (card), fake (demo, needs OBOP_DEMO_PAYMENTS=1)",
    ),
    (
        "payment_instructions",
        "shown to buyers who pay by bank transfer: account, reference, due date (up to 1000 characters)",
    ),
    (
        "default_country",
        "two-letter country preselected at checkout when tax rates differ by country",
    ),
    (
        "payment_hold_days",
        "days an order paid by bank transfer holds its stock before it is cancelled (1 to 60, default 7)",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn from(v: J) -> Settings {
        Settings::from_map(v.as_object().unwrap())
    }

    #[test]
    fn defaults_are_sensible() {
        let s = from(json!({}));
        assert!(s.enabled && !s.noindex);
        assert_eq!(
            (s.title.as_str(), s.shop_currency.as_str()),
            ("My Shop", "EUR")
        );
        assert_eq!(s.default_lang, Lang::En);
        assert_eq!(s.shop_page_size, 12);
        assert_eq!(s.logo_text, "My Shop");
    }

    #[test]
    fn every_value_is_validated() {
        let s = from(json!({
            "title": "  Café <b>Nord</b>  ",
            "accent": "javascript:alert(1)",
            "logo_url": "javascript:alert(1)",
            "base_url": "https://evil.test/path?x=1",
            "default_lang": "xx",
            "shop_currency": "eur",
            "shop_page_size": 9999,
            "security_contact": "javascript:alert(1)",
            "social": {"Mastodon": "https://m.example/@me", "Bad": "javascript:x", "Http": "http://x.test"},
            "enabled": "false",
        }));
        assert_eq!(
            s.title, "Café <b>Nord</b>",
            "text is kept, escaped on output"
        );
        assert_eq!(s.accent, theme::DEFAULT_ACCENT);
        assert_eq!(s.logo_url, None);
        assert_eq!(s.base_url, None);
        assert_eq!(s.default_lang, Lang::En);
        assert_eq!(s.shop_currency, "EUR");
        assert_eq!(s.shop_page_size, 48);
        assert_eq!(s.security_contact, None);
        assert_eq!(
            s.social,
            [("Mastodon".to_string(), "https://m.example/@me".to_string())]
        );
        assert!(!s.enabled);
    }

    #[test]
    fn good_values_are_accepted() {
        let s = from(json!({
            "accent": "#E11D48", "logo_url": "/brand/logo.svg", "base_url": "https://shop.example.com/",
            "default_lang": "de", "security_contact": "sec@example.com", "noindex": true,
            "shop_currency": "SEK", "shop_page_size": "24",
        }));
        assert_eq!(s.accent, "#e11d48");
        assert_eq!(s.logo_url.as_deref(), Some("/brand/logo.svg"));
        assert_eq!(s.base_url.as_deref(), Some("https://shop.example.com"));
        assert_eq!(s.default_lang, Lang::De);
        assert_eq!(
            s.security_contact.as_deref(),
            Some("mailto:sec@example.com")
        );
        assert!(s.noindex);
        assert_eq!((s.shop_currency.as_str(), s.shop_page_size), ("SEK", 24));
    }

    #[test]
    fn site_set_validates_and_normalises_each_key() {
        assert_eq!(parse_value("accent", "#E11D48").unwrap(), "#e11d48");
        assert_eq!(parse_value("enabled", "off").unwrap(), false);
        assert_eq!(parse_value("shop_page_size", "24").unwrap(), 24);
        assert_eq!(parse_value("shop_currency", "sek").unwrap(), "SEK");
        assert_eq!(parse_value("default_lang", "de-AT").unwrap(), "de");
        assert_eq!(
            parse_value("base_url", "https://a.example/").unwrap(),
            "https://a.example"
        );
        for (k, v) in [
            ("nope", "x"),
            ("accent", "red"),
            ("enabled", "maybe"),
            ("shop_page_size", "3"),
            ("default_lang", "xx"),
            ("base_url", "https://a.example/p"),
            ("logo_url", "javascript:x"),
            ("security_contact", "nobody"),
            ("social", "{\"a\":\"http://x\"}"),
            ("title", &"x".repeat(81)),
        ] {
            assert!(parse_value(k, v).is_err(), "{k}={v}");
        }
        assert!(parse_value("social", "{\"M\":\"https://m.example/@me\"}").is_ok());
    }

    #[test]
    fn origins_are_origins_only() {
        assert!(origin_ok("https://a.example"));
        assert!(origin_ok("http://localhost:8080"));
        for bad in [
            "https://a.example/",
            "https://a.example/x",
            "ftp://a",
            "https://",
            "https://u@a.example",
            "//a.example",
            "https://a b",
        ] {
            assert!(!origin_ok(bad), "{bad}");
        }
    }
}
