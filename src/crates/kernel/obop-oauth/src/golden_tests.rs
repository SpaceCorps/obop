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
// Moved on purpose on 2026-12-24: the 13 pins of the Spanish pages, for the Spanish texts, which now
// address the person with "tú" like the rest of the product. The same texts move the four `/es` pins
// of `TWIN_PINS` and the one digest of `CATALOGUE_PINS`. No other language and no markup changed.
// Moved on purpose on 2026-12-24: the eleven German rows below that differ since then, whose texts
// were read against the English ones and corrected; no other language and no markup changed.
//
// Moved on purpose on 2026-12-24: the Swedish texts were read against the English and corrected, so
// eleven `/sv` pages and five `/sv` twins below moved, and with them the one digest over the 35
// cells of all languages (whoever corrects another language prints that row again). No other
// language and nothing but text changed.
//
// Moved on purpose on 2026-12-24: the Finnish rows, whose texts were read against the English and
// corrected (and, in the tables below, the cells that take in every language). No page of another
// language changed.
//
// Moved on purpose on 2026-12-24, for a correction of the French texts of these pages: the French
// pins (`/fr`) of twelve of the thirteen pages here and of the six texts of `TWIN_PINS`, and the one
// pin of `CATALOGUE_PINS`, which covers all seven languages at once. No pin of another language moved.
//
// Moved on purpose on 2026-12-24: 12 of the 13 pins of the Polish pages (all but `err_busy`), whose
// texts were read against the English and corrected. The same texts move four `/pl` pins of
// `TWIN_PINS` and the one digest of `CATALOGUE_PINS`, which covers all languages together. No other
// language and no markup changed.
#[rustfmt::skip]
const PAGE_PINS: &[(&str, &str)] = &[
    ("login_mcp/en", "b0e32563c1f8c9c5a82efae13555551efeb2c7970a0d7170262de050cf395a7c"),
    ("login_mcp/de", "36c17a86829cf6121605bcedd99bbd4852b57e6a0f24b536583b613ce458eb3c"),
    ("login_mcp/fr", "9b21c6c06f2667207087edbbefe76632d7b0a41c2a17c8a5f280ca42626b6db6"),
    ("login_mcp/pl", "dddebf3c71c20491bd3bb529063a5264b9aa05fc00783bec6acbc5da8c84fc2f"),
    ("login_mcp/fi", "d4748374a02de63aacfaa7d9751a64e00d151337d6bbde6f2376176eba9addc5"),
    ("login_mcp/sv", "e947e34f5da85bdb1123e99f5a20e5ef4036716c1efa02fa8bbff16a1107eda6"),
    ("login_mcp/es", "bdb97525c91cfbeb0c560da1db0c0bce6c8dfb013dea1b04349466102ca391c4"),
    ("login_mobile_ms/en", "9021966affdaac60ccaadd63c849e2ff5ceaf10cb90c7c0b9399d1d784fa42f2"),
    ("login_mobile_ms/de", "552d4b4aad1a6986032d6720dbddfb47164d6ed54dbac21e38a7f0b3995519c9"),
    ("login_mobile_ms/fr", "dfd90ef22781140f3a9d454a26b2dea50be9e31216e97429c8ceda71fe5ff787"),
    ("login_mobile_ms/pl", "2418d9a3700f293cc12ae0aaa1079422e94a2eb03b5135db3f0f2d5bcb5c016c"),
    ("login_mobile_ms/fi", "4c3cf3e1ee84ea3af6feb9a4040d5d75f9a6380addd26e61c8ee2d982002f0c8"),
    ("login_mobile_ms/sv", "c286eab4e3ab775622f4318ee940c7632f3e2ed07512f5ce4885302a4ddd94d7"),
    ("login_mobile_ms/es", "ada19af29dcbbb6ce57241f2885672d17ffdb5a41e5900024292d9d230dd6fb7"),
    ("mfa_code/en", "ae80e354ccbf72d6ce4ae9deb3a4275e43d2e90d6300280fe6f805bca91a4058"),
    ("mfa_code/de", "604900f44c756e1d0fb688304f5d3ab3723ee2f47d0c54e6aa5b490813a44fc2"),
    ("mfa_code/fr", "4e9219e6c48cf86b4ab0c93b19126138465c228293e50b185bbadf37a43b607d"),
    ("mfa_code/pl", "321c9425affdaaa88f415570d0e90ee4716950fdd5262e0f95f45d7393dc171a"),
    ("mfa_code/fi", "08d66ab46a234279e935bcbc3b4d58629198ac92bd06f819685ede7d99f3f649"),
    ("mfa_code/sv", "3671b38a2be31af5cf00a48662fb1c79ba10e0b863f97efefbc65ff445cac36d"),
    ("mfa_code/es", "1f11f294a4421a39027c8a1064140b8ec29ea2320b1352cdc70e1ac491734445"),
    ("mfa_passkey/en", "f2641d26a59c077a0503cdcc51aae14c6579a639b6aa25b3f602b633aaac9731"),
    ("mfa_passkey/de", "6b476aa742eaf0f6649ce5568a66ed5784a62c3278c5f8d3c182b2420667b91b"),
    ("mfa_passkey/fr", "321b7084f98e4fc43b6c15c208eb033422be177a1601ecdf9e5288272c393227"),
    ("mfa_passkey/pl", "f7df2ae0704f358156664fe44673a85ac3927c5c80168b83218eb3ae0ae9873b"),
    ("mfa_passkey/fi", "9559c8d9dd9b970d5207cd0fddd8d251b48887e633f566a5b592d05664a7ef0d"),
    ("mfa_passkey/sv", "38a41461e48e18579f03f6caf2afeb12be61f5dec4981c760b3bdfd86b45f174"),
    ("mfa_passkey/es", "8b347106f249c863ec161564b6f4344b0e27ff873f1cc69d352efaaad63e8dad"),
    ("consent_mcp/en", "dee4f02a0534b986cbb1994bf33e96d6025929cd5903486dc68e6cb85bf7d1c2"),
    ("consent_mcp/de", "9360430100f2d28cb6e2f90af92c530267af2bd1f28e1f496da1923d7699442d"),
    ("consent_mcp/fr", "2cfec11a230eacdaa0c908a9fdcc8aa3c508649e7651082085fbad013b9adf9a"),
    ("consent_mcp/pl", "3a8ff97e5e06189b16cca2007ad71bab3868e0ca96943be769546afd57181ada"),
    ("consent_mcp/fi", "1eb73c817425f5e3c1389d321437df19d4a46b266d0596ddc555430cc621a74e"),
    ("consent_mcp/sv", "329fe59cd786a5e19b9441297237a11b3b897ceb747c12980691c3467eca93eb"),
    ("consent_mcp/es", "4af3837b1574f7627add453847d1888699b61a5e118ebd31674b23fe2fd25a04"),
    ("consent_mobile/en", "5aaf3701fdd0b11dac7776f0792d1a176d7cb910d01a4acac7814cbd2545d828"),
    ("consent_mobile/de", "3520bb2fe41169df72e5e421b2c51f97738c60063df3117c268da5b7a7d6ea92"),
    ("consent_mobile/fr", "f6510a1b55805c770d404310363746727e2b0bd8e150c73ad4be6426cd1bae45"),
    ("consent_mobile/pl", "1c874123aa1525fdde2933a1c0fb42f7751d4874af6b0ff1020270c333e0d37a"),
    ("consent_mobile/fi", "215b8db78fd8819727d62967c2f73530ee2a88296af1c8137a2c56f429a28702"),
    ("consent_mobile/sv", "f8560fc46b10c8f45d83001065afeef13c85535d29562f9dbfb455d50082f01c"),
    ("consent_mobile/es", "5e549ce2ffb45011e78877329f2a68251741eef8c006da2f1dc94d55c07fdd9a"),
    ("consent_loopback/en", "fddb3200b2df813fda24866ddba7b5c51304a262d603327cdc0a7e48a570d1c0"),
    ("consent_loopback/de", "a33cb1f1e87a2f2b1a8fb83a0a28c864b86984b80df15cb047fdf0d720d15e35"),
    ("consent_loopback/fr", "71ec511d079533451821716906fd973285727c58b08b0a6bf29e5af1b497811c"),
    ("consent_loopback/pl", "7789985ee6e2986ec1298c18142ea94c80a9ea7ab1842b819023cf9bf038901a"),
    ("consent_loopback/fi", "140c8bac1c5f07cf0db7389aba12b5c3019cbf6940f47457e1b23a827bf35a10"),
    ("consent_loopback/sv", "16e1e9317fda6a36381b79342c90662ed94164a4172f0e2225c5e001600e63a5"),
    ("consent_loopback/es", "b92a03e9ee3e7e3b5f3a2b98375c01fdf5057f49be44d35072390f1371641b19"),
    ("consent_capped/en", "78a3b3ab476b14954e150d40459a7b750b3a422eba1209a8951493308d493637"),
    ("consent_capped/de", "f2da9aa5553f684a73d7959dd0c3b6ef72dd76bf224bd56c2bcdb09c56dbfda9"),
    ("consent_capped/fr", "242cd6c65fa3cb5b18875a6d2a46ded8ec052667af5a098e2092f97aad420fb8"),
    ("consent_capped/pl", "afa13b111d4d35e374af00d864cc25db1c9ba623e411f0d01427da7777584b21"),
    ("consent_capped/fi", "c60216b6b899ee149a409a3650693929a39c3b15aeaf64b99b2b50b62c3b6128"),
    ("consent_capped/sv", "997c49e0c5f1709d471ce03d0685b97d86d7459ffcc09f15adaa0cb1d3e17705"),
    ("consent_capped/es", "b8f9f0efd11d3433b842f6bd411d0a4970ad36a54b8e865269a72957041b0e0e"),
    ("err_client/en", "cc08817d44fb3d1d86d079717b3ad0383c0c57fa5dda142f0f91a8c2d8b1380d"),
    ("err_client/de", "5cb7cdb3bed8339d3c099cbf1ca9efdd946806bf2aa64d83d477579e286983da"),
    ("err_client/fr", "72bc0ca83eb91d182db60e4f63cdefb5c73dddc1f4e2b8c03bbaf3ce607cf713"),
    ("err_client/pl", "ce045277deda1059a393e2d8a6094ab74b1e569fdcf649674e608bb51c1abff0"),
    ("err_client/fi", "c458e6d678d7fbde6df3f06626d6fc7ff0b9221e4e8e3d00fc3a1e69cbd0e9c8"),
    ("err_client/sv", "9d69a699f0094b8ed7a26689c57eac34c73c7ac20758c4841383fa4d4cf45e58"),
    ("err_client/es", "25012834a082de2547366ac6b87020a4a30ca2b53a7869e453d6a4ee61b58c2a"),
    ("err_redirect/en", "b3c4342a0fdea8f3f80ac9a282b8646b6c77c99aabd1ec740515ee28abbd05b0"),
    ("err_redirect/de", "ce2fb4758e03114e1f9cc636047bef02704779e442fb186cc52a30b3a667a541"),
    ("err_redirect/fr", "14aab7827dcf2cd2581fd998d806e5d9788e567177752bb4a4398ec0e9a52823"),
    ("err_redirect/pl", "ab7fab208f8a9e019a7813661cec2b9430608fde37889d9927a254ddef9f2f54"),
    ("err_redirect/fi", "9fdef508f3319b4cc49d4aa59d7755e61e06be4c63fd9748c6642ce2c2d8eb8c"),
    ("err_redirect/sv", "2319a63f205e89668892c1545db85199c1e02913ca65747bc8c788554eca5046"),
    ("err_redirect/es", "a802b2507d8b8382956537d30068f3926910c6df2f220de39e202e09a9e637aa"),
    ("err_gone/en", "65800a0a0b4e38178d62f0a22ed56681cac30e88708049cfb77b90ec3fd88e89"),
    ("err_gone/de", "49c3c55d0ed2f7e8a0b3dcf993464973a00125320f08526d1df2e4831c612d20"),
    ("err_gone/fr", "72c7c763207bbd094a748730c82189ae0854651c5cb0007e3da63f4fbb06b404"),
    ("err_gone/pl", "af3c3bb523286a8e69db37baf0a854306b70488edc33a625606d7e01685c281d"),
    ("err_gone/fi", "fcac6f0c8fbf197dd2a6f96fc9f65766b06f0770250064deed80ee05c16cf849"),
    ("err_gone/sv", "2cb4e6b9c3cf95f50e45bb785244966aad9e9ca8357fdce79c2bbdd1f2fb12b5"),
    ("err_gone/es", "c4ec4ca5fc6f42a43974bd132c35413224e4d03bc18500bab1750b8c55900a1d"),
    ("err_forbidden/en", "2b8eefd1c594b3c38c678095cd83487e345f9ed8a05d9119d2cb9b83ddfb0040"),
    ("err_forbidden/de", "85b88b512fc8120deba9a708a45162b6d13ed4d0764dd84d29b35754b2e27851"),
    ("err_forbidden/fr", "1d0800a046cb0f536cedbba8f4ae1486cdd807801500bcc1b06849c879c73bb4"),
    ("err_forbidden/pl", "11de47c39b48227ab82716b1d25f543907538aaed685af28c716aebb40afebcc"),
    ("err_forbidden/fi", "b69680dcb3992f19c897e15dc5828dc98bbb770a7320b0a48da21dfca880fc7c"),
    ("err_forbidden/sv", "54e10fd410db9b2d31641f6c4764aeba61ff2395cbb1b5163f1c16562b5e9b17"),
    ("err_forbidden/es", "d1378b1e8b5e2d96ebb573e0675879b765aa11d287984e5a3ee1b217a11de02a"),
    ("err_busy/en", "9ef5b12636e1fd38951eb6031c6e9b076ed0d72d791f1cade296e0a8dc97ffad"),
    ("err_busy/de", "e9557fb754c2334e1d87f7dd0073c7a8f2579966630ad147d503fe908b67f511"),
    ("err_busy/fr", "92daba8af81c34776354cd0b56507e036b5202b9bf0d569f827516fee450f71d"),
    ("err_busy/pl", "298af9ec29398fd8dee96540a4fbd0ec2184bb7149463f86d1e185ff76dbd135"),
    ("err_busy/fi", "3b6091c876698ab52cce36ac892a1176c0b333941915c1a7465277c7646c6602"),
    ("err_busy/sv", "ae6c5db07338af24aa05e250c02c94bb04317e8d6c6618d4b30c212dc7428356"),
    ("err_busy/es", "be8ed1f02e258ca22af4d56faeb4bc0b47f46affa8a5e441eb0fee4ee711b9d9"),
];

// Moved on purpose on 2026-12-24 with the texts of the six languages other than English corrected that
// day: cells of all six among the 35 changed, no English cell did. Printed once more when the six
// corrections were put together.
#[rustfmt::skip]
const CATALOGUE_PINS: &[(&str, &str)] = &[
    ("names_the_product_35_cells", "be8028ea3685f658c2c3452831f4b8cbf6ec890bc7e3a5379823379260851fbf"),
];

// Moved on purpose on 2026-12-24: three German texts were corrected, and the texts of other languages
// (the dated notes above name them).
#[rustfmt::skip]
const TWIN_PINS: &[(&str, &str)] = &[
    ("login.lead.neutral/en", "5d1ce67c4c497a3f02d0fbd0a8b162bf9d9bacc8dbd7e26cf72ac9613e78ef8d"),
    ("login.lead.neutral/de", "9cffedc45001401cf1d409dec3baeca5a10d62ea9dc0305ac1ec41a97bdc955b"),
    ("login.lead.neutral/fr", "f1ea8920525c66887804f27aa2241a6c094c09a6235c98d30ad24a314582d235"),
    ("login.lead.neutral/pl", "422aecfe789679e75768bf7dce851d587eebb675427f2c3bf1eaa0df6149f98d"),
    ("login.lead.neutral/fi", "9a3d56e374cbb7989115629073999a5c9b8e521a7949d6a0b2c2e373a6a3a05f"),
    ("login.lead.neutral/sv", "c15f1683ab543a5834a9ce6595b3e295ffbc556679c16fa848d5b3e53b9dc944"),
    ("login.lead.neutral/es", "011d3500e5917b4c175016f2f8278380b193e66c41adbd1fcb8817c00c5fbad1"),
    ("consent.who_body.neutral/en", "db14601ecb29a6934d7ddb218f3fc7c85ab3b3c747470fc9c4abf52b35ef785c"),
    ("consent.who_body.neutral/de", "7a5770a169e59ecb4e5a886cfb1e758f0a1d17277787e2b6df5f4d41361a3c02"),
    ("consent.who_body.neutral/fr", "44b08e2afb768568858a145a2ae91f88441e6b7e0a2bbd9e2f63a58f8be0a1fa"),
    ("consent.who_body.neutral/pl", "e8fee3321e4250d1e92b8ec176892b1088f5e5092e40eaf13659fcef40ce50df"),
    ("consent.who_body.neutral/fi", "5ec4fbd8a9ee1900410f7cdea91185b589d08dd4da6a5dab8464d2eac105c661"),
    ("consent.who_body.neutral/sv", "43c61b20eefa7222a23db688c60d6c52656589bd6c7fed4055bc440b0ede27b0"),
    ("consent.who_body.neutral/es", "44ac4527b16f44eb3db768c57ea2db52cf0d8a1e2da75d5be32a8ef15594853a"),
    ("consent.f2.neutral/en", "a6c42b09d92a75d31643e4d29b05258eafb30f3c03026c8abfb6bb310d0ac31b"),
    ("consent.f2.neutral/de", "94c2f414e9c275d713d99f7af5b265fd5307e5687ffa14083e8cb9e067fdd34a"),
    ("consent.f2.neutral/fr", "00d484493cc230ad969edd8e424aa43949ae25a459bf6057ad6682e5c800df0b"),
    ("consent.f2.neutral/pl", "689d4460fa1d2c5b5fd38c0362734a726b517b4a77aaeb349e8c0ddf00770474"),
    ("consent.f2.neutral/fi", "cda0db888962546e028952a43ff3743c7554fe5e8fc959c981f1f5ad77322223"),
    ("consent.f2.neutral/sv", "13693fe22c150ceb2a0d97051c5eef0155434b6517cc0b188d5cfc9466463de3"),
    ("consent.f2.neutral/es", "ed9d85093e6943a31d97c75ade2e15741bd83e75e4713999c3a296f2095e2fab"),
    ("consent.who_body_mobile.neutral/en", "c09c17e4acd3091ba1c980bf8a121ef8d59e85129d63fcabdce7493de7980e5a"),
    ("consent.who_body_mobile.neutral/de", "8e3b1700451ee16dca74a6b764b93180c45233927c046ee2614d7b69ba81308c"),
    ("consent.who_body_mobile.neutral/fr", "9172412056448fb0597002c08a55af07c10a9d264b53c3c60150f19ba45d8b6c"),
    ("consent.who_body_mobile.neutral/pl", "81d2d2d635f08a379fc81340d6fe0aff5f2e1bc192026723e178c7e4cba321be"),
    ("consent.who_body_mobile.neutral/fi", "d78a6a3d6b52248d3137109965b9b8b1dbdec347092c567ab2ddf612ecf87eea"),
    ("consent.who_body_mobile.neutral/sv", "701864d882f1b09218ce16cc5f5609a1a18a526202f80abdf3950935bdbe1084"),
    ("consent.who_body_mobile.neutral/es", "e657ec6b4c24af0902b3c673eb6519c95429aa85a268cd04069c565090613047"),
    ("consent.who_body_mobile_loopback.neutral/en", "452b904a5cf1173e8994a7bfeb1592d43ee87a57a3504ba743c23d5ef8b04190"),
    ("consent.who_body_mobile_loopback.neutral/de", "c0e032c19adf4cac6de9413916e32a43c4ac0d8011b86ed3563c3073cd80a7c6"),
    ("consent.who_body_mobile_loopback.neutral/fr", "51b6f8f23bf86434ae971123735f1e87c2852327f3023ce12fa28e3ba1946881"),
    ("consent.who_body_mobile_loopback.neutral/pl", "3ca141ca85cf29cdaa53826f068a346832b15d3349dd7ea42c09b8405c2622c2"),
    ("consent.who_body_mobile_loopback.neutral/fi", "64c10f87a86c24e435179241b5a0d8b8e55743e59415e1a811df048af306f1cb"),
    ("consent.who_body_mobile_loopback.neutral/sv", "bf8ece6f5438d655155e6a4541118be02c5b52d16e060185a5870fd458c6a491"),
    ("consent.who_body_mobile_loopback.neutral/es", "c58954fffaa448798edb6a6b6bb49ef7c3baf16f69de43bf85512e987b5e55ae"),
    ("consent.same_name/en", "89c9b0a1e4f856dcdfda6bd27c48267f63eee1305c1aeea09eaad2d00ba54b7b"),
    ("consent.same_name/de", "2c92b9ffe5f7cd329c58f2f14d199373a4702761491401846d7e29f273c8b36f"),
    ("consent.same_name/fr", "52521fbba41901a95f64bbeb512fa8b6a722bb1a41299ffbcce3098cfa8f7749"),
    ("consent.same_name/pl", "d62d21f4b8a3a317fda0102bd38d4aecff8955f98e34cdb933a2f415cb1cd9c1"),
    ("consent.same_name/fi", "a0c082ab24db2451e3506e734ced477f675b834698e3a62884de33c386e0f9ff"),
    ("consent.same_name/sv", "0b99f8668ca881a8bad1070a1a745ea21783ce146b0045caf306fca517042509"),
    ("consent.same_name/es", "304cb7113be65504fed625f901e6fd8136f82f72ee3cd7330769eacaf05113fa"),
];
