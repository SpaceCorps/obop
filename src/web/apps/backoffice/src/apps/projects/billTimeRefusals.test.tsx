// @vitest-environment jsdom
// What a person can do about a refused bill (U225, U226): the entries to approve are linked, the
// period that has unbilled time is offered, and a period that runs backwards is not asked. A message
// goes with the field it is about, and an answer to what was asked before a change is not shown.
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
  changed: vi.fn(async () => {}),
  notify: vi.fn(),
}));
const api = vi.hoisted(() => ({ search: vi.fn() }));
vi.mock("../../data.tsx", () => ({ useData: () => data }));
vi.mock("../../api.ts", async (original) => ({
  ...(await original<typeof import("../../api.ts")>()),
  search: api.search,
}));
// The customer is a plain box here; the picker has its own tests.
vi.mock("../../fields.tsx", () => ({
  RefPicker: (p: { id: string; value: unknown; onChange: (v: string) => void }) => (
    <input id={p.id} value={String(p.value)} onChange={(e) => p.onChange(e.currentTarget.value)} />
  ),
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
  data.notify.mockReset();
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
    fields: [{ name: "customer_id" }],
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

const message = () => document.querySelector('[role="alert"]')?.textContent ?? null;
const preview = () => document.querySelector(".prj-bill-preview");

describe("the message of a bill that was not asked for", () => {
  it.each([
    ["bill-customer", "", "c2", "bill-rate", "Choose the customer to bill"],
    ["bill-rate", "", "95", "bill-to", "Enter the hourly rate as an amount, such as 95.00"],
    [
      "bill-from",
      "soon",
      "2026-11-01",
      "bill-rate",
      "Enter the first and the last day of the period as dates",
    ],
  ])("about %s goes with that field only", async (id, wrong, right, other, text) => {
    type(id, wrong);
    await press("Preview");
    expect(message()).toBe(text);
    type(other, other === "bill-rate" ? "80" : "2026-11-30");
    expect(message()).toBe(text);
    type(id, right);
    expect(message()).toBeNull();
    expect(data.run).not.toHaveBeenCalled();
  });

  it("about a period that runs backwards goes with either of its days", async () => {
    type("bill-from", "2099-01-01");
    await press("Preview");
    expect(message()).toBe("The first day of the period is after the last day.");
    type("bill-to", "2099-01-31");
    expect(message()).toBeNull();
  });

  it("stays when the server refused, until the next try", async () => {
    data.run.mockResolvedValue(refused("the project is closed"));
    await press("Preview");
    expect(message()).toContain("the project is closed");
    type("bill-rate", "80");
    type("bill-to", "2099-01-31");
    expect(message()).toContain("the project is closed");
    data.run.mockResolvedValue({ kind: "ok", value: { lines: [] } });
    await press("Preview");
    expect(message()).toBeNull();
  });
});

describe("a change while the server works", () => {
  const drafts =
    "2 billable time entries of this project in the period are not submitted yet (ann); have them submitted and approved, or take Billable off them (nothing was written)";
  const elsewhere =
    "no approved, billable, unbilled time entries of this project in the period; there is unbilled time from 2026-12-14 to 2026-12-23";
  const bill = { kind: "ok", value: { entries: 1, hours: "1.00", net: 9000, lines: [] } };
  /** Ask, and leave the answer to `answer`. */
  const ask = async (text: string) => {
    let answer!: (reply: unknown) => void;
    data.run.mockImplementationOnce(() => new Promise((done) => (answer = done)));
    await press(text);
    return (reply: unknown) =>
      act(async () => {
        answer(reply);
        await new Promise((done) => setTimeout(done, 0));
      });
  };
  const changes: [string, () => void][] = [
    ["customer", () => type("bill-customer", "c2")],
    ["rate", () => type("bill-rate", "120")],
    ["first day", () => type("bill-from", "2026-11-01")],
    ["last day", () => type("bill-to", "2099-01-31")],
    ["invoice lines", () => act(() => button("One per time entry").click())],
  ];

  it.each(changes)("drops the preview of the old %s", async (_, change) => {
    const answer = await ask("Preview");
    change();
    await answer(bill);
    expect(preview()).toBeNull();
    data.run.mockResolvedValueOnce(bill);
    await press("Preview");
    expect(preview()).not.toBeNull();
  });

  describe.each([
    ["entries to approve", drafts],
    ["another period", elsewhere],
  ])("drops a refusal that names %s", (_, reply) => {
    it.each(changes)("after a change of the %s", async (_, change) => {
      const answer = await ask("Preview");
      change();
      await answer(refused(reply));
      expect(message()).toBeNull();
      expect(document.querySelector(".prj-bill-next")).toBeNull();
      expect(button("Preview").disabled).toBe(false);
    });
  });

  it("drops a refusal whose tasks were still being read", async () => {
    let tasks!: (found: unknown) => void;
    api.search.mockImplementationOnce(() => new Promise((done) => (tasks = done)));
    data.run.mockResolvedValueOnce(refused(drafts));
    await press("Preview");
    type("bill-rate", "120");
    await act(async () => tasks({ rows: [{ id: "t1" }], total: 1 }));
    expect(message()).toBeNull();
    expect(links()).toEqual([]);
  });

  it("still closes and opens the invoice once it is made", async () => {
    data.run.mockResolvedValueOnce(bill);
    await press("Preview");
    data.linkTo.mockReturnValue("#/invoicing/invoice?id=i1");
    const answer = await ask("Create draft invoice");
    type("bill-rate", "120");
    await answer({ kind: "ok", value: { invoice_id: "i1" } });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(data.notify).toHaveBeenCalledWith("Draft invoice created", "ok");
    expect(location.hash).toBe("#/invoicing/invoice?id=i1");
    location.hash = "";
  });

  it("says in a toast that the invoice was refused, not beside the new values", async () => {
    data.run.mockResolvedValueOnce(bill);
    await press("Preview");
    const answer = await ask("Create draft invoice");
    type("bill-rate", "120");
    await answer(refused("the project is closed"));
    expect(message()).toBeNull();
    expect(data.notify).toHaveBeenCalledWith(
      expect.stringContaining("the project is closed"),
      "error",
    );
  });
});
