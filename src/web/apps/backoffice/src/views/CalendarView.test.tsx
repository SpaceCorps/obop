// @vitest-environment jsdom
// The calendar view, mounted on records it holds: what an event says and how it looks.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { setTime, type FieldMeta, type ModelMeta, type Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
import { CalendarView } from "./CalendarView.tsx";
import type { ViewProps } from "./types.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, extra: Partial<FieldMeta> = {}): FieldMeta => ({
  name,
  kind: "text",
  description: "",
  class: "none",
  personal_data: false,
  required: false,
  ...extra,
});
const show: ModelMeta = {
  name: "events_event",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    field("name", { required: true }),
    field("starts", { kind: "datetime", required: true }),
    field("ends", { kind: "datetime" }),
  ],
  actions: [],
};

let container: HTMLDivElement;
let root: Root;

async function mount(model: ModelMeta, rows: Row[], others: ModelMeta[] = []) {
  const props = {
    model,
    title: "Event",
    fields: model.fields,
    rows,
    state: emptyState(),
    setState: () => {},
    selectedId: "",
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    newWith: () => {},
  } as unknown as ViewProps;
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={[{ id: "events", name: "Events", models: [model, ...others] }]}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={(name) => `#/x/${name}`}
      >
        <CalendarView {...props} />
      </DataProvider>,
    );
  });
}
const button = (label: string) =>
  [...container.querySelectorAll("button")].find((b) => b.textContent === label)!;
const click = (el: Element) =>
  act(async () => {
    el.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
  });
const chips = () => [...container.querySelectorAll(".cal-ev")].map((e) => e.textContent);

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en");
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date("2026-12-26T12:00:00Z"));
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("a night over midnight", () => {
  it("says when it ends, in the month too", async () => {
    await mount(show, [
      { id: "n", name: "Club night", starts: "2026-12-26T23:00:00Z", ends: "2026-12-27T05:00:00Z" },
    ]);
    await click(button("Month"));
    // Saturday ends this region's week, so the bar goes on into the next row without its times.
    expect(chips()).toEqual(["23:00–05:00 Club night", "Club night"]);
  });

  it("comes first on the day it runs into, on a phone", async () => {
    vi.stubGlobal("matchMedia", (q: string) => ({
      matches: q.includes("max-width"),
      addEventListener() {},
      removeEventListener() {},
    }));
    await mount(show, [
      { id: "m", name: "Morning run", starts: "2026-12-23T09:00:00Z" },
      { id: "n", name: "Club night", starts: "2026-12-22T23:00:00Z", ends: "2026-12-23T05:00:00Z" },
    ]);
    const day = [...container.querySelectorAll(".weeklist > li")].find(
      (li) => li.getAttribute("data-day") === "2026-12-23",
    )!;
    expect([...day.querySelectorAll(".cal-ev .evt")].map((e) => e.textContent)).toEqual([
      "23:00–05:00 Club night",
      "09:00 Morning run",
    ]);
  });
});

const resource: ModelMeta = {
  name: "appointments_resource",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [field("name", { required: true })],
  actions: [],
};
const appointment: ModelMeta = {
  name: "appointments_appointment",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields: [
    field("resource_id", { kind: "ref", to: "appointments_resource", required: true }),
    field("title", { required: true }),
    field("day", { kind: "date", required: true }),
    field("start_minute", { kind: "number", ui: { display: "time_of_day" } }),
    field("end_minute", { kind: "number", ui: { display: "time_of_day" } }),
    field("attendee_name"),
    field("state", {
      kind: "select",
      options: ["scheduled", "done", "no_show"],
      governed: true,
    }),
  ],
  actions: [
    {
      id: "appointments_appointment.done",
      description: "",
      needs_approval: false,
      field: "state",
      from: "scheduled",
      to: "done",
    },
  ],
  ui: {
    subtitle: "{resource_id} · {attendee_name}",
    calendar: { start: "day", color: "resource_id" },
  },
};
const booked = (id: string, at: number, resource_id: string, state: string): Row => ({
  id,
  resource_id,
  title: `Fitting ${id}`,
  day: "2026-12-23",
  start_minute: at,
  end_minute: at + 60,
  attendee_name: "Jonas Weber",
  state,
});
const bays = [
  { id: "b3", name: "Bay 3" },
  { id: "b2", name: "Bay 2" },
];
const appointments = () => {
  vi.setSystemTime(new Date("2026-12-23T12:00:00Z"));
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify({ value: { rows: bays, total: 2 } }))),
  );
  return mount(
    appointment,
    [
      booked("a", 540, "b3", "scheduled"),
      booked("b", 660, "b2", "done"),
      booked("c", 780, "b2", "no_show"),
    ],
    [resource],
  );
};
const block = (id: string) =>
  [...container.querySelectorAll<HTMLElement>(".tg-ev")].find((e) =>
    e.textContent!.includes(`Fitting ${id}`),
  )!;

describe("an appointment in the week", () => {
  it("says where and who, dims what is over and leaves out the no-show", async () => {
    await appointments();
    await vi.waitFor(() =>
      expect(block("a").getAttribute("aria-label")).toBe(
        "09:00–10:00, Fitting a, Bay 3 · Jonas Weber",
      ),
    );
    expect(block("a").classList.contains("done")).toBe(false);
    expect(block("b").classList.contains("done")).toBe(true);
    expect(block("c")).toBeUndefined();
    expect(container.querySelector(".cal-gone")!.textContent).toContain("(1)");
  });

  it("dims by the status alone, whatever steps the person may take", async () => {
    const leave: ModelMeta = {
      ...appointment,
      fields: appointment.fields.map((f) =>
        f.name === "state"
          ? { ...f, options: ["requested", "approved", "done"], ui: { tones: { approved: "ok" } } }
          : f,
      ),
      // This person may take no step at all.
      actions: [],
    };
    vi.setSystemTime(new Date("2026-12-23T12:00:00Z"));
    await mount(
      leave,
      [booked("a", 540, "b3", "approved"), booked("b", 660, "b2", "done")],
      [resource],
    );
    await vi.waitFor(() => expect(block("b").classList.contains("done")).toBe(true));
    expect(block("a").classList.contains("done")).toBe(false);
  });

  it("colours the resources in turn and names the colours", async () => {
    await appointments();
    await vi.waitFor(() =>
      expect(
        [...container.querySelectorAll(".cal-legend li")].map((e) => [e.textContent, e.className]),
      ).toEqual([
        ["Bay 2", "t-1"],
        ["Bay 3", "t-2"],
      ]),
    );
    expect(block("a").classList.contains("t-2")).toBe(true);
    expect(block("b").classList.contains("t-1")).toBe(true);
  });

  it("on a phone shows the month as counts and opens the day that is tapped", async () => {
    vi.stubGlobal("matchMedia", (q: string) => ({
      matches: q.includes("max-width"),
      addEventListener() {},
      removeEventListener() {},
    }));
    await appointments();
    await click(button("Month"));
    const day = container.querySelector<HTMLButtonElement>(".compact .daycell.today button")!;
    expect(day.getAttribute("aria-label")).toContain("2 records");
    expect(container.querySelectorAll(".compact .cal-ev")).toHaveLength(0);
    await click(day);
    expect(container.querySelector(".weeklist")).not.toBeNull();
    expect(chips().join()).toContain("Fitting a");
  });
});

describe("the calendar's clock (U184)", () => {
  afterEach(() => setTime(undefined));

  it("marks the company's today and minute, and names its zone", async () => {
    // 11:00 UTC is 01:00 the next day in Kiritimati, whatever the device's zone is.
    setTime("Pacific/Kiritimati");
    vi.setSystemTime(new Date("2026-12-24T11:00:00Z"));
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify({ value: { rows: [], total: 0 } }))),
    );
    await mount(appointment, [], [resource]);
    expect(container.querySelector(".tg-dayhead.today b")!.textContent).toBe("25");
    expect(container.querySelector<HTMLElement>(".tg-now")!.style.insetBlockStart).toBe("48px");
    expect(container.textContent).toContain("Times in Pacific/Kiritimati.");
  });
});
