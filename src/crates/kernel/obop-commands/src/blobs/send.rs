//! The file a record holds, read to be sent out of the instance (an attachment of a message).
//!
//! This is not a download: nothing here is handed back to the caller's surface, and an agent,
//! which never gets a file's bytes, may have a file sent along when the field's data class lets
//! agents see it at all. The checks come first and in one place, and until all of them passed
//! nothing about the file is said, not even that there is one.

use super::BlobService;
use crate::engine::Actor;
use crate::engine::access::Gate;
use crate::engine::unit::{Plain, Reads as _};
use crate::{NoRules, Principal, mode_for};
use obop_storage::blob::{self, Blobs};
use obop_types::{DataClass, MaskMode};

/// A record's file, as it may be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendFile {
    /// The name the record holds the file under, else `<model>-<field>` with the extension of
    /// the content type. It is as it was uploaded: whoever writes it into a header encodes it.
    pub name: String,
    pub content_type: String,
    /// The SHA-256 of `bytes`, which is the file's id.
    pub hash: String,
    pub bytes: Vec<u8>,
}

/// Why a file is not sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendFileError {
    /// The reference is not `model/record/field` of an image or file field.
    NotAFileField,
    /// No such record, or one the caller may not read: the two look the same.
    NotFound,
    /// The data class of the field keeps its files out of a message of this caller, or the
    /// settings for AI agents keep this agent out of the record's app.
    Refused,
    /// The record holds no file in the field.
    Empty,
    /// The file is larger than the number of bytes that was asked for.
    TooLarge(u64),
    /// The record names a file that is not in the store, or the stored bytes are not it.
    Damaged,
    Storage(String),
}

impl std::fmt::Display for SendFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAFileField => {
                f.write_str("a file is named as model/record/field, of an image or file field")
            }
            Self::NotFound => f.write_str("no such record"),
            Self::Refused => f.write_str("the files of this field may not be sent"),
            Self::Empty => f.write_str("the record holds no file there"),
            Self::TooLarge(max) => write!(f, "the file is larger than {max} bytes"),
            Self::Damaged => f.write_str("the stored file is missing or does not match its hash"),
            Self::Storage(e) => write!(f, "the file could not be read: {e}"),
        }
    }
}

impl std::error::Error for SendFileError {}

/// Why [`read_verified`] gave nothing.
#[derive(Debug)]
pub(crate) enum Unread {
    Missing,
    Mismatch,
    Storage(String),
}

/// The bytes of blob `id`, only if they are the bytes the id names.
pub(crate) fn read_verified(blobs: &dyn Blobs, id: &str, max: u64) -> Result<Vec<u8>, Unread> {
    let bytes = blobs
        .read_all(id, max)
        .map_err(Unread::Storage)?
        .ok_or(Unread::Missing)?;
    if blob::id_of(&bytes) != id {
        return Err(Unread::Mismatch);
    }
    Ok(bytes)
}

/// `model/record/field`; a record id may hold a `/` itself.
fn parts(file: &str) -> Option<(&str, &str, &str)> {
    let (model, rest) = file.split_once('/')?;
    let (record, field) = rest.rsplit_once('/')?;
    (![model, record, field].contains(&"")).then_some((model, record, field))
}

fn extension(content_type: &str) -> &'static str {
    match content_type {
        "application/pdf" => "pdf",
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "text/plain" => "txt",
        "text/csv" => "csv",
        "application/zip" => "zip",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => "docx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => "xlsx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => "pptx",
        "application/vnd.oasis.opendocument.text" => "odt",
        "application/vnd.oasis.opendocument.spreadsheet" => "ods",
        "application/vnd.oasis.opendocument.presentation" => "odp",
        _ => "bin",
    }
}

impl BlobService {
    /// The file in `file` (`model/record/field`), of at most `max` bytes, for `p` to send.
    ///
    /// In this order: for an agent, the settings for AI agents let it read in the model's app
    /// (D124); `p` holds the read group of the model and the group of the field, and sees the
    /// record under the model's row rules; then the data class of the field lets a message of
    /// `p` carry it (`secret` never, and for an agent no sensitive class either, which no
    /// approval lifts since an approved call runs as the agent). Only then is the file looked at,
    /// and its bytes are refused unless their hash is the one the record names.
    pub fn file_for_sending(
        &self,
        p: &Principal,
        file: &str,
        max: u64,
    ) -> Result<SendFile, SendFileError> {
        let (model, record, field) = parts(file).ok_or(SendFileError::NotAFileField)?;
        let hash = self.held_by(p, model, record, field)?;
        let info = self
            .store
            .blobs
            .info(&hash)
            .map_err(SendFileError::Storage)?
            .ok_or(SendFileError::Damaged)?;
        if info.size > max {
            return Err(SendFileError::TooLarge(max));
        }
        let bytes = read_verified(&*self.store.blobs, &hash, max).map_err(|e| match e {
            Unread::Missing | Unread::Mismatch => SendFileError::Damaged,
            Unread::Storage(e) => SendFileError::Storage(e),
        })?;
        // Only this record's name: the same bytes may be another record's file under a name
        // that is not this caller's to send.
        let name = info
            .owners
            .iter()
            .find(|o| o.model == model && o.record == record && o.field == field)
            .map(|o| o.filename.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("{model}-{field}.{}", extension(&info.content_type)));
        Ok(SendFile {
            name,
            content_type: info.content_type,
            hash,
            bytes,
        })
    }

    /// The id of the file a record holds, once `p` may have it sent.
    fn held_by(
        &self,
        p: &Principal,
        model: &str,
        record: &str,
        field: &str,
    ) -> Result<String, SendFileError> {
        let (def, module) = self
            .models
            .read()
            .unwrap()
            .get(model)
            .map(|m| (m.def.clone(), m.module.clone()))
            .ok_or(SendFileError::NotAFileField)?;
        // Asked before the record is looked at, and with no lock held: the gate reads the store.
        self.agents.may_read(p, &module).map_err(|no| match no {
            NoRules::Refused(_) => SendFileError::Refused,
            NoRules::Unread(why) => SendFileError::Storage(why),
        })?;
        let f = def
            .fields
            .iter()
            .find(|f| f.name == field && f.kind.is_blob())
            .ok_or(SendFileError::NotAFileField)?;
        if !p.allows(def.read_group) || !p.allows(f.permission_group) {
            return Err(SendFileError::NotFound);
        }
        let reads = Plain(&*self.store.backend);
        let actor = Actor::of(p);
        let models = self.models.read().unwrap();
        let lookup = |n: &str| models.get(n).map(|m| m.def.clone());
        let gate = Gate::new(&reads, &lookup, &actor);
        let rec = reads
            .get(model, record)
            .map_err(|_| SendFileError::Storage("the record could not be read".into()))?
            .filter(|rec| gate.visible(&def, rec))
            .ok_or(SendFileError::NotFound)?;
        // A field without a class is treated as `secret`, as everywhere.
        let class = f.class.unwrap_or(DataClass::Secret);
        if mode_for(p.kind, class, f.personal_data) == MaskMode::Deny {
            return Err(SendFileError::Refused);
        }
        let hash = super::text_of(rec.get(f.name)).ok_or(SendFileError::Empty)?;
        if !blob::valid_id(hash) {
            return Err(SendFileError::Damaged);
        }
        Ok(hash.to_string())
    }
}
