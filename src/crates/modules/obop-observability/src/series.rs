//! UTC day partitions of 64 samples per page. Point reads only. The shared counter
//! reserves a slot across processes and compare-and-set preserves concurrent appends.
//! Failed deliveries can leave holes, so readers skip missing pages.
use obop_storage::{Backend, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value as J;
use std::collections::BTreeMap;

pub const DAY: u64 = 86_400_000;
pub const RETAIN: u64 = 90;
const PAGE: u64 = 64;
const LIMIT: u64 = 16384;
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
    #[serde(default)]
    pub level: String,
    #[serde(default)]
    pub message: String,
}
#[derive(Serialize, Deserialize)]
pub struct Point {
    pub at: u64,
    pub channel: String,
    #[serde(flatten)]
    pub sample: Sample,
}
fn name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        && !matches!(s, "__proto__" | "constructor" | "prototype")
}
impl Sample {
    fn parse(raw: &J) -> Result<Self> {
        if raw.to_string().len() > 4096 {
            return Err("sample too large".into());
        }
        let mut s: Self =
            serde_json::from_value(raw.clone()).map_err(|_| "invalid sample shape")?;
        if !name(&s.name)
            || s.tags.len() > 12
            || s.tags
                .iter()
                .any(|(k, v)| !name(k) || v.len() > 128 || v.chars().any(char::is_control))
        {
            return Err("invalid name or tags".into());
        }
        if s.value.is_some_and(|v| !v.is_finite() || v.abs() > 1e100) {
            return Err("invalid measurement".into());
        }
        if s.kind != "log" && (!s.message.is_empty() || !s.level.is_empty()) {
            return Err("only logs have messages and levels".into());
        }
        match s.kind.as_str() {
            "event" if s.value.is_none() => s.value = Some(1.0),
            "counter" if s.value.unwrap_or(1.) >= 0. => s.value = Some(s.value.unwrap_or(1.)),
            "gauge" | "histogram" if s.value.is_some() => (),
            "log"
                if s.value.is_none()
                    && !s.message.trim().is_empty()
                    && s.message.len() <= 2048
                    && !s.message.contains('\0')
                    && matches!(
                        s.level.as_str(),
                        "trace" | "debug" | "info" | "warn" | "error" | "fatal"
                    ) =>
            {
                ()
            }
            _ => return Err("invalid kind, measurement or log".into()),
        }
        Ok(s)
    }
}

pub fn append(
    db: &dyn Backend,
    id: &str,
    project: &J,
    raw: &J,
    at: u64,
    channel: &str,
) -> Result<()> {
    if project["paused"] == true {
        return Err("paused".into());
    }
    let sample = Sample::parse(raw)?;
    let day = at / DAY;
    let ttl = (day + RETAIN + 1) * DAY - at;
    let prefix = format!("obs:data:{id}:{day}");
    if db.counter_add(&format!("obs:rate:{id}:{channel}"), 60_000, false)? > 600 {
        return Err("limited".into());
    }
    let n = db.counter_add(&prefix, ttl, false)?;
    if n > LIMIT {
        return Err("limited".into());
    }
    let page = format!("{prefix}:{}", (n - 1) / PAGE);
    let row = serde_json::to_string(&Point {
        at,
        channel: channel.into(),
        sample,
    })
    .map_err(|_| "invalid sample")?;
    for _ in 0..16 {
        let saved = match db.kv_get(&page)? {
            Some(old) => db.kv_swap(&page, &old, &format!("{old}\n{row}"))?,
            None => db.kv_put_new(&page, &row, Some(ttl))?,
        };
        if saved {
            return Ok(());
        }
    }
    Err("busy".into())
}

pub fn visit(
    db: &dyn Backend,
    id: &str,
    from: u64,
    to: u64,
    mut visit: impl FnMut(Point) -> Result<()>,
) -> Result<()> {
    for day in from / DAY..=to / DAY {
        let prefix = format!("obs:data:{id}:{day}");
        let n = db.counter_get(&prefix)?.min(LIMIT);
        for index in 0..n.div_ceil(PAGE) {
            if let Some(page) = db.kv_get(&format!("{prefix}:{index}"))? {
                for line in page.lines() {
                    let p: Point =
                        serde_json::from_str(line).map_err(|_| "unreadable observation")?;
                    if (from..=to).contains(&p.at) {
                        visit(p)?
                    }
                }
            }
        }
    }
    Ok(())
}
