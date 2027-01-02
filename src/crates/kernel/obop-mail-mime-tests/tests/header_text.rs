//! Dates, mailboxes, encoded words and the rule that `bcc` is no header.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use obop_mail_mime::{Message, encode_words, mailbox, rfc5322_date};

fn msg() -> Message {
    Message {
        from_name: "Nordlicht Werkzeuge GmbH".into(),
        from: "rechnung@example.com".into(),
        to: vec!["kunde@example.org".into()],
        cc: vec![],
        bcc: vec!["archiv@example.com".into()],
        reply_to: Some("buchhaltung@example.com".into()),
        subject: "Rechnung für Sie".into(),
        text: "Guten Tag,\nanbei.\n.\nGruß".into(),
        html: None,
        logo: None,
        files: vec![],
        message_id: "0190-abc@example.com".into(),
        date: 1_795_000_000,
    }
}

#[test]
fn the_date_is_rfc_5322() {
    assert_eq!(rfc5322_date(0), "Thu, 01 Jan 1970 00:00:00 +0000");
    assert_eq!(
        rfc5322_date(1_795_000_000),
        "Wed, 18 Nov 2026 11:06:40 +0000"
    );
    assert_eq!(rfc5322_date(951_782_400), "Tue, 29 Feb 2000 00:00:00 +0000");
}

#[test]
fn headers_are_encoded_and_bcc_is_not_one() {
    let text = String::from_utf8(msg().to_bytes().unwrap()).unwrap();
    assert!(text.contains("From: Nordlicht Werkzeuge GmbH <rechnung@example.com>\r\n"));
    assert!(text.contains("Subject: =?UTF-8?B?"));
    assert!(text.contains("Reply-To: buchhaltung@example.com\r\n"));
    assert!(
        !text.contains("archiv@example.com"),
        "bcc leaked into a header"
    );
    let (_, body) = text.split_once("\r\n\r\n").unwrap();
    let decoded = B64.decode(body.replace("\r\n", "")).unwrap();
    assert_eq!(
        String::from_utf8(decoded).unwrap(),
        "Guten Tag,\r\nanbei.\r\n.\r\nGruß"
    );
    assert!(body.lines().all(|l| l.len() <= 76));
}

#[test]
fn a_name_with_specials_is_quoted_and_a_long_word_is_split() {
    assert_eq!(mailbox("A, B", "x@example.com"), "\"A, B\" <x@example.com>");
    let long = "ä".repeat(60);
    let enc = encode_words(&long);
    assert!(enc.split(' ').all(|w| w.len() <= 75), "{enc}");
    assert!(!enc.contains(['\r', '\n']));
    // A subject that looks like an encoded word is encoded itself.
    let mut m = msg();
    m.subject = "=?UTF-8?B?x?=".into();
    let text = String::from_utf8(m.to_bytes().unwrap()).unwrap();
    let line = format!("Subject: {}\r\n", encode_words("=?UTF-8?B?x?="));
    assert!(text.contains(&line), "{text}");
}
