//! Images and files held by records (D60): the rules around the blob store.
//!
//! - **Upload** (`BlobService::upload`): the caller names the target field (`model.field`) and
//!   needs write access to it; the field's kind decides what is accepted and how large. Images
//!   are decoded and re-encoded (`obop-media`), files are checked against a short list. Nothing
//!   is public and nothing is attached yet: the blob waits as an upload of that principal.
//! - **Reference** (a guard on `create` and `update` of models with such fields): a blob id may be
//!   saved into a field only by the principal who uploaded it *for that field* (the claim names
//!   the `model.field`, so the size limit and the re-encoding of an image field cannot be skipped
//!   by uploading for a file field, K55), or when the principal can already read a record that
//!   holds it (the model's group, the field's group and the row rules, as in a read). A field
//!   whose group the caller does not hold cannot be set, replaced or cleared at all, as it cannot
//!   be uploaded for (K55). The `id` in the input is the caller's claim: `create` ignores it and an `update`'s
//!   says nothing about the caller's right to the record, so "this field already holds it" is no
//!   reason to accept an id. Knowing a hash is not enough, and a guessed id answers like a
//!   missing one.
//! - **Hold** (after `create`, `update`, `delete` and erasure): saving a record attaches its
//!   blobs and spends the saver's own claim only (another person who uploaded the same bytes keeps
//!   theirs, K55), replacing a value detaches the old one, deleting a record detaches all of them;
//!   a blob nobody holds is deleted (see `obop_storage::blob`).
//! - **Read** (`BlobService::get`): a signed-in user who may read a record that holds the blob:
//!   the model's read group, the field's group and, when the model has row rules (D58), the
//!   record itself (a record the caller cannot see answers like a missing blob). Agents are refused: they get ids and metadata through the generated commands and never the
//!   bytes (a dedicated `blob.read` command is not part of obop and would have to be added and
//!   granted on purpose).
//! - **Public read** (`PublicApi::public_blob`): only blobs held by a *published* record through
//!   a field the package declared public, see `public.rs`.
//! - **Send** (`BlobService::file_for_sending`): the server reads the file a record holds to send
//!   it out, with the checks of a read of that record and of the field's data class, and for an
//!   agent the settings for AI agents (D124).

use crate::agent_gate::GateSlot;
use crate::engine::Actor;
use crate::engine::Models as ModelsMap;
use crate::engine::access::Gate;
use crate::engine::unit::{Plain, Reads, Unit};
use crate::store::Store;
use crate::{Dispatcher, Guard, Principal, PrincipalKind, Value, Verdict};
use obop_media::{Limits, MediaError};
use obop_registry::{FieldKind, ModelDef};
use obop_storage::Fields;
use obop_storage::blob::{self, BlobInfo, NewBlob, Owner, THUMB_WIDTHS};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod send;
pub use send::{SendFile, SendFileError};
pub(crate) use send::{Unread, read_verified};

/// Why a blob request was refused. Each variant maps to one HTTP status in `obop-http`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobError {
    /// 400: the request is malformed (unknown field, not a blob field).
    Bad(String),
    /// 413: larger than the field allows.
    TooLarge(usize),
    /// 415: not an accepted type, or not what it says it is.
    Unsupported(String),
    /// 404: no such blob, or it is not visible to the caller (the two look the same).
    NotFound,
    /// 403: the caller may not write the target field.
    Forbidden,
    /// 429: too many uploads; the number is the seconds to wait.
    Rate(u64),
    Storage(String),
}

/// A blob ready to be sent.
#[derive(Debug, Clone)]
pub struct Served {
    pub content_type: String,
    pub bytes: Vec<u8>,
    /// Strong validator (the content hash, plus the width for a thumbnail), quoted.
    pub etag: String,
    pub filename: String,
    /// Files are downloads, images are shown.
    pub attachment: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Uploads one principal may make in ten minutes, unless the operator changes it
/// (`OBOP_BLOB_UPLOADS_PER_10_MINUTES`, see [`upload_limit_from`]).
pub const DEFAULT_UPLOADS_PER_WINDOW: usize = 40;
/// The most the operator's setting `OBOP_BLOB_UPLOADS_PER_10_MINUTES` may allow one principal in
/// ten minutes: enough for a bulk load of a few hundred files, and low enough that the count, which
/// is the only guard on the two routes that store an upload (`POST /api/blobs` and
/// `POST /api/drive/import`), still bounds what one principal can store in a window (an account is
/// two principals: the person, and the person's agent tokens together). It does not bound the
/// decodes running at once (D109 O2). It is not the ceiling of a service account's own limit
/// (10,000, `obop-auth`), which no route lets upload over HTTP; the two are chosen apart.
pub const MAX_UPLOADS_SETTING: u32 = 1_000;
/// The environment setting of the limit of every ordinary account (people and agent tokens).
pub const UPLOADS_SETTING: &str = "OBOP_BLOB_UPLOADS_PER_10_MINUTES";
const WINDOW: Duration = Duration::from_secs(600);

/// The value of `OBOP_BLOB_UPLOADS_PER_10_MINUTES`: how many uploads one principal may make in
/// ten minutes. Unset, empty or only spaces is `None` (the limit stays
/// [`DEFAULT_UPLOADS_PER_WINDOW`]); otherwise the text, with the spaces around it left out, must be
/// a whole number of 1 to [`MAX_UPLOADS_SETTING`] written with digits only, and anything else is
/// an error that names the variable, so that a typo stops the start and is never read as the
/// default. The limit stays per principal and per ten-minute window; a service account keeps the
/// limit of its own account.
pub fn upload_limit_from(raw: Option<&str>) -> Result<Option<usize>, String> {
    let Some(text) = raw.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    let number = text
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse::<u64>().ok())
        .flatten()
        .filter(|n| (1..=u64::from(MAX_UPLOADS_SETTING)).contains(n));
    number
        .map(|n| Some(n as usize))
        .ok_or_else(invalid_upload_limit)
}

fn invalid_upload_limit() -> String {
    format!("{UPLOADS_SETTING} must be a whole number from 1 to {MAX_UPLOADS_SETTING}")
}

/// [`upload_limit_from`] over the environment of this process.
pub fn upload_limit_from_env() -> Result<Option<usize>, String> {
    match std::env::var(UPLOADS_SETTING) {
        Ok(v) => upload_limit_from(Some(&v)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        // Not text: it is not a number either, and must not be read as "unset".
        Err(std::env::VarError::NotUnicode(_)) => Err(invalid_upload_limit()),
    }
}

/// A blob larger than this is never loaded whole by the HTTP layer.
const MAX_SERVE: u64 = 64 * 1024 * 1024;

pub struct BlobService {
    models: ModelsMap,
    store: Store,
    /// What the instance lets agents do (D124): asked before a file is read for one.
    agents: GateSlot,
    per_window: std::sync::atomic::AtomicUsize,
    hits: Mutex<HashMap<String, VecDeque<Instant>>>,
}

/// File name safe for storage and headers: the last path component, no control characters,
/// quotes or separators, at most 120 characters.
pub fn clean_filename(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = last
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '<' | '>' | ':' | '|' | '?' | '*' | ';'))
        .take(120)
        .collect();
    let s = s.trim().trim_start_matches('.').to_string();
    if s.is_empty() { "file".into() } else { s }
}

/// `Content-Disposition` for a download: ASCII fallback plus the RFC 5987 form.
pub fn disposition(attachment: bool, filename: &str) -> String {
    let ascii: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut enc = String::new();
    for b in filename.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            enc.push(b as char);
        } else {
            enc.push_str(&format!("%{b:02X}"));
        }
    }
    format!(
        "{}; filename=\"{}\"; filename*=UTF-8''{enc}",
        if attachment { "attachment" } else { "inline" },
        ascii.replace('"', "_")
    )
}

impl BlobService {
    pub fn new(d: &Dispatcher, store: Store) -> Arc<Self> {
        Arc::new(Self {
            models: d.models.clone(),
            store,
            agents: d.agent_gate.clone(),
            per_window: std::sync::atomic::AtomicUsize::new(DEFAULT_UPLOADS_PER_WINDOW),
            hits: Mutex::default(),
        })
    }

    /// Change how many uploads one principal may make in ten minutes: the operator's setting
    /// (`OBOP_BLOB_UPLOADS_PER_10_MINUTES`, applied once at start), tests and bulk imports.
    pub fn set_upload_limit(&self, per_ten_minutes: usize) {
        self.per_window
            .store(per_ten_minutes, std::sync::atomic::Ordering::Relaxed);
    }

    pub fn blobs(&self) -> Arc<dyn blob::Blobs> {
        self.store.blobs()
    }

    /// The store the service reads, for the anonymous door (`Dispatcher::public_blob`).
    pub(crate) fn store(&self) -> &Store {
        &self.store
    }

    fn target(&self, target: &str) -> Result<(Arc<ModelDef>, usize), BlobError> {
        let Some((model, field)) = target.split_once('.') else {
            return Err(BlobError::Bad("field must be model.field".into()));
        };
        let models = self.models.read().unwrap();
        let def = models
            .get(model)
            .map(|m| m.def.clone())
            .ok_or_else(|| BlobError::Bad(format!("no field {target}")))?;
        let idx = def
            .fields
            .iter()
            .position(|f| f.name == field && f.kind.is_blob())
            .ok_or_else(|| BlobError::Bad(format!("{target} is not an image or file field")))?;
        Ok((def, idx))
    }

    /// Count an upload of `who`. A service account brings its own limit (D102), which may be 0.
    fn rate(&self, who: &str, own: Option<usize>) -> Result<(), BlobError> {
        let now = Instant::now();
        let mut g = self.hits.lock().unwrap();
        if g.len() > 10_000 {
            g.retain(|_, q| q.back().is_some_and(|t| now.duration_since(*t) < WINDOW));
        }
        let q = g.entry(who.to_string()).or_default();
        while q.front().is_some_and(|t| now.duration_since(*t) >= WINDOW) {
            q.pop_front();
        }
        let limit =
            own.unwrap_or_else(|| self.per_window.load(std::sync::atomic::Ordering::Relaxed));
        if q.len() >= limit {
            let wait = q.front().map_or(60, |t| {
                WINDOW
                    .saturating_sub(now.duration_since(*t))
                    .as_secs()
                    .max(1)
            });
            return Err(BlobError::Rate(wait));
        }
        q.push_back(now);
        Ok(())
    }

    /// The largest body `upload` could accept for `target` (for the HTTP body limit).
    pub fn max_upload(&self, target: &str) -> usize {
        self.target(target)
            .ok()
            .and_then(|(d, i)| d.fields[i].kind.max_bytes())
            .unwrap_or(0)
    }

    /// Store an upload for `target` (`model.field`). `declared` is the client's `Content-Type`.
    pub fn upload(
        &self,
        p: &Principal,
        target: &str,
        declared: &str,
        filename: &str,
        bytes: &[u8],
    ) -> Result<BlobInfo, BlobError> {
        let (def, idx) = self.target(target)?;
        let f = &def.fields[idx];
        if !p.allows(def.write_group) || !p.allows(f.permission_group) {
            return Err(BlobError::Forbidden);
        }
        // A read-only model's files are the publisher's: an upload is a write to the model, and
        // an administrator does not hold its write group by being one (D103, P2).
        if def.ext.read_only && !p.holds_directly(def.write_group) {
            return Err(BlobError::Forbidden);
        }
        self.rate(&p.id, p.service.map(|l| l.uploads_per_10_minutes as usize))?;
        let max = f.kind.max_bytes().unwrap_or(0);
        let media_err = |e: MediaError| match e {
            MediaError::TooLarge { max } => BlobError::TooLarge(max),
            e => BlobError::Unsupported(e.to_string()),
        };
        let (content_type, out, dims) = match &f.kind {
            FieldKind::Image(_) => {
                let lim = Limits {
                    max_bytes: max,
                    ..Limits::default()
                };
                let pi = obop_media::process_image(bytes, declared, &lim).map_err(media_err)?;
                (
                    pi.content_type.to_string(),
                    pi.bytes,
                    Some((pi.width, pi.height)),
                )
            }
            _ => {
                let ct = obop_media::check_file(bytes, declared, max).map_err(media_err)?;
                let dims = obop_media::dimensions(bytes);
                (ct.to_string(), bytes.to_vec(), dims)
            }
        };
        self.store
            .blobs
            .put_for(
                &out,
                NewBlob {
                    content_type,
                    width: dims.map(|d| d.0),
                    height: dims.map(|d| d.1),
                    uploader: p.id.clone(),
                    filename: clean_filename(filename),
                },
                &format!("{}.{}", def.name, f.name),
            )
            .map_err(BlobError::Storage)
    }

    /// Whether `p` may read the bytes of a blob.
    fn may_read(&self, p: &Principal, info: &BlobInfo) -> bool {
        if p.kind == PrincipalKind::Agent {
            return false;
        }
        if info.pending.iter().any(|(by, ..)| by == &p.id) {
            return true;
        }
        let models = self.models.read().unwrap();
        let reads = Plain(&*self.store.backend);
        let actor = Actor::of(p);
        info.owners
            .iter()
            .any(|o| can_read_owner(p, &actor, &models, &reads, o))
    }

    /// The blob for a signed-in caller; `width` asks for a thumbnail.
    pub fn get(&self, p: &Principal, id: &str, width: Option<u32>) -> Result<Served, BlobError> {
        self.get_from(p, id, width, None)
    }

    /// Like `get`, downloaded from one record: `from` is its model, record id and field. Identical
    /// bytes are stored once, so the file is named as that record holds it when the caller can
    /// read that record and it holds these bytes there; otherwise as `get` names it (K55).
    pub fn get_from(
        &self,
        p: &Principal,
        id: &str,
        width: Option<u32>,
        from: Option<(&str, &str, &str)>,
    ) -> Result<Served, BlobError> {
        let info = self
            .store
            .blobs
            .info(id)
            .map_err(BlobError::Storage)?
            .ok_or(BlobError::NotFound)?;
        if !self.may_read(p, &info) {
            return Err(BlobError::NotFound);
        }
        let mut served = serve(&self.store, &info, width)?;
        served.filename = self.filename_for(p, &info, from);
        Ok(served)
    }

    /// The file name `p` is served: the one the record named by `from` gave it, else the one they
    /// gave their own upload, else the one of a record they can read. Identical bytes are stored
    /// once, so the name another person gave the same file is never shown to someone who only
    /// uploaded it too, nor on a record that holds it under another name (K55).
    fn filename_for(
        &self,
        p: &Principal,
        info: &BlobInfo,
        from: Option<(&str, &str, &str)>,
    ) -> String {
        if let Some((model, record, field)) = from {
            let models = self.models.read().unwrap();
            let reads = Plain(&*self.store.backend);
            let actor = Actor::of(p);
            if let Some(o) = info.owners.iter().find(|o| {
                o.model == model
                    && o.record == record
                    && o.field == field
                    && !o.filename.is_empty()
                    && can_read_owner(p, &actor, &models, &reads, o)
            }) {
                return o.filename.clone();
            }
        }
        let own = info
            .pending
            .iter()
            .filter(|c| c.0 == p.id)
            .map(|c| c.2.as_str())
            .find(|f| !f.is_empty());
        if let Some(f) = own {
            return f.to_string();
        }
        let models = self.models.read().unwrap();
        let reads = Plain(&*self.store.backend);
        let actor = Actor::of(p);
        info.owners
            .iter()
            .filter(|o| !o.filename.is_empty())
            .find(|o| can_read_owner(p, &actor, &models, &reads, o))
            .map_or_else(|| "file".to_string(), |o| o.filename.clone())
    }
}

/// Whether `p` may read the bytes a record holds through one field: the group of the model, the
/// group of the field and, for a model with row rules (D58), the record itself. The rules are the
/// ones of `get` on the record: invisible is the same as missing, and so is an owner entry whose
/// record is gone. A model without rules (and the instance administrator, who sees every record)
/// is decided by the groups alone, as it always was.
///
/// `models` is the guard the caller already holds; the lookup of the row rules is built from it,
/// because taking the lock again while a writer waits for it could stop the instance.
fn can_read_owner(
    p: &Principal,
    actor: &Actor,
    models: &HashMap<String, crate::ModelMeta>,
    reads: &dyn Reads,
    o: &Owner,
) -> bool {
    models.get(&o.model).is_some_and(|m| {
        p.allows(m.def.read_group)
            && m.def
                .fields
                .iter()
                .find(|f| f.name == o.field)
                .is_some_and(|f| p.allows(f.permission_group))
            && {
                let lookup = |n: &str| models.get(n).map(|m| m.def.clone());
                let gate = Gate::new(reads, &lookup, actor);
                !gate.restricts(&m.def)
                    || reads
                        .get(&o.model, &o.record)
                        .ok()
                        .flatten()
                        .is_some_and(|rec| gate.visible(&m.def, &rec))
            }
    })
}

/// Read a blob (or a cached thumbnail of it) into a response. Thumbnails are made on first use
/// from the stored, already cleaned image, with the same decoding limits, and cached.
pub(crate) fn serve(
    store: &Store,
    info: &BlobInfo,
    width: Option<u32>,
) -> Result<Served, BlobError> {
    let filename = info
        .owners
        .iter()
        .map(|o| o.filename.as_str())
        .chain(info.pending.iter().map(|p| p.2.as_str()))
        .find(|f| !f.is_empty())
        .unwrap_or("file")
        .to_string();
    let is_image = info.content_type == "image/png" || info.content_type == "image/jpeg";
    if let Some(w) = width {
        if !is_image || !THUMB_WIDTHS.contains(&w) {
            return Err(BlobError::NotFound);
        }
        // Never scale up: ask for the original when it is no wider than the request.
        if info.width.is_some_and(|ow| ow > w) {
            let variant = format!("w{w}");
            let bytes = match store.blobs.derived(&info.id, &variant) {
                Ok(Some(b)) => b,
                _ => {
                    let original = store
                        .blobs
                        .read_all(&info.id, MAX_SERVE)
                        .map_err(BlobError::Storage)?
                        .ok_or(BlobError::NotFound)?;
                    let t = obop_media::thumbnail(&original, w, &Limits::default())
                        .map_err(|e| BlobError::Unsupported(e.to_string()))?;
                    let _ = store.blobs.put_derived(&info.id, &variant, &t.bytes);
                    t.bytes
                }
            };
            return Ok(Served {
                content_type: info.content_type.clone(),
                etag: format!("\"{}-w{w}\"", info.id),
                bytes,
                filename,
                attachment: false,
                width: Some(w),
                height: info
                    .height
                    .zip(info.width)
                    .map(|(h, ow)| ((u64::from(h) * u64::from(w)) / u64::from(ow)).max(1) as u32),
            });
        }
    }
    let bytes = store
        .blobs
        .read_all(&info.id, MAX_SERVE)
        .map_err(BlobError::Storage)?
        .ok_or(BlobError::NotFound)?;
    Ok(Served {
        content_type: info.content_type.clone(),
        etag: format!("\"{}\"", info.id),
        bytes,
        filename,
        attachment: !is_image,
        width: info.width,
        height: info.height,
    })
}

// ---- validation, references and holds -------------------------------------------------------

/// The shape check of `validate`: a well-formed id of an existing blob of the right kind.
pub(crate) fn check_field_value(
    store: &Store,
    model: &str,
    name: &str,
    kind: &FieldKind,
    id: &str,
) -> Result<(), String> {
    let bad = || format!("{model}.{name} must be {}", kind.describe());
    if !blob::valid_id(id) {
        return Err(bad());
    }
    let info = store.blobs.info(id)?.ok_or_else(bad)?;
    if matches!(kind, FieldKind::Image(_))
        && !matches!(info.content_type.as_str(), "image/png" | "image/jpeg")
    {
        return Err(bad());
    }
    Ok(())
}

fn blob_fields(def: &ModelDef) -> Vec<&obop_registry::FieldDef> {
    def.fields.iter().filter(|f| f.kind.is_blob()).collect()
}

/// The guard that decides who may put which blob into a field (see the module comment). `None`
/// for a model without image or file fields.
pub(crate) fn reference_guard(def: &ModelDef, store: &Store, models: ModelsMap) -> Option<Guard> {
    if blob_fields(def).is_empty() {
        return None;
    }
    let (def, store) = (def.clone(), store.clone());
    Some(Box::new(move |p, input| {
        let actor = Actor::of(p);
        let Value::Map(m) = input else {
            return Ok(Verdict::default());
        };
        for f in blob_fields(&def) {
            let Some(Value::Text(id)) = m.get(f.name) else {
                continue;
            };
            let none = || format!("{}.{} must be {}", def.name, f.name, f.kind.describe());
            let info = blob::valid_id(id)
                .then(|| store.blobs.info(id))
                .transpose()?
                .flatten()
                .ok_or_else(none)?;
            // The caller's own upload, made for this very field (an older claim names none).
            let here = format!("{}.{}", def.name, f.name);
            let by_me = info
                .pending
                .iter()
                .any(|c| c.0 == p.id && (c.3.is_empty() || c.3 == here));
            // Not "the record named in the input already holds it": that id is the caller's
            // claim, and telling a held id from any other would confirm a guess at a file by its
            // hash. A record the caller can read holds it, or the caller uploaded it.
            let readable = || {
                let models = models.read().unwrap();
                let reads = Plain(&*store.backend);
                info.owners
                    .iter()
                    .any(|o| can_read_owner(p, &actor, &models, &reads, o))
            };
            if !(by_me || readable()) {
                return Err(none());
            }
        }
        Ok(Verdict::default())
    }))
}

/// K55 (c): the group of an image or file field gates setting, replacing and clearing it, as it
/// gates its upload, not only reading it. Run by the generated `create`, `update` and each row of
/// `bulk_create`, after the guards (a module's own refusal of a field it owns comes first).
pub(crate) fn check_write_groups(
    def: &ModelDef,
    sent: &mut dyn Iterator<Item = &String>,
    actor: &Actor,
) -> Result<(), String> {
    if actor.admin {
        return Ok(());
    }
    for k in sent {
        if let Some(f) = blob_fields(def).into_iter().find(|f| f.name == k.as_str())
            && !actor.groups.contains(f.permission_group)
        {
            return Err(format!(
                "{}.{} can be changed only by a holder of {}",
                def.name, f.name, f.permission_group
            ));
        }
    }
    Ok(())
}

fn owner_of(def: &ModelDef, record: &str, field: &str, filename: &str) -> Owner {
    Owner {
        filename: filename.to_string(),
        ..Owner::new(def.name, record, field)
    }
}

fn text_of(v: Option<&serde_json::Value>) -> Option<&str> {
    v.and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty())
}

/// A follow-up of a change that has committed and that the change needs: the record points at a
/// blob, and only a hold keeps the next `gc` from deleting the file. It is tried again while the
/// store is busy (the write is allowed although an earlier call of the request was refused: it
/// rests on what was just committed). If it still fails the request is answered 503 with
/// `"applied":"partial"` (D74), never as a success that leaves the file to be deleted.
fn follow_up(what: &str, mut step: impl FnMut() -> Result<(), String>) {
    let r = obop_storage::fault::patiently(5, std::time::Duration::from_millis(150), || {
        obop_storage::fault::allow(&mut step)
    });
    if let Err(e) = r {
        eprintln!("blobs: could not {what}: {e}");
        if obop_storage::fault::Fault::is_transient(&e) {
            obop_storage::fault::mark_partial();
        }
    }
}

/// After a record was created with blob values: hold them. The file name travels from the
/// upload of `caller` (the principal that saved the record).
pub(crate) fn hold_created(store: &Store, def: &ModelDef, id: &str, rec: &Fields, caller: &str) {
    for f in blob_fields(def) {
        if let Some(b) = text_of(rec.get(f.name)) {
            follow_up("hold a blob for a new record", || {
                let name = upload_name(store, b, caller, def.name, f.name)?;
                store
                    .blobs
                    .attach_by(b, &owner_of(def, id, f.name, &name), caller)
            });
        }
    }
}

/// The records a unit is about to insert that hold a picture the server filled itself
/// (`fill_from` on an image field). Ask before the commit, hold after it (`hold_filled`).
pub(crate) fn filled_of(
    unit: &Unit<'_>,
    def_of: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
) -> Vec<(String, String, Fields)> {
    unit.inserted_records(&|m| {
        def_of(m).is_some_and(|d| {
            blob_fields(&d)
                .iter()
                .any(|f| f.hints.as_ref().is_some_and(|h| h.fill_from.is_some()))
        })
    })
}

/// After the server's own paths created records that fill pictures (a bulk or upserted row, an
/// action's effect, a module's `create_all`): hold what they point at, or the next `gc` would
/// delete the file with the record it was copied from. The copy itself was read as the caller.
pub(crate) fn hold_filled(
    store: &Store,
    def_of: &dyn Fn(&str) -> Option<Arc<ModelDef>>,
    records: &[(String, String, Fields)],
    caller: &str,
) {
    for (model, id, rec) in records {
        if let Some(def) = def_of(model) {
            hold_created(store, &def, id, rec, caller);
        }
    }
}

/// After an update: detach what was replaced or cleared, attach what is new.
pub(crate) fn hold_updated(
    store: &Store,
    def: &ModelDef,
    id: &str,
    before: &Fields,
    after: &Fields,
    caller: &str,
) {
    for f in blob_fields(def) {
        let (old, new) = (text_of(before.get(f.name)), text_of(after.get(f.name)));
        if old == new {
            continue;
        }
        if let Some(o) = old {
            follow_up("release a replaced blob", || {
                store.blobs.detach(o, &owner_of(def, id, f.name, ""))
            });
        }
        if let Some(n) = new {
            follow_up("hold a blob for an updated record", || {
                let name = upload_name(store, n, caller, def.name, f.name)?;
                store
                    .blobs
                    .attach_by(n, &owner_of(def, id, f.name, &name), caller)
            });
        }
    }
}

/// Before a record goes away: release everything it held.
pub(crate) fn release_record(store: &Store, model: &str, id: &str) {
    follow_up("release the blobs of a deleted record", || {
        store.blobs.detach_record(model, id).map(|_| ())
    });
}

/// The name a new hold carries: the one `caller` gave their own upload for this field, else the
/// name of an earlier holder (the caller could read that record, or the guard refused the id).
fn upload_name(
    store: &Store,
    id: &str,
    caller: &str,
    model: &str,
    field: &str,
) -> Result<String, String> {
    let here = format!("{model}.{field}");
    Ok(store
        .blobs
        .info(id)?
        .and_then(|i| {
            i.pending
                .iter()
                .filter(|c| c.0 == caller && (c.3 == here || c.3.is_empty()))
                .map(|c| c.2.clone())
                .chain(i.owners.iter().map(|o| o.filename.clone()))
                .find(|f| !f.is_empty())
        })
        .unwrap_or_default())
}

impl Store {
    /// Erase the image and file values of one record (a person asked to be forgotten): the fields
    /// are cleared and the blobs are released, which deletes them when nothing else holds them.
    /// Returns how many blob fields were cleared.
    pub fn erase_blob_fields(&self, def: &ModelDef, id: &str) -> Result<usize, String> {
        let Some(rec) = self.backend.get(def.name, id)? else {
            return Ok(0);
        };
        let mut patch = Fields::new();
        for f in blob_fields(def) {
            if rec.get(f.name).is_some_and(|v| !v.is_null()) {
                patch.insert(f.name.to_string(), serde_json::Value::Null);
            }
        }
        let n = patch.len();
        if n > 0 {
            self.backend.update(def.name, id, &patch)?;
        }
        self.blobs.detach_record(def.name, id)?;
        Ok(n)
    }
}

impl Dispatcher {
    /// [`Store::erase_blob_fields`] for a registered model.
    pub fn erase_blob_fields(&self, store: &Store, model: &str, id: &str) -> Result<usize, String> {
        let def = self
            .model_def(model)
            .ok_or_else(|| format!("no model {model}"))?;
        store.erase_blob_fields(&def, id)
    }
}

#[cfg(test)]
mod tests;
