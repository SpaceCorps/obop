//! What a file is called in a message, and how that is written into the header.

mod support;

use obop_mail_mime::{Attachment, Message, attachment_name};
use support::{message, parse};

const PDF: &str = "application/pdf";

fn name(raw: &str, content_type: &str) -> String {
    attachment_name(raw, content_type).unwrap()
}

#[test]
fn only_the_last_path_component_is_kept() {
    assert_eq!(name("report.pdf", PDF), "report.pdf");
    assert_eq!(name("C:\\Users\\ann\\report.pdf", PDF), "report.pdf");
    assert_eq!(name("../../etc/passwd", "text/plain"), "passwd.txt");
    assert_eq!(name("reports/", PDF), "file.pdf");
}

#[test]
fn what_is_not_seen_cannot_change_how_the_name_reads() {
    // Right-to-left override: would show as "invoiceexe.pdf".
    assert_eq!(name("invoice\u{202e}fdp.exe", PDF), "invoicefdp.exe.pdf");
    assert_eq!(name("a\u{200b}b\u{feff}c\u{2066}.pdf", PDF), "abc.pdf");
    assert_eq!(name("\u{3164}.pdf", PDF), "pdf.pdf");
    assert_eq!(name("\"quoted\" <x>|?*;:.csv", "text/csv"), "quoted x.csv");
    for raw in ["a\r\nBcc: x.pdf", "a\u{0}.pdf", "a\tb.pdf", "a\u{85}.pdf"] {
        assert!(attachment_name(raw, PDF).is_err(), "{raw:?}");
    }
}

#[test]
fn the_extension_fits_the_content_type() {
    assert_eq!(name("photo.JPEG", "image/jpeg"), "photo.JPEG");
    assert_eq!(name("photo.jpg", "image/jpeg"), "photo.jpg");
    assert_eq!(name("photo.png", "image/jpeg"), "photo.png.jpg");
    assert_eq!(name("invoice.pdf.exe", PDF), "invoice.pdf.exe.pdf");
    assert_eq!(name("notes", "text/plain"), "notes.txt");
    assert_eq!(name("  .report. ", PDF), "report.pdf");
    assert_eq!(name("", PDF), "file.pdf");
    assert_eq!(name("...", PDF), "file.pdf");
    assert!(attachment_name("x", "text/html").is_err());
}

#[test]
fn every_type_a_record_holds_can_be_sent() {
    for content_type in obop_media::FILE_TYPES {
        assert!(attachment_name("x", content_type).is_ok(), "{content_type}");
    }
}

#[test]
fn a_long_name_is_cut_and_keeps_its_extension() {
    let long = name(&format!("{}.pdf", "a".repeat(300)), PDF);
    assert_eq!(long, format!("{}.pdf", "a".repeat(116)));
    let wide = name(&"\u{e4}".repeat(300), PDF);
    assert_eq!(wide.chars().count(), 120);
    assert!(wide.ends_with(".pdf"));
}

/// The file name of a header written by RFC 2231 or as a quoted string.
fn decoded(disposition: &str) -> String {
    if let Some(quoted) = disposition.strip_prefix("attachment; filename=\"") {
        return quoted.strip_suffix('"').unwrap().to_string();
    }
    let mut encoded = String::new();
    let mut parts = disposition
        .strip_prefix("attachment; ")
        .unwrap()
        .split("; ");
    for (i, part) in parts.by_ref().enumerate() {
        let (key, value) = part.split_once('=').unwrap();
        assert!(
            key == "filename*" && i == 0 || key == format!("filename*{i}*"),
            "{key}"
        );
        encoded.push_str(value);
    }
    let encoded = encoded.strip_prefix("UTF-8''").unwrap().as_bytes();
    let mut bytes = Vec::new();
    let mut i = 0;
    while i < encoded.len() {
        if encoded[i] == b'%' {
            let hex = std::str::from_utf8(&encoded[i + 1..i + 3]).unwrap();
            bytes.push(u8::from_str_radix(hex, 16).unwrap());
            i += 3;
        } else {
            bytes.push(encoded[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).unwrap()
}

#[test]
fn a_name_arrives_as_it_is_whatever_its_characters() {
    let names = [
        "plain name.pdf".to_string(),
        "50% (draft) & 'final'.pdf".to_string(),
        "back=?slash.pdf".to_string(),
        "Rechnung f\u{fc}r M\u{e4}rz.pdf".to_string(),
        format!("{}.pdf", "a".repeat(80)),
        format!("{}.pdf", "\u{4fa1}\u{683c}\u{8868}".repeat(20)),
        format!("\u{1f4c4} {}.pdf", "offer ".repeat(9)),
    ];
    for raw in names {
        let m = Message {
            files: vec![Attachment {
                name: raw.clone(),
                content_type: PDF.into(),
                data: b"x".to_vec(),
            }],
            ..message()
        };
        let bytes = m.to_bytes().unwrap();
        let got = parse(&bytes);
        let header = got.parts[1].header("Content-Disposition");
        assert_eq!(decoded(header), name(&raw, PDF), "{header}");
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.split("\r\n").all(|l| l.len() <= 78), "{raw}: {text}");
    }
}
