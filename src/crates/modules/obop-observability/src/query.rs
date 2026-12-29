//! A board is evaluated in a single pass over the selected sources.
//! Budgets reject overly broad reports instead of silently sampling them.
use super::{
    SOURCE,
    series::{self, DAY, Point, RETAIN},
};
use obop_storage::{Backend, Result};
use serde::Deserialize;
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Request {
    source: String,
    hours: Option<u64>,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
    queries: Vec<Query>,
    search: String,
    level: String,
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Query {
    source: String,
    name: String,
    kind: String,
    channel: String,
    aggregate: String,
    group: String,
    filter: BTreeMap<String, String>,
    distinct: String,
}

#[derive(Default)]
struct Values {
    count: u64,
    sum: f64,
    min: f64,
    max: f64,
    at: u64,
    last: f64,
    ordered: Vec<f64>,
    unique: BTreeSet<String>,
}
impl Values {
    fn add(&mut self, q: &Query, p: &Point) {
        let v = p.sample.value.unwrap_or(1.);
        if self.count == 0 {
            self.min = v;
            self.max = v
        }
        self.count += 1;
        self.sum += v;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        if p.at >= self.at {
            self.at = p.at;
            self.last = v
        }
        if q.aggregate == "p95" {
            self.ordered.push(v)
        }
        if q.aggregate == "distinct"
            && let Some(s) = p.sample.tags.get(&q.distinct)
        {
            self.unique.insert(s.clone());
        }
    }
    fn finish(mut self, q: &Query) -> J {
        if self.count == 0 {
            return J::Null;
        }
        json!(match q.aggregate.as_str() {
            "sum" => self.sum,
            "avg" => self.sum / self.count as f64,
            "min" => self.min,
            "max" => self.max,
            "last" => self.last,
            "distinct" => self.unique.len() as f64,
            "p95" => {
                let i = (self.ordered.len() * 95).div_ceil(100) - 1;
                *self.ordered.select_nth_unstable_by(i, f64::total_cmp).1
            }
            _ => self.count as f64,
        })
    }
}
#[derive(Default)]
struct Tile {
    current: Values,
    previous: Values,
    groups: BTreeMap<String, Values>,
}
impl Query {
    fn matches(&self, id: &str, p: &Point) -> bool {
        let s = &p.sample;
        (self.source.is_empty() || self.source == id)
            && (self.kind.is_empty() || self.kind == s.kind)
            && (self.name.is_empty() || self.name == s.name)
            && (self.channel.is_empty() || self.channel == p.channel)
            && self.filter.iter().all(|(k, v)| s.tags.get(k) == Some(v))
    }
    fn group(&self, id: &str, p: &Point) -> String {
        match self.group.as_str() {
            "day" => ((p.at / DAY) * DAY).to_string(),
            "hour" => ((p.at / 3_600_000) * 3_600_000).to_string(),
            "minute" => ((p.at / 60_000) * 60_000).to_string(),
            "source" => id.to_owned(),
            "name" => p.sample.name.clone(),
            "level" => p.sample.level.clone(),
            "channel" => p.channel.clone(),
            tag => p
                .sample
                .tags
                .get(tag.strip_prefix("tag:").unwrap_or(tag))
                .cloned()
                .unwrap_or_else(|| "(missing)".into()),
        }
    }
}

pub fn run(db: &dyn Backend, request: &J, now: u64, logs: bool) -> Result<J> {
    let mut r = if request.is_null() {
        Request::default()
    } else {
        serde_json::from_value::<Request>(request.clone()).map_err(|_| "invalid report options")?
    };
    let hours = r.hours.unwrap_or(24);
    let to = r.to_ms.unwrap_or(now);
    if !(1..=RETAIN * 24).contains(&hours)
        || to > now
        || r.queries.len() > 32
        || r.search.len() > 256
    {
        return Err("invalid range or report size".into());
    }
    let from = r
        .from_ms
        .unwrap_or_else(|| to.saturating_sub(hours * 3_600_000 - 1));
    let earliest = now.saturating_sub(RETAIN * DAY);
    if from > to || from < earliest {
        return Err("range outside retention".into());
    }
    let previous = from.saturating_sub(to - from + 1);
    let compare = !logs && !r.queries.is_empty() && previous >= earliest;
    let start = if compare { previous } else { from };
    r.search = r.search.to_lowercase();
    for q in &r.queries {
        if !matches!(
            q.aggregate.as_str(),
            "" | "count" | "sum" | "avg" | "min" | "max" | "last" | "p95" | "distinct"
        ) || (q.aggregate == "distinct" && q.distinct.is_empty())
        {
            return Err("invalid aggregation".into());
        }
    }
    let mut tiles: Vec<Tile> = r.queries.iter().map(|_| Tile::default()).collect();
    let mut catalogue: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    let mut summary = vec![];
    let mut messages = BTreeMap::new();
    let mut scanned = 0;
    let mut matches = 0;
    let sources = if r.source.is_empty() {
        db.list(SOURCE)?
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    } else {
        super::source(db, &r.source)?;
        vec![r.source]
    };
    if sources.len() > 128 {
        return Err("select a source to narrow this report".into());
    }
    for id in sources {
        let (mut count, mut last, mut errors) = (0u64, 0u64, 0u64);
        series::visit(db, &id, start, to, |p| {
            scanned += 1;
            if scanned > 250_000 {
                return Err("too many samples, narrow the range or source".into());
            }
            let s = &p.sample;
            if logs {
                if s.kind == "log"
                    && (r.level.is_empty() || s.level == r.level)
                    && (r.search.is_empty()
                        || [&s.name, &s.message, &s.level]
                            .into_iter()
                            .chain(s.tags.iter().flat_map(|(key, value)| [key, value]))
                            .any(|value| value.to_lowercase().contains(&r.search)))
                {
                    messages.insert((p.at, scanned), json!({"source":id,"point":p}));
                    if messages.len() > 200 {
                        messages.pop_first();
                    }
                }
                return Ok(());
            }
            if p.at >= from {
                count += 1;
                last = last.max(p.at);
                if matches!(s.level.as_str(), "error" | "fatal") {
                    errors += 1
                }
                let keys = catalogue
                    .entry((s.kind.clone(), s.name.clone()))
                    .or_default();
                keys.extend(s.tags.keys().cloned());
                if keys.len() > 128 || catalogue.len() > 2048 {
                    return Err("too many distinct signals or tag names, narrow the report".into());
                }
            }
            for (q, t) in r.queries.iter().zip(&mut tiles) {
                if !q.matches(&id, &p) {
                    continue;
                }
                matches += 1;
                if matches > 1_000_000 {
                    return Err("report too large, narrow the range".into());
                }
                if p.at < from {
                    t.previous.add(q, &p);
                    continue;
                }
                t.current.add(q, &p);
                if !q.group.is_empty() {
                    t.groups.entry(q.group(&id, &p)).or_default().add(q, &p);
                    if t.groups.len() > 512 {
                        return Err(
                            "too many groups, choose a coarser interval or a different tag".into(),
                        );
                    }
                }
            }
            Ok(())
        })?;
        summary.push(json!({"source":id,"count":count,"last":last,"errors":errors}));
    }
    if logs {
        return Ok(json!({"logs":messages.into_values().rev().collect::<Vec<_>>()}));
    }
    let signals = catalogue
        .into_iter()
        .map(|((kind, name), tags)| json!({"kind":kind,"name":name,"tags":tags}))
        .collect::<Vec<_>>();
    let results = tiles
        .into_iter()
        .zip(&r.queries)
        .map(|(tile, q)| {
            let groups = tile
                .groups
                .into_iter()
                .map(|(k, v)| json!({"key": k, "value": v.finish(q)}))
                .collect::<Vec<_>>();
            json!({
                "value": tile.current.finish(q),
                "previous": tile.previous.finish(q),
                "groups": groups
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"from_ms":from,"to_ms":to,"signals":signals,"sources":summary,"results":results}))
}
