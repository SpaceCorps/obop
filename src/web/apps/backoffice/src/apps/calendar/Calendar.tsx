import { useEffect, useState } from "react";
import { Button, Notice, t, tx } from "@obop/ui";
import { call } from "../../api.ts";
import { useData } from "../../data.tsx";
import { fromZonedInput, toZonedInput, epochToInstant } from "../../instants.ts";
import { TimeGrid } from "../../views/TimeGrid.tsx";
import { addDaysIso, type CalEvent } from "../../views/calendarModel.ts";
import { PersonalGoogle } from "../../PersonalGoogle.tsx";
import { href } from "../../route.ts";
import "./calendar.css";

type Profile = { zone: string; open: number; close: number; shared: boolean };
type Settings = { account: string; directory: string[]; profile: Profile };
type Entry = {
  person: string;
  start: number;
  end: number;
  busy: boolean;
  details: null | { title: string; source: string; id?: string; owner?: string; people?: string[] };
};
type Week = { agenda: Entry[]; slots: number[]; unavailable: string[] };

const wall = (at: number, zone: string) => toZonedInput(epochToInstant(at), zone).slice(0, 16);
const minutes = (hhmm: string) => Number(hhmm.slice(0, 2)) * 60 + Number(hhmm.slice(3, 5));
const clock = (min: number) =>
  [Math.floor(min / 60), min % 60].map((n) => String(n).padStart(2, "0")).join(":");
function event(e: Entry, i: number, zone: string): CalEvent {
  const from = wall(e.start, zone),
    to = wall(e.end, zone);
  const start = from.slice(0, 10),
    end = to.slice(0, 10),
    row = { id: String(i) };
  const a = minutes(from.slice(11)),
    b = minutes(to.slice(11));
  if (!a && !b && start !== end) return { row, start, end: addDaysIso(end, -1) };
  return { row, start, end, startMin: a, endMin: b };
}
const source = (e: Entry) => (e.details?.source === "local" ? t("Calendar") : e.details?.source);
const caption = (e: Entry) =>
  e.details ? e.details.title || t("Untitled") : e.person + " · " + t("Busy");
async function request<T>(token: string, cmd: string, body: object = {}): Promise<T> {
  const reply = await call(token, "calendar." + cmd, body, 60000);
  if (reply.kind !== "ok")
    throw new Error(reply.kind === "error" ? reply.message : t("Could not load calendar."));
  return reply.value as T;
}
export default function Calendar({ page }: { page: string }) {
  const { token } = useData();
  const [settings, setSettings] = useState<Settings>();
  const [error, setError] = useState("");
  const [refresh, setRefresh] = useState(0);
  useEffect(() => {
    let live = true;
    void request<Settings>(token, "settings")
      .then((result) => {
        if (live) setSettings(result);
      })
      .catch((e: Error) => {
        if (live) setError(e.message);
      });
    return () => {
      live = false;
    };
  }, [token, refresh]);
  return (
    <section className="main panel team-calendar" aria-label={tx("app", "Calendar")}>
      {error && (
        <Notice tone="danger">
          {error}
          <Button
            onClick={() => {
              setError("");
              setRefresh(refresh + 1);
            }}
          >
            {t("Retry")}
          </Button>
        </Notice>
      )}
      {!settings && !error && <p className="pad">{t("Loading…")}</p>}
      {settings &&
        (page === "preferences" ? (
          <Preferences settings={settings} />
        ) : (
          <Schedule team={page === "team"} settings={settings} />
        ))}
    </section>
  );
}

function Preferences({ settings }: { settings: Settings }) {
  const { token, notify } = useData();
  const [profile, set] = useState(settings.profile);
  const [saving, save] = useState(false);
  const [error, setError] = useState("");
  async function commit() {
    save(true);
    setError("");
    try {
      await request(token, "configure", { profile });
      notify(t("Calendar settings saved."));
    } catch (e) {
      setError((e as Error).message);
    } finally {
      save(false);
    }
  }
  return (
    <div className="content pad">
      <div className="stack tc-settings">
        <h2>{t("Calendar settings")}</h2>
        <label>
          {t("Time zone")}
          <input
            className="input"
            list="tc-zones"
            value={profile.zone}
            onChange={(e) => set({ ...profile, zone: e.target.value })}
          />
        </label>
        <datalist id="tc-zones">
          {Intl.supportedValuesOf("timeZone").map((z) => (
            <option key={z} value={z} />
          ))}
        </datalist>
        <Button
          onClick={() =>
            set({ ...profile, zone: Intl.DateTimeFormat().resolvedOptions().timeZone })
          }
        >
          {t("Use device time zone")}
        </Button>
        <strong>{t("Working hours · Monday to Friday")}</strong>
        <div className="row">
          {(["open", "close"] as const).map((key) => (
            <label key={key}>
              {key === "open" ? t("Start") : t("End")}
              <input
                type="time"
                className="input"
                required
                value={clock(profile[key])}
                onChange={(e) => {
                  if (e.target.value) set({ ...profile, [key]: minutes(e.target.value) });
                }}
              />
            </label>
          ))}
        </div>
        <label>
          <input
            type="checkbox"
            checked={profile.shared}
            onChange={(e) => set({ ...profile, shared: e.target.checked })}
          />{" "}
          {t("Share busy times and let colleagues book meetings with me")}
        </label>
        <p className="muted">
          {t("Includes your connected Google calendar. Only participants see meeting titles.")}
        </p>
        {error && <Notice tone="danger">{error}</Notice>}
        <Button variant="primary" loading={saving} onClick={() => void commit()}>
          {t("Save")}
        </Button>
        <hr />
        <PersonalGoogle token={token} calendarOnly />
      </div>
    </div>
  );
}

function Schedule({ team, settings }: { team: boolean; settings: Settings }) {
  const { token, confirm, notify } = useData();
  const {
    directory,
    profile: { zone },
    account,
  } = settings;
  const today = wall(Math.floor(Date.now() / 1000), zone).slice(0, 10);
  const monday = addDaysIso(today, -((new Date(today).getUTCDay() + 6) % 7));
  const [day, setDay] = useState(monday);
  const [people, setPeople] = useState<string[]>([]);
  const [duration, setDuration] = useState(30);
  const [title, setTitle] = useState("");
  const [time, setTime] = useState("");
  const [selected, select] = useState("");
  const [week, show] = useState<Week>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [revision, refresh] = useState(0);
  const [agenda, setAgenda] = useState(() => window.innerWidth < 900);
  useEffect(() => setTime(""), [day, people, revision]);
  const [all, setAll] = useState(false);
  const days = Array.from({ length: 7 }, (_, i) => addDaysIso(day, i));
  useEffect(() => {
    let live = true;
    show(undefined);
    select("");
    setAll(false);
    const timer = setTimeout(() => {
      void request<Week>(token, "week", { day, duration, people })
        .then((data) => {
          if (live) show(data);
        })
        .catch((e: Error) => {
          if (live) setError(e.message);
        });
    }, 150);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [day, duration, people, token, revision]);
  function reload() {
    setError("");
    refresh((v) => v + 1);
  }
  async function write(cmd: string, body: object) {
    setBusy(true);
    setError("");
    try {
      await request(token, cmd, body);
      setTitle("");
      notify(cmd === "book" ? t("Meeting booked.") : t("Meeting cancelled."));
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
      refresh((v) => v + 1);
    }
  }
  const entries = week?.agenda.slice().sort((a, b) => a.start - b.start) ?? [];
  const chosen = entries[Number(selected || "-1")];
  const parse = fromZonedInput(time.replace("T", " "), zone);
  const start = "value" in parse ? Date.parse(parse.value) / 1000 : 0;
  const blocked = !week || week.unavailable.length > 0;
  const slots = week?.slots ?? [];
  // Offer one early, one midday and one later choice before listing every start.
  const suggestions = slots
    .filter((s, i) => i === 0 || Math.floor(s / 10800) !== Math.floor(slots[i - 1]! / 10800))
    .slice(0, 6);
  const choose = (at: number) => {
    select("");
    setTime(wall(at, zone).replace(" ", "T"));
  };
  const when = (at: number) => wall(at, zone);
  return (
    <>
      <div className="controlpanel">
        <div className="cp-top">
          <div className="crumbs">
            <strong>{team ? t("Team availability") : t("My calendar")}</strong>
          </div>
          <div className="actionrow">
            <Button onClick={() => setDay(addDaysIso(day, -7))}>{t("Previous week")}</Button>
            <Button onClick={() => setDay(monday)}>{t("Today")}</Button>
            <Button onClick={() => setDay(addDaysIso(day, 7))}>{t("Next week")}</Button>
            <Button onClick={() => setAgenda(!agenda)}>{agenda ? t("Week") : t("Agenda")}</Button>
            <Button onClick={reload}>{t("Refresh")}</Button>
          </div>
        </div>
        <div className="row tc-controls">
          <input
            type="date"
            className="input tc-date"
            aria-label={t("First day")}
            value={day}
            onChange={(e) => {
              if (e.target.value) setDay(e.target.value);
            }}
          />
          <span className="muted">{zone}</span>
          <a href={href({ app: "calendar", model: "preferences" })}>{t("Calendar settings")}</a>
        </div>
      </div>
      {error && <Notice tone="danger">{error}</Notice>}
      {!!week?.unavailable.length && (
        <Notice tone="warning">
          {t("Availability unknown. Check the connection and refresh.")}{" "}
          {week.unavailable.join(", ")}
        </Notice>
      )}
      <div className="tc-layout">
        <div className="tc-week">
          {!week ? (
            <p className="pad" role="status">
              {!error && t("Checking availability…")}
            </p>
          ) : agenda ? (
            <div className="pad stack">
              {!entries.length && <p>{t("No events this week.")}</p>}
              {entries.map((e, i) => (
                <button
                  type="button"
                  className="tc-entry"
                  key={i}
                  onClick={() => select(String(i))}
                >
                  <span>
                    {when(e.start)} –{" "}
                    {when(e.end).slice(0, 10) === when(e.start).slice(0, 10)
                      ? when(e.end).slice(11)
                      : when(e.end)}
                  </span>
                  <strong>{caption(e)}</strong>
                  <small>{source(e)}</small>
                </button>
              ))}
            </div>
          ) : (
            <TimeGrid
              days={days}
              today={today}
              zone={zone}
              events={entries.map((e, i) => event(e, i, zone))}
              selectedId={selected}
              label={(e) => caption(entries[Number(e.row.id)]!)}
              second={(e) => source(entries[Number(e.row.id)]!) ?? ""}
              tone={(e) => (entries[Number(e.row.id)]!.details ? "tc-own" : "tc-busy")}
              onOpen={select}
              onCreate={(date, min, end) => {
                select("");
                setTime(date + "T" + clock(min));
                if (end - min !== duration && end - min >= 5 && end - min <= 480)
                  setDuration(end - min);
              }}
            />
          )}
        </div>
        <aside className="tc-side stack">
          {team && (
            <>
              <strong>{t("People")}</strong>
              <span>
                {account} · {t("You")}
              </span>
              {!directory.length && (
                <p className="muted">
                  {t("Colleagues appear here when they share availability in Calendar settings.")}
                </p>
              )}
              {directory.map((name) => (
                <label key={name}>
                  <input
                    type="checkbox"
                    disabled={busy || (!people.includes(name) && people.length >= 11)}
                    checked={people.includes(name)}
                    onChange={(e) =>
                      setPeople(
                        e.target.checked ? [...people, name] : people.filter((n) => n !== name),
                      )
                    }
                  />{" "}
                  {name}
                </label>
              ))}
            </>
          )}
          {chosen ? (
            <>
              <strong>{caption(chosen)}</strong>
              <span>
                {when(chosen.start)} – {when(chosen.end)}
              </span>
              <span>{chosen.details?.people?.join(", ") ?? source(chosen)}</span>
              {chosen.details?.owner === account && (
                <Button
                  disabled={busy}
                  onClick={async () => {
                    if (
                      await confirm(
                        t("Cancel this meeting for everyone?"),
                        t("Cancel meeting"),
                        t("Back"),
                      )
                    )
                      void write("cancel", { id: chosen.details?.id });
                  }}
                >
                  {t("Cancel meeting")}
                </Button>
              )}
              <Button onClick={() => select("")}>{t("Close")}</Button>
            </>
          ) : (
            <>
              <strong>{t("Find a time")}</strong>
              {!team && (
                <a href={href({ app: "calendar", model: "team" })}>{t("Add colleagues")}</a>
              )}
              <label>
                {t("Duration (minutes)")}
                <select
                  className="input"
                  value={duration}
                  onChange={(e) => setDuration(Number(e.target.value))}
                >
                  {Array.from(new Set([15, 30, 45, 60, 90, 120, duration])).map((n) => (
                    <option key={n}>{n}</option>
                  ))}
                </select>
              </label>
              {!blocked && !slots.length && (
                <p>{t("No common times this week. Try a shorter meeting or another week.")}</p>
              )}
              {!blocked && slots.length > 0 && (
                <>
                  <div className="tc-slots">
                    {(all ? slots : suggestions).map((s) => (
                      <button
                        type="button"
                        key={s}
                        aria-pressed={start === s}
                        onClick={() => choose(s)}
                      >
                        {when(s).slice(5)}
                      </button>
                    ))}
                  </div>
                  {slots.length > suggestions.length && (
                    <Button onClick={() => setAll(!all)}>
                      {all ? t("Show fewer") : t("All available times")}
                    </Button>
                  )}
                </>
              )}
              <label>
                {t("Meeting title")}
                <input
                  className="input"
                  maxLength={160}
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                />
              </label>
              <label>
                {t("Start")}
                <input
                  className="input"
                  type="datetime-local"
                  value={time}
                  onChange={(e) => setTime(e.target.value)}
                />
              </label>
              {time && !start && <p>{t("Choose an unambiguous local time.")}</p>}
              <Button
                variant="primary"
                disabled={blocked || !title.trim() || !start || busy}
                loading={busy}
                onClick={() => void write("book", { title, start, duration, people })}
              >
                {t("Book meeting")}
              </Button>
              <small className="muted">
                {t("Adds this meeting to participants’ calendars here. Google is read-only.")}
              </small>
            </>
          )}
        </aside>
      </div>
    </>
  );
}
