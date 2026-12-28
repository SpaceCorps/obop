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

describe("a drag in the week (U187)", () => {
  const frozenWhenDone: ModelMeta = {
    ...appointment,
    guard: { immutable_when: { field: "state", values: ["done", "no_show"] } },
  };
  /** A mouse drag of a block, `by` pixels down, within its day. */
  const drag = async (el: Element, by: number) => {
    const at = (target: Element, type: string, y: number) =>
      act(async () => {
        const init = { bubbles: true, cancelable: true, clientX: 350, clientY: y, button: 0 };
        target.dispatchEvent(new MouseEvent(type, init));
      });
    const body = container.querySelector(".tg-body")!;
    await at(el, "pointerdown", 400);
    await at(body, "pointermove", 400 + by);
    await at(body, "pointerup", 400 + by);
  };

  beforeEach(() => {
    Object.assign(HTMLElement.prototype, { setPointerCapture() {} });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
      this: HTMLElement,
    ) {
      const width = this.classList.contains("tg-day") ? 100 : 700;
      return { top: 0, left: 0, width, height: 0, right: width, bottom: 0 } as DOMRect;
    });
  });
  afterEach(() => {
    vi.restoreAllMocks();
    delete (HTMLElement.prototype as { setPointerCapture?: unknown }).setPointerCapture;
  });

  it("leaves a frozen record where it is, and says where the others went, with Undo", async () => {
    vi.setSystemTime(new Date("2026-12-23T12:00:00Z"));
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify({ value: { rows: bays, total: 2 } }))),
    );
    const updates: Record<string, unknown>[] = [];
    const toasts: { text: string; action?: { label: string; onClick?: () => void } }[] = [];
    await act(async () => {
      root.render(
        <DataProvider
          token="t"
          modules={[{ id: "events", name: "Events", models: [frozenWhenDone, resource] }]}
          apps={[]}
          notify={(text, _tone, opts) => toasts.push({ text, action: opts?.action })}
          confirm={async () => true}
          linkFor={() => null}
        >
          <CalendarView
            {...({
              model: frozenWhenDone,
              title: "Appointment",
              fields: frozenWhenDone.fields,
              rows: [booked("a", 540, "b3", "scheduled"), booked("b", 660, "b2", "done")],
              state: emptyState(),
              setState: () => {},
              selectedId: "",
              onOpen: () => {},
              canCreate: true,
              canUpdate: true,
              update: async (_id: string, patch: Record<string, unknown>) => {
                updates.push(patch);
                return null;
              },
              newWith: () => {},
            } as unknown as ViewProps)}
          />
        </DataProvider>,
      );
    });
    expect(block("a").classList.contains("movable")).toBe(true);
    expect(block("b").classList.contains("movable")).toBe(false);
    expect(block("b").querySelector(".tg-resize")).toBeNull();

    await drag(block("a"), 48);
    expect(updates).toEqual([{ day: "2026-12-23", start_minute: 600, end_minute: 660 }]);
    expect(toasts.map((x) => [x.text, x.action?.label])).toEqual([
      ["Moved to 10:00–11:00", "Undo"],
    ]);
    await act(async () => toasts[0]!.action!.onClick!());
    expect(updates[1]).toEqual({ day: "2026-12-23", start_minute: 540, end_minute: 600 });
  });
});

describe("the week list on a phone", () => {
  const scrolled: (string | null)[] = [];
  beforeEach(() => {
    scrolled.length = 0;
    vi.stubGlobal("matchMedia", (q: string) => ({
      matches: q.includes("max-width"),
      addEventListener() {},
      removeEventListener() {},
    }));
    // jsdom has no layout and so no scrolling of its own.
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this.getAttribute("data-day"));
    };
  });
  afterEach(() => {
    delete (Element.prototype as Partial<Element>).scrollIntoView;
  });

  it("is brought to today, once", async () => {
    vi.setSystemTime(new Date("2026-12-24T12:00:00Z"));
    await mount(show, []);
    await mount(show, [{ id: "n", name: "Club night", starts: "2026-12-22T23:00:00Z" }]);
    expect(scrolled).toEqual(["2026-12-24"]);
  });

  it("stays at the top on the first day of the week", async () => {
    vi.setSystemTime(new Date("2026-12-20T12:00:00Z"));
    await mount(show, []);
    expect(container.querySelector(".weeklist li.today")).not.toBeNull();
    expect(scrolled).toEqual([]);
  });
});

describe("the week's heading, colours and hidden records", () => {
  it("names both years over New Year (D10)", async () => {
    vi.setSystemTime(new Date("2026-12-29T12:00:00Z"));
    await mount(show, []);
    expect(container.querySelector(".calhead")!.textContent).toBe("Dec 27, 2026 – Jan 2, 2027");
  });

  it("keeps a resource's colour from one week to the next (D11)", async () => {
    vi.setSystemTime(new Date("2026-12-23T12:00:00Z"));
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => new Response(JSON.stringify({ value: { rows: bays, total: 2 } }))),
    );
    const later = { ...booked("d", 540, "b3", "scheduled"), day: "2026-12-30" };
    await mount(appointment, [booked("b", 660, "b2", "done"), later], [resource]);
    await vi.waitFor(() => expect(block("b").classList.contains("t-1")).toBe(true));
    await click(container.querySelector('[aria-label="Next"]')!);
    expect(block("d").classList.contains("t-2")).toBe(true);
  });

  it("says that the box brings back the no-show too (D19)", async () => {
    const withCancel: ModelMeta = {
      ...appointment,
      fields: appointment.fields.map((f) =>
        f.name === "state" ? { ...f, options: ["scheduled", "done", "no_show", "cancelled"] } : f,
      ),
    };
    vi.setSystemTime(new Date("2026-12-23T12:00:00Z"));
    await mount(
      withCancel,
      [booked("c", 780, "b2", "no_show"), booked("x", 900, "b2", "cancelled")],
      [resource],
    );
    expect(container.querySelector(".cal-gone")!.textContent).toBe(
      "Show no show and cancelled (2)",
    );
  });
});
