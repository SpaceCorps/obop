//! The signature certificate of a signed copy (docs/SIGN.md "The signed copy"): the held PDF,
//! byte for byte, followed by an incremental update (ISO 32000-1, 7.5.6) that adds one or more
//! pages listing the signatures. The first `original.len()` bytes of the result are the file that
//! was signed, unchanged, so anyone can cut them off and check them against the SHA-256 the page
//! prints; a PDF reader shows the original pages and then the certificate.
//!
//! The page uses the standard Helvetica fonts with WinAnsiEncoding, so no font is embedded. A
//! character that encoding cannot show (Cyrillic, Greek, CJK, ...) is printed as `?`, and the page
//! then says so: the records in obop keep the exact text.

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, IncrementalDocument, Object, Stream, StringFormat};

/// One signed request, as the certificate lists it. Every text is the stored value. The address
/// and the browser of the signature are left out on purpose: the copy goes to whoever holds its
/// link, and those stay in the records (docs/SIGN.md "The signed copy").
#[derive(Debug, Clone, Default)]
pub struct Signature {
    pub request_title: String,
    pub requested_name: String,
    pub typed_name: String,
    /// The canonical UTC instant of the signature (`signed_at`).
    pub signed_at: String,
    pub consent_version: String,
}

/// What the certificate says about the file and when it was made.
#[derive(Debug, Clone, Default)]
pub struct Certificate {
    pub document_title: String,
    /// The SHA-256 of the signed file (hex), the hash every signature was made on.
    pub file_hash: String,
    /// The canonical UTC instant of the last signature listed: the certificate states the records
    /// as they stood then, so the same signatures always give the same bytes.
    pub made_at: String,
    /// The public address of the instance, or empty.
    pub origin: String,
    pub signatures: Vec<Signature>,
}

const PAGE_W: f32 = 595.28;
const PAGE_H: f32 = 841.89;
const MARGIN: f32 = 56.0;

#[derive(Clone, Copy, PartialEq)]
enum Face {
    Regular,
    Bold,
}

struct Line {
    face: Face,
    size: f32,
    text: Vec<u8>,
    /// Extra space above the line, in points.
    gap: f32,
}

/// `original` with the certificate appended. Refused for a file lopdf cannot read, for an
/// encrypted file, and for a file without a page tree.
pub fn append(original: &[u8], cert: &Certificate) -> Result<Vec<u8>, String> {
    let mut inc: IncrementalDocument = original
        .try_into()
        .map_err(|e| format!("the signed file could not be read as a PDF: {e}"))?;
    if inc.get_prev_documents().is_encrypted() {
        return Err(
            "the signed file is encrypted; a copy with a certificate cannot be made".into(),
        );
    }
    let pages_id = inc
        .get_prev_documents()
        .catalog()
        .and_then(|c| c.get(b"Pages"))
        .and_then(Object::as_reference)
        .map_err(|_| "the signed file has no page tree".to_string())?;

    let mut lossy = false;
    let lines = layout(cert, &mut lossy);
    let pages = paginate(&lines);

    let doc = &mut inc.new_document;
    let font = |doc: &mut lopdf::Document, base: &str| {
        let mut d = Dictionary::new();
        d.set("Type", Object::Name(b"Font".to_vec()));
        d.set("Subtype", Object::Name(b"Type1".to_vec()));
        d.set("BaseFont", Object::Name(base.as_bytes().to_vec()));
        d.set("Encoding", Object::Name(b"WinAnsiEncoding".to_vec()));
        doc.add_object(Object::Dictionary(d))
    };
    let regular = font(doc, "Helvetica");
    let bold = font(doc, "Helvetica-Bold");
    let mut fonts = Dictionary::new();
    fonts.set("F1", Object::Reference(regular));
    fonts.set("F2", Object::Reference(bold));
    let mut resources = Dictionary::new();
    resources.set("Font", Object::Dictionary(fonts));
    let resources = doc.add_object(Object::Dictionary(resources));

    let mut kids = Vec::new();
    for page in &pages {
        let content = Content {
            operations: page_operations(page),
        };
        let bytes = content
            .encode()
            .map_err(|e| format!("the certificate page could not be written: {e}"))?;
        let stream = doc.add_object(Object::Stream(Stream::new(Dictionary::new(), bytes)));
        let mut p = Dictionary::new();
        p.set("Type", Object::Name(b"Page".to_vec()));
        p.set("Parent", Object::Reference(pages_id));
        p.set(
            "MediaBox",
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Real(PAGE_W),
                Object::Real(PAGE_H),
            ]),
        );
        p.set("Resources", Object::Reference(resources));
        p.set("Contents", Object::Reference(stream));
        kids.push(doc.add_object(Object::Dictionary(p)));
    }

    inc.opt_clone_object_to_new_document(pages_id)
        .map_err(|_| "the signed file's page tree could not be read".to_string())?;
    let root = inc
        .new_document
        .get_dictionary_mut(pages_id)
        .map_err(|_| "the signed file's page tree is not a dictionary".to_string())?;
    let count = root.get(b"Count").and_then(Object::as_i64).unwrap_or(0);
    let mut list = match root.get(b"Kids") {
        Ok(Object::Array(a)) => a.clone(),
        _ => return Err("the signed file's page tree has no list of pages".into()),
    };
    list.extend(kids.iter().map(|id| Object::Reference(*id)));
    root.set("Kids", Object::Array(list));
    root.set(
        "Count",
        Object::Integer(count + i64::try_from(kids.len()).unwrap_or(0)),
    );

    let mut out = Vec::with_capacity(original.len() + 8 * 1024);
    inc.save_to(&mut out)
        .map_err(|e| format!("the signed copy could not be written: {e}"))?;
    if !out.starts_with(original) {
        return Err("the signed copy does not start with the signed file".into());
    }
    Ok(out)
}

/// The lines of the certificate, top to bottom.
fn layout(c: &Certificate, lossy: &mut bool) -> Vec<Line> {
    let mut out = Vec::new();
    let mut push = |face: Face, size: f32, gap: f32, text: &str, lossy: &mut bool| {
        for (i, piece) in wrap(text, size).into_iter().enumerate() {
            out.push(Line {
                face,
                size,
                text: win_ansi(&piece, lossy),
                gap: if i == 0 { gap } else { 0.0 },
            });
        }
    };
    push(Face::Bold, 18.0, 0.0, "Signature certificate", lossy);
    push(
        Face::Regular,
        9.0,
        4.0,
        "The signing service added this page to the signed file. It is not part of what was signed.",
        lossy,
    );
    push(Face::Bold, 11.0, 16.0, "Document", lossy);
    push(Face::Regular, 10.0, 2.0, &c.document_title, lossy);
    push(Face::Bold, 11.0, 12.0, "Signed file", lossy);
    push(
        Face::Regular,
        10.0,
        2.0,
        &format!("SHA-256 {}", c.file_hash),
        lossy,
    );
    push(
        Face::Regular,
        9.0,
        2.0,
        "Every signature below was made on this exact file. The pages before this certificate are that file, unchanged: its bytes are the beginning of this PDF, up to the point where the certificate was appended.",
        lossy,
    );
    let n = c.signatures.len();
    for (i, s) in c.signatures.iter().enumerate() {
        push(
            Face::Bold,
            11.0,
            16.0,
            &format!("Signature {} of {n}: {}", i + 1, s.request_title),
            lossy,
        );
        let rows = [
            ("Requested signer", s.requested_name.as_str()),
            ("Typed name", s.typed_name.as_str()),
            (
                "Signed at",
                &format!("{} (UTC, the server's clock)", s.signed_at),
            ),
            ("Consent wording", s.consent_version.as_str()),
        ];
        for (k, v) in rows {
            let v = if v.is_empty() { "-" } else { v };
            push(Face::Regular, 10.0, 2.0, &format!("{k}: {v}"), lossy);
        }
    }
    push(
        Face::Regular,
        9.0,
        18.0,
        "These are simple electronic signatures. Each signer opened a personal link, read the file, typed a name and agreed. The link was the only authentication: this page records what was done with each link, not who the person was. The time is the server's clock. The address and the browser of each signature are kept in the records of the signing service, not on this page.",
        lossy,
    );
    let made = if c.origin.is_empty() {
        format!("The signatures recorded up to {} (UTC).", c.made_at)
    } else {
        format!(
            "The signatures recorded at {} up to {} (UTC).",
            c.origin, c.made_at
        )
    };
    push(Face::Regular, 9.0, 4.0, &made, lossy);
    if *lossy {
        push(
            Face::Regular,
            9.0,
            4.0,
            "Characters this page cannot show are printed as ?; the records of the signing service hold the exact text.",
            &mut false,
        );
    }
    out
}

/// The lines split over pages, each page's lines with their baseline.
fn paginate(lines: &[Line]) -> Vec<Vec<(&Line, f32)>> {
    let mut pages = vec![Vec::new()];
    let mut y = PAGE_H - MARGIN;
    for line in lines {
        let step = line.gap + line.size * 1.3;
        if y - step < MARGIN && !pages.last().is_some_and(Vec::is_empty) {
            pages.push(Vec::new());
            y = PAGE_H - MARGIN;
            y -= line.size * 1.3;
        } else {
            y -= step;
        }
        pages.last_mut().expect("one page").push((line, y));
    }
    pages
}

fn page_operations(page: &[(&Line, f32)]) -> Vec<Operation> {
    let mut ops = Vec::new();
    for (line, y) in page {
        let font = match line.face {
            Face::Regular => "F1",
            Face::Bold => "F2",
        };
        ops.push(Operation::new("BT", vec![]));
        ops.push(Operation::new(
            "Tf",
            vec![
                Object::Name(font.as_bytes().to_vec()),
                Object::Real(line.size),
            ],
        ));
        ops.push(Operation::new(
            "Td",
            vec![Object::Real(MARGIN), Object::Real(*y)],
        ));
        ops.push(Operation::new(
            "Tj",
            vec![Object::String(line.text.clone(), StringFormat::Literal)],
        ));
        ops.push(Operation::new("ET", vec![]));
    }
    ops
}

/// `text` broken into lines that fit the width of the page at `size` points, at spaces where it
/// can and inside a word (a hash, a browser string) where it must. The width of a character is
/// estimated generously, so a line never runs off the page.
fn wrap(text: &str, size: f32) -> Vec<String> {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let max = (((PAGE_W - 2.0 * MARGIN) / (size * 0.56)) as usize).max(10);
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in text.split(' ') {
        let mut word = word.to_string();
        loop {
            let used = cur.chars().count();
            let need = word.chars().count() + usize::from(used > 0);
            if used + need <= max {
                if used > 0 {
                    cur.push(' ');
                }
                cur.push_str(&word);
                break;
            }
            if used > 0 {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            // A word longer than a line.
            let head: String = word.chars().take(max).collect();
            word = word.chars().skip(max).collect();
            out.push(head);
            if word.is_empty() {
                break;
            }
        }
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

/// `text` in WinAnsiEncoding (Windows-1252). A character it has no code for becomes `?`, and
/// `lossy` is set.
fn win_ansi(text: &str, lossy: &mut bool) -> Vec<u8> {
    text.chars()
        .map(|c| {
            let code = u32::from(c);
            let b = match code {
                0x20..=0x7e | 0xa0..=0xff => u8::try_from(code).ok(),
                _ => match c {
                    '€' => Some(0x80),
                    '‚' => Some(0x82),
                    'ƒ' => Some(0x83),
                    '„' => Some(0x84),
                    '…' => Some(0x85),
                    '†' => Some(0x86),
                    '‡' => Some(0x87),
                    'ˆ' => Some(0x88),
                    '‰' => Some(0x89),
                    'Š' => Some(0x8a),
                    '‹' => Some(0x8b),
                    'Œ' => Some(0x8c),
                    'Ž' => Some(0x8e),
                    '‘' => Some(0x91),
                    '’' => Some(0x92),
                    '“' => Some(0x93),
                    '”' => Some(0x94),
                    '•' => Some(0x95),
                    '–' => Some(0x96),
                    '—' => Some(0x97),
                    '˜' => Some(0x98),
                    '™' => Some(0x99),
                    'š' => Some(0x9a),
                    '›' => Some(0x9b),
                    'œ' => Some(0x9c),
                    'ž' => Some(0x9e),
                    'Ÿ' => Some(0x9f),
                    _ => None,
                },
            };
            b.unwrap_or_else(|| {
                *lossy = true;
                b'?'
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-page PDF with a classic cross-reference table, written by hand.
    fn tiny_pdf() -> Vec<u8> {
        let mut doc = lopdf::Document::with_version("1.7");
        let pages_id = doc.new_object_id();
        let content = doc.add_object(Stream::new(
            Dictionary::new(),
            b"BT /F1 12 Tf 72 720 Td (Agreement) Tj ET".to_vec(),
        ));
        let mut font = Dictionary::new();
        font.set("Type", Object::Name(b"Font".to_vec()));
        font.set("Subtype", Object::Name(b"Type1".to_vec()));
        font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
        let font = doc.add_object(font);
        let mut fonts = Dictionary::new();
        fonts.set("F1", Object::Reference(font));
        let mut res = Dictionary::new();
        res.set("Font", Object::Dictionary(fonts));
        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", Object::Reference(pages_id));
        page.set("Contents", Object::Reference(content));
        page.set("Resources", Object::Dictionary(res));
        page.set(
            "MediaBox",
            Object::Array(vec![0.into(), 0.into(), 612.into(), 792.into()]),
        );
        let page = doc.add_object(page);
        let mut pages = Dictionary::new();
        pages.set("Type", Object::Name(b"Pages".to_vec()));
        pages.set("Kids", Object::Array(vec![Object::Reference(page)]));
        pages.set("Count", Object::Integer(1));
        doc.objects.insert(pages_id, Object::Dictionary(pages));
        let mut cat = Dictionary::new();
        cat.set("Type", Object::Name(b"Catalog".to_vec()));
        cat.set("Pages", Object::Reference(pages_id));
        let cat = doc.add_object(cat);
        doc.trailer.set("Root", Object::Reference(cat));
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    fn cert(n: usize) -> Certificate {
        Certificate {
            document_title: "Publishing agreement (BadBetsLeague)".into(),
            file_hash: "c17649182315f0297264b0be16b5c5eb7d17de636c6c833b7279e28d910a1c0f".into(),
            made_at: "2026-12-10T12:00:00.000000Z".into(),
            origin: "https://example.test".into(),
            signatures: (0..n)
                .map(|i| Signature {
                    request_title: format!("Request {i} (company signature)"),
                    requested_name: "Mikael Rinne".into(),
                    typed_name: "Mikael Rinne".into(),
                    signed_at: "2026-12-10T11:47:47.281474Z".into(),
                    consent_version: "v1-draft/en/a05c68c3".into(),
                })
                .collect(),
        }
    }

    #[test]
    fn the_copy_starts_with_the_signed_file_and_adds_a_page() {
        let original = tiny_pdf();
        let out = append(&original, &cert(2)).unwrap();
        assert!(out.starts_with(&original), "the signed bytes are a prefix");
        assert!(out.len() > original.len());
        let doc = lopdf::Document::load_mem(&out).unwrap();
        assert_eq!(doc.get_pages().len(), 2);
        let text = doc.extract_text(&[2]).unwrap();
        assert!(text.contains("Signature certificate"), "{text}");
        assert!(text.contains("Mikael Rinne"), "{text}");
        assert!(text.contains("c17649182315f029"), "{text}");
        // The original page is still the first one.
        assert!(doc.extract_text(&[1]).unwrap().contains("Agreement"));
    }

    #[test]
    fn many_signatures_flow_onto_more_pages() {
        let original = tiny_pdf();
        let out = append(&original, &cert(12)).unwrap();
        let doc = lopdf::Document::load_mem(&out).unwrap();
        assert!(doc.get_pages().len() >= 3, "{}", doc.get_pages().len());
        let last = u32::try_from(doc.get_pages().len()).unwrap();
        assert!(
            doc.extract_text(&[last])
                .unwrap()
                .contains("simple electronic")
        );
    }

    #[test]
    fn a_name_outside_win_ansi_is_marked_and_said() {
        let mut lossy = false;
        assert_eq!(win_ansi("Õun – ok", &mut lossy), b"\xd5un \x96 ok".to_vec());
        assert!(!lossy);
        assert_eq!(win_ansi("Никита", &mut lossy), b"??????".to_vec());
        assert!(lossy);
        let mut c = cert(1);
        c.signatures[0].typed_name = "Никита".into();
        let out = append(&tiny_pdf(), &c).unwrap();
        let doc = lopdf::Document::load_mem(&out).unwrap();
        assert!(
            doc.extract_text(&[2])
                .unwrap()
                .contains("cannot show are printed as ?")
        );
    }

    #[test]
    fn text_that_is_not_a_pdf_is_refused() {
        assert!(append(b"not a pdf", &cert(1)).is_err());
    }

    #[test]
    fn long_words_and_lines_wrap_inside_the_page() {
        let lines = wrap(&"x".repeat(300), 10.0);
        assert!(lines.len() > 3);
        assert!(lines.iter().all(|l| l.chars().count() <= 87));
        assert_eq!(wrap("", 10.0), vec![String::new()]);
    }
}
