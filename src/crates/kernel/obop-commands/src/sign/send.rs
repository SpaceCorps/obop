//! Sending a request: `send` keeps its old contract for a request made from a template, and
//! `send_document` is the send of a request about a Document in Documents.
//!
//! `send_document` is its own command so that connections subscribed to `sign_request.send` (a
//! DocuSeal connection) do not fire for it: a document request has nothing to hand to them.

use super::*;
use crate::Value;
use crate::blobs::Unread;
use crate::engine::Actor;
use crate::engine::access::Gate;
use crate::engine::unit::Plain;
use obop_storage::Op;
use obop_storage::blob::Owner;

pub(super) fn install(d: &Dispatcher, svc: &Arc<SignService>) {
    let s = svc.clone();
    d.around(
        "sign_request.send",
        Box::new(move |_, input, inner| {
            s.check_template_send(input)?;
            inner(input)
        }),
    );
    let s = svc.clone();
    d.around(
        "sign_request.send_document",
        Box::new(move |p, input, inner| s.send_document(p, input, inner)),
    );
    let s = svc.clone();
    d.screen(
        "sign_request.send_document",
        Box::new(move |p, input| s.screen_send(p, input)),
    );
}

/// The key under which a call of `send_document` carries the file it is about: set by the screen
/// when the call is made (the proposal of an agent stores it), compared when a person approves
/// and again when it runs. The dispatcher strips the prefix from what a client sends.
fn pinned_key() -> String {
    format!("{}_sign_hash", crate::query::ACTOR_PREFIX)
}

fn pinned(input: &Value) -> Option<&str> {
    match input {
        Value::Map(m) => match m.get(&pinned_key()) {
            Some(Value::Text(t)) => Some(t),
            _ => None,
        },
        _ => None,
    }
}

const FILE_CHANGED: &str = "sign_request: the file of the Document changed after the send was proposed; the proposal is about the earlier file, so propose the send again";

/// The person who approved an agent's proposal, when the call carries the stamp of one
/// (`stamp_approver`): the dispatcher strips these keys from what a client sends.
pub(super) fn approver_actor(input: &Value) -> Option<Actor> {
    let Value::Map(m) = input else {
        return None;
    };
    let prefix = format!("{}_approver", crate::query::ACTOR_PREFIX);
    let Some(Value::Text(id)) = m.get(&prefix) else {
        return None;
    };
    let groups = match m.get(&format!("{prefix}_groups")) {
        Some(Value::List(l)) => l
            .iter()
            .filter_map(|x| match x {
                Value::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect(),
        _ => Default::default(),
    };
    Some(Actor {
        id: id.clone(),
        admin: m.get(&format!("{prefix}_admin")) == Some(&Value::Bool(true)),
        groups,
        // The approver of a document signs as a person who holds what they hold; this actor
        // reads and does not write a model, so it holds nothing by name (D103, P2).
        direct: Default::default(),
        caller: id.clone(),
        agent: false,
        bulk_limit: None,
    })
}

impl SignService {
    /// The Document `doc_id` as `p` may see it: the caller reads Documents and the row rules of
    /// the Document let them see this one, and so does the approver when a person approved an
    /// agent's proposal. A Document that is not visible answers like one that does not exist.
    pub(super) fn visible_document(
        &self,
        p: &Principal,
        input: &Value,
        doc_id: &str,
    ) -> Result<Fields, String> {
        // The same words whether the Document does not exist or may not be seen, so that the
        // answer does not tell a stranger which ids exist.
        let miss = || {
            format!(
                "documents_document {doc_id} was not found, or you may not see it: a confidential or restricted document is visible to its owner and to documents.manager only"
            )
        };
        let models = self.models.read().unwrap();
        let def = models
            .get("documents_document")
            .map(|m| m.def.clone())
            .ok_or_else(miss)?;
        let lookup = |n: &str| models.get(n).map(|m| m.def.clone());
        let reads = Plain(&*self.store.backend);
        let load = |a: &Actor| -> Option<Fields> {
            if !a.holds(def.read_group) {
                return None;
            }
            Gate::new(&reads, &lookup, a).load(&def, doc_id).ok()
        };
        let rec = load(&Actor::of(p)).ok_or_else(miss)?;
        if let Some(approver) = approver_actor(input)
            && load(&approver).is_none()
        {
            return Err(miss());
        }
        Ok(rec)
    }

    /// The held copy or the Document's file as bytes, checked to be what its id says and a PDF
    /// of an acceptable size. `blob` is the id (the SHA-256) it must have.
    pub(super) fn checked_pdf(&self, blob: &str) -> Result<Vec<u8>, String> {
        let blobs = &self.store.blobs;
        let info = blobs
            .info(blob)?
            .ok_or_else(|| "the file is not in the store".to_string())?;
        if info.content_type != "application/pdf" {
            return Err("only a PDF can be sent for signature".into());
        }
        if info.size > MAX_PDF {
            return Err("the PDF is larger than 25 MiB".into());
        }
        crate::blobs::read_verified(&**blobs, blob, MAX_PDF).map_err(|e| match e {
            Unread::Missing => "the file is not in the store".to_string(),
            Unread::Mismatch => "the stored file does not match its hash".to_string(),
            Unread::Storage(e) => e,
        })
    }

    /// `send` keeps the contract it had: a request made from a template, with a signer address.
    /// A request about a document is sent with `send_document`.
    fn check_template_send(&self, input: &Value) -> Result<(), String> {
        let Ok(id) = id_of(input) else {
            return Ok(());
        };
        let Some(req) = self.get("sign_request", &id)? else {
            return Ok(());
        };
        let (doc, tpl, email) = (
            text(&req, "document_id"),
            text(&req, "template_id"),
            text(&req, "signer_email"),
        );
        match (doc.is_empty(), tpl.is_empty()) {
            (false, true) => Err(
                "sign_request: this request is about a document; send it with send_document".into(),
            ),
            (true, true) => Err("sign_request: a request needs a template or a document".into()),
            (_, false) if email.is_empty() => Err(
                "sign_request.signer_email is required to send a request made from a template"
                    .into(),
            ),
            _ => Ok(()),
        }
    }

    /// Before a `send_document` runs or is proposed, and again before an approved proposal is
    /// spent: the caller (and the approver, once a person approves) must see the Document, and
    /// the call is pinned to the file the Document holds now. An approval is of those bytes: a
    /// file replaced after the proposal is refused, and the plan stays for nobody to approve
    /// (docs/ISSUES.md O5, O24). A request that is not a draft about a Document is left to the
    /// handler and its wrapper, which word the refusal.
    fn screen_send(&self, p: &Principal, input: &Value) -> Result<Option<Value>, String> {
        let Ok(id) = id_of(input) else {
            return Ok(None);
        };
        let Some(req) = self.visible_record(p, "sign_request", &id)? else {
            return Ok(None);
        };
        let doc_id = text(&req, "document_id");
        if text(&req, "state") != "draft" || doc_id.is_empty() {
            return Ok(None);
        }
        let doc = self.visible_document(p, input, doc_id)?;
        let file = text(&doc, "attachment").to_string();
        match pinned(input) {
            Some(h) if h != file => Err(FILE_CHANGED.into()),
            Some(_) => Ok(None),
            None => {
                let Value::Map(mut m) = input.clone() else {
                    return Ok(None);
                };
                m.insert(pinned_key(), Value::Text(file));
                Ok(Some(Value::Map(m)))
            }
        }
    }

    fn send_document(
        &self,
        p: &Principal,
        input: &Value,
        inner: &dyn Fn(&Value) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let id = id_of(input)?;
        let Some(req) = self.visible_record(p, "sign_request", &id)? else {
            // The generated handler words the refusal.
            return inner(input);
        };
        if text(&req, "state") != "draft" {
            return inner(input);
        }
        let doc_id = text(&req, "document_id").to_string();
        if doc_id.is_empty() {
            return Err(
                "sign_request: set document_id (the PDF in Documents) before sending".into(),
            );
        }
        let doc = self.visible_document(p, input, &doc_id)?;
        let file = text(&doc, "attachment").to_string();
        if pinned(input).is_some_and(|h| h != file) {
            return Err(FILE_CHANGED.into());
        }
        if file.is_empty() {
            return Err(format!("documents_document {doc_id} has no file to sign"));
        }
        // The hash is the blob id; recompute it from the stored bytes so that a store that was
        // written behind our back cannot give us a hash of something else.
        self.checked_pdf(&file)?;
        // Hold an exact copy for this request, so that replacing the Document's file later does
        // not delete what was sent. A copy held before for another file is let go first.
        let owner = Owner {
            filename: "document.pdf".to_string(),
            ..Owner::new("sign_request", &id, "document_file")
        };
        let previous = text(&req, "document_file").to_string();
        let blobs = self.store.blobs.clone();
        if !previous.is_empty() && previous != file {
            obop_storage::fault::needed(|| blobs.detach(&previous, &owner))?;
        }
        // The copy spends nobody's upload claim: a person who uploaded the same bytes and has
        // not saved yet keeps theirs (K55 d). No uploader is named, so no claim matches.
        obop_storage::fault::needed(|| blobs.attach_by(&file, &owner, ""))?;
        let mut patch = Fields::new();
        patch.insert("document_file".into(), J::from(file.clone()));
        patch.insert("document_hash".into(), J::from(file.clone()));
        if text(&req, "sent_on").is_empty() {
            patch.insert("sent_on".into(), J::from(self.today()));
        }
        let op = Op::Patch {
            model: "sign_request".into(),
            id: id.clone(),
            patch,
            expect: vec![("state".into(), J::from("draft"))],
        };
        self.store
            .backend
            .apply_checked(&[op])
            .map_err(|e| format!("could not hold the document for sign_request {id}: {e}"))?;
        // A crash or a refusal from here on leaves a draft that carries a hash and a held copy:
        // harmless, and a retry replaces both. (A request sent with the old `send` while it has a
        // template and a Document holds neither; link creation and the door refuse such a
        // request, so nobody gets a link for it.)
        inner(input)
    }
}
