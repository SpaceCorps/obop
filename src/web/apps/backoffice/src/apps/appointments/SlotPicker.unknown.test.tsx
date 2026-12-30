// @vitest-environment jsdom
// The booking form with its free times when a request behind them fails, in the real record page:
// a time that is not known to be free is not offered, the person reads why and can try again.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "../../api.ts";
import type { App } from "../../Chrome.tsx";
import { DataProvider, useData } from "../../data.tsx";
import { ModelPage } from "../../ModelPage.tsx";
import { backoff } from "../../net.ts";
import type { Route } from "../../route.ts";
import "../../registrations/appointments.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
Element.prototype.scrollIntoView ??= () => {};

const field = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const clock = { kind: "number", required: true, ui: { display: "time_of_day" } } as const;
const model = (name: string, title: string, fields: FieldMeta[]): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [field(title, { required: true }), ...fields],
  actions: [],
  ui: { title: `{${title}}`, default_view: "list" },
});
const appointment = model("appointments_appointment", "title", [
  field("resource_id", { kind: "ref", to: "appointments_resource", required: true }),
  field("day", { kind: "date", required: true }),
  field("start_minute", clock),
  field("end_minute", clock),
]);
const resource = model("appointments_resource", "name", [field("capacity", { kind: "number" })]);
const module: ModuleMeta = {
  id: "appointments",
  name: "Appointments",
  models: [appointment, resource],
};
const app = { id: "appointments", name: "Appointments", color: "#000000", module } as App;
const route = {
  app: "appointments",
  model: "appointments_appointment",
  view: "list",
  id: "mine",
  tab: "",
  st: "",
  page: "",
  section: "",
  full: "",
  field: "",
  week: "",
} as Route;

const MONDAY = "2030-01-07";
const TUESDAY = "2030-01-08";
const booking = (id: string, day: string, start: number, end: number): Row =>
  ({
    id,
    title: `Booking ${id}`,
    resource_id: "r1",
    day,
    start_minute: start,
    end_minute: end,
  }) as Row;
const page = (rows: Row[]) => Response.json({ value: { rows, total: rows.length }, denied: [] });
const broken = () => Response.json({ error: "The server had a problem" }, { status: 500 });

type Filter = { field: string; op: string; value: unknown };
let rows: Row[];
let capacity: number;
/** The answer to the day's bookings, or to the capacity; the made-up server's own by default. */
let bookings: (day: string) => Response | Promise<Response>;
let places: () => Response | Promise<Response>;
let refreshAll: () => void;
let container: HTMLDivElement;
let root: Root;

const bookedOn = (day: string) => page(rows.filter((r) => r.day === day));
const room = () => page([{ id: "r1", name: "Studio", capacity } as Row]);
/** An answer that arrives when the test says so. */
function later() {
  let send!: (r: Response) => void;
  const answer = new Promise<Response>((r) => (send = r));
  return {
    // A copy for each request: the body of an answer is read once.
    answer: () => answer.then((r) => r.clone()),
    send: async (r: Response) => {
      await act(async () => send(r));
      await settle();
    },
  };
}

const wait = (ms: number) => act(async () => new Promise<void>((done) => setTimeout(done, ms)));
const settle = async () => {
  for (let i = 0; i < 5; i++) await wait(0);
};
const until = async (ready: () => boolean) => {
  for (let i = 0; i < 1500 && !ready(); i++) await wait(20);
  expect(ready()).toBe(true);
};

function Refresh() {
  refreshAll = useData().refreshAll;
  return null;
}

const part = () => document.querySelector<HTMLElement>(".ap-slots")!;
const text = () => part().textContent ?? "";
const alert = () => part().querySelector('[role="alert"]');
const slots = () => [...part().querySelectorAll<HTMLButtonElement>(".ap-slot")];
const slot = (at: string) => slots().find((b) => b.textContent === at);
const free = () => slots().filter((b) => !b.disabled).length;
const button = (name: string) =>
  [...document.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);
const click = async (el: HTMLElement) => {
  await act(async () => {
    el.focus();
    el.click();
  });
  await settle();
};
const input = (name: string) =>
  document.querySelector<HTMLInputElement>(
    `.rp-stack input[id$="-${name}"], input[id$="-${name}"]`,
  )!;
const type = async (name: string, value: string) => {
  const el = input(name);
  await act(async () => {
    el.focus();
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.blur();
  });
  await settle();
};
/** Any write, or a connection that is back: everything on the screen is read again. */
const readAgain = async () => {
  await act(async () => refreshAll());
  await settle();
};

async function open() {
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[module]}
        apps={[app]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Refresh />
        <ModelPage app={app} model={appointment} route={route} go={() => {}} />
      </DataProvider>,
    ),
  );
  await until(() => !!document.querySelector(".ap-slots") && !text().includes("Loading"));
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  backoff.delays = [0, 0];
  capacity = 1;
  // The appointment that is open, from 09:00 to 09:30, and others at 10:00 to 11:00 on Monday and
  // at 14:00 to 15:00 on Tuesday.
  rows = [
    booking("mine", MONDAY, 540, 570),
    booking("a", MONDAY, 600, 660),
    booking("b", TUESDAY, 840, 900),
  ];
  bookings = bookedOn;
  places = room;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url);
      const body = JSON.parse(String(init?.body ?? "{}")) as { filter?: Filter[] };
      const by = (name: string) => body.filter?.find((f) => f.field === name && f.op === "eq");
      if (path.includes("appointments_resource")) return by("id") ? places() : room();
      if (by("resource_id")) return bookings(String(by("day")!.value));
      return page(rows);
    }),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

describe("free times that are known", () => {
  it("offers the free ones and fills the form, as before", async () => {
    await open();
    expect(text()).toContain("18 free slots");
    expect(slot("10:00")!.title).toBe("Booked");
    expect(slot("10:30")!.disabled).toBe(true);
    expect(alert()).toBeNull();
    await click(slot("11:00")!);
    expect(input("start_minute").value).toBe("11:00");
    expect(input("end_minute").value).toBe("11:30");
  });
});

describe("free times that are not known", () => {
  it("offers none when the bookings cannot be loaded", async () => {
    bookings = broken;
    await open();
    expect(free()).toBe(0);
    expect(text()).not.toContain("free slot");
    expect(alert()?.textContent).toContain("Could not load records");
  });

  it("offers none when the server cannot be reached", async () => {
    bookings = () => Promise.reject(new TypeError("Failed to fetch"));
    await open();
    expect(free()).toBe(0);
    expect(alert()?.textContent).toContain("Could not load records");
  });

  it("offers none when a later load fails, and shows them when they can be read again", async () => {
    await open();
    expect(free()).toBe(18);
    bookings = broken;
    await readAgain();
    expect(free()).toBe(0);
    expect(alert()).not.toBeNull();
    bookings = bookedOn;
    await readAgain();
    expect(alert()).toBeNull();
    expect(free()).toBe(18);
  });

  it("calls no place taken when the capacity cannot be loaded", async () => {
    capacity = 4;
    places = broken;
    await open();
    await type("start_minute", "10:00");
    await type("end_minute", "10:30");
    expect(slot("10:00")).toBeUndefined();
    expect(text()).not.toContain("Clashes with");
    expect(alert()?.textContent).toContain("Could not load records");
  });

  it("tries again with the button, and the focus goes to the heading", async () => {
    bookings = broken;
    await open();
    const answer = later();
    bookings = () => answer.answer();
    await click(button("Try again")!);
    expect(alert()).toBeNull();
    expect(text()).toContain("Loading");
    expect(free()).toBe(0);
    expect(document.activeElement?.textContent).toBe("Free times");
    await answer.send(broken());
    expect(alert()).not.toBeNull();
    bookings = bookedOn;
    await click(button("Try again")!);
    expect(alert()).toBeNull();
    expect(free()).toBe(18);
    expect(slot("10:00")!.title).toBe("Booked");
  });

  it("still says that the end is not after the start", async () => {
    bookings = broken;
    await open();
    await type("end_minute", "08:00");
    expect(text()).toContain("The end is not after the start.");
    expect(text()).toContain("Could not load records");
  });
});

describe("another day", () => {
  it("shows the times of the day chosen last, whichever answer comes first", async () => {
    await open();
    const monday = later();
    const tuesday = later();
    bookings = (day) => (day === MONDAY ? monday.answer() : tuesday.answer());
    await readAgain();
    await type("day", TUESDAY);
    await tuesday.send(bookedOn(TUESDAY));
    expect(slot("14:00")!.disabled).toBe(true);
    expect(slot("10:00")!.disabled).toBe(false);
    await monday.send(bookedOn(MONDAY));
    expect(slot("14:00")!.disabled).toBe(true);
    expect(slot("10:00")!.disabled).toBe(false);
  });

  it("offers nothing while it loads, and says nothing of the failure of the day before", async () => {
    await open();
    const monday = later();
    const tuesday = later();
    bookings = (day) => (day === MONDAY ? monday.answer() : tuesday.answer());
    await readAgain();
    await type("day", TUESDAY);
    await monday.send(broken());
    expect(slots()).toHaveLength(0);
    expect(alert()).toBeNull();
    expect(text()).toContain("Loading");
    await tuesday.send(bookedOn(TUESDAY));
    expect(alert()).toBeNull();
    expect(slot("14:00")!.disabled).toBe(true);
  });

  it("fails and works by itself", async () => {
    bookings = (day) => (day === TUESDAY ? broken() : bookedOn(day));
    await open();
    await type("day", TUESDAY);
    expect(free()).toBe(0);
    expect(alert()).not.toBeNull();
    await type("day", MONDAY);
    expect(alert()).toBeNull();
    expect(free()).toBe(18);
  });
});
