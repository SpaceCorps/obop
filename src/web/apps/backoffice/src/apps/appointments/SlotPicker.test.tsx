// @vitest-environment jsdom
// A group class (U172): missed bookings free their place, and a class is only full, or a clash, when
// the resource's capacity is reached.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const asked: { model: string; body: { filter?: unknown } }[] = [];
let capacity = 4;
let booked = { start_minute: 600, end_minute: 660 };
vi.mock("../../api.ts", async (original) => ({
  ...(await original<object>()),
  getTime: () => ({ zone: "Europe/Stockholm" }),
  search: (_: string, model: string, body: { filter?: unknown }) => {
    asked.push({ model, body });
    const rows =
      model === "appointments_resource"
        ? [{ id: "r1", name: "Group training", capacity }]
        : [{ id: "a1", title: "Course A", ...booked }];
    return Promise.resolve({ rows, total: rows.length });
  },
}));
const data = { token: "t", mutations: 0, refText: () => "Group training" };
vi.mock("../../data.tsx", async (original) => ({
  ...(await original<object>()),
  useData: () => data,
}));
const values: Record<string, unknown> = {
  resource_id: "r1",
  day: "2030-01-07",
  start_minute: "600",
  end_minute: "660",
};
vi.mock("../../inputs/form.ts", async (original) => ({
  ...(await original<object>()),
  useFieldForm: () => ({ peek: (f: string) => values[f], fill: () => {} }),
}));
const { SlotPicker } = await import("./SlotPicker.tsx");

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

beforeEach(() => {
  asked.length = 0;
  capacity = 4;
  booked = { start_minute: 600, end_minute: 660 };
  values.end_minute = "660";
});

async function show() {
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () => root.render(createElement(SlotPicker, { canEdit: true } as never)));
  await act(async () => new Promise((r) => setTimeout(r, 0)));
  return { host, root };
}
const slot = (host: Element, at: string) =>
  [...host.querySelectorAll<HTMLButtonElement>(".ap-slot")].find((b) => b.textContent === at)!;

describe("free times of a group class", () => {
  it("shows the places left and no clash below capacity", async () => {
    const { host, root } = await show();
    const bookings = asked.find((a) => a.model === "appointments_appointment")!;
    expect(bookings.body.filter).toContainEqual({ field: "state", op: "ne", value: "no_show" });
    expect(host.textContent).not.toContain("Clashes with");
    expect(host.textContent).toContain("3 of 4 places left");
    expect(slot(host, "10:00").disabled).toBe(false);
    await act(async () => root.unmount());
  });

  it("is booked and warns at capacity 1", async () => {
    capacity = 1;
    const { host, root } = await show();
    expect(host.textContent).toContain("Clashes with Course A");
    expect(host.textContent).not.toContain("places left");
    expect(slot(host, "10:00").disabled).toBe(true);
    await act(async () => root.unmount());
  });
});

describe("free times of a short appointment", () => {
  beforeEach(() => {
    capacity = 1;
    booked = { start_minute: 615, end_minute: 630 };
  });

  it("offers the quarter of an hour before a booking", async () => {
    values.end_minute = "615";
    const { host, root } = await show();
    expect(slot(host, "10:00").disabled).toBe(false);
    expect(slot(host, "10:00").title).toBe("");
    await act(async () => root.unmount());
  });

  it.each(["", "600", "abc"])("takes half an hour when the end is %j", async (end) => {
    values.end_minute = end;
    const { host, root } = await show();
    expect(slot(host, "10:00").title).toBe("Booked");
    expect(slot(host, "09:30").disabled).toBe(false);
    await act(async () => root.unmount());
  });
});
