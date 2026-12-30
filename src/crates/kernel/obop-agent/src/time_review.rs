//! A compact view of the signed-in worker's time. One normal, scoped search reads a
//! consistent set of rows. Only totals and dates go to the model, even on a busy quarter.

use crate::catalogue::{Catalogue, Effect};
use obop_commands::{Dispatcher, Principal, Vault};
use obop_values::datetime::parse_date;
use serde_json::{Value as J, json};
use std::collections::{BTreeMap, HashSet};

pub const NAME: &str = "review_my_time";
const SEARCH: &str = "timesheets_entry__search";

pub fn available(cat: &Catalogue) -> bool {
    cat.offered
        .get_key_value(SEARCH)
        .is_some_and(|(_, o)| o.module == "timesheets" && o.effect == Effect::Read)
}

pub fn definition(today: &str) -> J {
    json!({
        "name": NAME,
        "description": format!("Use first for reviews of my timesheets or time entries. One call for the whole inclusive date range, even multiple months. Signed-in worker only. Returns totals and checks without raw entries. Today is {today}."),
        "input_schema":{"type":"object","properties":{
            "from":{"type":"string","description":"YYYY-MM-DD"},
            "to":{"type":"string","description":"YYYY-MM-DD"}
        },"required":["from","to"],"additionalProperties":false}
    })
}

pub fn review(d: &Dispatcher, agent: &Principal, args: &J) -> Result<J, String> {
    let date = |k: &str| args[k].as_str().filter(|s| parse_date(s).is_some());
    let (Some(from), Some(to)) = (date("from"), date("to")) else {
        return Err("Supply from and to as calendar dates YYYY-MM-DD".into());
    };
    if from > to || args.as_object().is_none_or(|o| o.len() != 2) {
        return Err("Supply only from and to, in order, for the signed-in worker".into());
    }
    // The package's own-row rule applies to the agent, even for an administrator.
    // No manager scopes, no worker names or mask tokens accepted as filters.
    let mut worker = agent.clone();
    if let Some(scopes) = &mut worker.scopes {
        scopes.retain(|g| g == "timesheets.user");
    }
    let input = json!({"limit":5000,"filter":[
        {"field":"worked_on","op":"gte","value":from},
        {"field":"worked_on","op":"lte","value":to}
    ]});
    // No placeholders leave this calculation, so keep none in the chat's vault.
    let reply = obop_mcp::run_tool(d, &worker, &mut Vault::new(), SEARCH, &input, false)?;
    let value = &reply["structuredContent"]["value"];
    let rows = value["rows"]
        .as_array()
        .ok_or("Time entries could not be read")?;
    if value["total"].as_u64() != Some(rows.len() as u64) {
        return Err("Too many entries for one review. Split the dates into smaller periods and review each.".into());
    }
    summarize(rows, from, to)
}

#[derive(Default)]
struct Month {
    entries: usize,
    minutes: u64,
    billable: u64,
    states: BTreeMap<String, usize>,
    days: usize,
}

fn summarize(rows: &[J], from: &str, to: &str) -> Result<J, String> {
    let mut days = BTreeMap::<&str, Vec<&J>>::new();
    for row in rows {
        let day = row["worked_on"]
            .as_str()
            .filter(|s| parse_date(s).is_some() && *s >= from && *s <= to)
            .ok_or("Cannot review an invalid work date")?;
        days.entry(day).or_default().push(row);
    }
    let mut months = BTreeMap::<&str, Month>::new();
    let mut daily = Vec::new();
    let mut flags = BTreeMap::<&str, Vec<&str>>::new();
    let mut minutes = 0;
    for (date, entries) in &days {
        let month = months.entry(&date[..7]).or_default();
        month.days += 1;
        month.entries += entries.len();
        let mut total = 0;
        let mut seen = HashSet::new();
        let mut times = Vec::new();
        let mut flag = |issue| {
            let dates = flags.entry(issue).or_default();
            if dates.last() != Some(date) {
                dates.push(*date);
            }
        };
        for r in entries {
            let n = r["minutes"]
                .as_u64()
                .filter(|n| *n <= 1440)
                .ok_or("Invalid duration")?;
            total += n;
            if r["billable"] == true {
                month.billable += n;
            }
            let state = r["state"]
                .as_str()
                .filter(|s| matches!(*s, "draft" | "submitted" | "approved"))
                .ok_or("Unknown time entry state")?;
            *month.states.entry(state.to_string()).or_default() += 1;
            if n == 0 {
                flag("zero_minutes");
                continue;
            }
            let start = r["start_minute"].as_u64();
            if !seen.insert((
                r["task_id"].as_str(),
                start,
                n,
                r["description"].as_str().unwrap_or(""),
            )) {
                flag("possible_duplicate");
            }
            if let Some(s) = start {
                if s >= 1440 {
                    return Err("Invalid start time".into());
                }
                if s + n > 1440 {
                    flag("crosses_midnight");
                }
                times.push((s, s + n));
            } else {
                flag("missing_start");
            }
        }
        times.sort_unstable();
        let mut end = 0;
        for (start, stop) in times {
            if start < end {
                flag("overlap");
            }
            end = end.max(stop);
        }
        if total > 1440 {
            flag("over_24h");
        }
        minutes += total;
        month.minutes += total;
        daily.push((date, total));
    }
    let monthly: Vec<_> = months
        .iter()
        .take(24)
        .map(|(month, m)| {
            json!({
                "month":month,"days":m.days,"entries":m.entries,"minutes":m.minutes,
                "billable_minutes":m.billable,"entries_by_state":m.states
            })
        })
        .collect();
    let issues: BTreeMap<_, _> = flags
        .iter()
        .map(|(issue, dates)| {
            (
                *issue,
                json!({
                    "days":dates.len(),"first_dates":&dates[..dates.len().min(20)]
                }),
            )
        })
        .collect();
    Ok(json!({
        "worker":"signed-in worker only","from":from,"to":to,"entries":rows.len(),
        "minutes":minutes,"days_with_entries":days.len(),"months_with_entries":months.len(),
        "first_months":monthly,"first_daily_minutes":&daily[..daily.len().min(100)],
        "issues":issues,"coverage":"Checked all entries. Overlap checks compare timed entries on the same day only. Only dates with entries are listed."
    }))
}
