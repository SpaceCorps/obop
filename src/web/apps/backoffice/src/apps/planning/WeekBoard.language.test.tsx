// @vitest-environment jsdom
// The week plan follows the language and region obop is set to, not the browser's: its days, the
// order of its names, and what the server refused.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vite-plus/test";
import { I18nProvider, provideCatalogue, setLanguage, setRegion, type Lang } from "@obop/ui";
import { NETWORK_MESSAGE } from "../../net.ts";
import de from "../../../locales/de/messages.json";
import sv from "../../../locales/sv/messages.json";
import type { ModelPageProps } from "../../extensions.ts";

const REFUSED = 'state must be open to do this, it is "published"';
let answer: unknown;
vi.mock("../../api.ts", async (original) => ({
  ...(await original<object>()),
  search: async () => answer,
}));
const notify = vi.fn();
const data = {
  token: "t",
  mutations: 0,
  models: new Map(),
  lang: "en",
  refText: (_model: string, id: string) => id,
  notify,
  run: async () => ({ kind: "error", status: 409, message: REFUSED }),
};
vi.mock("../../data.tsx", async (original) => ({
  ...(await original<object>()),
  useData: () => data,
}));
const { WeekBoard } = await import("./WeekBoard.tsx");
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLElement;
let root: Root;
const shift = (id: string, employee: string) => ({
  id,
  name: "Morning",
  work_date: "2026-12-22",
  state: "open",
  employee_id: employee,
});
async function show(lang: Lang, region = "auto") {
  await setLanguage(lang, false);
  setRegion(region);
  const props = {
    app: { id: "planning" },
    route: { week: "2026-12-21" },
    go: () => {},
    model: {
      name: "planning_shift",
      fields: [{ name: "state", options: [] }],
      actions: [{ id: "planning_shift.publish" }],
      can_create: false,
    },
  } as unknown as ModelPageProps;
  await act(async () =>
    root.render(
      <I18nProvider>
        <WeekBoard {...props} />
      </I18nProvider>,
    ),
  );
}
const heads = () => [...host.querySelectorAll("thead th")].slice(1);
const seen = (th: Element) => [...th.children].map((x) => x.textContent).join(" ");
const names = () => [...host.querySelectorAll("tbody th")].slice(1).map((x) => x.textContent);

beforeAll(() => {
  provideCatalogue("de", de);
  provideCatalogue("sv", sv);
});
beforeEach(() => {
  // The browser is English, whatever this computer is set to.
  vi.spyOn(navigator, "language", "get").mockReturnValue("en-US");
  answer = { rows: [] };
  notify.mockClear();
  host = document.createElement("div");
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  await setLanguage("en", false);
  setRegion("auto");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it.each([
  ["de", "auto", "Mo 21. Dez.", "So 27. Dez.", "Montag, 21. Dezember"],
  ["sv", "auto", "mån 21 dec.", "sön 27 dec.", "måndag 21 december"],
  ["en", "en-GB", "Mon 21 Dec", "Sun 27 Dec", "Monday 21 December"],
  ["en", "en-US", "Mon Dec 21", "Sun Dec 27", "Monday, December 21"],
] as const)("heads the days in %s (region %s)", async (lang, region, monday, sunday, full) => {
  await show(lang, region);
  expect(heads()).toHaveLength(7);
  expect(seen(heads()[0]!)).toBe(monday);
  expect(seen(heads()[6]!)).toBe(sunday);
  // A screen reader gets the whole day, not the abbreviation.
  expect(heads()[0]!.getAttribute("aria-label")).toBe(full);
});

it("keeps the days of an English browser as they were", async () => {
  const own = Intl.DateTimeFormat().resolvedOptions().locale;
  const browser = own.startsWith("en") ? own : "en-US";
  vi.spyOn(navigator, "language", "get").mockReturnValue(browser);
  await show("en");
  const monday = new Date("2026-12-21T12:00:00");
  const text = (o: Intl.DateTimeFormatOptions) => monday.toLocaleDateString(browser, o);
  expect(seen(heads()[0]!)).toBe(
    `${text({ weekday: "short" })} ${text({ day: "numeric", month: "short" })}`,
  );
});

it.each([
  ["de", "Montag 21. Dez."],
  ["sv", "måndag 21 dec."],
] as const)("writes the whole weekday in the list of a phone (%s)", async (lang, monday) => {
  vi.stubGlobal("matchMedia", () => ({
    matches: true,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
  await show(lang);
  expect(host.querySelector(".pl-days h2")!.textContent).toBe(monday);
});

it("says why the week could not be loaded in the language of obop, also after a switch", async () => {
  answer = { error: NETWORK_MESSAGE, status: 0 };
  await show("de");
  expect(host.textContent).toContain("Der Server ist nicht erreichbar.");
  expect(host.textContent).not.toContain(NETWORK_MESSAGE);
  await act(async () => setLanguage("sv", false));
  expect(host.textContent).toContain("Det gick inte att nå servern.");
  await act(async () => setLanguage("en", false));
  expect(host.textContent).toContain(NETWORK_MESSAGE);
});

it.each([
  ["de", "0 von 1 veröffentlicht. Status muss dafür Offen sein, ist aber Veröffentlicht"],
  ["sv", "0 av 1 publicerade. Status måste vara Öppen för att det här ska gå, men är Publicerad"],
  ["en", `Published 0 of 1. ${REFUSED}`],
] as const)("says why a shift was not published in %s", async (lang, message) => {
  answer = { rows: [shift("s1", "Ann")] };
  await show(lang);
  const press = async (b: Element | null | undefined) =>
    act(async () => (b as HTMLButtonElement).click());
  await press(host.querySelector(".pl-bar .btn-primary, .pl-bar .primary"));
  const dialog = document.querySelector('[role="alertdialog"]') ?? host;
  await press([...dialog.querySelectorAll("button")].at(-1));
  expect(notify.mock.calls).toEqual([[message, "error"]]);
});

it("sorts the names as the region does, also after a switch", async () => {
  answer = { rows: [shift("s1", "Zoe"), shift("s2", "Åsa"), shift("s3", "Ann")] };
  await show("sv");
  expect(names()).toEqual(["Ann", "Zoe", "Åsa"]);
  await act(async () => setRegion("en-GB"));
  expect(names()).toEqual(["Ann", "Åsa", "Zoe"]);
});
