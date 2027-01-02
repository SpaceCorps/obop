//! A plain message is byte for byte what it was before HTML and files existed.

use obop_mail_mime::Message;

fn fixtures() -> Vec<Message> {
    let base = Message {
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
    };
    let quoted = Message {
        from_name: "Nordlicht, \"Werkzeuge\"".into(),
        cc: vec!["zwei@example.org".into(), "drei@example.org".into()],
        bcc: vec![],
        reply_to: None,
        subject: format!("Mahnung {} Ende", "über längere Beträge ".repeat(6)),
        text: format!("one\r\ntwo\rthree\n\n{}\n", "long line ".repeat(20)),
        ..base.clone()
    };
    let wide = Message {
        from_name: "Bäckerei Süß".into(),
        to: (0..6)
            .map(|i| format!("empfaenger-{i}@abteilung.example.org"))
            .collect(),
        subject: "A plain subject that is long enough to be folded onto a second line, \
                  because it does not stop before the limit"
            .into(),
        text: String::new(),
        ..base.clone()
    };
    let bare = Message {
        from_name: String::new(),
        subject: String::new(),
        text: "x".repeat(57),
        ..base.clone()
    };
    vec![base, quoted, wide, bare]
}

/// What the builder wrote for these messages before HTML and files existed, printed by that code.
const EXPECTED: [&str; 4] = [
    "Date: Wed, 18 Nov 2026 11:06:40 +0000\r\nFrom: Nordlicht Werkzeuge GmbH <rechnung@example.com>\r\nTo: kunde@example.org\r\nReply-To: buchhaltung@example.com\r\nSubject: =?UTF-8?B?UmVjaG51bmcgZsO8ciBTaWU=?=\r\nMessage-ID: <0190-abc@example.com>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\nR3V0ZW4gVGFnLA0KYW5iZWkuDQouDQpHcnXDnw==\r\n",
    "Date: Wed, 18 Nov 2026 11:06:40 +0000\r\nFrom: \"Nordlicht, \\\"Werkzeuge\\\"\" <rechnung@example.com>\r\nTo: kunde@example.org\r\nCc: zwei@example.org, drei@example.org\r\nSubject: =?UTF-8?B?TWFobnVuZyDDvGJlciBsw6RuZ2VyZSBCZXRyw6RnZSDDvGJlciBs?=\r\n =?UTF-8?B?w6RuZ2VyZSBCZXRyw6RnZSDDvGJlciBsw6RuZ2VyZSBCZXRyw6Rn?=\r\n =?UTF-8?B?ZSDDvGJlciBsw6RuZ2VyZSBCZXRyw6RnZSDDvGJlciBsw6RuZ2Vy?=\r\n =?UTF-8?B?ZSBCZXRyw6RnZSDDvGJlciBsw6RuZ2VyZSBCZXRyw6RnZSAgRW5k?=\r\n =?UTF-8?B?ZQ==?=\r\nMessage-ID: <0190-abc@example.com>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\nb25lDQp0d28NCnRocmVlDQoNCmxvbmcgbGluZSBsb25nIGxpbmUgbG9uZyBsaW5lIGxvbmcgbGlu\r\nZSBsb25nIGxpbmUgbG9uZyBsaW5lIGxvbmcgbGluZSBsb25nIGxpbmUgbG9uZyBsaW5lIGxvbmcg\r\nbGluZSBsb25nIGxpbmUgbG9uZyBsaW5lIGxvbmcgbGluZSBsb25nIGxpbmUgbG9uZyBsaW5lIGxv\r\nbmcgbGluZSBsb25nIGxpbmUgbG9uZyBsaW5lIGxvbmcgbGluZSBsb25nIGxpbmUgDQo=\r\n",
    "Date: Wed, 18 Nov 2026 11:06:40 +0000\r\nFrom: =?UTF-8?B?QsOkY2tlcmVpIFPDvMOf?= <rechnung@example.com>\r\nTo: empfaenger-0@abteilung.example.org, empfaenger-1@abteilung.example.org,\r\n empfaenger-2@abteilung.example.org, empfaenger-3@abteilung.example.org,\r\n empfaenger-4@abteilung.example.org, empfaenger-5@abteilung.example.org\r\nReply-To: buchhaltung@example.com\r\nSubject: A plain subject that is long enough to be folded onto a second line,\r\n because it does not stop before the limit\r\nMessage-ID: <0190-abc@example.com>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n",
    "Date: Wed, 18 Nov 2026 11:06:40 +0000\r\nFrom: rechnung@example.com\r\nTo: kunde@example.org\r\nReply-To: buchhaltung@example.com\r\nSubject: \r\nMessage-ID: <0190-abc@example.com>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\neHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4eHh4\r\n",
];

#[test]
fn a_plain_message_is_byte_for_byte_what_it_was() {
    let messages = fixtures();
    assert_eq!(messages.len(), EXPECTED.len());
    for (m, expected) in messages.iter().zip(EXPECTED) {
        let bytes = m.to_bytes().unwrap();
        assert_eq!(String::from_utf8(bytes).unwrap(), expected);
    }
}
