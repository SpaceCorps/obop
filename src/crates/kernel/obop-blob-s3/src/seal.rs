//! Every file is sealed before it leaves the process: the provider of the bucket, and anybody who
//! gets at it, holds ciphertext.
//!
//! An object is one sealed stream of `obop_keys::stream` (ChaCha20-Poly1305 in 64 KiB chunks,
//! each authenticated, a cut or reordered file refused) under a random data key of its own. The
//! data key is in the stream's header, wrapped by the key of `OBOP_BLOB_KEY` and bound to the
//! object's name, so an object that was swapped with another one does not open.

use obop_keys::stream::{CHUNK, OpenReader, SealWriter, read_header};
use obop_keys::{KeyError, KeyRing};
use obop_storage::Result;
use serde_json::{Value as J, json};
use std::io::{Read, Write};

const KIND: &str = "obop-blob";
const FORMAT: u64 = 1;

fn purpose(name: &str) -> String {
    format!("blob-data-key:{name}")
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

/// `plain` sealed for the object `name`.
pub(crate) fn seal(ring: &KeyRing, name: &str, plain: &[u8]) -> Result<Vec<u8>> {
    let data_key = random::<32>()?;
    // The nonce prefix can be fixed because every object has a data key of its own.
    let header = json!({
        "kind": KIND, "format": FORMAT, "chunk": CHUNK,
        "wrapped_key": ring.seal(&purpose(name), &data_key).map_err(|e| e.to_string())?,
    })
    .to_string();
    let out = Vec::with_capacity(plain.len() + plain.len() / 1024 + 1024);
    let mut w = SealWriter::new(out, header.as_bytes(), &data_key, [0; 7], CHUNK)
        .map_err(|e| e.to_string())?;
    w.write_all(plain).map_err(|e| e.to_string())?;
    Ok(w.finish().map_err(|e| e.to_string())?.0)
}

/// Read the header of the object `name` and get ready to yield its plaintext. A wrong key or a
/// swapped object fails here; a damaged or cut body fails while it is read.
pub(crate) fn open(
    ring: &KeyRing,
    name: &str,
    mut sealed: Box<dyn Read + Send>,
) -> Result<Box<dyn Read + Send>> {
    let bad = || format!("the stored file {name} is not one obop sealed, or it is damaged");
    let header = read_header(&mut sealed).map_err(|_| bad())?;
    let h: J = serde_json::from_slice(&header).map_err(|_| bad())?;
    if h["kind"] != KIND || h["format"] != FORMAT {
        return Err(bad());
    }
    let chunk = h["chunk"].as_u64().and_then(|c| usize::try_from(c).ok());
    let (Some(chunk), Some(wrapped)) = (chunk, h["wrapped_key"].as_str()) else {
        return Err(bad());
    };
    let key = ring.open(&purpose(name), wrapped).map_err(|e| match e {
        KeyError::UnknownKey(id) => format!(
            "the stored file {name} was sealed with the key {id}, which is neither OBOP_BLOB_KEY nor in OBOP_BLOB_KEY_PREVIOUS"
        ),
        _ => bad(),
    })?;
    let key = <[u8; 32]>::try_from(key.as_slice()).map_err(|_| bad())?;
    let r = OpenReader::new(sealed, &header, &key, [0; 7], chunk).map_err(|_| bad())?;
    Ok(Box::new(r))
}
