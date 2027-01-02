//! Calendar is a separate built-in app. Only the authenticated person can configure
//! or read their calendar. The team projection contains intervals, never their titles.
use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};
use obop_commands::{Actor, Dispatcher, Value};
use obop_connectors::Runtime;
use obop_registry::{CommandDef, FieldDef, FieldKind, ModelDef, Module, ModuleMeta};
use obop_storage::{Backend, Fields};
use obop_types::DataClass;
use serde::{Deserialize, Serialize};
use serde_json::{Value as J, json};
use std::sync::Arc;
use uuid::Uuid;

mod google;
const USER: &str = "calendar.user";
const PREF: &str = "calendar_preferences";
const MEETING: &str = "calendar_meeting";
const LOCK: &str = "calendar.booking";
const UNAVAILABLE: &str = "Availability changed. Refresh the calendar and choose another time.";

pub fn module() -> Module {
    let field =
        |key, desc, kind| FieldDef::new(key, desc, DataClass::Internal, true, USER).kind(kind);
    let command = |name, desc| CommandDef::new(name, desc, USER).of_model();
    let m = Module {
        id: "calendar".into(),
        name: "Calendar".into(),
        description: "Personal schedules, team availability and meeting suggestions.".into(),
        models: vec![ModelDef {
            name: "calendar",
            description: "My calendar and shared availability",
            read_group: USER,
            write_group: USER,
            access: None,
            ext: Default::default(),
            fields: vec![
                field(
                    "profile",
                    "Working hours, time zone and sharing",
                    FieldKind::Json,
                ),
                field("directory", "People sharing availability", FieldKind::Json),
                field(
                    "people",
                    "Other participants by account name",
                    FieldKind::Json,
                ),
                field("day", "First local date, YYYY-MM-DD", FieldKind::Text),
                field("duration", "Meeting length in minutes", FieldKind::Number),
                field("start", "Start time, Unix seconds", FieldKind::Number),
                field("title", "Meeting title", FieldKind::Text),
                field(
                    "agenda",
                    "My events and shared busy intervals",
                    FieldKind::Json,
                ),
                field(
                    "slots",
                    "Available start times in Unix seconds",
                    FieldKind::Json,
                ),
                field(
                    "unavailable",
                    "Calendars that could not be checked",
                    FieldKind::Json,
                ),
                field("account", "Account name", FieldKind::Text),
            ],
            commands: vec![
                command(
                    "settings",
                    "Get my calendar profile and people sharing availability",
                ),
                command(
                    "configure",
                    "Set profile {zone,open,close,shared}. Hours in minutes after midnight. Sharing includes connected Google busy times.",
                ),
                command(
                    "week",
                    "See seven days from day and suggest times for duration and people",
                ),
                command(
                    "book",
                    "Schedule title at start (Unix seconds) for duration minutes with people. Checks all calendars again.",
                ),
                command("cancel", "Cancel my meeting by id"),
            ],
        }],
        network_destinations: vec![],
        translations: Default::default(),
        meta: ModuleMeta::first_party(
            "Plan meetings and see availability",
            &["platform"],
            &["calendar", "meetings", "scheduling"],
            "calendar",
            &["connectors"],
        ),
    };
    m.translated(&[
        include_str!("../../../../packages/labels/en/calendar.toml"),
        include_str!("../../../../packages/labels/de/calendar.toml"),
        include_str!("../../../../packages/labels/es/calendar.toml"),
        include_str!("../../../../packages/labels/fi/calendar.toml"),
        include_str!("../../../../packages/labels/fr/calendar.toml"),
        include_str!("../../../../packages/labels/pl/calendar.toml"),
        include_str!("../../../../packages/labels/sv/calendar.toml"),
    ])
}

pub fn register(d: &Arc<Dispatcher>, rt: &Arc<Runtime>) {
    let m = module();
    // Expose only the opted-in directory through the ordinary list/search
    // surface. Private events and preferences have no generic CRUD handlers.
    let db = rt.backend.clone();
    crate::handlers::virtual_model(
        d,
        &m,
        "calendar",
        Arc::new(move |_| {
            db.list(PREF)
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, f)| f.get("shared") == Some(&J::Bool(true)))
                .map(|(name, _)| {
                    (
                        name.clone(),
                        [("account".into(), J::String(name))].into_iter().collect(),
                    )
                })
                .collect()
        }),
    );
    for cmd in ["list", "get", "search"] {
        d.person_only(&format!("calendar.{cmd}"));
    }
    for cmd in &m.models[0].commands {
        let name = cmd.name;
        let runtime = rt.clone();
        d.register_with_actor(
            &m,
            "calendar",
            name,
            Box::new(move |input| {
                let who = Actor::from_input(input).id;
                let google = google::Google(&runtime);
                let app = Calendar {
                    db: &*runtime.backend,
                    providers: &[&google],
                };
                app.run(&who, name, &input.to_json(), Timestamp::now().as_second())
                    .map(|r| Value::from_json(&r))
            }),
        );
        let id = format!("calendar.{name}");
        d.person_only(&id);
        if matches!(name, "week" | "book") {
            d.mark_waits_outside(&id);
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Profile {
    zone: String,
    open: i64,
    close: i64,
    shared: bool,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            zone: "UTC".into(),
            open: 540,
            close: 1020,
            shared: false,
        }
    }
}
fn zone(name: &str) -> Result<TimeZone, String> {
    TimeZone::get(name).map_err(|_| "Choose a valid IANA time zone.".into())
}
fn stamp(s: i64) -> Result<Timestamp, String> {
    Timestamp::from_second(s).map_err(|_| "Invalid calendar time.".into())
}
fn midnight(day: Date, tz: &TimeZone) -> Result<i64, String> {
    day.at(0, 0, 0, 0)
        .to_zoned(tz.clone())
        .map(|v| v.timestamp().as_second())
        .map_err(|_| "Invalid calendar date.".into())
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Span {
    start: i64,
    end: i64,
}
impl Span {
    fn overlaps(self, b: Self) -> bool {
        self.start < b.end && self.end > b.start
    }
}
struct Member {
    name: String,
    profile: Profile,
    tz: TimeZone,
}
impl Member {
    fn works(&self, span: Span) -> Result<bool, String> {
        let local = stamp(span.start)?.to_zoned(self.tz.clone());
        let end = stamp(span.end)?.to_zoned(self.tz.clone());
        let minute = |z: &jiff::Zoned| i64::from(z.hour()) * 60 + i64::from(z.minute());
        Ok(local.date() == end.date()
            && local.weekday().to_monday_one_offset() <= 5
            && minute(&local) >= self.profile.open
            && minute(&end) <= self.profile.close
            && local.offset() == end.offset())
    }
}
#[derive(Serialize, Deserialize)]
struct Meeting {
    title: String,
    owner: String,
    people: Vec<String>,
    time: Span,
}
struct External {
    time: Span,
    title: Option<String>,
    busy: bool,
}
/// A provider resolves its own credentials, expands recurrences, and must fail
/// the entire window on an incomplete read. Never request titles for team reads.
trait CalendarProvider {
    fn name(&self) -> &'static str;
    fn events(&self, account: &str, window: Span, personal: bool) -> Result<Vec<External>, String>;
}

#[derive(Default)]
struct Schedule {
    agenda: Vec<J>,
    busy: Vec<Span>,
    unavailable: Vec<String>,
}
impl Schedule {
    fn add(&mut self, person: &str, time: Span, busy: bool, details: Option<J>, window: Span) {
        if !time.overlaps(window) {
            return;
        }
        if busy {
            self.busy.push(time)
        }
        if details.is_some() || busy {
            self.agenda.push(json!({"person":person,"start":time.start.max(window.start),"end":time.end.min(window.end),"busy":busy,"details":details}));
        }
    }
    fn slots(
        &self,
        participants: &[Member],
        window: Span,
        duration: i64,
        now: i64,
    ) -> Result<Vec<i64>, String> {
        let mut slots = vec![];
        if !self.unavailable.is_empty() {
            return Ok(slots);
        }
        let mut start = window.start;
        while start + duration <= window.end {
            let span = Span {
                start,
                end: start + duration,
            };
            if start > now
                && start <= now + 366 * 86400
                && !self.busy.iter().any(|b| b.overlaps(span))
                && in_hours(participants, span)?
            {
                slots.push(start);
            }
            start += 900;
        }
        Ok(slots)
    }
}
fn in_hours(people: &[Member], span: Span) -> Result<bool, String> {
    for person in people {
        if !person.works(span)? {
            return Ok(false);
        }
    }
    Ok(true)
}
fn fields(value: &impl Serialize) -> Result<Fields, String> {
    serde_json::from_value(json!(value)).map_err(|e| e.to_string())
}
struct Calendar<'a> {
    db: &'a dyn Backend,
    providers: &'a [&'a dyn CalendarProvider],
}
impl Calendar<'_> {
    fn profile(&self, name: &str) -> Result<Profile, String> {
        self.db
            .get(PREF, name)?
            .map(|f| serde_json::from_value(json!(f)).map_err(|e| e.to_string()))
            .transpose()
            .map(Option::unwrap_or_default)
    }
    fn members(&self, who: &str, args: &J) -> Result<Vec<Member>, String> {
        let others: Vec<String> =
            serde_json::from_value(args.get("people").cloned().unwrap_or(json!([])))
                .map_err(|_| "Provide a list of people.")?;
        if others.len() > 11 {
            return Err("Choose up to 11 other people.".into());
        }
        let mut members = vec![];
        for name in std::iter::once(who.to_owned()).chain(others) {
            if members.iter().any(|m: &Member| m.name == name) {
                return Err("Choose each person once.".into());
            }
            let profile = self.profile(&name)?;
            if name != who && !profile.shared {
                return Err(UNAVAILABLE.into());
            }
            members.push(Member {
                tz: zone(&profile.zone)?,
                profile,
                name,
            });
        }
        Ok(members)
    }
    fn external(&self, who: &str, members: &[Member], window: Span) -> Schedule {
        let mut schedule = Schedule::default();
        for m in members {
            let own = m.name == who;
            for provider in self.providers {
                match provider.events(&m.name, window, own) {
                    Err(_) => {
                        schedule.unavailable.push(m.name.clone());
                        break;
                    }
                    Ok(events) => {
                        for event in events {
                            let detail =
                                own.then(|| json!({"source":provider.name(),"title":event.title}));
                            schedule.add(&m.name, event.time, event.busy, detail, window);
                        }
                    }
                }
            }
        }
        schedule
    }
    fn native(
        &self,
        s: &mut Schedule,
        who: &str,
        members: &[Member],
        window: Span,
    ) -> Result<(), String> {
        self.db.scan(MEETING, &mut |id, f| {
            let m: Meeting =
                serde_json::from_value(json!(f)).map_err(|_| "Cannot check meetings.")?;
            if !m.time.overlaps(window) {
                return Ok(true);
            }
            // One shared meeting should occupy one block in the organiser's
            // and participants' combined view. Everyone else sees busy only.
            if m.people.iter().any(|name| name == who) {
                let detail = json!({
                    "source":"local", "title":m.title, "owner":m.owner, "people":m.people, "id":id
                });
                s.add(who, m.time, true, Some(detail), window);
            } else {
                for member in members {
                    if m.people.contains(&member.name) {
                        s.add(&member.name, m.time, true, None, window);
                    }
                }
            }
            Ok(true)
        })
    }
    fn run(&self, who: &str, cmd: &str, args: &J, now: i64) -> Result<J, String> {
        if who.is_empty() {
            return Err("Sign in first.".into());
        }
        match cmd {
            "settings" => {
                let mut directory: Vec<_> = self
                    .db
                    .list(PREF)?
                    .into_iter()
                    .filter(|(id, f)| id != who && f.get("shared") == Some(&J::Bool(true)))
                    .map(|(id, _)| id)
                    .collect();
                directory.sort();
                return Ok(
                    json!({"account":who,"profile":self.profile(who)?,"directory":directory}),
                );
            }
            "configure" => {
                let p: Profile = serde_json::from_value(args["profile"].clone())
                    .map_err(|_| "Invalid calendar profile.")?;
                zone(&p.zone)?;
                if p.open < 0 || p.close > 1439 || p.open >= p.close {
                    return Err("Check your working hours.".into());
                }
                let _lock = self.db.lock(LOCK)?;
                let row = fields(&p)?;
                if !self.db.update(PREF, who, &row)? {
                    self.db.insert(PREF, who, &row)?
                }
                return Ok(json!({"profile":p}));
            }
            "cancel" => {
                let id = args["id"].as_str().ok_or("Choose a meeting.")?;
                let _lock = self.db.lock(LOCK)?;
                let row = self.db.get(MEETING, id)?;
                if row
                    .as_ref()
                    .and_then(|f| f.get("owner"))
                    .and_then(J::as_str)
                    != Some(who)
                {
                    return Err("Only the organiser can cancel this meeting.".into());
                }
                self.db.delete(MEETING, id)?;
                return Ok(json!({"id":id}));
            }
            "book" | "week" => {}
            _ => return Err("Unknown calendar command.".into()),
        }
        let minutes = args["duration"]
            .as_i64()
            .filter(|n| (5..=480).contains(n))
            .ok_or("Choose a duration of 5 to 480 minutes.")?;
        let duration = minutes * 60;
        let members = self.members(who, args)?;
        if cmd == "week" {
            let day = args["day"]
                .as_str()
                .unwrap_or("")
                .parse::<Date>()
                .map_err(|_| "Choose a date.")?;
            let next = day.checked_add(7_i64.days()).map_err(|_| "Invalid week.")?;
            let tz = &members[0].tz;
            let window = Span {
                start: midnight(day, tz)?,
                end: midnight(next, tz)?,
            };
            let mut s = self.external(who, &members, window);
            let _lock = self.db.lock(LOCK)?;
            self.recheck(who, args, &members)?;
            self.native(&mut s, who, &members, window)?;
            drop(_lock);
            let slots = s.slots(&members, window, duration, now)?;
            return Ok(json!({"agenda":s.agenda,"slots":slots,"unavailable":s.unavailable}));
        }
        let title = args["title"].as_str().unwrap_or("").trim();
        if title.is_empty() || title.chars().count() > 160 || title.chars().any(char::is_control) {
            return Err("Enter a meeting title of up to 160 characters.".into());
        }
        let start = args["start"]
            .as_i64()
            .filter(|n| *n > now && *n <= now + 366 * 86400 && n % 60 == 0)
            .ok_or("Choose a future time within one year.")?;
        let time = Span {
            start,
            end: start + duration,
        };
        if members.len() > 1 && !in_hours(&members, time)? {
            return Err("Choose a time within everyone's working hours.".into());
        }
        // Never hold the scheduling lock over network I/O. Serialise the final
        // local check and single insert across workers sharing the database.
        let mut s = self.external(who, &members, time);
        let _lock = self.db.lock(LOCK)?;
        self.recheck(who, args, &members)?;
        self.native(&mut s, who, &members, time)?;
        if !s.unavailable.is_empty() || !s.busy.is_empty() {
            return Err(UNAVAILABLE.into());
        }
        let id = Uuid::now_v7().to_string();
        let meeting = Meeting {
            title: title.into(),
            owner: who.into(),
            people: members.into_iter().map(|m| m.name).collect(),
            time,
        };
        self.db.insert(MEETING, &id, &fields(&meeting)?)?;
        Ok(json!({"id":id}))
    }
    fn recheck(&self, who: &str, args: &J, members: &[Member]) -> Result<(), String> {
        if self
            .members(who, args)?
            .iter()
            .zip(members)
            .any(|(a, b)| a.profile != b.profile)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests;
