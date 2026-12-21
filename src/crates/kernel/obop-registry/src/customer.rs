//! A module of a customer's own crate, compiled into the customer's build of obop (D98, C2): its
//! metadata, what it may say about its author and licence, and the warning that a proprietary
//! licence earns. The first-party modules go through `ModuleMeta::first_party` and are not checked
//! here.

use crate::{Module, ModuleMeta, Origin, Violation};

impl ModuleMeta {
    /// The metadata of a customer's module: the customer's own author and licence, origin
    /// [`Origin::Customer`], version 0.1.0 (set the real one with `with_version`), and a
    /// requirement on exactly the core series this build was made with. `ModuleMeta::first_party`
    /// is for obop's own crates and sets the author SpaceCorps and the licence Apache-2.0; this
    /// constructor takes both from the caller, and [`check_meta`] refuses a customer module that
    /// names SpaceCorps as its author or Apache-2.0 as its licence.
    pub fn customer(author: &str, licence: &str, summary: &str) -> Self {
        let mut parts = obop_types::CORE_VERSION.split('.');
        let (major, minor) = (parts.next().unwrap_or("0"), parts.next().unwrap_or("0"));
        Self {
            version: "0.1.0".into(),
            summary: summary.to_string(),
            author: author.to_string(),
            license: licence.to_string(),
            requires_core: format!("^{major}.{minor}"),
            maturity: "stable".into(),
            origin: Origin::Customer,
            ..Self::default()
        }
    }

    /// The module's own version (semantic), normally `env!("CARGO_PKG_VERSION")` of its crate.
    pub fn with_version(mut self, version: &str) -> Self {
        self.version = version.to_string();
        self
    }

    /// Needs another module (built in or a customer's, registered earlier) at a version that
    /// satisfies the semver requirement `req`, for example `^0.2`.
    pub fn with_dependency(mut self, id: &str, req: &str) -> Self {
        self.dependencies.push((id.to_string(), req.to_string()));
        self
    }
}

/// Whether `text` is nothing but printable characters (no control character, so that a line of
/// `--version` or of `modules list` cannot be made into several by a module's metadata).
fn plain(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

/// What a customer module may not say about itself (D98 Decision 5). A module whose origin is not
/// [`Origin::Customer`] has nothing checked here. The problems are install-gate violations, so
/// `obop modules check` reports them and a build refuses to start with the module.
pub fn check_meta(m: &Module) -> Vec<Violation> {
    if m.meta.origin != Origin::Customer {
        return Vec::new();
    }
    let meta = &m.meta;
    let mut v = Vec::new();
    let mut bad = |what: &str, problem: String| {
        v.push(Violation {
            path: format!("{}.meta.{what}", m.id),
            problem,
        })
    };
    let claims_obop = |a: &str| a.trim().eq_ignore_ascii_case("spacecorps");
    if meta.author.trim().is_empty() {
        bad("author", "a customer module names its author".into());
    } else if claims_obop(&meta.author) || meta.authors.iter().any(|a| claims_obop(a)) {
        bad(
            "author",
            "a customer module cannot name SpaceCorps as its author: that is the author of the built-in modules".into(),
        );
    }
    if meta.license.trim().is_empty() {
        bad("license", "a customer module names its licence".into());
    } else if meta.license.trim().eq_ignore_ascii_case("apache-2.0") {
        bad(
            "license",
            "a customer module cannot name Apache-2.0 as its licence: that is the licence of the built-in modules; name the module's own terms (a LicenseRef-..., proprietary, or the expression of its own choice)".into(),
        );
    }
    for (what, text) in [
        ("id", m.id.as_str()),
        ("name", m.name.as_str()),
        ("version", meta.version.as_str()),
        ("author", meta.author.as_str()),
        ("license", meta.license.as_str()),
        ("summary", meta.summary.as_str()),
    ] {
        if !plain(text) {
            bad(what, "contains a control character".into());
        }
    }
    v
}

/// What the owner of a build should read once about a customer module (D98 Decision 5). Not a
/// violation: the module is allowed. A proprietary licence is the customer's right under obop's
/// Apache-2.0 licence, and the warning says what stays with the binary.
pub fn warnings(m: &Module) -> Vec<String> {
    if m.meta.origin != Origin::Customer {
        return Vec::new();
    }
    let licence = m.meta.license.trim();
    if licence.eq_ignore_ascii_case("proprietary") || licence.eq_ignore_ascii_case("unlicensed") {
        vec![format!(
            "the licence is {licence}: the Apache-2.0 licence of the platform lets a build link it into a proprietary binary, \
             and the build keeps the platform's LICENSE and NOTICE; this module's terms are the customer's own and nobody reading the platform's files can see them"
        )]
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(meta: ModuleMeta) -> Module {
        Module {
            id: "probe".into(),
            name: "Probe".into(),
            meta,
            ..Module::default()
        }
    }

    #[test]
    fn the_constructor_takes_author_and_licence_from_the_caller_and_says_customer() {
        let m = ModuleMeta::customer("Example AB", "LicenseRef-X", "A summary");
        assert_eq!(m.origin, Origin::Customer);
        assert_eq!(m.author, "Example AB");
        assert_eq!(m.license, "LicenseRef-X");
        assert_eq!(m.summary, "A summary");
        assert_eq!(m.version, "0.1.0");
        // The core series it was built with, as the first-party modules require.
        assert!(m.requires_core.starts_with('^'), "{}", m.requires_core);
        let first = ModuleMeta::first_party("s", &["other"], &["k"], "box", &[]);
        assert_eq!(first.origin, Origin::FirstParty);
        assert_eq!(first.author, "SpaceCorps");
        assert_eq!(ModuleMeta::default().origin, Origin::Undeclared);
    }

    #[test]
    fn only_a_customer_module_is_checked_for_what_it_says_about_itself() {
        // A first-party module may say SpaceCorps and Apache-2.0.
        let first = module(ModuleMeta::first_party("s", &["other"], &["k"], "box", &[]));
        assert!(check_meta(&first).is_empty());
        assert!(warnings(&first).is_empty());
        // A customer module may not.
        for (author, licence, said) in [
            ("SpaceCorps", "LicenseRef-X", "SpaceCorps"),
            (" SPACECORPS ", "LicenseRef-X", "SpaceCorps"),
            ("Example AB", "Apache-2.0", "Apache-2.0"),
            ("Example AB", "APACHE-2.0", "Apache-2.0"),
            ("", "LicenseRef-X", "names its author"),
            ("Example AB", "  ", "names its licence"),
        ] {
            let v = check_meta(&module(ModuleMeta::customer(author, licence, "s")));
            assert!(
                v.iter().any(|x| x.problem.contains(said)),
                "{author:?} {licence:?}: {v:?}"
            );
        }
        let mut m = ModuleMeta::customer("Example AB", "LicenseRef-X", "s");
        m.authors = vec!["spacecorps".into()];
        assert_eq!(check_meta(&module(m)).len(), 1);
        // An expression that merely contains Apache-2.0 is the customer's own choice.
        let m = module(ModuleMeta::customer("Example AB", "MIT OR Apache-2.0", "s"));
        assert!(check_meta(&m).is_empty());
    }

    #[test]
    fn a_control_character_in_the_metadata_is_refused() {
        for text in ["a\nb", "a\u{1b}[2J", "tab\there"] {
            let v = check_meta(&module(ModuleMeta::customer(text, "LicenseRef-X", "s")));
            assert!(
                v.iter().any(|x| x.problem.contains("control character")),
                "{text:?}: {v:?}"
            );
        }
    }

    #[test]
    fn check_module_reports_what_check_meta_finds() {
        let m = module(ModuleMeta::customer("SpaceCorps", "LicenseRef-X", "s"));
        assert!(
            crate::check_module(&m)
                .iter()
                .any(|v| v.path == "probe.meta.author")
        );
    }

    #[test]
    fn a_proprietary_licence_earns_one_warning_and_no_other_does() {
        for licence in ["proprietary", "UNLICENSED", " Proprietary "] {
            let w = warnings(&module(ModuleMeta::customer("Example AB", licence, "s")));
            assert_eq!(w.len(), 1, "{licence}: {w:?}");
        }
        for licence in ["LicenseRef-Example", "MIT", "GPL-3.0-only"] {
            assert!(warnings(&module(ModuleMeta::customer("Example AB", licence, "s"))).is_empty());
        }
    }
}
