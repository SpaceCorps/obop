//! HTML beside the text, a picture in the HTML and attached files: the MIME tree.

mod support;

use obop_mail_mime::{Attachment, Inline, Message, Planned};
use support::{message, parse};

const HTML: &str = "<p>Hello, <b>w\u{f6}rld</b></p>\n<img src=\"cid:logo@obop\">";

fn logo() -> Inline {
    Inline {
        content_id: "logo@obop".into(),
        content_type: "image/png".into(),
        data: (0..=255).collect(),
    }
}

fn pdf(name: &str, len: usize) -> Attachment {
    Attachment {
        name: name.into(),
        content_type: "application/pdf".into(),
        data: (0..len).map(|i| (i % 251) as u8).collect(),
    }
}

fn csv() -> Attachment {
    Attachment {
        name: "list.csv".into(),
        content_type: "text/csv".into(),
        data: b"a;b\n1;2\n".to_vec(),
    }
}

#[test]
fn html_and_text_are_alternatives_text_first() {
    let m = Message {
        html: Some(HTML.into()),
        ..message()
    };
    let got = parse(&m.to_bytes().unwrap());
    assert_eq!(got.header("MIME-Version"), "1.0");
    assert_eq!(got.header("Subject"), "Hello");
    assert_eq!(got.kind(), "multipart/alternative");
    assert_eq!(got.kinds(), ["text/plain", "text/html"]);
    assert_eq!(got.parts[0].text(), "Hello,\r\nworld.");
    assert_eq!(got.parts[1].text(), HTML.replace('\n', "\r\n"));
    assert!(
        got.parts[1]
            .header("Content-Type")
            .contains("charset=utf-8")
    );
}

#[test]
fn the_picture_is_related_to_the_html() {
    let m = Message {
        html: Some(HTML.into()),
        logo: Some(logo()),
        ..message()
    };
    let got = parse(&m.to_bytes().unwrap());
    assert_eq!(got.kinds(), ["text/plain", "multipart/related"]);
    let related = &got.parts[1];
    assert!(
        related
            .header("Content-Type")
            .contains("type=\"text/html\"")
    );
    assert_eq!(related.kinds(), ["text/html", "image/png"]);
    let picture = &related.parts[1];
    assert_eq!(picture.header("Content-ID"), "<logo@obop>");
    assert_eq!(
        picture.header("Content-Disposition"),
        "inline; filename=\"logo.png\""
    );
    assert_eq!(picture.body, logo().data);
}

#[test]
fn files_make_the_whole_mixed() {
    let m = Message {
        html: Some(HTML.into()),
        logo: Some(logo()),
        files: vec![pdf("Offer 7.pdf", 5000), csv()],
        ..message()
    };
    let got = parse(&m.to_bytes().unwrap());
    assert_eq!(got.kind(), "multipart/mixed");
    assert_eq!(
        got.kinds(),
        ["multipart/alternative", "application/pdf", "text/csv"]
    );
    let (offer, list) = (&got.parts[1], &got.parts[2]);
    assert_eq!(
        offer.header("Content-Disposition"),
        "attachment; filename=\"Offer 7.pdf\""
    );
    assert_eq!(offer.header("Content-Type"), "application/pdf");
    assert_eq!(offer.body, pdf("x", 5000).data);
    assert_eq!(list.header("Content-Type"), "text/csv; charset=utf-8");
    // A file's bytes are not touched, line breaks included.
    assert_eq!(list.body, csv().data);

    // Without HTML the text is the first part.
    let m = Message {
        files: vec![pdf("a.pdf", 3)],
        ..message()
    };
    let got = parse(&m.to_bytes().unwrap());
    assert_eq!(got.kinds(), ["text/plain", "application/pdf"]);
}

#[test]
fn empty_parts_are_whole_parts() {
    let m = Message {
        text: String::new(),
        html: Some(String::new()),
        files: vec![pdf("none.pdf", 0)],
        ..message()
    };
    let got = parse(&m.to_bytes().unwrap());
    let body = &got.parts[0];
    assert_eq!(body.kinds(), ["text/plain", "text/html"]);
    assert!(body.parts.iter().all(|p| p.body.is_empty()));
    assert!(got.parts[1].body.is_empty());
}

#[test]
fn boundaries_are_new_in_every_message_and_in_no_content() {
    let m = Message {
        html: Some(HTML.into()),
        files: vec![pdf("a.pdf", 10)],
        ..message()
    };
    let boundaries = |bytes: Vec<u8>| {
        let text = String::from_utf8(bytes).unwrap();
        text.split("boundary=\"")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let (first, second) = (
        boundaries(m.to_bytes().unwrap()),
        boundaries(m.to_bytes().unwrap()),
    );
    assert_eq!(first.len(), 2);
    assert_ne!(first[0], first[1]);
    for b in first.iter().chain(&second) {
        // `=_` is in no base64 line.
        assert!(b.starts_with("=_obop_") && b.len() == 39, "{b}");
    }
    assert!(first.iter().all(|b| !second.contains(b)));
}

/// One value of a message changed.
type Change = Box<dyn Fn(&mut Message)>;

#[test]
fn a_line_break_in_any_given_value_is_refused() {
    let bad = "x\r\nBcc: someone@example.net";
    let cases: [(&str, Change); 14] = [
        ("from name", Box::new(|m| m.from_name = bad.into())),
        ("from", Box::new(|m| m.from = bad.into())),
        ("to", Box::new(|m| m.to.push(bad.into()))),
        ("cc", Box::new(|m| m.cc.push(bad.into()))),
        ("bcc", Box::new(|m| m.bcc.push(bad.into()))),
        ("reply to", Box::new(|m| m.reply_to = Some(bad.into()))),
        ("subject", Box::new(|m| m.subject = "a\nb".into())),
        ("message id", Box::new(|m| m.message_id = "a\rb".into())),
        (
            "file name",
            Box::new(|m| m.files = vec![pdf("a\r\nb.pdf", 1)]),
        ),
        (
            "file type",
            Box::new(|m| {
                let mut f = csv();
                f.content_type = "text/csv\r\nX-Other: 1".into();
                m.files = vec![f];
            }),
        ),
        (
            "picture id",
            Box::new(|m| {
                let mut l = logo();
                l.content_id = "a\r\nb".into();
                m.logo = Some(l);
            }),
        ),
        (
            "picture type",
            Box::new(|m| {
                let mut l = logo();
                l.content_type = "image/png\r\n".into();
                m.logo = Some(l);
            }),
        ),
        // Not line breaks, and refused too: ids that would end the header early.
        (
            "picture id with brackets",
            Box::new(|m| {
                let mut l = logo();
                l.content_id = "a> <b".into();
                m.logo = Some(l);
            }),
        ),
        (
            "control character in a file name",
            Box::new(|m| m.files = vec![pdf("a\u{0}.pdf", 1)]),
        ),
    ];
    for (what, change) in cases {
        let mut m = Message {
            html: Some(HTML.into()),
            ..message()
        };
        change(&mut m);
        assert!(m.to_bytes().is_err(), "{what}");
        assert!(m.encoded_len().is_err(), "{what}");
    }
}

#[test]
fn what_does_not_fit_together_is_refused() {
    let alone = Message {
        logo: Some(logo()),
        ..message()
    };
    assert!(alone.to_bytes().is_err(), "a picture without HTML");
    let mut text_logo = logo();
    text_logo.content_type = "text/plain".into();
    let m = Message {
        html: Some(HTML.into()),
        logo: Some(text_logo),
        ..message()
    };
    assert!(m.to_bytes().is_err(), "a text as a picture");
    let mut program = pdf("a.exe", 1);
    program.content_type = "application/x-msdownload".into();
    let m = Message {
        files: vec![program],
        ..message()
    };
    assert!(m.to_bytes().is_err(), "a type no record holds");
}

#[test]
fn the_size_is_known_without_encoding() {
    for len in [
        0,
        1,
        2,
        3,
        56,
        57,
        58,
        113,
        114,
        115,
        1000,
        57 * 100,
        100_000,
    ] {
        let file = pdf("Rechnung f\u{fc}r M\u{e4}rz.pdf", len);
        let shapes = [
            Message {
                text: "x".repeat(len),
                ..message()
            },
            Message {
                html: Some("y".repeat(len)),
                ..message()
            },
            Message {
                html: Some(HTML.into()),
                logo: Some(Inline {
                    data: vec![7; len],
                    ..logo()
                }),
                files: vec![file.clone(), csv()],
                ..message()
            },
        ];
        for m in shapes {
            assert_eq!(
                m.encoded_len().unwrap(),
                m.to_bytes().unwrap().len(),
                "{len}"
            );
        }

        // The size with files that are not read yet is the size with them.
        let bare = Message {
            html: Some(HTML.into()),
            ..message()
        };
        let planned = Planned {
            name: &file.name,
            content_type: &file.content_type,
            len,
        };
        let full = Message {
            files: vec![file.clone()],
            ..bare.clone()
        };
        assert_eq!(
            bare.encoded_len_with(&[planned]).unwrap(),
            full.to_bytes().unwrap().len(),
            "{len}"
        );
    }
}
