// @vitest-environment jsdom
// What a person can do about a refused bill (U225, U226): the entries to approve are linked, the
// period that has unbilled time is offered, and a period that runs backwards is not asked.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { companyDay, formatDate } from "../../format.ts";
import { decodeState } from "../../query.ts";
import { href, parse } from "../../route.ts";
import { BillTimeAction, lastMonth } from "./BillTime.tsx";

const data = vi.hoisted(() => ({
  token: "t",
  models: new Map([
    ["invoice", { model: { can_create: true, actions: [] } }],
    ["timesheets_entry", { model: { actions: [{ id: "timesheets_entry.approve" }] } }],
  ]),
  run: vi.fn(),
  linkTo: vi.fn(),
}));
const api = vi.hoisted(() => ({ search: vi.fn() }));
vi.mock("../../data.tsx", () => ({ useData: () => data }));
vi.mock("../../api.ts", async (original) => ({
  ...(await original<typeof import("../../api.ts")>()),
  search: api.search,
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const button = (text: string) =>
  [...document.body.querySelectorAll("button")].find((b) => b.textContent?.trim() === text)!;
const links = () => [...document.body.querySelectorAll("a")];
const press = async (text: string) => {
  await act(async () => {
    button(text).click();
    await new Promise((done) => setTimeout(done, 0));
  });
};
const type = (id: string, value: string) => {
  const box = document.getElementById(id) as HTMLInputElement;
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  act(() => {
    set.call(box, value);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
};

let root: Root;
let container: HTMLDivElement;

beforeEach(() => {
  data.run.mockReset();
  data.linkTo
    .mockReset()
    .mockImplementation((model: string, o?: { st?: string }) =>
      href({ app: "timesheets", model, st: o?.st }),
    );
  api.search.mockReset().mockResolvedValue({ rows: [{ id: "t1" }, { id: "t2" }], total: 2 });
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  const props = {
    row: { id: "p1", customer_id: "c1", hourly_rate: 9000 },
    fields: [],
    busy: false,
  } as unknown as Parameters<typeof BillTimeAction>[0];
  act(() => root.render(<BillTimeAction {...props} />));
  act(() => button("Bill time").click());
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const refused = (message: string) => ({ kind: "error", message });

describe("a refused bill", () => {
  it("links the drafts and the entries waiting for approval of the period", async () => {
    data.run.mockResolvedValue(
      refused(
        "2 billable time entries of this project in the period are not submitted yet (ann) and 1 waits for approval; have them submitted and approved, or take Billable off them (nothing was written)",
      ),
    );
    await press("Preview");
    expect(document.body.textContent).toContain("are not submitted yet (ann)");
    expect(api.search).toHaveBeenCalledWith(
      "t",
      "projects_task",
      expect.objectContaining({ filter: [{ field: "project_id", op: "eq", value: "p1" }] }),
    );
    const period = lastMonth(new Date(`${companyDay()}T12:00:00`));
    for (const [text, state] of [
      ["Open the drafts", "draft"],
      ["Open the entries waiting for approval", "submitted"],
    ] as const) {
      const link = links().find((a) => a.textContent === text)!;
      const route = parse(link.getAttribute("href")!);
      expect([route.model, route.view]).toEqual(["timesheets_entry", "list"]);
      expect(decodeState(route.st).facets).toEqual([
        { op: "is", f: "task_id", v: ["t1", "t2"] },
        { op: "is", f: "state", v: [state] },
        { op: "bool", f: "billable", v: true },
        { op: "range", f: "worked_on", min: period.from, max: period.to },
      ]);
    }
  });

  it("offers the period that has unbilled time and previews it", async () => {
    data.run
      .mockResolvedValueOnce(
        refused(
          "no approved, billable, unbilled time entries of this project in the period; there is unbilled time from 2026-12-14 to 2026-12-23",
        ),
      )
      .mockResolvedValueOnce({
        kind: "ok",
        value: { entries: 1, hours: "1.00", net: 9000, lines: [], notes: [] },
      });
    await press("Preview");
    expect(document.body.textContent).not.toContain("2026-12-14");
    expect(links()).toEqual([]);
    await press(`Use ${formatDate("2026-12-14")} to ${formatDate("2026-12-23")}`);
    expect(data.run).toHaveBeenLastCalledWith(
      "time_billing.create_invoice",
      expect.objectContaining({ from: "2026-12-14", to: "2026-12-23", dry_run: true }),
    );
    expect(document.querySelector(".prj-bill-preview")).not.toBeNull();
  });

  it("does not ask for a period that runs backwards", async () => {
    type("bill-from", "2099-01-01");
    await press("Preview");
    expect(data.run).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain(
      "The first day of the period is after the last day.",
    );
  });
});
