//! The store streams a single snapshot in insertion order. Spool each model under a
//! throwaway key so we can write ordinary TAR files in one pass without a plaintext
//! file on the server or nested database calls inside the snapshot transaction.
use super::{CHUNK, KeyRing, Store, now, snapshot::Schema};
use obop_keys::stream::{self, OpenReader, SealWriter};
use obop_storage::Backend;
use serde_json::{Value as J, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::PathBuf;

pub(super) const FORMAT: &str = "obop.business.v1";

struct Spool {
    dir: PathBuf,
    writers: BTreeMap<String, Part>,
}

struct Part {
    key: [u8; 32],
    prefix: [u8; 7],
    count: u64,
    writer: SealWriter<File>,
}

impl Spool {
    fn open() -> io::Result<Self> {
        let dir = std::env::temp_dir().join(format!(
            "obop-business-{}",
            obop_keys::hex(&obop_keys::random::<16>())
        ));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir)?;
        Ok(Self {
            dir,
            writers: BTreeMap::new(),
        })
    }

    fn append(&mut self, path: String, data: &[u8]) -> io::Result<()> {
        use std::collections::btree_map::Entry;
        let next = self.writers.len();
        let writer = match self.writers.entry(path) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let file = File::options()
                    .create_new(true)
                    .read(true)
                    .write(true)
                    .open(self.dir.join(next.to_string()))?;
                let key = obop_keys::random();
                let prefix = obop_keys::random();
                let writer =
                    SealWriter::new(file, e.key().as_bytes(), &key, prefix, stream::CHUNK)?;
                e.insert(Part {
                    key,
                    prefix,
                    count: 0,
                    writer,
                })
            }
        };
        writer.count += 1;
        writer.writer.write_all(data)
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        self.writers.clear();
        // Only files created under our random private directory. Never follow links.
        if let Ok(files) = std::fs::read_dir(&self.dir) {
            for file in files.flatten() {
                if file
                    .file_name()
                    .to_string_lossy()
                    .bytes()
                    .all(|b| b.is_ascii_digit())
                {
                    let _ = std::fs::remove_file(file.path());
                }
            }
        }
        let _ = std::fs::remove_dir(&self.dir);
    }
}

pub(super) struct Info {
    pub chunks: u64,
    pub bytes: u64,
    pub sha256: String,
}

struct Parts<'a> {
    db: &'a dyn Backend,
    ring: &'a KeyRing,
    id: &'a str,
    expires: u64,
    index: u64,
    data: Vec<u8>,
    sha: Sha256,
    bytes: u64,
}

impl Write for Parts<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = buf.len().min(CHUNK - self.data.len());
        self.data.extend_from_slice(&buf[..n]);
        self.sha.update(&buf[..n]);
        self.bytes += n as u64;
        if self.data.len() == CHUNK {
            self.flush()?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.data.is_empty() {
            return Ok(());
        }
        let key = format!("business_export:{}:{}", self.id, self.index);
        let ttl = self
            .expires
            .checked_sub(now())
            .filter(|s| *s > 0)
            .ok_or_else(|| io::Error::other("export expired"))?;
        let sealed = self.ring.seal(&key, &self.data).map_err(io::Error::other)?;
        self.db
            .kv_put(&key, &sealed, Some(ttl * 1000))
            .map_err(io::Error::other)?;
        self.data.clear();
        self.index += 1;
        Ok(())
    }
}

struct Hashing<R>(R, Sha256);
impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.update(&buf[..n]);
        Ok(n)
    }
}

fn append(
    writer: &mut tar::Builder<Parts<'_>>,
    path: &str,
    size: u64,
    source: impl Read,
) -> io::Result<String> {
    let mut h = tar::Header::new_gnu();
    h.set_mode(0o600);
    h.set_size(size);
    h.set_cksum();
    let mut reader = Hashing(source, Sha256::new());
    writer.append_data(&mut h, path, &mut reader)?;
    Ok(obop_keys::hex(&reader.1.finalize()))
}

pub(super) fn create(
    store: &Store,
    ring: &KeyRing,
    schema: &Schema,
    id: &str,
    expires: u64,
) -> io::Result<Info> {
    let db = store.backend();
    let mut files = BTreeSet::new();
    let mut spool = Spool::open()?;
    db.export(128, &mut |rows| {
        for (model, key, rec) in rows {
            if let Some((path, data)) = schema.project(model, key, rec, &mut files)? {
                spool.append(path, &data).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    })
    .map_err(io::Error::other)?;
    let mut tar = tar::Builder::new(Parts {
        db: db.as_ref(),
        ring,
        id,
        expires,
        index: 0,
        data: Vec::with_capacity(CHUNK),
        sha: Sha256::new(),
        bytes: 0,
    });
    let mut digests = BTreeMap::new();
    let mut counts = BTreeMap::new();
    for (name, part) in std::mem::take(&mut spool.writers) {
        let (mut file, report) = part.writer.finish()?;
        file.rewind()?;
        let header = stream::read_header(&mut file)?;
        let reader = OpenReader::new(file, &header, &part.key, part.prefix, stream::CHUNK)?;
        let digest = append(&mut tar, &name, report.plain_bytes, reader)?;
        if let Some(model) = name
            .strip_prefix("records/")
            .and_then(|n| n.strip_suffix(".ndjson"))
        {
            counts.insert(model.to_string(), part.count);
        }
        digests.insert(name, digest);
    }
    let blobs = store.blobs();
    let mut attachments = Vec::new();
    for key in files {
        let missing = || io::Error::other("missing file");
        let info = blobs
            .info(&key)
            .map_err(io::Error::other)?
            .ok_or_else(missing)?;
        let reader = blobs
            .read(&key)
            .map_err(io::Error::other)?
            .ok_or_else(missing)?;
        let name = format!("attachments/{key}");
        let digest = append(&mut tar, &name, info.size, reader)?;
        if digest != key {
            return Err(io::Error::other("file digest mismatch"));
        }
        digests.insert(name, digest);
        attachments.push(json!({"sha256":key,"type":info.content_type,"bytes":info.size,"filename":info.filename()}));
    }
    for (name, value) in [
        ("schema.json", &schema.json),
        ("openapi.json", &schema.openapi),
        ("attachments.json", &J::Array(attachments)),
    ] {
        let bytes = value.to_string();
        let digest = append(&mut tar, name, bytes.len() as u64, bytes.as_bytes())?;
        digests.insert(name.into(), digest);
    }
    let manifest=json!({"format":FORMAT,"core":obop_types::CORE_VERSION,"modules":schema.modules,"counts":counts,"sha256":digests}).to_string();
    append(
        &mut tar,
        "manifest.json",
        manifest.len() as u64,
        manifest.as_bytes(),
    )?;
    let mut parts = tar.into_inner()?;
    parts.flush()?;
    Ok(Info {
        bytes: parts.bytes,
        chunks: parts.index,
        sha256: obop_keys::hex(&parts.sha.finalize()),
    })
}

/// Verify without extracting, opening paths from the archive, or loading attachments in memory.
pub(super) fn verify(source: impl Read) -> io::Result<()> {
    let invalid = || io::Error::other("invalid business archive or digest mismatch");
    let mut actual = BTreeMap::new();
    let mut manifest = J::Null;
    let mut tar = tar::Archive::new(source);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.to_str().ok_or_else(invalid)?.to_owned();
        if !entry.header().entry_type().is_file()
            || path
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == ".." || p.contains(['\\', ':']))
            || !manifest.is_null()
            || actual.contains_key(&path)
        {
            return Err(invalid());
        }
        if path == "manifest.json" {
            if entry.size() > 64 * 1024 * 1024 {
                return Err(invalid());
            }
            manifest = serde_json::from_reader(entry)?;
            if manifest["format"] != FORMAT {
                return Err(invalid());
            }
        } else {
            let mut reader = Hashing(&mut entry, Sha256::new());
            io::copy(&mut reader, &mut io::sink())?;
            let digest = obop_keys::hex(&reader.1.finalize());
            if let Some(key) = path.strip_prefix("attachments/")
                && digest != key
            {
                return Err(invalid());
            }
            actual.insert(path, digest);
        }
    }
    // The writer terminates the TAR with two zero blocks. The entry iterator
    // consumed the first one. Reject a truncated archive or an appended payload.
    let mut source = tar.into_inner();
    let mut end = [0u8; 512];
    source.read_exact(&mut end)?;
    if end != [0u8; 512] || source.read(&mut [0u8])? != 0 {
        return Err(invalid());
    }
    if !actual.contains_key("schema.json")
        || !actual.contains_key("openapi.json")
        || !actual.contains_key("attachments.json")
        || manifest["sha256"] != json!(actual)
    {
        return Err(invalid());
    }
    Ok(())
}
