//! The rules both stores share, as pure functions: what an outcome does to a job, how long a
//! backoff is, which names and payloads are allowed. The stores only run the SQL that carries a
//! decision out, so memory-free tests of this file cover what both of them decide.

use crate::types::{
    Backoff, JobError, MAX_BLOCK_MS, MAX_CLAIM, MAX_JITTER_PER_MILLE, MAX_LEASE_MS,
    MAX_PAYLOAD_BYTES, MAX_RETRY_AFTER_MS, MAX_TEXT_CHARS, MIN_LEASE_MS, Ms, NewJob, Outcome,
    RetryClass,
};
use serde_json::Value;
use std::time::Duration;

/// The job as `settle` needs to see it.
pub(crate) struct Running {
    pub failures: u32,
    pub max_attempts: u32,
    pub backoff: Backoff,
}

/// What to write when an attempt ends.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Next {
    Done,
    Requeue {
        run_at_ms: Ms,
        failures: u32,
        payload: Option<Value>,
        /// The word for the attempt's row.
        outcome: &'static str,
        /// Stored as the attempt's reason; stored as the job's last error for a retry.
        reason: String,
    },
    Dead {
        failures: u32,
        reason: String,
        outcome: &'static str,
    },
}

/// The wait before the retry that follows failure number `failures` (1 for the first): the base
/// times the factor to the power of `failures - 1`, at most the cap, shortened by `jitter` per
/// mille (at most 200, so never by more than a fifth).
pub fn backoff_delay_ms(b: &Backoff, failures: u32, jitter_per_mille: u32) -> u64 {
    let mut delay = b.base_ms;
    for _ in 1..failures {
        delay = delay.saturating_mul(u64::from(b.factor));
        if delay >= b.max_ms {
            break;
        }
    }
    let delay = delay.min(b.max_ms);
    let jitter = u64::from(jitter_per_mille.min(MAX_JITTER_PER_MILLE));
    delay - delay * jitter / 1000
}

/// How the dead reason of a job that failed for good starts; [`crate::Job::last_error_class`]
/// reads it.
pub(crate) const PERMANENT_PREFIX: &str = "permanent failure: ";

/// Decide what an outcome does. `now` is the store's clock, `jitter` the thousandths to take off a
/// backoff.
pub(crate) fn settle(r: &Running, outcome: &Outcome, now: Ms, jitter: u32) -> Next {
    match outcome {
        Outcome::Done => Next::Done,
        Outcome::More { payload, after } => Next::Requeue {
            run_at_ms: now.saturating_add(duration_ms(*after).min(MAX_BLOCK_MS)),
            failures: 0,
            payload: payload.clone(),
            outcome: "more",
            reason: String::new(),
        },
        Outcome::Blocked { until_ms, reason } => Next::Requeue {
            run_at_ms: (*until_ms).clamp(now, now.saturating_add(MAX_BLOCK_MS)),
            failures: r.failures,
            payload: None,
            outcome: "blocked",
            reason: clean_text(reason),
        },
        Outcome::Failed {
            class: RetryClass::Permanent,
            reason,
            ..
        } => Next::Dead {
            failures: r.failures + 1,
            reason: format!("{PERMANENT_PREFIX}{}", clean_text(reason)),
            outcome: "dead",
        },
        Outcome::Failed {
            class: RetryClass::Retriable,
            reason,
            retry_after,
        } => {
            let failures = r.failures + 1;
            let reason = clean_text(reason);
            if failures >= r.max_attempts {
                return Next::Dead {
                    failures,
                    reason: format!("retries exhausted after {failures} attempts: {reason}"),
                    outcome: "dead",
                };
            }
            let backoff = backoff_delay_ms(&r.backoff, failures, jitter);
            let floor = retry_after
                .map(|d| duration_ms(d).min(MAX_RETRY_AFTER_MS))
                .unwrap_or(0);
            Next::Requeue {
                run_at_ms: now.saturating_add(backoff.max(floor)),
                failures,
                payload: None,
                outcome: "retry",
                reason,
            }
        }
    }
}

pub(crate) fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// A reason or error text as it is stored: no NUL (PostgreSQL text cannot hold one), at most
/// 1,000 characters.
pub(crate) fn clean_text(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\0' { '?' } else { c })
        .take(MAX_TEXT_CHARS)
        .collect()
}

/// A queue or kind name: 1 to 64 characters from `a-z 0-9 _ . : -`, not starting with a symbol.
pub(crate) fn check_name(what: &str, s: &str) -> Result<(), JobError> {
    let ok = !s.is_empty()
        && s.len() <= 64
        && s.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && s.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | ':' | '-')
        });
    if ok {
        Ok(())
    } else {
        Err(JobError::Invalid(format!(
            "a {what} name is 1 to 64 characters from a-z 0-9 _ . : - and starts with a letter or digit"
        )))
    }
}

pub(crate) fn check_key(key: &str) -> Result<(), JobError> {
    if key.is_empty() || key.chars().count() > 200 || key.chars().any(char::is_control) {
        return Err(JobError::Invalid(
            "an idempotency key is 1 to 200 characters with no control character".into(),
        ));
    }
    Ok(())
}

pub(crate) fn check_owner(owner: &str) -> Result<(), JobError> {
    if owner.is_empty() || owner.chars().count() > 100 || owner.chars().any(char::is_control) {
        return Err(JobError::Invalid(
            "a lease owner is 1 to 100 characters with no control character".into(),
        ));
    }
    Ok(())
}

pub(crate) fn check_lease(lease: Duration) -> Result<u64, JobError> {
    let ms = duration_ms(lease);
    if !(MIN_LEASE_MS..=MAX_LEASE_MS).contains(&ms) {
        return Err(JobError::Invalid("a lease is 1 second to 24 hours".into()));
    }
    Ok(ms)
}

pub(crate) fn check_limit(limit: usize) -> Result<usize, JobError> {
    if (1..=MAX_CLAIM).contains(&limit) {
        Ok(limit)
    } else {
        Err(JobError::Invalid("a claim takes 1 to 1,000 jobs".into()))
    }
}

/// A payload must serialise to at most 256 KiB and hold no NUL character in a string or a key
/// (PostgreSQL's `jsonb` refuses it). Returns the serialised text.
pub(crate) fn check_payload(p: &Value) -> Result<String, JobError> {
    if has_nul(p) {
        return Err(JobError::Invalid(
            "a payload may not contain a NUL character".into(),
        ));
    }
    let text = serde_json::to_string(p)
        .map_err(|e| JobError::Invalid(format!("the payload is not JSON: {e}")))?;
    if text.len() > MAX_PAYLOAD_BYTES {
        return Err(JobError::Invalid(format!(
            "a payload is at most {MAX_PAYLOAD_BYTES} bytes"
        )));
    }
    Ok(text)
}

/// What a holder hands back must obey the limits a new job does: the payload of `More` is stored
/// as the job's next payload, so it may hold no NUL and is at most 256 KiB. Checked before any
/// write, so a refused outcome changes nothing and the holder may settle again with a good one.
pub(crate) fn check_outcome(o: &Outcome) -> Result<(), JobError> {
    if let Outcome::More {
        payload: Some(p), ..
    } = o
    {
        check_payload(p)?;
    }
    Ok(())
}

fn has_nul(v: &Value) -> bool {
    match v {
        Value::String(s) => s.contains('\0'),
        Value::Array(a) => a.iter().any(has_nul),
        Value::Object(m) => m.iter().any(|(k, v)| k.contains('\0') || has_nul(v)),
        _ => false,
    }
}

/// Everything about a new job that can be checked without a database.
pub(crate) fn check_new(j: &NewJob) -> Result<String, JobError> {
    check_name("queue", &j.queue)?;
    check_name("kind", &j.kind)?;
    if let Some(k) = &j.key {
        check_key(k)?;
    }
    if !(1..=100).contains(&j.max_attempts) {
        return Err(JobError::Invalid("max_attempts is 1 to 100".into()));
    }
    j.backoff.check()?;
    check_payload(&j.payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn running(failures: u32, max: u32) -> Running {
        Running {
            failures,
            max_attempts: max,
            backoff: Backoff::default(),
        }
    }

    #[test]
    fn backoff_grows_by_the_factor_and_stops_at_the_cap() {
        let b = Backoff::default();
        let waits: Vec<u64> = (1..=8).map(|n| backoff_delay_ms(&b, n, 0)).collect();
        assert_eq!(
            waits,
            vec![
                5_000, 20_000, 80_000, 320_000, 1_280_000, 5_120_000, 7_200_000, 7_200_000
            ]
        );
        // A huge failure count neither overflows nor loops for long.
        assert_eq!(backoff_delay_ms(&b, u32::MAX, 0), 7_200_000);
    }

    #[test]
    fn jitter_only_shortens_and_never_by_more_than_a_fifth() {
        let b = Backoff::default();
        let plain = backoff_delay_ms(&b, 3, 0);
        assert_eq!(backoff_delay_ms(&b, 3, 200), plain - plain / 5);
        // Asking for more is cut to a fifth.
        assert_eq!(backoff_delay_ms(&b, 3, 900), plain - plain / 5);
        for j in 0..=200 {
            let d = backoff_delay_ms(&b, 3, j);
            assert!(d <= plain && d >= plain - plain / 5, "{j}: {d}");
        }
    }

    #[test]
    fn a_retriable_failure_waits_the_backoff() {
        let n = settle(&running(0, 5), &Outcome::retriable("timeout"), 1_000, 0);
        assert_eq!(
            n,
            Next::Requeue {
                run_at_ms: 6_000,
                failures: 1,
                payload: None,
                outcome: "retry",
                reason: "timeout".into()
            }
        );
    }

    #[test]
    fn retry_after_is_a_floor_and_is_capped_at_a_day() {
        let long = Outcome::retriable("429").retry_after(Duration::from_secs(600));
        let Next::Requeue { run_at_ms, .. } = settle(&running(0, 5), &long, 0, 0) else {
            panic!("not requeued")
        };
        assert_eq!(run_at_ms, 600_000, "longer than the 5 s backoff");

        let short = Outcome::retriable("429").retry_after(Duration::from_secs(1));
        let Next::Requeue { run_at_ms, .. } = settle(&running(0, 5), &short, 0, 0) else {
            panic!("not requeued")
        };
        assert_eq!(run_at_ms, 5_000, "the backoff when it is longer");

        let absurd = Outcome::retriable("429").retry_after(Duration::from_secs(10_000_000_000));
        let Next::Requeue { run_at_ms, .. } = settle(&running(0, 5), &absurd, 0, 200) else {
            panic!("not requeued")
        };
        assert_eq!(
            run_at_ms, MAX_RETRY_AFTER_MS,
            "cut to a day, never jittered"
        );
    }

    #[test]
    fn the_last_allowed_attempt_dead_letters_with_the_reason() {
        let n = settle(&running(2, 3), &Outcome::retriable("HTTP 503"), 0, 0);
        assert_eq!(
            n,
            Next::Dead {
                failures: 3,
                reason: "retries exhausted after 3 attempts: HTTP 503".into(),
                outcome: "dead"
            }
        );
    }

    #[test]
    fn a_permanent_failure_is_dead_at_once() {
        let n = settle(&running(0, 5), &Outcome::permanent("no such office"), 0, 0);
        assert_eq!(
            n,
            Next::Dead {
                failures: 1,
                reason: "permanent failure: no such office".into(),
                outcome: "dead"
            }
        );
    }

    #[test]
    fn more_resets_the_failures_and_blocked_keeps_them() {
        let more = Outcome::More {
            payload: Some(json!({"cursor": 7})),
            after: Duration::from_secs(2),
        };
        let Next::Requeue {
            failures,
            run_at_ms,
            payload,
            ..
        } = settle(&running(3, 5), &more, 10_000, 0)
        else {
            panic!("not requeued")
        };
        assert_eq!((failures, run_at_ms), (0, 12_000));
        assert_eq!(payload, Some(json!({"cursor": 7})));

        let blocked = Outcome::Blocked {
            until_ms: 50_000,
            reason: "gate closed".into(),
        };
        let Next::Requeue {
            failures,
            run_at_ms,
            ..
        } = settle(&running(3, 5), &blocked, 10_000, 0)
        else {
            panic!("not requeued")
        };
        assert_eq!((failures, run_at_ms), (3, 50_000));
    }

    #[test]
    fn more_waits_at_most_a_week() {
        let far = Outcome::More {
            payload: None,
            after: Duration::from_secs(30 * 24 * 3600),
        };
        let Next::Requeue { run_at_ms, .. } = settle(&running(0, 5), &far, 9_000, 0) else {
            panic!("not requeued")
        };
        assert_eq!(run_at_ms, 9_000 + MAX_BLOCK_MS);
        let absurd = Outcome::More {
            payload: None,
            after: Duration::MAX,
        };
        let Next::Requeue { run_at_ms, .. } = settle(&running(0, 5), &absurd, 9_000, 0) else {
            panic!("not requeued")
        };
        assert_eq!(run_at_ms, 9_000 + MAX_BLOCK_MS);
    }

    #[test]
    fn blocked_is_never_in_the_past_and_never_more_than_a_week_ahead() {
        let past = Outcome::Blocked {
            until_ms: 1,
            reason: "x".into(),
        };
        let Next::Requeue { run_at_ms, .. } = settle(&running(0, 5), &past, 9_000, 0) else {
            panic!("not requeued")
        };
        assert_eq!(run_at_ms, 9_000);
        let far = Outcome::Blocked {
            until_ms: u64::MAX,
            reason: "x".into(),
        };
        let Next::Requeue { run_at_ms, .. } = settle(&running(0, 5), &far, 9_000, 0) else {
            panic!("not requeued")
        };
        assert_eq!(run_at_ms, 9_000 + MAX_BLOCK_MS);
    }

    #[test]
    fn reasons_are_cut_and_lose_their_nul() {
        let long = "é".repeat(5_000) + "\0";
        let t = clean_text(&long);
        assert_eq!(t.chars().count(), MAX_TEXT_CHARS);
        assert_eq!(clean_text("a\0b"), "a?b");
    }

    #[test]
    fn names_keys_and_payloads_are_checked() {
        assert!(check_name("queue", "intranet.news-sync:2").is_ok());
        for bad in ["", "Upper", "a b", "-x", "a/b", &"x".repeat(65), "é"] {
            assert!(check_name("queue", bad).is_err(), "{bad:?}");
        }
        assert!(check_key("notices:2026-11-28T10:05").is_ok());
        assert!(check_key("").is_err());
        assert!(check_key("a\nb").is_err());
        assert!(check_key(&"k".repeat(201)).is_err());
        assert!(check_payload(&json!({"a": [1, "x"]})).is_ok());
        assert!(check_payload(&json!({"a": "x\u{0}y"})).is_err());
        assert!(check_payload(&json!({"k\u{0}": 1})).is_err());
        assert!(check_payload(&json!("x".repeat(MAX_PAYLOAD_BYTES))).is_err());
        let more = |p| Outcome::More {
            payload: Some(p),
            after: Duration::ZERO,
        };
        assert!(check_outcome(&more(json!({"cursor": 1}))).is_ok());
        assert!(check_outcome(&more(json!({"cursor": "a\u{0}b"}))).is_err());
        assert!(check_outcome(&more(json!("x".repeat(MAX_PAYLOAD_BYTES)))).is_err());
        assert!(check_outcome(&Outcome::Done).is_ok());
        assert!(check_lease(Duration::from_millis(999)).is_err());
        assert!(check_lease(Duration::from_secs(60)).is_ok());
        assert!(check_lease(Duration::from_secs(25 * 3600)).is_err());
        assert!(
            check_limit(0).is_err() && check_limit(1_001).is_err() && check_limit(1_000).is_ok()
        );
        let mut j = NewJob::new("q", "k", json!({}));
        assert!(check_new(&j).is_ok());
        j.max_attempts = 0;
        assert!(check_new(&j).is_err());
        j.max_attempts = 5;
        j.backoff.factor = 0;
        assert!(check_new(&j).is_err());
    }
}
