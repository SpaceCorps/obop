import { useSyncExternalStore } from "react";
import { t } from "@obop/ui";
import { heldLeaveQuestions, type LeaveQuestion } from "./leaveGuard.ts";

/**
 * The URL holds where you are, so links and the back button work:
 * `#/crm/lead?view=kanban&id=…&st={…}`. `st` is the encoded search state (facets, grouping, sort).
 */
export type Route = {
  app: string;
  model: string;
  view: string;
  id: string;
  tab: string;
  st: string;
  /** The page of a list, 1-based; empty is the first. */
  page: string;
  /** A section inside a Customize tab, for example a heading of the module guide. */
  section: string;
  /** "1": the open record fills the page instead of the side panel (`&full=1`); empty: the panel. */
  full: string;
  /** A field of the open record to bring into view and focus (`&field=tax_id`, Q19). */
  field: string;
  /** The Monday of the week a week view shows (`&week=2026-11-23`); empty: the current week. */
  week: string;
  /** Calendar month in the time grid (YYYY-MM). */
  month?: string;
};

/** The route name of an app's generated overview page: `#/<app>/overview`. */
export const OVERVIEW = "overview";

/** Whether the route shows an app's overview page. */
export const isOverview = (r: Pick<Route, "app" | "model">): boolean =>
  !!r.app && r.app !== "customize" && r.model === OVERVIEW;

/** The address of an app's overview page. */
export const overviewHref = (app: string): string => href({ app, model: OVERVIEW });

/** Whether the open record is shown as a full page. */
export const isFull = (r: Pick<Route, "full">): boolean => r.full === "1";

/** The same route with the record as a full page (`on`) or in the side panel. */
export const withFull = (r: Partial<Route>, on: boolean): Partial<Route> => ({
  ...r,
  full: on ? "1" : "",
});

export function parse(hash: string): Route {
  const [path = "", query = ""] = hash.replace(/^#\/?/, "").split("?");
  const [app = "", model = ""] = path.split("/");
  const q = new URLSearchParams(query);
  return {
    app,
    model,
    view: q.get("view") ?? "",
    id: q.get("id") ?? "",
    tab: q.get("tab") ?? "",
    st: q.get("st") ?? "",
    page: q.get("page") ?? "",
    section: q.get("section") ?? "",
    full: q.get("full") === "1" ? "1" : "",
    field: /^[a-z][a-z0-9_]*$/.test(q.get("field") ?? "") ? q.get("field")! : "",
    week: q.get("week") ?? "",
    month: q.get("month") ?? "",
  };
}

/** Whether two addresses are the same place, however they are written (`#`, `#/`, an empty view). */
export function sameRoute(a: string, b: string): boolean {
  const x = parse(a);
  const y = parse(b);
  return (Object.keys(x) as (keyof Route)[]).every((k) => x[k] === y[k]);
}

export function href(r: Partial<Route>): string {
  const q = new URLSearchParams();
  if (r.view) q.set("view", r.view);
  if (r.id) q.set("id", r.id);
  if (r.tab) q.set("tab", r.tab);
  if (r.st) q.set("st", r.st);
  if (r.page && r.page !== "1") q.set("page", r.page);
  if (r.section) q.set("section", r.section);
  if (r.full === "1") q.set("full", "1");
  if (r.field) q.set("field", r.field);
  if (r.week) q.set("week", r.week);
  if (r.month) q.set("month", r.month);
  const qs = q.toString();
  return `#/${[r.app, r.model].filter(Boolean).join("/")}${qs ? `?${qs}` : ""}`;
}

/**
 * Unsaved work registers here; leaving the page asks first. So does anything that is lost for good
 * when the person leaves (`leaveGuard.ts`, a signing link that was not copied).
 *
 * `saving` is the save that is on its way, if any: a promise that settles when the save is over,
 * whatever came of it. Its changes are still `dirty`, yet they are being saved, so "leave and
 * discard them?" would be a question about nothing (Create, then Escape before the server has
 * answered). Leaving waits for the save instead, and what the save left decides what is asked.
 *
 * `save` saves the unsaved work (true when it is saved), where that can be done from here: the
 * question then offers it, and `ask` may answer "save" (U106). `made` tells of the form in a
 * picker's dialog: the record it has made while it still holds something that could not be saved in
 * it, whether it is saving itself (and not a form below it), and whether its record was deleted.
 */
export const nav: {
  dirty: (() => boolean) | null;
  saving: (() => Promise<void> | null) | null;
  save: (() => Promise<boolean>) | null;
  made: (() => { id: string; unsaved: boolean; saving: boolean; gone: boolean }) | null;
  ask:
    | ((message: string, leave: string, stay: string, save?: string) => Promise<boolean | "save">)
    | null;
} = { dirty: null, saving: null, save: null, made: null, ask: null };

/**
 * What to ask before the address changes, in order; nothing to ask means go ahead. Unsaved changes
 * and things that are lost for good (`leaveGuard.ts`, one question for each) can all be true. When
 * the first hold has words for a person who also has unsaved changes, one question names both;
 * otherwise the unsaved changes are asked about first and every hold after them, so none is dropped.
 */
function leaveQuestions(): (LeaveQuestion & { save?: string })[] {
  const held = heldLeaveQuestions();
  if (!nav.dirty?.()) return held;
  const [first, ...rest] = held;
  if (first?.whenUnsaved)
    return [{ message: first.whenUnsaved, leave: t("Leave anyway"), stay: t("Stay") }, ...rest];
  const unsaved = nav.save
    ? {
        message: t("Your changes are not saved yet."),
        leave: t("Discard changes"),
        stay: t("Keep editing"),
        save: t("Save and continue"),
      }
    : {
        message: t("You have unsaved changes. Leave and discard them?"),
        leave: t("Leave and discard"),
        stay: t("Keep editing"),
      };
  return [unsaved, ...held];
}

/**
 * Ask each question in turn. The page is left only when the person says leave to every one, or has
 * the changes saved and they are.
 */
async function askAll(questions: (LeaveQuestion & { save?: string })[]): Promise<boolean> {
  for (const q of questions) {
    const answer = await nav.ask?.(q.message, q.leave, q.stay, ...(q.save ? [q.save] : []));
    if (!answer || (answer === "save" && !(await nav.save?.()))) return false;
  }
  return true;
}

/** `stays`: the page goes on with all it holds under the new address, so nothing waits or is asked. */
export type Go = (r: Partial<Route>, opts?: { replace?: boolean; stays?: boolean }) => void;

// One route for the page, however many components read it: the shell and an open record both do
// (App.tsx, RecordPanel.tsx). A change of the address is one departure, so it is guarded once, and
// no reader sees the new address before the person has answered.
let route = parse("");
/** The address `route` was read from: the one to put back while a question is open. */
let last = "";
/** The history entry of `last`, by the browser's own key: the one to go back to. */
let entry = "";
/** The way back to `entry` while it is under way. */
let returning: Promise<void> | null = null;
/** The next change of the address was already answered with leave. */
let skip = false;
const readers = new Set<() => void>();

// The browser says that the address changed (`hashchange`) once it already stands on the other
// history entry. To ask first, the page goes back to its own entry, and to the other one after
// "leave". Nothing is written over an entry, so Back and Forward find what was there before. The
// keys are those of the Navigation API: they stay with an entry whatever is added around it, and
// over a reload. A browser without that API gets the old address written over the other entry.
const entryKey = (): string => window.navigation?.currentEntry?.key ?? "";
const hasEntry = (key: string): boolean =>
  !!key && !!window.navigation?.entries().some((e) => e.key === key);

/** Go to an entry; settles when the browser is there, or was sent elsewhere on the way. */
async function goToEntry(key: string): Promise<void> {
  const way = window.navigation.traverseTo(key);
  way.finished?.catch(() => {});
  await way.committed?.catch(() => {});
}

/** Put the address of the page on screen back; settles when it is there. */
async function putBack(): Promise<void> {
  if (entryKey() === entry || !hasEntry(entry)) {
    history.replaceState(null, "", last || "#/");
    entry = entryKey();
    return;
  }
  const way = goToEntry(entry);
  returning = way;
  await way;
  if (returning === way) returning = null;
}

/** Go on to where the browser stood before `putBack`. */
async function goOn(target: string, key: string): Promise<void> {
  if (key !== entry && hasEntry(key)) await goToEntry(key);
  else location.hash = target;
}

/** How often the page has gone to another address. */
let turns = 0;
export const turnsSoFar = (): number => turns;

function show(hash: string) {
  turns++;
  last = hash;
  entry = entryKey();
  route = parse(hash);
  for (const changed of readers) changed();
}

function current(): Route {
  // Nobody has listened until now, so the address may have changed unseen.
  if (!readers.size && last !== location.hash) show(location.hash);
  return route;
}

function subscribe(changed: () => void): () => void {
  if (!readers.size) {
    skip = false;
    entry = entryKey();
    addEventListener("hashchange", onHashChange);
  }
  readers.add(changed);
  return () => {
    readers.delete(changed);
    if (!readers.size) removeEventListener("hashchange", onHashChange);
  };
}

function onHashChange() {
  const target = location.hash;
  const key = entryKey();
  // Back on the entry of the page on screen (`putBack`): nothing changed.
  if (key && key === entry && target === last) return;
  if (skip) {
    skip = false;
    show(target);
    return;
  }
  const saving = nav.saving?.();
  if (saving) {
    // Put the old address back until the save is over, then go there again: asked then, if
    // the save was refused and the changes are unsaved after all.
    void Promise.all([putBack(), saving]).then(() => {
      if (location.hash !== target) void goOn(target, key);
    });
    return;
  }
  const questions = nav.ask ? leaveQuestions() : [];
  if (questions.length) {
    // Put the old address back until the person decides.
    void Promise.all([putBack(), askAll(questions)]).then(([, leave]) => {
      if (!leave) return;
      // The browser has that address already: no `hashchange` follows, so show the page from here.
      if (location.hash === target) {
        void goOn(target, key).then(() => {
          skip = false;
          show(target);
        });
        return;
      }
      skip = true;
      void goOn(target, key);
    });
    return;
  }
  show(target);
}

// Navigating from code updates the route at once (no wait for the hashchange event).
const go: Go = (r, opts) => {
  // On the way back to the page on screen: from there, or its place in the history is lost.
  if (returning) {
    void returning.then(() => go(r, opts));
    return;
  }
  const h = href(r);
  const apply = () => {
    if (opts?.replace) history.replaceState(null, "", h);
    else if (h !== location.hash) history.pushState(null, "", h);
    show(h);
  };
  // Going to the address that is already shown (saving a record goes to its own address) leaves
  // nothing behind, so nothing is asked.
  const leaving = !opts?.stays && !sameRoute(h, location.hash);
  // A save is on its way: go when it is over (see `nav.saving`).
  const saving = leaving ? nav.saving?.() : null;
  if (saving) {
    void saving.then(() => go(r, opts));
    return;
  }
  const questions = nav.ask && leaving ? leaveQuestions() : [];
  if (questions.length) {
    void askAll(questions).then((leave) => {
      if (leave) apply();
    });
  } else apply();
};

export function useRoute(): [Route, Go] {
  return [useSyncExternalStore(subscribe, current), go];
}
