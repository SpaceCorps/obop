export type Source = { id: string; title: string; origin?: string; paused?: boolean };
export type Signal = { kind: string; name: string; tags: string[] };
export type Query = {
  source: string;
  name: string;
  kind: string;
  channel: string;
  aggregate: string;
  group: string;
  filter: Record<string, string>;
  distinct: string;
};
export type Widget = { title: string; display: string; wide: boolean; query: Query; goal: number };
export type Board = { id: string; title: string; members?: string; widgets: Widget[] };
export type Result = {
  value: number | null;
  previous: number | null;
  groups: { key: string; value: number }[];
};
export type Report = {
  from_ms: number;
  to_ms: number;
  results: Result[];
  signals: Signal[];
  sources: { source: string; count: number; last: number; errors: number }[];
};
export type Log = {
  source: string;
  point: { at: number; level: string; name: string; message: string; tags: Record<string, string> };
};

export const displays = ["Number", "Line", "Bar", "Pie", "Table", "Gauge", "Heatmap", "Funnel"];
export function tile(title = "", name = "", kind = "", display = "Number", group = ""): Widget {
  return {
    title,
    display,
    wide: false,
    goal: 100,
    query: {
      source: "",
      name,
      kind,
      aggregate: "count",
      group,
      filter: {},
      channel: "",
      distinct: "",
    },
  };
}
export function template(site: boolean): Widget[] {
  return site
    ? [
        tile("Page views", "page_view", "event"),
        tile("Sign-ups", "signup_completed", "event"),
        tile("Trials started", "trial_started", "event"),
        tile("Page views over time", "page_view", "event", "Line", "day"),
        tile("Events by name", "", "event", "Bar", "name"),
      ]
    : [
        tile("All signals"),
        tile("Events", "", "event"),
        tile("Log entries", "", "log"),
        tile("Signals by source", "", "", "Bar", "source"),
        tile("Activity over time", "", "", "Line", "hour"),
      ];
}

// Boards can be written by CLI clients too. Never spread untrusted widget
// objects into a request or assume their shape when drawing the page.
export function widgets(raw: unknown): Widget[] | null {
  if (!Array.isArray(raw) || raw.length > 32) return null;
  const valid = raw.every(
    (w: Widget) =>
      w &&
      typeof w.title === "string" &&
      displays.includes(w.display) &&
      typeof w.wide === "boolean" &&
      Number.isFinite(w.goal) &&
      w.query &&
      [
        w.query.name,
        w.query.source,
        w.query.kind,
        w.query.aggregate,
        w.query.group,
        w.query.channel,
        w.query.distinct,
      ].every((x) => typeof x === "string") &&
      w.query.filter &&
      typeof w.query.filter === "object" &&
      !Array.isArray(w.query.filter) &&
      Object.values(w.query.filter).every((x) => typeof x === "string"),
  );
  return valid ? (raw as Widget[]) : null;
}
// Count charts can fill empty intervals with zero. A missing gauge, sum or
// percentile does not imply a numeric reading.
export function points(w: Widget, r: Result, from: number, to: number) {
  const step =
    w.query.group === "minute"
      ? 60000
      : w.query.group === "hour"
        ? 3600000
        : w.query.group === "day"
          ? 86400000
          : 0;
  if (!step || w.display !== "Line" || w.query.aggregate !== "count" || r.value == null)
    return r.groups;
  const start = from - (from % step);
  const count = Math.floor((to - start) / step) + 1;
  if (count > 512) return r.groups;
  const values = new Map(r.groups.map((x) => [x.key, x.value]));
  return Array.from({ length: count }, (_, i) => {
    const key = String(start + i * step);
    return { key, value: values.get(key) ?? 0 };
  });
}
export function move<T>(items: T[], from: number, to: number) {
  const result = items.slice();
  if (from >= 0 && to >= 0 && from < items.length && to < items.length)
    result.splice(to, 0, ...result.splice(from, 1));
  return result;
}
export const number = (v: number) => v.toLocaleString(undefined, { maximumFractionDigits: 2 });
export function delta(v: Result) {
  if (v.previous == null || v.value == null || v.previous === 0) return "";
  const change = (100 * (v.value - v.previous)) / Math.abs(v.previous);
  return (change > 0 ? "+" : "") + number(change) + "%";
}
