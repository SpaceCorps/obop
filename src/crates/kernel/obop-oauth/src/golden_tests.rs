//! Golden pins of every page of the authorization flow, as an end user sees them today (S1a-0 of
//! the instance branding work, docs/spec/branding.md). Taken from `origin/main` before any brand
//! code existed: an instance with no brand row must render these pages byte for byte as they are
//! here, in every language, so a later change that moves one of them is a finding, not a refresh.
//!
//! A pin is the SHA-256 of the page's HTML joined to its content security policy header, in this
//! form (the pages carry nothing random here: the ids, the token and the texts are fixed below):
//!
//! ```text
//! {html}\nContent-Security-Policy: {policy}\n
//! ```
//!
//! So the OAuth pages and the signer pages are pinned as HTML plus the policy header, and nothing
//! else of the answer: their status code and their other headers (`Cache-Control`, the content
//! type and the rest) are NOT pinned by these tests.
//!
//! To read the values again from the tree as it is (after a change that is meant to move them, in
//! the same commit that explains why), run
//!
//! ```text
//! OBOP_PRINT_PINS=1 cargo test -p obop-oauth pins -- --nocapture --test-threads=1
//! ```
//!
//! which prints each table as Rust source instead of asserting it. Print mode is not a check: a
//! pin that runs with `OBOP_PRINT_PINS=1` prints its table and then panics, so a stray variable in
//! the environment cannot give a green run.
//!
//! # Running every pin
//!
//! The pins sit in several crates. These two commands (from the `src/` workspace, with a Docker-free
//! `PATH` on this machine) run all of them in assert mode; each filter is an OR of its words:
//!
//! ```text
//! cargo test --locked -p obop-oauth -p obop-auth -p obop-http -p obop-site -- pins signer_pins
//! cargo test --locked -p obop -- pins the_google_drive_page_end_to_end
//! ```
//!
//! The first selects every test whose name has `pins` in it (the pages here, the shop files, the
//! authenticator label and the default issuer, the relying-party name of the OAuth ceremony site)
//! and the signer pin of `obop-http`, whose name has `signer_pins` in it. The second selects the
//! pins of the `obop` crate by `pins`, and the container test
//! `the_google_drive_page_end_to_end_against_a_fake_google`, one scenario of which is the pin of
//! the return page after a Drive sign-in (the scenarios share one fake Google, so they run in one
//! test and that pin has no test name of its own).

use crate::client::Class;
use crate::flow::FlowCtx;
use crate::page::{
    CATALOGUE, LANGS, Rendered, consent_page, error_page, login_page, mfa_page, t as text,
};
use crate::redirect::RedirectForm;
use obop_commands::brand::Shown;
use sha2::{Digest, Sha256};

fn sha(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The pin of a rendered page: its HTML and its policy header.
fn pin_of(r: &Rendered) -> String {
    sha(&format!("{}\nContent-Security-Policy: {}\n", r.html, r.csp))
}

/// Print the table as source (`OBOP_PRINT_PINS=1`), or hold the pages to it.
fn check(table: &str, pinned: &[(&str, &str)], now: &[(String, String)]) {
    if std::env::var("OBOP_PRINT_PINS").is_ok_and(|v| v == "1") {
        let mut out = format!("\n//@pins {table}\nconst {table}: &[(&str, &str)] = &[\n");
        for (name, digest) in now {
            out.push_str(&format!("    (\"{name}\", \"{digest}\"),\n"));
        }
        out.push_str(&format!("];\n//@end {table}\n"));
        println!("{out}");
        panic!(
            "OBOP_PRINT_PINS=1 is print mode, not a check: this run printed the table and proved \
             nothing. Unset it to run the pins."
        );
    }
    assert!(
        !pinned.is_empty(),
        "{table} is empty: print it with OBOP_PRINT_PINS=1"
    );
    let mut moved = Vec::new();
    for (i, (name, digest)) in now.iter().enumerate() {
        match pinned.get(i) {
            Some((n, d)) if n == name && d == digest => {}
            Some((n, _)) if n != name => moved.push(format!("{name}: the table has {n} here")),
            Some(_) => moved.push(format!("{name}: {digest}")),
            None => moved.push(format!("{name}: not in the table")),
        }
    }
    if pinned.len() > now.len() {
        moved.push(format!(
            "the table has {} entries, the test makes {}",
            pinned.len(),
            now.len()
        ));
    }
    assert!(
        moved.is_empty(),
        "{table}: {} of {} pins moved (a page differs from what an instance with no brand row has \
         always sent):\n{}",
        moved.len(),
        now.len(),
        moved.join("\n")
    );
}

/// A flow in the state a page is rendered for. Everything is fixed: no random id, no nonce.
struct Case {
    class: Class,
    form: RedirectForm,
    origin: &'static str,
    host: &'static str,
    client: &'static str,
    user: Option<&'static str>,
    groups: &'static [&'static str],
    preselected: &'static [&'static str],
    microsoft: bool,
    max_days: u32,
}

impl Case {
    fn ctx(&self, lang: &str) -> FlowCtx {
        FlowCtx {
            id: "flow-0001".into(),
            csrf: "csrf-0001".into(),
            lang: lang.into(),
            client_name: self.client.into(),
            redirect_origin: self.origin.into(),
            redirect_host: self.host.into(),
            redirect_form: self.form,
            user: self.user.map(Into::into),
            class: self.class,
            groups: self.groups.iter().map(|g| (*g).into()).collect(),
            preselected: self.preselected.iter().map(|g| (*g).into()).collect(),
            microsoft: self.microsoft,
            max_days: self.max_days,
            brand: std::sync::Arc::new(Shown::not_set(None)),
        }
    }
}

/// An MCP client (Claude) on the web: the sign-in and second-factor pages and the consent page.
const MCP: Case = Case {
    class: Class::Mcp,
    form: RedirectForm::Web,
    origin: "https://claude.ai",
    host: "claude.ai",
    client: "Claude",
    user: Some("ada"),
    groups: &["base.user", "sales.user", "platform.admin"],
    preselected: &["base.user"],
    microsoft: false,
    max_days: 90,
};

/// A mobile app that registered a private-use scheme, with the Microsoft step on its sign-in page.
const MOBILE: Case = Case {
    class: Class::Mobile,
    form: RedirectForm::PrivateUse,
    origin: "org.obop.mileage:",
    host: "org.obop.mileage",
    client: "Mileage",
    user: Some("ada"),
    groups: &["base.user", "sales.user"],
    preselected: &["base.user"],
    microsoft: true,
    max_days: 90,
};

/// A mobile app whose result goes to a program on this computer (a loopback address).
const LOOPBACK: Case = Case {
    form: RedirectForm::Loopback,
    origin: "http://127.0.0.1:53682",
    host: "127.0.0.1:53682",
    ..MOBILE
};

/// The consent page of an account that signs in with Microsoft only, on a phone: capped at 30 days.
const CAPPED: Case = Case {
    user: Some("bob"),
    max_days: 30,
    ..MOBILE
};

/// A page of the table: how to render it in a language.
type Render = Box<dyn Fn(&str) -> Rendered>;

/// The kinds of page, in the order of the table.
fn pages() -> Vec<(&'static str, Render)> {
    let login_mcp = Case { user: None, ..MCP };
    let login_mobile = Case {
        user: None,
        ..MOBILE
    };
    vec![
        (
            "login_mcp",
            Box::new(move |l| login_page(&login_mcp.ctx(l), None)),
        ),
        (
            "login_mobile_ms",
            Box::new(move |l| login_page(&login_mobile.ctx(l), None)),
        ),
        (
            "mfa_code",
            Box::new(|l| mfa_page(&MCP.ctx(l), "mfa-token-0001", None, false)),
        ),
        (
            "mfa_passkey",
            Box::new(|l| mfa_page(&MCP.ctx(l), "mfa-token-0001", None, true)),
        ),
        ("consent_mcp", Box::new(|l| consent_page(&MCP.ctx(l), None))),
        (
            "consent_mobile",
            Box::new(|l| consent_page(&MOBILE.ctx(l), None)),
        ),
        (
            "consent_loopback",
            Box::new(|l| consent_page(&LOOPBACK.ctx(l), None)),
        ),
        (
            "consent_capped",
            Box::new(|l| consent_page(&CAPPED.ctx(l), None)),
        ),
        ("err_client", Box::new(|l| error_page(l, "err.client"))),
        ("err_redirect", Box::new(|l| error_page(l, "err.redirect"))),
        ("err_gone", Box::new(|l| error_page(l, "err.gone"))),
        (
            "err_forbidden",
            Box::new(|l| error_page(l, "err.forbidden")),
        ),
        ("err_busy", Box::new(|l| error_page(l, "err.busy"))),
    ]
}

/// The names of the kinds of page, in the order of the table, for the tests that render the same
/// kinds with a brand (`brand_page_tests.rs`).
pub(crate) fn kind_names() -> Vec<&'static str> {
    pages().into_iter().map(|(kind, _)| kind).collect()
}

#[test]
fn pins_the_pages_of_the_flow_are_what_they_were_before_the_brand() {
    let mut now = Vec::new();
    for (kind, render) in pages() {
        for lang in LANGS {
            now.push((format!("{kind}/{lang}"), pin_of(&render(lang))));
        }
    }
    assert_eq!(now.len(), 13 * 7, "13 kinds of page in 7 languages");
    check("PAGE_PINS", PAGE_PINS, &now);
}

/// The five texts that name the product, in the seven languages: 35 cells that the brand work
/// leaves byte for byte as they are (a brand adds neutral twins beside them and changes none).
const NAMES_THE_PRODUCT: [&str; 5] = [
    "login.lead",
    "consent.who_body",
    "consent.f2",
    "consent.who_body_mobile",
    "consent.who_body_mobile_loopback",
];

#[test]
fn pins_the_35_texts_that_name_the_product_are_unchanged() {
    // They are the only texts that hold the name: no other cell of the catalogue says it.
    for (key, cols) in CATALOGUE {
        let names = NAMES_THE_PRODUCT.contains(key);
        for (i, cell) in cols.iter().enumerate() {
            assert_eq!(
                cell.to_lowercase().contains("obop"),
                names,
                "{key} in {}: whether the cell names the product",
                LANGS[i]
            );
        }
    }
    let mut all = String::new();
    let mut cells = 0;
    for key in NAMES_THE_PRODUCT {
        for lang in LANGS {
            all.push_str(&format!("{key}\t{lang}\t{}\n", text(lang, key)));
            cells += 1;
        }
    }
    assert_eq!(cells, 35);
    check(
        "CATALOGUE_PINS",
        CATALOGUE_PINS,
        &[("names_the_product_35_cells".into(), sha(&all))],
    );
}

/// The six keys that the branding work adds to the catalogue: the neutral twin of each of the five
/// texts above, and the sentence for a client that is named like the instance.
const NEW_KEYS: [&str; 6] = [
    "login.lead.neutral",
    "consent.who_body.neutral",
    "consent.f2.neutral",
    "consent.who_body_mobile.neutral",
    "consent.who_body_mobile_loopback.neutral",
    "consent.same_name",
];

/// The 42 cells of the six new keys, one pin each. Unlike the tables above these were not taken from
/// `origin/main`: they are new, and several are claims about security (who can be verified, who may
/// approve) that the pages of a branded instance make in place of the five texts that name the
/// product. The pin makes any edit of one a visible diff, in the commit that explains why, so that a
/// change of a word in a translation cannot invert a claim unseen; `the_new_texts_keep_the_claims_of_the_texts_they_stand_for`
/// (`brand_page_tests.rs`) says in words which claims they are. The other columns are machine-drafted
/// (docs/ISSUES.md BRN1): a native speaker's correction moves the pin of that cell and nothing else.
#[test]
fn pins_the_42_cells_of_the_six_texts_the_branding_work_adds() {
    let mut now = Vec::new();
    for key in NEW_KEYS {
        for lang in LANGS {
            now.push((format!("{key}/{lang}"), sha(text(lang, key))));
        }
    }
    assert_eq!(now.len(), 42);
    check("TWIN_PINS", TWIN_PINS, &now);
}

// The tables. Printed by `OBOP_PRINT_PINS=1` on origin/main 12a59a79 and pasted here.

// Moved on purpose on 2026-11-20 (E7c): the 21 pins of `login_mcp`, `login_mobile_ms` and
// `mfa_passkey` in every language, for the passkey script (autofill offer by conditional mediation,
// the name typed sent with the button) and `autocomplete="username webauthn"` on the username
// field. No text and no other page changed.
//
// Moved on purpose on 2026-12-24: the Finnish rows, whose texts were read against the English and
// corrected (and, in the tables below, the cells that take in every language). No page of another
// language changed.
#[rustfmt::skip]
const PAGE_PINS: &[(&str, &str)] = &[
    ("login_mcp/en", "b0e32563c1f8c9c5a82efae13555551efeb2c7970a0d7170262de050cf395a7c"),
    ("login_mcp/de", "2e91c552396c9a2dc2f7e1f15fcb657bb89970b297891ec6d743905deed824a2"),
    ("login_mcp/fr", "a4d8c118b7c2828624acdd4076682332bc878bfab298ee4a6455e5a097b057a8"),
    ("login_mcp/pl", "6515f6ca6c4f1a5db4886241fbbe1292dbee7f84ea24c618c9b565b2b17857b9"),
    ("login_mcp/fi", "d4748374a02de63aacfaa7d9751a64e00d151337d6bbde6f2376176eba9addc5"),
    ("login_mcp/sv", "5f87ffb9fc4f68e57e2b1e9c9ebc6429a7b6d34bf3307268c2b1391a9cfa49f7"),
    ("login_mcp/es", "25df85ed8f678f3e3c07037a69f243cc29bee82a2c36a3898275bfa0ffe0e0d6"),
    ("login_mobile_ms/en", "9021966affdaac60ccaadd63c849e2ff5ceaf10cb90c7c0b9399d1d784fa42f2"),
    ("login_mobile_ms/de", "3d4c89e8a5bf729a6fc73d7240d7b12778a5b5eb17b41546e8703e416a602e47"),
    ("login_mobile_ms/fr", "a1b76fb5e6d96a835544892d844d6e5576564af793e4ec573af3581068722e5d"),
    ("login_mobile_ms/pl", "cae6b30f774c3a6e93d58f0c7df56bf584694af0497f90c34be958f92842f57d"),
    ("login_mobile_ms/fi", "4c3cf3e1ee84ea3af6feb9a4040d5d75f9a6380addd26e61c8ee2d982002f0c8"),
    ("login_mobile_ms/sv", "a38a0c33775921ec44d901a99b3f65b4ac0fefb2ae2134987b3e925bc0e31469"),
    ("login_mobile_ms/es", "3f9af990c45fea9a8d05920bca01b0cf81b7ee70613544210440a6cae4ad91c1"),
    ("mfa_code/en", "ae80e354ccbf72d6ce4ae9deb3a4275e43d2e90d6300280fe6f805bca91a4058"),
    ("mfa_code/de", "604900f44c756e1d0fb688304f5d3ab3723ee2f47d0c54e6aa5b490813a44fc2"),
    ("mfa_code/fr", "a029b2eff0e6e36144c1b46915e9c905f0a5c0c012f4efaca2f675e9d505389b"),
    ("mfa_code/pl", "2120e83431b3ea8fae31e1541f746985cd7cbe41c390ec690f3fb168f2470c12"),
    ("mfa_code/fi", "08d66ab46a234279e935bcbc3b4d58629198ac92bd06f819685ede7d99f3f649"),
    ("mfa_code/sv", "3671b38a2be31af5cf00a48662fb1c79ba10e0b863f97efefbc65ff445cac36d"),
    ("mfa_code/es", "72d81514c3ce9052fdf47203532b044a04e9186bae908b602602264d52a66c7f"),
    ("mfa_passkey/en", "f2641d26a59c077a0503cdcc51aae14c6579a639b6aa25b3f602b633aaac9731"),
    ("mfa_passkey/de", "6b476aa742eaf0f6649ce5568a66ed5784a62c3278c5f8d3c182b2420667b91b"),
    ("mfa_passkey/fr", "6bccfa5dbdeeb2f890117099fa2d0c20ef3f264588e1a685d37e81b97d1da3db"),
    ("mfa_passkey/pl", "5aa94f9730c7bf99b36d819dde5a46fb51185b4f87059175aee8c7241794bcf4"),
    ("mfa_passkey/fi", "9559c8d9dd9b970d5207cd0fddd8d251b48887e633f566a5b592d05664a7ef0d"),
    ("mfa_passkey/sv", "2c1ed73ed7d1535320d610005125b820fb938765cb57937b67a1acc05da54632"),
    ("mfa_passkey/es", "a17ac90a98016660ef4b2d05ff2106fdf7d17759ba407f5b3853f93adf22f95c"),
    ("consent_mcp/en", "dee4f02a0534b986cbb1994bf33e96d6025929cd5903486dc68e6cb85bf7d1c2"),
    ("consent_mcp/de", "3d460f34236d9aeb203ab38575a97f6110c577f1aa5e5c9fe96a681d56a4e939"),
    ("consent_mcp/fr", "55f165b69bb069d4b8cbd0f42bcf3e1d3632741a26fb6b38a48c104d5b6212dd"),
    ("consent_mcp/pl", "49f8596dc522b596d1f0d6461059fda08611e0350b0f7cdd3ef947f7f1ed003a"),
    ("consent_mcp/fi", "1eb73c817425f5e3c1389d321437df19d4a46b266d0596ddc555430cc621a74e"),
    ("consent_mcp/sv", "f2bea28bf8c85feaa0ed4232093dc2b6aa2ce31d67a84b1ea1c6514744337424"),
    ("consent_mcp/es", "5338709345bafed4c23e08526b8f2a293713a1255a4280ef882f69a718499ba0"),
    ("consent_mobile/en", "5aaf3701fdd0b11dac7776f0792d1a176d7cb910d01a4acac7814cbd2545d828"),
    ("consent_mobile/de", "35f0a478e9b4e75aa387ed8f933e62ea38c800187ee9af877beef299d0e0b424"),
    ("consent_mobile/fr", "69edc51140fc156fc76a73f66217d5ef3296cdc872c54e48ad23634b8fed2920"),
    ("consent_mobile/pl", "957d61683a04009b046cfbab4ccdc35c128beb8301b7f24dff63d25ed9dd1183"),
    ("consent_mobile/fi", "215b8db78fd8819727d62967c2f73530ee2a88296af1c8137a2c56f429a28702"),
    ("consent_mobile/sv", "52d7ef069690c9edb6355952622899568072e4d61196df79ce5863664ffc10ca"),
    ("consent_mobile/es", "79c566b9c4c64155fdec5bbb186e94c9bd06e20f5e98e26995d2e37cdb0c3c0a"),
    ("consent_loopback/en", "fddb3200b2df813fda24866ddba7b5c51304a262d603327cdc0a7e48a570d1c0"),
    ("consent_loopback/de", "17c1ccfc164cb275996e7a037d441df3ba2851724be2ba42702a8dd1b6289e32"),
    ("consent_loopback/fr", "e63c1b202aebb4eb5640d765b142a63bc8738ad589ae75330ae3cee65091a04e"),
    ("consent_loopback/pl", "8e83a93b225ee0634ab918f477ada3f39c3cf9f431f288b775f4bddaf838ded2"),
    ("consent_loopback/fi", "140c8bac1c5f07cf0db7389aba12b5c3019cbf6940f47457e1b23a827bf35a10"),
    ("consent_loopback/sv", "733b81fe6700a994f3154f3454d6189d542646485da26dbd7caa3b0acc3ccecb"),
    ("consent_loopback/es", "b25d18bc51dfc0fcbd77131bec18d9ff979753261df1bb4d00ce84d4272dfb84"),
    ("consent_capped/en", "78a3b3ab476b14954e150d40459a7b750b3a422eba1209a8951493308d493637"),
    ("consent_capped/de", "0363ede7ae21bff42bd2f1cd0d6bbc2a218204d7b24e2dd23204d96fae428a19"),
    ("consent_capped/fr", "133843e2d2f8347b409f8890681bd66d13a2b38b3144c2867511606a271c6095"),
    ("consent_capped/pl", "c38b39f18a1d0b70a811934f239d365366b83ebfc7a3b23ab81c1166f9acf1cc"),
    ("consent_capped/fi", "c60216b6b899ee149a409a3650693929a39c3b15aeaf64b99b2b50b62c3b6128"),
    ("consent_capped/sv", "7c54752ce5cc2c4cc18c263ea41ea377c64ae6d751a1f1028e76670e79a8f2d0"),
    ("consent_capped/es", "9dffb741d774c4cfd342bf5e1524c78f0a4539ff674e8630c91a05cc4c547508"),
    ("err_client/en", "cc08817d44fb3d1d86d079717b3ad0383c0c57fa5dda142f0f91a8c2d8b1380d"),
    ("err_client/de", "d8a92adf02c8b9fb907a8fec3e78c643d222801f8e1c557f19bf890edfcf1d11"),
    ("err_client/fr", "2905370b185dc92d3afc1bcf92df73bff4e1ff9e5822cd25d010164d3ddc61f1"),
    ("err_client/pl", "c4a676f2710374d13a71c2cf3c2d774d7aec8441d891144039c0515c0921d4ac"),
    ("err_client/fi", "c458e6d678d7fbde6df3f06626d6fc7ff0b9221e4e8e3d00fc3a1e69cbd0e9c8"),
    ("err_client/sv", "c8644533176e6c08b938ffe3c6ad453ed4c692945933a69014be3a3da2751d93"),
    ("err_client/es", "6424922340ce3477fa6022e5a5b62e83f14003cfe875fe36a238f2555fc27c49"),
    ("err_redirect/en", "b3c4342a0fdea8f3f80ac9a282b8646b6c77c99aabd1ec740515ee28abbd05b0"),
    ("err_redirect/de", "11b5419697905bb24e163f342cdbf4a037bd3b49f020d5eb969b32ebed8e3316"),
    ("err_redirect/fr", "56f447a1a512967b1cee47580ab5da86b5cf1c99461c396df357aa352c4c5ed6"),
    ("err_redirect/pl", "d1c2e2811ff9a6e51a023459522d6a154c2da33f857cb256e0ab01132e226dca"),
    ("err_redirect/fi", "9fdef508f3319b4cc49d4aa59d7755e61e06be4c63fd9748c6642ce2c2d8eb8c"),
    ("err_redirect/sv", "00bb987a0f1df81c5c165be94eb6a19986e1a747da35b0cc6c7b7e2cc8acc7d0"),
    ("err_redirect/es", "645c42647009c7519fbec6112601a09f9b283e1bf6ee3d4c5da7ed1f25aa18f8"),
    ("err_gone/en", "65800a0a0b4e38178d62f0a22ed56681cac30e88708049cfb77b90ec3fd88e89"),
    ("err_gone/de", "6b1dc3276cc86acc215477b06347b0cb51894bae7a67719ce3643de910b43389"),
    ("err_gone/fr", "41f915b90cb15f6177fbb20236097cc9aad16afa8711a6d67fec729fc054e10f"),
    ("err_gone/pl", "9df2a392245ca223fa07db38b872c8708e842ae7a6beff3e9aedf7990e59505a"),
    ("err_gone/fi", "fcac6f0c8fbf197dd2a6f96fc9f65766b06f0770250064deed80ee05c16cf849"),
    ("err_gone/sv", "8156aa058d0c7ee2dc31c330de2e12b1c5a9b072dff0c051187f17809dbea202"),
    ("err_gone/es", "573c1e739d81bf65b3d35f4ae5326d1dd0edb1330a5c3a311109e73c39824a0a"),
    ("err_forbidden/en", "2b8eefd1c594b3c38c678095cd83487e345f9ed8a05d9119d2cb9b83ddfb0040"),
    ("err_forbidden/de", "84f1c32b89201ae180c3acd2fce0c7f7b8e6abe43cd4c42ce7cc518568c17cd2"),
    ("err_forbidden/fr", "9d5967313ddd7380382791fb408cdbd63b97ab043fafee275e01123da0a717c4"),
    ("err_forbidden/pl", "307f54c340e170e54224d529bb207c07270bf7f90c03ea46bd6a5d9c8b34be6f"),
    ("err_forbidden/fi", "b69680dcb3992f19c897e15dc5828dc98bbb770a7320b0a48da21dfca880fc7c"),
    ("err_forbidden/sv", "ae53782e543bb7bd9f60097fcf9509f18421e716f9d1b2de3a8a60734d0a4025"),
    ("err_forbidden/es", "cc25816125607bc1b8f85cf0424bd8a29db726f479be5310c1de34958767065c"),
    ("err_busy/en", "9ef5b12636e1fd38951eb6031c6e9b076ed0d72d791f1cade296e0a8dc97ffad"),
    ("err_busy/de", "8a1ffaa89e32e8a322c7be6b8a60978ed5d3d16d21fec8e735082d03ff56fe72"),
    ("err_busy/fr", "92daba8af81c34776354cd0b56507e036b5202b9bf0d569f827516fee450f71d"),
    ("err_busy/pl", "298af9ec29398fd8dee96540a4fbd0ec2184bb7149463f86d1e185ff76dbd135"),
    ("err_busy/fi", "3b6091c876698ab52cce36ac892a1176c0b333941915c1a7465277c7646c6602"),
    ("err_busy/sv", "ae6c5db07338af24aa05e250c02c94bb04317e8d6c6618d4b30c212dc7428356"),
    ("err_busy/es", "7297a9dad99a8f819e4efa9aed5697407fd96b6cdf11c5492f60439318935e1e"),
];

#[rustfmt::skip]
const CATALOGUE_PINS: &[(&str, &str)] = &[
    ("names_the_product_35_cells", "79d4d68342ba9d715d0e2be056a435198be0665e56990ec5fc5a7a3d3aff3827"),
];

#[rustfmt::skip]
const TWIN_PINS: &[(&str, &str)] = &[
    ("login.lead.neutral/en", "5d1ce67c4c497a3f02d0fbd0a8b162bf9d9bacc8dbd7e26cf72ac9613e78ef8d"),
    ("login.lead.neutral/de", "9cffedc45001401cf1d409dec3baeca5a10d62ea9dc0305ac1ec41a97bdc955b"),
    ("login.lead.neutral/fr", "4620509c771aa9151610556a632528144461ffa4638a94838d43c8e7d3945411"),
    ("login.lead.neutral/pl", "de9737418c78793b0a7bfd7aeb2404bb9bf01c423728b501bba3891c1c34f40f"),
    ("login.lead.neutral/fi", "9a3d56e374cbb7989115629073999a5c9b8e521a7949d6a0b2c2e373a6a3a05f"),
    ("login.lead.neutral/sv", "c15f1683ab543a5834a9ce6595b3e295ffbc556679c16fa848d5b3e53b9dc944"),
    ("login.lead.neutral/es", "7a942f7447d208f8d7f91fdd381c319f5deabc2611d23edec58c699363f4484b"),
    ("consent.who_body.neutral/en", "db14601ecb29a6934d7ddb218f3fc7c85ab3b3c747470fc9c4abf52b35ef785c"),
    ("consent.who_body.neutral/de", "7a5770a169e59ecb4e5a886cfb1e758f0a1d17277787e2b6df5f4d41361a3c02"),
    ("consent.who_body.neutral/fr", "9dbc61aa04d8e877bdc83969aba9024555cb78a22ec6c62ea7bfc7c38d3b938f"),
    ("consent.who_body.neutral/pl", "2d94f30983bca399803878c229a82bdf7c87abac85d79629cf086070aee84ed2"),
    ("consent.who_body.neutral/fi", "5ec4fbd8a9ee1900410f7cdea91185b589d08dd4da6a5dab8464d2eac105c661"),
    ("consent.who_body.neutral/sv", "105f4d8f2a266b99c8af121d240c898d0281585ada0159e9d35ddd017cbff9ea"),
    ("consent.who_body.neutral/es", "d7e1547cc8a654d6692a18622c49efc543320f1a885fe2cf29cdc53df769aefa"),
    ("consent.f2.neutral/en", "a6c42b09d92a75d31643e4d29b05258eafb30f3c03026c8abfb6bb310d0ac31b"),
    ("consent.f2.neutral/de", "3b682708ff3bb3099c059a5e96578ced2170afc1118a88e9018e799eb05fa42b"),
    ("consent.f2.neutral/fr", "4b190a40e5b64a73080074d6a6babeebb95fc06d3d83eec7eaaba5e4b093746f"),
    ("consent.f2.neutral/pl", "689d4460fa1d2c5b5fd38c0362734a726b517b4a77aaeb349e8c0ddf00770474"),
    ("consent.f2.neutral/fi", "cda0db888962546e028952a43ff3743c7554fe5e8fc959c981f1f5ad77322223"),
    ("consent.f2.neutral/sv", "17fe6b175bc7408ef576a76a43399cd5a419571481931714a16b03368e45b1e4"),
    ("consent.f2.neutral/es", "ed9d85093e6943a31d97c75ade2e15741bd83e75e4713999c3a296f2095e2fab"),
    ("consent.who_body_mobile.neutral/en", "c09c17e4acd3091ba1c980bf8a121ef8d59e85129d63fcabdce7493de7980e5a"),
    ("consent.who_body_mobile.neutral/de", "8e3b1700451ee16dca74a6b764b93180c45233927c046ee2614d7b69ba81308c"),
    ("consent.who_body_mobile.neutral/fr", "4b6f1286bcb31f496f37cad766eb7e29d577509fdc2df7d88286256300770e1f"),
    ("consent.who_body_mobile.neutral/pl", "b07b2eda15727f751cedf90dd35ab37c6f97ea7b3271ee33b078f7635992ef2e"),
    ("consent.who_body_mobile.neutral/fi", "d78a6a3d6b52248d3137109965b9b8b1dbdec347092c567ab2ddf612ecf87eea"),
    ("consent.who_body_mobile.neutral/sv", "7847bc95ccd900c7dae6d256991644b4281f8a6b762a34ce23089f52de4e0c6e"),
    ("consent.who_body_mobile.neutral/es", "4f164abb0be0a5c2f104fd4dc08f2cac6ac3216c45f468986c03e435310a8abf"),
    ("consent.who_body_mobile_loopback.neutral/en", "452b904a5cf1173e8994a7bfeb1592d43ee87a57a3504ba743c23d5ef8b04190"),
    ("consent.who_body_mobile_loopback.neutral/de", "38cb2e8fc4118035f3716df25649bc87b4db87b573ed43f1f62798e40bd397e3"),
    ("consent.who_body_mobile_loopback.neutral/fr", "5f6460c08dc7bdbf60b4ffb2e1abeb84b1c1902694c2744f7b63b1baaad1b3ea"),
    ("consent.who_body_mobile_loopback.neutral/pl", "c58fa29f7a8c18c07ae6425a615d6cef9caf6b917da5e020363f3d80350a8534"),
    ("consent.who_body_mobile_loopback.neutral/fi", "64c10f87a86c24e435179241b5a0d8b8e55743e59415e1a811df048af306f1cb"),
    ("consent.who_body_mobile_loopback.neutral/sv", "be8a895da0b7e64d54951b0b624e73257985d6a8bfff35562240fa14e44820c8"),
    ("consent.who_body_mobile_loopback.neutral/es", "6c60495d9c4879f52c335d6659dc63b502eba27d617e493b67ecffde9634b13f"),
    ("consent.same_name/en", "89c9b0a1e4f856dcdfda6bd27c48267f63eee1305c1aeea09eaad2d00ba54b7b"),
    ("consent.same_name/de", "bbff96fa25ba38227579f1f81d95bc9dfb0e2509234d6e6fd78833c86fa07e3b"),
    ("consent.same_name/fr", "22e460060319e265410713f7e38691a761bdea4149d6baa83b56ac08b4d22367"),
    ("consent.same_name/pl", "d62d21f4b8a3a317fda0102bd38d4aecff8955f98e34cdb933a2f415cb1cd9c1"),
    ("consent.same_name/fi", "a0c082ab24db2451e3506e734ced477f675b834698e3a62884de33c386e0f9ff"),
    ("consent.same_name/sv", "e5e528df11ac637f4b3c3f9e8675f0de4b1dbb400dd8cb12f36b0b8c2e386690"),
    ("consent.same_name/es", "304cb7113be65504fed625f901e6fd8136f82f72ee3cd7330769eacaf05113fa"),
];
