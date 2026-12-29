//! A launch from the hosted dashboard. Only the public key for this particular instance is
//! provisioned. The private key and all provider credentials stay on the control plane.
use crate::webauthn::{b64url, b64url_decode};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

pub struct SigningKey(Ed25519KeyPair);
impl SigningKey {
    pub fn from_seed(seed: &[u8; 32]) -> Result<Self, String> {
        Ed25519KeyPair::from_seed_unchecked(seed)
            .map(Self)
            .map_err(|_| "invalid launch key".into())
    }
    pub fn public(&self) -> String {
        b64url(self.0.public_key().as_ref())
    }
    pub fn ticket(&self, user: &str, origin: &str, now: u64, nonce: &str) -> String {
        let body = format!("obop-launch-v1\n{user}\n{origin}\n{now}\n{nonce}");
        format!(
            "{}.{}",
            b64url(body.as_bytes()),
            b64url(self.0.sign(body.as_bytes()).as_ref())
        )
    }
}

pub struct Ticket {
    body: Vec<u8>,
    signature: Vec<u8>,
    pub user: String,
}
impl Ticket {
    pub fn parse(raw: &str) -> Option<Self> {
        let (body, sig) = raw.split_once('.')?;
        let body = b64url_decode(body)?;
        let user = std::str::from_utf8(&body).ok()?.lines().nth(1)?.to_string();
        Some(Self {
            body,
            signature: b64url_decode(sig)?,
            user,
        })
    }
    pub fn verify(&self, key: &str, origin: &str, now: u64) -> Option<String> {
        UnparsedPublicKey::new(&ED25519, b64url_decode(key)?)
            .verify(&self.body, &self.signature)
            .ok()?;
        let text = std::str::from_utf8(&self.body).ok()?;
        let mut lines = text.split('\n');
        if lines.next()? != "obop-launch-v1"
            || lines.next()? != self.user
            || lines.next()? != origin
        {
            return None;
        }
        let issued = lines.next()?.parse::<u64>().ok()?;
        let nonce = lines.next()?;
        if issued > now.saturating_add(5)
            || now >= issued.saturating_add(60)
            || lines.next().is_some()
            || nonce.len() != 64
            || !nonce.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return None;
        }
        Some(nonce.to_string())
    }
}
