//! AWS Signature Version 4 for the few requests this store makes: the signature is in the
//! `Authorization` header and covers the method, the path, the query, the host, the time and the
//! SHA-256 of the body.

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn sha256_hex(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

fn mac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// Percent-encode everything but the unreserved characters, as a query value needs it.
pub(crate) fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Unix seconds as `YYYYMMDDTHHMMSSZ`.
pub(crate) fn amz_date(unix: u64) -> String {
    let (days, rest) = (unix / 86_400, unix % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm, for dates after 1970).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

pub(crate) struct Signing<'a> {
    pub method: &'a str,
    pub host: &'a str,
    /// Already encoded, starting with `/`.
    pub path: &'a str,
    /// Already encoded, its pairs sorted by name; every pair has its `=`.
    pub query: &'a str,
    pub body_sha256: &'a str,
    /// `YYYYMMDDTHHMMSSZ`.
    pub date: &'a str,
    pub region: &'a str,
    pub access_key: &'a str,
    pub secret_key: &'a str,
}

/// The value of the `Authorization` header.
pub(crate) fn authorization(s: &Signing<'_>) -> String {
    const SIGNED: &str = "host;x-amz-content-sha256;x-amz-date";
    let canonical = format!(
        "{}\n{}\n{}\nhost:{}\nx-amz-content-sha256:{}\nx-amz-date:{}\n\n{SIGNED}\n{}",
        s.method, s.path, s.query, s.host, s.body_sha256, s.date, s.body_sha256
    );
    let day = &s.date[..8];
    let scope = format!("{day}/{}/s3/aws4_request", s.region);
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{}\n{scope}\n{}",
        s.date,
        sha256_hex(canonical.as_bytes())
    );
    let mut key = mac(format!("AWS4{}", s.secret_key).as_bytes(), day);
    for part in [s.region, "s3", "aws4_request"] {
        key = mac(&key, part);
    }
    format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope},SignedHeaders={SIGNED},Signature={}",
        s.access_key,
        hex(&mac(&key, &to_sign))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two worked examples of the AWS documentation that sign exactly these headers
    /// ("Signature Calculations for the Authorization Header", GET Bucket Lifecycle and
    /// GET Bucket (List Objects)).
    #[test]
    fn the_signatures_are_those_of_the_aws_examples() {
        for (query, want) in [
            (
                "lifecycle=",
                "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543",
            ),
            (
                "max-keys=2&prefix=J",
                "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7",
            ),
        ] {
            let got = authorization(&Signing {
                method: "GET",
                host: "examplebucket.s3.amazonaws.com",
                path: "/",
                query,
                body_sha256: &sha256_hex(b""),
                date: "20130524T000000Z",
                region: "us-east-1",
                access_key: "AKIAIOSFODNN7EXAMPLE",
                secret_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
            });
            assert!(
                got.ends_with(&format!("Signature={want}")),
                "{query}: {got}"
            );
        }
    }

    #[test]
    fn dates_are_utc_and_know_leap_days() {
        for (unix, want) in [
            (0, "19700101T000000Z"),
            (951_782_400, "20000229T000000Z"),
            (1_369_353_600, "20130524T000000Z"),
            (1_709_251_199, "20240229T235959Z"),
            (1_798_761_599, "20261231T235959Z"),
        ] {
            assert_eq!(amz_date(unix), want);
        }
    }

    #[test]
    fn query_values_are_encoded_strictly() {
        assert_eq!(encode("a/b+c=d e~"), "a%2Fb%2Bc%3Dd%20e~");
    }
}
