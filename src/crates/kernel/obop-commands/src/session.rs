//! Fingerprint of the token a transport authenticated for this synchronous call.
//! The bearer itself never enters command input or this thread-local. A privileged
//! operation must still check the principal and revalidate the session in storage.
use sha2::{Digest, Sha256};
use std::cell::Cell;

thread_local! {
    static HASH: Cell<Option<[u8;32]>> = const { Cell::new(None) };
}

/// Run a request in the scope of its authenticated bearer, restoring an outer
/// request even when this closure unwinds.
pub fn with_token<T>(token: &str, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<[u8; 32]>);
    impl Drop for Reset {
        fn drop(&mut self) {
            HASH.set(self.0);
        }
    }
    let digest = (!token.is_empty()).then(|| Sha256::digest(token.as_bytes()).into());
    let _reset = Reset(HASH.replace(digest));
    f()
}

/// Storage id of the current credential. Never put this in a reply or audit entry.
pub fn fingerprint() -> Option<String> {
    HASH.get().map(|hash| obop_keys::hex(&hash))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_and_unwinding_requests_cannot_leak_their_session() {
        assert_eq!(fingerprint(), None);
        with_token("first", || {
            let outer = fingerprint().unwrap();
            assert!(
                std::panic::catch_unwind(|| with_token("second", || {
                    assert_ne!(fingerprint().unwrap(), outer);
                    panic!("worker interrupted");
                }))
                .is_err()
            );
            assert_eq!(fingerprint().unwrap(), outer);
            with_token("", || assert_eq!(fingerprint(), None));
        });
        assert_eq!(fingerprint(), None);
    }
}
