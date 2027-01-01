//! Where packages come from besides an admin's own upload: a bundled catalog that ships in the
//! binary, and any HTTPS or HTTP host serving `index.json` plus `packages/<id>.toml`.

use crate::manifest::Manifest;
use serde::{Deserialize, Serialize};

/// One entry of a marketplace index (`index.json`, docs/MODULES.md section 9). Everything after
/// `author` is optional so older indexes keep working; a listing that carries the catalogue
/// metadata lets the interface show cards without fetching each manifest (D55).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub homepage: String,
    #[serde(default)]
    pub repository: String,
    #[serde(default)]
    pub documentation: String,
    #[serde(default)]
    pub support: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub requires_core: String,
    #[serde(default)]
    pub maturity: String,
    /// Release notes of this version (D63); optional in an index.
    #[serde(default)]
    pub changelog: String,
    /// Module id to the versions of it this module supports.
    #[serde(default)]
    pub dependencies: std::collections::BTreeMap<String, String>,
    /// Optional interoperability; never used to install or block another module.
    #[serde(default)]
    pub supported_modules: std::collections::BTreeMap<String, String>,
    /// False means an extension with no standalone launcher app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher: Option<bool>,
}

impl Listing {
    pub fn from_manifest(m: &Manifest) -> Self {
        let x = &m.module;
        Self {
            id: x.id.clone(),
            name: x.name.clone(),
            version: x.version.clone(),
            description: x.description.clone(),
            author: x.author.clone(),
            summary: x.summary.clone(),
            authors: x.authors.clone(),
            license: x.license.clone(),
            homepage: x.homepage.clone(),
            repository: x.repository.clone(),
            documentation: x.documentation.clone(),
            support: x.support.clone(),
            keywords: x.keywords.clone(),
            categories: x.categories.clone(),
            icon: x.icon.clone(),
            requires_core: x.requires_core.clone(),
            maturity: x.maturity.clone(),
            changelog: x.changelog.clone(),
            dependencies: m
                .requirements()
                .into_iter()
                .map(|r| (r.id, r.req.to_string()))
                .collect(),
            supported_modules: m
                .supported_requirements()
                .into_iter()
                .map(|r| (r.id, r.req.to_string()))
                .collect(),
            launcher: x.launcher,
        }
    }

    /// A manifest without models that carries only what the listing says, so the resolver can
    /// reason about a package it has not fetched. `Err` if the entry is malformed.
    pub fn stub(&self) -> Result<Manifest, String> {
        let deps: Vec<String> = self
            .dependencies
            .iter()
            .map(|(k, v)| format!("{k:?} = {v:?}"))
            .collect();
        let supports: Vec<String> = self
            .supported_modules
            .iter()
            .map(|(k, v)| format!("{k:?} = {v:?}"))
            .collect();
        let launcher = self
            .launcher
            .map_or(String::new(), |v| format!("launcher = {v}\n"));
        let toml_str = |s: &str| toml::Value::String(s.to_string()).to_string();
        let toml_list = |l: &[String]| {
            toml::Value::Array(l.iter().map(|x| toml::Value::String(x.clone())).collect())
                .to_string()
        };
        let text = format!(
            "[module]\nid = {}\nversion = {}\nname = {}\ndescription = {}\nauthor = {}\nauthors = {}\nsummary = {}\nlicense = {}\nhomepage = {}\nrepository = {}\ndocumentation = {}\nsupport = {}\nkeywords = {}\ncategories = {}\nicon = {}\nrequires_core = {}\nmaturity = {}\nchangelog = {}\n{}[module.dependencies]\n{}\n[module.supported_modules]\n{}\n",
            toml_str(&self.id),
            toml_str(&self.version),
            toml_str(&self.name),
            toml_str(if self.description.is_empty() {
                &self.name
            } else {
                &self.description
            }),
            toml_str(&self.author),
            toml_list(&self.authors),
            toml_str(&self.summary),
            toml_str(&self.license),
            toml_str(&self.homepage),
            toml_str(&self.repository),
            toml_str(&self.documentation),
            toml_str(&self.support),
            toml_list(&self.keywords),
            toml_list(&self.categories),
            toml_str(&self.icon),
            toml_str(&self.requires_core),
            toml_str(&self.maturity),
            toml_str(&self.changelog),
            launcher,
            deps.join("\n"),
            supports.join("\n"),
        );
        Manifest::parse(&text).map_err(|e| format!("listing {}: {e}", self.id))
    }
}

pub trait Marketplace: Send + Sync {
    fn list(&self) -> Result<Vec<Listing>, String>;
    /// The `obop.toml` text of one package. The caller validates it exactly as an upload.
    fn fetch(&self, id: &str) -> Result<String, String>;
}

/// Packages compiled into the binary from `packages/*.toml`.
pub struct Bundled;

/// A bundled package: its id, the English `obop.toml` and one labels document per language
/// (`packages/labels/<lang>/<id>.toml`, D52; `en` holds the English names and plurals of D95).
type Bundle = (&'static str, &'static str, [&'static str; 7]);

macro_rules! bundle {
    ($id:literal) => {
        (
            $id,
            include_str!(concat!("../../../../packages/", $id, ".toml")),
            [
                include_str!(concat!("../../../../packages/labels/en/", $id, ".toml")),
                include_str!(concat!("../../../../packages/labels/de/", $id, ".toml")),
                include_str!(concat!("../../../../packages/labels/fr/", $id, ".toml")),
                include_str!(concat!("../../../../packages/labels/pl/", $id, ".toml")),
                include_str!(concat!("../../../../packages/labels/fi/", $id, ".toml")),
                include_str!(concat!("../../../../packages/labels/sv/", $id, ".toml")),
                include_str!(concat!("../../../../packages/labels/es/", $id, ".toml")),
            ],
        )
    };
}

const BUNDLED: &[Bundle] = &[
    bundle!("accounting"),
    bundle!("accounting_se"),
    bundle!("appointments"),
    bundle!("dashboards"),
    bundle!("discord_connector"),
    bundle!("documents"),
    bundle!("ecommerce"),
    bundle!("email_marketing"),
    bundle!("equipment"),
    bundle!("events"),
    bundle!("expenses"),
    bundle!("field_service"),
    bundle!("fleet"),
    bundle!("helpdesk"),
    bundle!("hr"),
    bundle!("instagram_connector"),
    bundle!("inventory"),
    bundle!("knowledge"),
    bundle!("manufacturing"),
    bundle!("planning"),
    bundle!("pos"),
    bundle!("projects"),
    bundle!("purchase"),
    bundle!("sign"),
    bundle!("sign_docuseal"),
    bundle!("subscriptions"),
    bundle!("telegram_connector"),
    bundle!("timesheets"),
    bundle!("venue_bookings"),
    bundle!("website"),
    bundle!("whatsapp_connector"),
];

/// The English manifest with its labels documents appended: one TOML document, which is what
/// is installed, stored and served (an upload of the same text installs identically).
fn combined((_, manifest, labels): &Bundle) -> String {
    let mut text = manifest.trim_end().to_string();
    for l in labels.iter().filter(|l| !l.trim().is_empty()) {
        text.push_str("\n\n");
        text.push_str(l.trim_end());
    }
    text.push('\n');
    text
}

impl Bundled {
    /// The labels documents of a bundled package, concatenated (empty when it has none).
    pub fn labels_text(id: &str) -> String {
        BUNDLED
            .iter()
            .find(|b| b.0 == id)
            .map(|(_, _, labels)| {
                labels
                    .iter()
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| l.trim_end())
                    .collect::<Vec<_>>()
                    .join("\n\n")
            })
            .unwrap_or_default()
    }
}

impl Marketplace for Bundled {
    fn list(&self) -> Result<Vec<Listing>, String> {
        BUNDLED
            .iter()
            .map(|b| {
                let m = Manifest::parse(&combined(b))
                    .map_err(|e| format!("bundled package {}: {e}", b.0))?;
                let problems = m.catalog_problems();
                if !problems.is_empty() {
                    return Err(format!("bundled package {}: {}", b.0, problems.join("; ")));
                }
                Ok(Listing::from_manifest(&m))
            })
            .collect()
    }

    fn fetch(&self, id: &str) -> Result<String, String> {
        BUNDLED
            .iter()
            .find(|b| b.0 == id)
            .map(combined)
            .ok_or_else(|| format!("no package {id} in the bundled catalog"))
    }
}

/// A remote catalog. Only the configured base URL is ever contacted, and package ids are
/// restricted to identifier characters so a listing cannot steer a request elsewhere.
pub struct Http {
    base: String,
}

impl Http {
    pub fn new(base: &str) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
        }
    }

    fn get(&self, path: &str) -> Result<String, String> {
        let url = format!("{}/{path}", self.base);
        let mut resp = ureq::get(&url)
            .call()
            .map_err(|e| format!("marketplace request failed: {e}"))?;
        resp.body_mut()
            .with_config()
            .limit(crate::manifest::MAX_BYTES as u64 * 4)
            .read_to_string()
            .map_err(|e| e.to_string())
    }
}

impl Marketplace for Http {
    fn list(&self) -> Result<Vec<Listing>, String> {
        let all: Vec<Listing> = serde_json::from_str(&self.get("index.json")?)
            .map_err(|e| format!("bad marketplace index: {e}"))?;
        // An entry that does not parse (a bad id, version or requirement) is left out rather
        // than failing the whole catalogue.
        Ok(all.into_iter().filter(|l| l.stub().is_ok()).collect())
    }

    fn fetch(&self, id: &str) -> Result<String, String> {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return Err("invalid package id".into());
        }
        self.get(&format!("packages/{id}.toml"))
    }
}

/// Several catalogs, first match wins.
pub struct Chain(pub Vec<Box<dyn Marketplace>>);

impl Marketplace for Chain {
    fn list(&self) -> Result<Vec<Listing>, String> {
        let mut all: Vec<Listing> = Vec::new();
        for m in &self.0 {
            if let Ok(l) = m.list() {
                for x in l {
                    if !all.iter().any(|y| y.id == x.id) {
                        all.push(x);
                    }
                }
            }
        }
        Ok(all)
    }

    fn fetch(&self, id: &str) -> Result<String, String> {
        let mut last = format!("no package {id}");
        for m in &self.0 {
            match m.fetch(id) {
                Ok(t) => return Ok(t),
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_support_and_launcher_round_trip_through_marketplace() {
        let m = Manifest::parse(
            r#"
[module]
id = "connector_example"
version = "0.1.0"
name = "Connector example"
description = "Optional extension"
license = "AGPL-3.0-only"
requires_core = "^0.2"
launcher = false
[module.dependencies]
base = "^0.2"
[module.supported_modules]
helpdesk = "^0.2"
crm = ">=0.2, <1"
"#,
        )
        .unwrap();
        let l = Listing::from_manifest(&m);
        let round: Listing = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(round, l);
        let s = round.stub().unwrap();
        assert_eq!(s.module.launcher, Some(false));
        assert_eq!(s.module.supported_modules, m.module.supported_modules);
        assert_eq!(s.dependency_ids(), ["base"]);
        let old: Listing = serde_json::from_str(
            r#"{"id":"old","name":"Old","version":"0.1.0","description":"Old"}"#,
        )
        .unwrap();
        assert!(old.supported_modules.is_empty());
        assert_eq!(old.launcher, None);
    }

    #[test]
    fn messaging_extensions_require_the_next_core_and_do_not_install_optional_modules() {
        use crate::resolve::{World, plan_install};
        use crate::semver::Version;
        use std::collections::BTreeMap;

        for id in [
            "discord_connector",
            "telegram_connector",
            "whatsapp_connector",
            "instagram_connector",
        ] {
            let manifest = Manifest::parse(&Bundled.fetch(id).unwrap()).unwrap();
            let listing = Listing::from_manifest(&manifest);
            let stub = listing.stub().unwrap();
            assert_eq!(listing.launcher, Some(false));
            assert_eq!(
                stub.module.supported_modules,
                manifest.module.supported_modules
            );
            assert_eq!(
                listing.dependencies,
                BTreeMap::from([("connectors".into(), "^0.2.7".into())])
            );
            assert_eq!(
                listing.supported_modules,
                BTreeMap::from([
                    ("crm".into(), "^0.2.6".into()),
                    ("helpdesk".into(), "^0.5.4".into()),
                    ("observability".into(), "^0.2.6".into()),
                ])
            );
            let world = |core| World {
                core,
                builtin: BTreeMap::from([("connectors".into(), vec!["connection".into()])]),
                installed: BTreeMap::new(),
                market: &|_| Ok(None),
                registered: &|_| false,
            };
            let old = plan_install(&world(Version::new(0, 2, 7)), &manifest, "marketplace");
            assert!(!old.ok());
            assert!(
                old.blockers
                    .iter()
                    .any(|b| b.kind == "core" && b.module == id)
            );
            let next = plan_install(&world(Version::new(0, 2, 8)), &manifest, "marketplace");
            assert!(next.ok(), "{id}: {:?}", next.blockers);
            assert_eq!(next.work().map(|s| s.id.as_str()).collect::<Vec<_>>(), [id]);
            let unsupported = plan_install(&world(Version::new(0, 3, 0)), &manifest, "marketplace");
            assert!(!unsupported.ok());
        }
    }

    #[test]
    fn bundled_catalog_is_valid() {
        let l = Bundled.list().unwrap();
        let ids: Vec<_> = l.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "accounting",
                "accounting_se",
                "appointments",
                "dashboards",
                "discord_connector",
                "documents",
                "ecommerce",
                "email_marketing",
                "equipment",
                "events",
                "expenses",
                "field_service",
                "fleet",
                "helpdesk",
                "hr",
                "instagram_connector",
                "inventory",
                "knowledge",
                "manufacturing",
                "planning",
                "pos",
                "projects",
                "purchase",
                "sign",
                "sign_docuseal",
                "subscriptions",
                "telegram_connector",
                "timesheets",
                "venue_bookings",
                "website",
                "whatsapp_connector",
            ]
        );
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(
            ids, sorted,
            "the catalogue is listed in a stable, sorted order"
        );
        for x in &l {
            assert!(
                crate::manifest::Manifest::parse(&Bundled.fetch(&x.id).unwrap())
                    .unwrap()
                    .to_module()
                    .is_ok(),
                "{}",
                x.id
            );
        }
        assert!(Bundled.fetch("nope").is_err());
    }

    #[test]
    fn http_rejects_path_tricks() {
        assert!(
            Http::new("http://127.0.0.1:1")
                .fetch("../etc/passwd")
                .is_err()
        );
        assert!(Http::new("http://127.0.0.1:1").fetch("").is_err());
    }
}
