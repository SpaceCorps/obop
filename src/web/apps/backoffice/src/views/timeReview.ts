import type { Row } from "../api.ts";

export type Issue = "overlap" | "duplicate" | "untimed" | "empty" | "midnight" | "long";
export type Finding = { entry: Row; issues: Set<Issue> };

/** Check each person's day across tasks and approval states. A duration alone
 * cannot establish a collision. Adjacent intervals share no working time. */
export function reviewTime(entries: Row[]): Finding[] {
  const days = new Map<string, Row[]>();
  const findings = new Map<string, Finding>();
  function flag(entry: Row, issue: Issue) {
    const finding = findings.get(entry.id) ?? { entry, issues: new Set<Issue>() };
    finding.issues.add(issue);
    findings.set(entry.id, finding);
  }
  for (const r of entries) {
    const key = JSON.stringify([r.worker, r.worked_on]);
    const day = days.get(key) ?? [];
    day.push(r);
    days.set(key, day);
  }
  for (const day of days.values()) {
    const total = day.reduce((n, r) => n + Number(r.minutes), 0);
    const seen = new Map<string, Row>();
    const timed: Row[] = [];
    for (const r of day) {
      if (total > 1440) flag(r, "long");
      if (!(Number(r.minutes) > 0)) {
        flag(r, "empty");
        continue;
      }
      const signature = JSON.stringify([r.task_id, r.start_minute, r.minutes, r.description ?? ""]);
      const first = seen.get(signature);
      if (first) {
        flag(first, "duplicate");
        flag(r, "duplicate");
      }
      seen.set(signature, r);
      if (r.start_minute == null || r.start_minute === "") {
        if (day.length > 1) flag(r, "untimed");
      } else {
        if (Number(r.start_minute) + Number(r.minutes) > 1440) flag(r, "midnight");
        timed.push(r);
      }
    }
    let latest: Row | undefined;
    const end = (r: Row) => Number(r.start_minute) + Number(r.minutes);
    for (const r of timed.sort((a, b) => Number(a.start_minute) - Number(b.start_minute))) {
      if (latest && Number(r.start_minute) < end(latest)) {
        flag(latest, "overlap");
        flag(r, "overlap");
      }
      if (!latest || end(r) > end(latest)) latest = r;
    }
  }
  return [...findings.values()];
}
