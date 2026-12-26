//! Uploaded files in the place an administrator chose (D113).
//!
//! [`Routed`] is a [`BlobBytes`] over the server's own store (the database, a directory, or what
//! `OBOP_BLOB_STORE` names) and the places connected in obop (a Google Drive, an S3 bucket). New
//! files go to the place in use; a file is found wherever it is, so changing the place never
//! makes an older file go missing; [`Routed::move_some`] brings the older ones along.
//!
//! Three rules:
//!
//! - **A failed place is an error, never another place.** An upload that the chosen place refuses
//!   fails; it does not quietly land somewhere the administrator did not choose.
//! - **Thumbnails stay with the server.** They are derived, small and read often.
//! - **[`Routed::keys`] lists the server's own store only.** The clean-up (`Blobs::gc`) deletes
//!   listed bytes that the database does not know. A copy of the database started for a test has
//!   the same places connected and knows fewer files, so listing a place would let that copy
//!   delete the files of the real instance.

use obop_storage::Result;
use obop_storage::blob::{BlobBytes, Named, id_of};
use std::io::{Cursor, Read};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

/// The places connected now, asked at every call so that a change needs no restart.
pub trait Places: Send + Sync {
    /// Where new files go; `None` is the server's own store.
    fn active(&self) -> Result<Option<Arc<dyn BlobBytes>>>;
    /// The other connected places, which may still hold files.
    fn others(&self) -> Result<Vec<Arc<dyn BlobBytes>>>;
}

/// The server's own store and the places an administrator connected.
pub struct Routed {
    own: Arc<dyn BlobBytes>,
    places: RwLock<Option<Arc<dyn Places>>>,
}

/// The name and the content type of a file.
pub type About = (String, String);

/// What one call of [`Routed::move_some`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Moved {
    pub moved: usize,
    pub left: usize,
}

/// A thumbnail: `<id>.w<width>`.
fn derived(key: &str) -> bool {
    key.contains('.')
}

fn read_all(r: Box<dyn Read + Send>) -> Result<Vec<u8>> {
    let mut r = r;
    let mut out = Vec::new();
    r.read_to_end(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

/// The bytes of `key` in `place` when they are the file its name says (the key is the SHA-256).
fn intact(place: &dyn BlobBytes, key: &str) -> Result<Option<Vec<u8>>> {
    let Some(r) = place.open(key)? else {
        return Ok(None);
    };
    let b = read_all(r)?;
    if id_of(&b) == key {
        Ok(Some(b))
    } else {
        Err(format!(
            "the stored file {} is not the one that was uploaded (it was changed where it is stored)",
            key.get(..12).unwrap_or("")
        ))
    }
}

impl Routed {
    pub fn new(own: Arc<dyn BlobBytes>) -> Self {
        Self {
            own,
            places: RwLock::new(None),
        }
    }

    /// Use the places `p` from now on.
    pub fn attach(&self, p: Arc<dyn Places>) {
        *self.places.write().unwrap_or_else(|e| e.into_inner()) = Some(p);
    }

    fn places(&self) -> Option<Arc<dyn Places>> {
        self.places
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn active(&self) -> Result<Option<Arc<dyn BlobBytes>>> {
        self.places().map_or(Ok(None), |p| p.active())
    }

    /// The connected places, the one in use first.
    fn remote(&self) -> Result<Vec<Arc<dyn BlobBytes>>> {
        let Some(p) = self.places() else {
            return Ok(vec![]);
        };
        let mut v: Vec<_> = p.active()?.into_iter().collect();
        v.extend(p.others()?);
        Ok(v)
    }

    /// Bring files that are elsewhere to the place in use, until `budget` is spent (one file at
    /// least). `about` says what a file is called and is `None` for one the database does not
    /// know, which is left alone. A file leaves its old place only after the new one gave the
    /// same bytes back.
    pub fn move_some(
        &self,
        about: &dyn Fn(&str) -> Result<Option<About>>,
        budget: Duration,
    ) -> Result<Moved> {
        let start = Instant::now();
        let active = self.active()?;
        let mut from: Vec<Arc<dyn BlobBytes>> = Vec::new();
        if active.is_some() {
            from.push(self.own.clone());
        }
        if let Some(p) = self.places() {
            from.extend(p.others()?);
        }
        let to = active.unwrap_or_else(|| self.own.clone());
        let mut out = Moved::default();
        for old in from {
            for key in old.keys()?.into_iter().filter(|k| !derived(k)) {
                let Some((name, content_type)) = about(&key)? else {
                    continue;
                };
                if out.moved > 0 && start.elapsed() >= budget {
                    out.left += 1;
                    continue;
                }
                let Some(bytes) = intact(&*old, &key)? else {
                    continue; // deleted meanwhile
                };
                if !matches!(intact(&*to, &key), Ok(Some(_))) {
                    let named = Named {
                        name: &name,
                        content_type: &content_type,
                    };
                    to.put_named(&key, &bytes, named)?;
                    if intact(&*to, &key)?.is_none() {
                        return Err("a file did not arrive in the new place; nothing was removed from the old one".into());
                    }
                }
                // Deleted while it was copied: the copy goes too.
                if about(&key)?.is_none() {
                    to.delete(&key)?;
                }
                old.delete(&key)?;
                out.moved += 1;
            }
        }
        Ok(out)
    }
}

impl BlobBytes for Routed {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<()> {
        self.put_named(key, bytes, Named::default())
    }

    fn put_named(&self, key: &str, bytes: &[u8], named: Named<'_>) -> Result<()> {
        if derived(key) {
            return self.own.put(key, bytes);
        }
        match self.active()? {
            Some(p) => p.put_named(key, bytes, named),
            None => self.own.put_named(key, bytes, named),
        }
    }

    fn open(&self, key: &str) -> Result<Option<Box<dyn Read + Send>>> {
        // The server's own store first: it is near, and a file it does not hold costs little.
        if let Some(r) = self.own.open(key)? {
            return Ok(Some(r));
        }
        if derived(key) {
            return Ok(None);
        }
        let mut failed = None;
        for p in self.remote()? {
            // People can reach a connected place, so what comes back is checked before anyone
            // sees it: a file edited there is refused, never served as the uploaded one.
            match intact(&*p, key) {
                Ok(Some(b)) => return Ok(Some(Box::new(Cursor::new(b)))),
                Ok(None) => {}
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        // "Not there" is only true when every place answered.
        failed.map_or(Ok(None), Err)
    }

    fn delete(&self, key: &str) -> Result<bool> {
        let mut any = self.own.delete(key)?;
        if derived(key) {
            return Ok(any);
        }
        let mut failed = None;
        for p in self.remote()? {
            match p.delete(key) {
                Ok(d) => any |= d,
                Err(e) => failed = failed.or(Some(e)),
            }
        }
        failed.map_or(Ok(any), Err)
    }

    fn keys(&self) -> Result<Vec<String>> {
        self.own.keys()
    }
}

#[cfg(test)]
mod tests;
