//! Golden pins (S1a-0 of the branding work, docs/spec/branding.md): the digests of what an
//! instance with no brand row sends today, taken from `origin/main` before any brand code
//! existed. A table is a list of `(name, SHA-256 hex)`; a test makes the same list from the real
//! router and holds it to the table. To read the values again from the tree as it is (in the
//! commit that explains why they move), run
//!
//! ```text
//! OBOP_PRINT_PINS=1 cargo test -p obop -- pins the_google_drive_page_end_to_end --nocapture \
//!     --test-threads=1
//! ```
//!
//! which prints each table as Rust source instead of asserting it, and then panics: print mode is
//! not a check, so a stray `OBOP_PRINT_PINS=1` cannot give a green run. (The pin of the return page
//! after a Drive sign-in is a scenario of `the_google_drive_page_end_to_end_against_a_fake_google`,
//! which shares one fake Google, so that test is in the filter. `OBOP_SHOW_PINNED=1` prints the
//! text of an answer that `sha` hashes.)

/// The SHA-256 of a text, as lowercase hex. With `OBOP_SHOW_PINNED=1` the text is printed too
/// (`--nocapture`), to see what a pin that moved was a pin of.
pub(crate) fn sha(text: &str) -> String {
    let digest = obop_oauth::util::sha_hex(text);
    if std::env::var("OBOP_SHOW_PINNED").is_ok_and(|v| v == "1") {
        println!("\n---- text of {digest} ----\n{text}\n---- end ----");
    }
    digest
}

/// Print the table as source, or hold `now` to `pinned`: the same names in the same order, the
/// same digests. A failure lists every pin that moved.
pub(crate) fn check(table: &str, pinned: &[(&str, &str)], now: &[(String, String)]) {
    if std::env::var("OBOP_PRINT_PINS").is_ok_and(|v| v == "1") {
        let mut out = format!("\n//@pins {table}\nconst {table}: &[(&str, &str)] = &[\n");
        for (name, digest) in now {
            out.push_str(&format!("    (\"{name}\", \"{digest}\"),\n"));
        }
        out.push_str(&format!("];\n//@end {table}\n"));
        println!("{out}");
        panic!(
            "OBOP_PRINT_PINS=1 is print mode, not a check: this run printed the table and \
                 proved nothing. Unset it to run the pins."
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
        "{table}: {} of {} pins moved (an output differs from what an instance with no brand \
             row has always sent):\n{}",
        moved.len(),
        now.len(),
        moved.join("\n")
    );
}

/// The answer of a router as one text: the status, every header (sorted by name; not the
/// length, which the body's own pin already holds and which moves with the version string), a
/// blank line and the body. What the pin of a response hashes.
pub(crate) async fn answer(resp: axum::response::Response) -> String {
    use http_body_util::BodyExt;
    let status = resp.status().as_u16();
    let mut headers: Vec<String> = resp
        .headers()
        .iter()
        .filter(|(k, _)| *k != axum::http::header::CONTENT_LENGTH)
        .map(|(k, v)| format!("{k}: {}", String::from_utf8_lossy(v.as_bytes())))
        .collect();
    headers.sort();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    format!(
        "{status}\n{}\n\n{}",
        headers.join("\n"),
        String::from_utf8_lossy(&body)
    )
}
