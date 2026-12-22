//! Where uploaded files are kept (D60): reads `OBOP_BLOB_STORE` and `OBOP_BLOB_DIR` and opens the
//! store they name. The stores themselves are `obop-blob-s3`, `obop-blob-gdrive` and
//! `obop_storage::blob`.

use obop_blob_gdrive::DriveBytes;
use obop_blob_s3::{Probe, S3Bytes};
use obop_storage::Result;
use obop_storage::blob::BlobBytes;
use std::sync::Arc;

enum Remote {
    Drive(DriveBytes),
    S3(S3Bytes),
}

fn remote(store: &str) -> Result<Remote> {
    if let Some(folder) = store.strip_prefix(obop_blob_gdrive::SCHEME) {
        let cfg = obop_blob_gdrive::Config::from_env(folder)?;
        return Ok(Remote::Drive(DriveBytes::new(cfg)?));
    }
    if let Some(place) = store.strip_prefix(obop_blob_s3::SCHEME) {
        let cfg = obop_blob_s3::Config::from_env(place)?;
        return Ok(Remote::S3(S3Bytes::new(cfg)?));
    }
    Err("OBOP_BLOB_STORE must look like s3://<BUCKET> or gdrive://<FOLDER_ID>".into())
}

/// Choose where uploaded bytes go for the database at `url`, with the settings of the
/// environment: `OBOP_BLOB_STORE` (`s3://<bucket>` or `gdrive://<folder id>`) or else the rules
/// of [`obop_storage::blob::open_bytes`] with `OBOP_BLOB_DIR`. Setting both is refused, because
/// neither could be said to win.
pub fn open_configured(url: &str) -> Result<Arc<dyn BlobBytes>> {
    let dir = std::env::var("OBOP_BLOB_DIR").ok();
    let store = std::env::var("OBOP_BLOB_STORE").ok();
    open_with(url, dir.as_deref(), store.as_deref())
}

/// [`open_configured`] with the two settings given instead of read.
pub fn open_with(url: &str, dir: Option<&str>, store: Option<&str>) -> Result<Arc<dyn BlobBytes>> {
    let store = store.map(str::trim).filter(|s| !s.is_empty());
    let dir = dir.map(str::trim).filter(|s| !s.is_empty());
    let Some(store) = store else {
        return obop_storage::blob::open_bytes(url, dir);
    };
    if dir.is_some() {
        return Err(
            "OBOP_BLOB_STORE and OBOP_BLOB_DIR are both set: choose one place for uploaded files"
                .into(),
        );
    }
    Ok(match remote(store)? {
        Remote::Drive(d) => Arc::new(d),
        Remote::S3(s) => Arc::new(s),
    })
}

/// A remote store that answered, for `obop storage check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reached {
    /// The name of the folder.
    Drive(String),
    S3(Probe),
}

/// Try the remote store `OBOP_BLOB_STORE` names; `None` when the bytes stay with this server.
pub fn probe_configured() -> Result<Option<Reached>> {
    let store = std::env::var("OBOP_BLOB_STORE").unwrap_or_default();
    if store.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(match remote(store.trim())? {
        Remote::Drive(d) => Reached::Drive(d.probe()?),
        Remote::S3(s) => Reached::S3(s.probe()?),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_setting_is_validated_and_the_two_places_cannot_both_be_set() {
        assert!(open_with("memory:", None, None).is_ok());
        assert!(
            open_with("memory:", Some(" "), Some(" ")).is_ok(),
            "blank settings are unset"
        );
        for (dir, store, want) in [
            (Some("/tmp/x"), "gdrive://abc", "both set"),
            (Some("/tmp/x"), "s3://bucket", "both set"),
            (None, "https://bucket", "s3://<BUCKET> or gdrive://"),
            (None, "gdrive://bad/id", "folder id"),
            (None, "gdrive://", "folder id"),
            (None, "s3://", "name of a bucket"),
            (None, "s3://Not_A_Bucket", "name of a bucket"),
            (None, "s3://bucket/a//b", "prefix"),
        ] {
            let e = open_with("memory:", dir, Some(store)).err().unwrap();
            assert!(e.contains(want), "{store}: {e}");
        }
    }
}
