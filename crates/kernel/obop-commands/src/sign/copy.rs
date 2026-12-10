//! The signed copy of a Document (docs/SIGN.md "The signed copy"; D92 amendment of 2026-12-10,
//! PROPOSED; answers Q69 as the owner asked): once the requests about a Document are signed, a
//! person with `sign.manager` makes a link, `/signed/{document}/{token}`, that serves the file the
//! signers signed with a certificate page appended ([`super::certificate`]).
//!
//! The link follows the signing link's rules: 256 bits from the operating system, shown once,
//! only the SHA-256 of (domain, Document id, token) is kept, as the record id of `sign_copy_link`;
//! a person makes it (an agent token is refused), it ends ([`COPY_DAYS`] at most) and a person
//! revokes it (`revoked_at`). Unlike a signing link it is not used up: it may be opened again
//! until it ends, by anyone who holds it. A view is not logged; the making and the revoking are.
//!
//! What the copy lists: the requests about the Document whose held copy is the file of the link
//! (`document_hash`) and that are signed at the door (a time and a typed name). The copy can be
//! made only when no request about the Document is still waiting (`draft` or `sent`), at least one
//! is signed, and every signed one signed the same file.

use super::certificate::{self, Certificate, Signature};
use super::door::{Client, DoorError, Gone, unavailable, without_bidi};
use super::*;
use crate::Value;
use crate::blobs::Served;
use obop_storage::Op;
use sha2::{Digest, Sha256};

/// Days a copy link works, unless the caller asks for less.
pub(crate) const COPY_DAYS: i64 = 30;

/// The model of the copy links.
pub(crate) const COPY_MODEL: &str = "sign_copy_link";

const DOMAIN: &[u8] = b"obop-sign-copy-v1\0";

/// Copy links one person may make in an hour.
const MINT_PER_HOUR: u64 = 20;

/// The record id of the copy link made from `token` for the Document `doc`.
fn copy_id(doc: &str, token: &str) -> String {
    let mut h = Sha256::new();
    h.update(DOMAIN);
    h.update(doc.as_bytes());
    h.update([0u8]);
    h.update(token.as_bytes());
    token::hex(&h.finalize())
}

pub(super) fn install(d: &Dispatcher, svc: &Arc<SignService>) {
    let s = svc.clone();
    d.around(
        "sign_copy_link.create",
        Box::new(move |p, input, _| s.create_copy_link(p, input)),
    );
    let s = svc.clone();
    d.around(
        "sign_copy_link.update",
        Box::new(move |p, input, inner| s.update_copy_link(p, input, inner)),
    );
    d.around(
        "sign_copy_link.delete",
        Box::new(|p, input, inner| {
            if !is_admin(p) {
                return Err(
                    "sign_copy_link: a link is kept as a record of what was issued; revoke it instead (set revoked_at)"
                        .into(),
                );
            }
            inner(input)
        }),
    );
    d.around(
        "sign_copy_link.bulk_create",
        Box::new(|_, _, _| {
            Err("sign_copy_link: links are made one at a time by sign_copy_link.create".into())
        }),
    );
}

/// The signed requests a copy of the file `hash` of Document `doc` lists, oldest signature first.
struct Signed {
    hash: String,
    rows: Vec<(i64, Fields)>,
}

impl SignService {
    /// Whether the package has the copy model (a `sign` older than 0.3.2 does not).
    fn copies_registered(&self) -> bool {
        self.registered() && self.models.read().unwrap().contains_key(COPY_MODEL)
    }

    /// The requests about `doc` when they are all done and at least one is signed, signed on one
    /// file. The refusal says why not, in words for staff.
    fn signed_set(&self, doc: &str) -> Result<Signed, String> {
        let rows = self
            .store
            .backend
            .find("sign_request", "document_id", &J::from(doc))?;
        let mut waiting = 0usize;
        let mut hash = String::new();
        let mut signed = Vec::new();
        for (_, rec) in rows {
            if text(&rec, "document_id") != doc {
                continue;
            }
            match text(&rec, "state") {
                "draft" | "sent" => waiting += 1,
                "signed" => {
                    let h = text(&rec, "document_hash");
                    let Some(at) = instant_micros(text(&rec, "signed_at")) else {
                        return Err("sign_copy_link: a request about this document was marked signed without signing at the door, so there is no signature to show".into());
                    };
                    if h.is_empty() || text(&rec, "document_file") != h {
                        return Err("sign_copy_link: a signed request about this document holds no copy of the file".into());
                    }
                    if hash.is_empty() {
                        hash = h.to_string();
                    } else if hash != h {
                        return Err("sign_copy_link: the signed requests about this document signed different files; a copy shows one file".into());
                    }
                    signed.push((at, rec));
                }
                _ => {}
            }
        }
        if waiting > 0 {
            return Err(format!(
                "sign_copy_link: {waiting} request(s) about this document are not signed yet; a signed copy is made when none is waiting"
            ));
        }
        if signed.is_empty() {
            return Err("sign_copy_link: no request about this document is signed".into());
        }
        signed.sort_by_key(|a| a.0);
        Ok(Signed { hash, rows: signed })
    }

    fn create_copy_link(&self, p: &Principal, input: &Value) -> Result<Value, String> {
        if !p.is_person() {
            return Err(
                "sign_copy_link: a link to the signed copy is a secret; ask a person to create it"
                    .into(),
            );
        }
        if !p.allows("sign.manager") {
            return Err(
                "sign_copy_link: creating a link to the signed copy needs the sign.manager group"
                    .into(),
            );
        }
        let Value::Map(m) = input else {
            return Err("sign_copy_link: expected an object".into());
        };
        let doc = match m.get("document_id") {
            Some(Value::Text(t)) if !t.is_empty() => t.clone(),
            _ => return Err("sign_copy_link.document_id is required".into()),
        };
        for (k, v) in m {
            let blank = matches!(v, Value::Null) || *v == Value::Text(String::new());
            if !matches!(k.as_str(), "document_id" | "expires_at")
                && !(k == "id" && blank)
                && !k.starts_with(crate::query::ACTOR_PREFIX)
                && k != "_caller"
            {
                return Err(format!(
                    "sign_copy_link.{k} cannot be given: the server sets it (give document_id, and optionally expires_at)"
                ));
            }
        }
        if !token::rid_shape(&doc) {
            return Err(format!("there is no documents_document {doc}"));
        }
        if let Err(wait) = obop_storage::limit::hit(
            &*self.store.backend,
            &format!(
                "rl:sign:mint:{}",
                token::short_hash("obop-sign-mint:", &p.id)
            ),
            MINT_PER_HOUR,
            3_600_000,
        ) {
            return Err(format!(
                "sign_copy_link: too many links were made lately; try again in {wait} seconds"
            ));
        }
        self.visible_document(p, input, &doc)?;
        let set = self.signed_set(&doc)?;
        self.checked_pdf(&set.hash)?;
        let now = self.now_micros();
        let mut end = now + COPY_DAYS * MICROS_PER_DAY;
        if let Some(asked) = m.get("expires_at").filter(|v| **v != Value::Null) {
            let asked = match asked {
                Value::Text(t) => instant_micros(t),
                _ => None,
            }
            .ok_or("sign_copy_link.expires_at must be a date and time (UTC)".to_string())?;
            if asked <= now {
                return Err("sign_copy_link.expires_at must be in the future".into());
            }
            end = end.min(asked);
        }
        let tok = token::mint()?;
        let id = copy_id(&doc, &tok);
        let expires_at = micros_text(end);
        let mut f = Fields::new();
        f.insert("document_id".into(), J::from(doc.clone()));
        f.insert("document_hash".into(), J::from(set.hash.clone()));
        f.insert("expires_at".into(), J::from(expires_at.clone()));
        let id12: String = id.chars().take(12).collect();
        let ops = [
            Op::Insert {
                model: COPY_MODEL.into(),
                id: id.clone(),
                fields: f,
            },
            crate::audit::event_op(
                u64::try_from(now / MICROS_PER_SECOND).unwrap_or(0),
                &format!("documents_document:{doc}"),
                "sign_copy_link_issued",
                &p.id,
                &format!(
                    "copy link {id12}; expires {expires_at}; document {}; signatures {}",
                    set.hash.chars().take(16).collect::<String>(),
                    set.rows.len()
                ),
            ),
        ];
        self.store
            .backend
            .apply_checked(&ops)
            .map_err(|e| format!("could not make the link: {e}"))?;
        let path = format!("/signed/{doc}/{tok}");
        let link = match self.public_url() {
            Some(base) => format!("{base}{path}"),
            None => path,
        };
        Ok(Value::map([
            ("id", Value::Text(id)),
            ("document_id", Value::Text(doc)),
            ("document_hash", Value::Text(set.hash)),
            ("expires_at", Value::Text(expires_at)),
            ("link", Value::Text(link)),
        ]))
    }

    /// The only change a copy link takes from anyone but an administrator: `revoked_at`, stamped
    /// with the server's clock whatever the caller wrote, once, by a person.
    fn update_copy_link(
        &self,
        p: &Principal,
        input: &Value,
        inner: &dyn Fn(&Value) -> Result<Value, String>,
    ) -> Result<Value, String> {
        if is_admin(p) {
            return inner(input);
        }
        let Value::Map(m) = input else {
            return inner(input);
        };
        let id = id_of(input)?;
        let Some(cur) = self.visible_record(p, COPY_MODEL, &id)? else {
            return inner(input);
        };
        let mut out = m.clone();
        let mut revoking = false;
        for (k, v) in m {
            if k == "id" || k == "_caller" || k.starts_with(crate::query::ACTOR_PREFIX) {
                continue;
            }
            if k == "revoked_at" {
                let stored = text(&cur, "revoked_at");
                let empty = *v == Value::Null || *v == Value::Text(String::new());
                if empty && stored.is_empty() {
                    out.remove("revoked_at");
                    continue;
                }
                if empty {
                    return Err(
                        "sign_copy_link: a revoked link cannot be made to work again".into(),
                    );
                }
                if !stored.is_empty() {
                    if *v == Value::Text(stored.to_string()) {
                        continue;
                    }
                    return Err("sign_copy_link: the link is already revoked".into());
                }
                revoking = true;
                continue;
            }
            let same = match (cur.get(k), v) {
                (None | Some(J::Null), Value::Null) => true,
                (Some(c), v) => *c == v.to_json(),
                (None, _) => false,
            };
            if !same {
                return Err(format!(
                    "sign_copy_link.{k} cannot be changed; to stop a link, set revoked_at"
                ));
            }
            out.remove(k);
        }
        if !revoking {
            out.remove("revoked_at");
            return inner(&Value::Map(out));
        }
        if !p.is_person() {
            return Err(
                "sign_copy_link: revoking a link is a person's decision; ask a person to revoke it"
                    .into(),
            );
        }
        let now = self.now_micros();
        out.insert("revoked_at".into(), Value::Text(micros_text(now)));
        let id12: String = id.chars().take(12).collect();
        let line = crate::audit::event_op(
            u64::try_from(now / MICROS_PER_SECOND).unwrap_or(0),
            &format!("documents_document:{}", text(&cur, "document_id")),
            "sign_copy_link_revoked",
            &p.id,
            &format!("copy link {id12}"),
        );
        crate::engine::crud::update_with(COPY_MODEL, &id, vec![line], || inner(&Value::Map(out)))
    }

    /// The signed copy behind `/signed/{doc}/{tok}`: the held file with its certificate. 404 for
    /// anything that is not a link (counted like the signer door's misses), 410 for a link that is
    /// revoked or has ended, or whose Document has no signed request left on the file.
    pub fn signed_copy(&self, doc: &str, tok: &str, client: &Client) -> Result<Served, DoorError> {
        if !self.copies_registered() {
            return Err(DoorError::NotFound);
        }
        if !token::token_shape(tok) || !token::rid_shape(doc) {
            return Err(self.fail(client));
        }
        let id = copy_id(doc, tok);
        let Some(link) = self.get(COPY_MODEL, &id).map_err(unavailable)? else {
            return Err(self.fail(client));
        };
        if !token::ct_eq(text(&link, "document_id"), doc) {
            return Err(self.fail(client));
        }
        self.limit(&format!("rl:sign:view:{}", client.source()), 120, 600_000)?;
        if !text(&link, "revoked_at").is_empty() {
            return Err(DoorError::Gone(Gone::Revoked));
        }
        let now = self.now_micros();
        let end = instant_micros(text(&link, "expires_at")).unwrap_or(i64::MIN);
        if now <= 0 || now > end {
            return Err(DoorError::Gone(Gone::Expired));
        }
        let hash = text(&link, "document_hash");
        // The signatures on the link's file now: a request signed since is listed too, one that an
        // administrator moved away from `signed` is not.
        let rows = self
            .store
            .backend
            .find("sign_request", "document_id", &J::from(doc))
            .map_err(unavailable)?;
        let mut signed: Vec<(i64, String, Fields)> = rows
            .into_iter()
            .filter(|(_, r)| {
                text(r, "document_id") == doc
                    && text(r, "document_hash") == hash
                    && text(r, "document_file") == hash
                    && text(r, "state") == "signed"
            })
            .filter_map(|(rid, r)| instant_micros(text(&r, "signed_at")).map(|at| (at, rid, r)))
            .collect();
        if signed.is_empty() {
            return Err(DoorError::Gone(Gone::Closed));
        }
        signed.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        let bytes = self
            .store
            .blobs
            .read_all(hash, MAX_PDF)
            .map_err(unavailable)?
            .ok_or(DoorError::Changed)?;
        if token::sha256_hex(&bytes) != hash {
            return Err(DoorError::Changed);
        }
        let title = self
            .get("documents_document", doc)
            .map_err(unavailable)?
            .map(|d| text(&d, "title").to_string())
            .unwrap_or_default();
        let cut = |s: &str, n: usize| without_bidi(&s.chars().take(n).collect::<String>());
        let cert = Certificate {
            document_title: cut(&title, 300),
            file_hash: hash.to_string(),
            made_at: micros_text(signed.last().map_or(0, |s| s.0)),
            origin: self.public_url().unwrap_or_default(),
            signatures: signed
                .iter()
                .map(|(at, _, r)| Signature {
                    request_title: cut(text(r, "title"), 300),
                    requested_name: cut(text(r, "signer_name"), 200),
                    typed_name: cut(text(r, "signed_name"), 200),
                    signed_at: micros_text(*at),
                    consent_version: cut(text(r, "consent_version"), 60),
                })
                .collect(),
        };
        let out = certificate::append(&bytes, &cert).map_err(|e| {
            eprintln!("sign: the signed copy of {doc} could not be made: {e}");
            DoorError::Changed
        })?;
        let etag = format!("\"{}\"", token::sha256_hex(&out));
        let mut filename: String = title
            .chars()
            .filter(|c| {
                !c.is_control()
                    && !matches!(c, '"' | '/' | '\\' | ':' | '*' | '?' | '<' | '>' | '|')
            })
            .take(100)
            .collect();
        if filename.trim().is_empty() {
            filename = "document".into();
        }
        Ok(Served {
            content_type: "application/pdf".to_string(),
            bytes: out,
            etag,
            filename: format!("{} (signed).pdf", filename.trim()),
            attachment: false,
            width: None,
            height: None,
        })
    }
}
