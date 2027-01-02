import type { ModuleMeta, Settings } from "../api.ts";

export const repository = "SpaceCorps/obop";
export const project = "https://github.com/" + repository;

export function reportsEnabled(settings: Settings, host = location.hostname) {
  return typeof settings.bug_reports === "boolean"
    ? settings.bug_reports
    : host === "spacecorps-obop.sliplane.app";
}

// Compare semantic versions, including numeric prerelease identifiers. Builds of the
// same version and rollbacks must not look like new releases.
export function newer(next: string, previous: string): boolean {
  const split = (v: string) => /^(\d+)\.(\d+)\.(\d+)(?:-([\w.-]+))?(?:\+.+)?$/.exec(v);
  const a = split(next),
    b = split(previous);
  if (!a || !b) return false;
  for (const i of [1, 2, 3]) if (a[i] !== b[i]) return BigInt(a[i]) > BigInt(b[i]);
  if (!a[4] || !b[4]) return !a[4] && !!b[4];
  const left = a[4].split("."),
    right = b[4].split(".");
  for (let i = 0; i < Math.min(left.length, right.length); i++) {
    const x = left[i],
      y = right[i];
    if (x === y) continue;
    const nx = /^\d+$/.test(x),
      ny = /^\d+$/.test(y);
    if (nx && ny) return BigInt(x) > BigInt(y);
    return nx === ny ? x > y : ny;
  }
  return left.length > right.length;
}

export type History = { versions: Record<string, string>; pending: Record<string, string> };

export function observe(
  previous: History | undefined,
  core: string,
  modules: ModuleMeta[],
): History {
  const versions: Record<string, string> = { "@core": core };
  for (const m of modules) if (m.version && !m.versioned_with_core) versions[m.id] = m.version;
  const pending: Record<string, string> = {};
  for (const [id, v] of Object.entries(versions)) {
    const before = previous?.versions[id];
    if (typeof before !== "string") continue;
    const from = previous?.pending[id];
    if (newer(v, before) || (before === v && typeof from === "string")) {
      pending[id] = typeof from === "string" ? from : before;
    }
  }
  // 0.2.8 is the first release with notes. Earlier versions saved no baseline.
  // An empty string keeps the notice unread without guessing a previous version.
  if (!previous && core === "0.2.8") pending["@core"] = "";
  return { versions, pending };
}

function key(owner: string) {
  return "release-notices:" + location.pathname + ":" + owner;
}
export function historyFor(owner: string): History | undefined {
  try {
    const data = JSON.parse(localStorage.getItem(key(owner)) ?? "null");
    if (data?.versions && data?.pending) return data;
  } catch {
    /* Storage is optional on locked-down browsers. */
  }
  return undefined;
}
export function remember(owner: string, history: History) {
  try {
    localStorage.setItem(key(owner), JSON.stringify(history));
  } catch {
    /* session only */
  }
}
