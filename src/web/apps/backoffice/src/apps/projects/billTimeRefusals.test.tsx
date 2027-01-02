// @vitest-environment jsdom
// What a person can do about a refused bill (U225, U226): the entries to approve are linked, the
// period that has unbilled time is offered, and a period that runs backwards is not asked. A message
// goes with the field it is about, and an answer to what was asked before a change is not shown.
// The invoice is made only when it is still what the preview on the screen says, and a press counts
// once that preview was there for a moment. Whoever pressed hears what became of it, also elsewhere.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { companyDay, formatDate } from "../../format.ts";
import { decodeState } from "../../query.ts";
import { href, parse } from "../../route.ts";
import { write } from "../../sessionGuard.ts";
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
/** Preview, and wait until a press counts for it. */
const look = async () => {
  vi.useFakeTimers();
  act(() => button("Preview").click());
  // First the answer, then the moment that begins once it is on the screen.
  for (const ms of [0, 1000]) await act(async () => void (await vi.advanceTimersByTimeAsync(ms)));
  vi.useRealTimers();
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
  sessionStorage.setItem("obop-token", "t");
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
  sessionStorage.clear();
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
    await look();
    data.linkTo.mockReturnValue("#/invoicing/invoice?id=i1");
    data.run.mockResolvedValueOnce(bill);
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
    await look();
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

describe("the invoice that the preview shows", () => {
  const CHANGED = "The preview has changed, so no invoice was created. Check it and try again.";
  const EDITED = "You changed a field meanwhile, so no invoice was created.";
  const BILLED =
    "no approved, billable, unbilled time entries of this project in the period; all approved, billable time is billed already";
  const value = {
    entries: 1,
    hours: "10.00",
    net: 90000,
    lines: [{ description: "Design: 10.00 h", minutes: 600, amount: 90000 }],
    notes: ["a draft until it is posted"],
  };
  const ok = (v: object) => ({ kind: "ok", value: v });
  /** The same after a colleague approved five hours more. */
  const more = {
    ...value,
    entries: 2,
    hours: "15.00",
    net: 135000,
    lines: [{ description: "Design: 15.00 h", minutes: 900, amount: 135000 }],
  };
  /** What the server answers from now on. */
  let bill: unknown;
  /** Set to leave the answers out until `release`, one at a time. */
  let hold: boolean;
  let held: (() => void)[];
  const pass = (ms: number) => act(async () => void (await vi.advanceTimersByTimeAsync(ms)));
  const click = async (text: string) => {
    act(() => button(text).click());
    await pass(0);
  };
  const release = async () => {
    act(() => held.shift()!());
    await pass(0);
  };
  /** What was asked of the server, in order. */
  const asked = () => data.run.mock.calls.map(([, b]) => (b.dry_run ? "preview" : "create"));
  const dialog = () => document.querySelector('[role="dialog"]');

  beforeEach(async () => {
    vi.useFakeTimers();
    bill = ok(value);
    hold = false;
    held = [];
    data.run.mockImplementation(async (_: string, b: { dry_run: boolean }) => {
      if (hold) await new Promise<void>((done) => held.push(done));
      const r = structuredClone(bill) as { kind: string; value: object };
      return r.kind === "ok" && !b.dry_run ? ok({ ...r.value, invoice_id: "i1" }) : r;
    });
    await click("Preview");
    await pass(1000);
    data.run.mockClear();
  });
  afterEach(() => {
    vi.useRealTimers();
    location.hash = "";
  });

  it("is made at once, for what was previewed", async () => {
    await click("Create draft invoice");
    expect(asked()).toEqual(["preview", "create"]);
    const [dry, real] = data.run.mock.calls.map(([, b]) => b);
    expect({ ...real, dry_run: true }).toEqual(dry);
    expect(dialog()).toBeNull();
    expect(data.notify).toHaveBeenCalledWith("Draft invoice created", "ok");
  });

  it("is not made when it would be another: the new preview is shown, and said", async () => {
    bill = ok(more);
    await click("Create draft invoice");
    expect(asked()).toEqual(["preview"]);
    expect(preview()!.textContent).toContain("1,350.00");
    expect(preview()!.textContent).not.toContain("900.00");
    expect(message()).toBe(CHANGED);
    await pass(1000);
    await click("Create draft invoice");
    expect(asked()).toEqual(["preview", "preview", "create"]);
    expect(dialog()).toBeNull();
  });

  it.each([
    ["sum", { net: 90001 }],
    ["hours", { hours: "10.02" }],
    ["number of entries", { entries: 2 }],
    ["lines", { lines: [{ description: "Review: 10.00 h", minutes: 600, amount: 90000 }] }],
    ["notes", { notes: [...value.notes, "left out: 1 (1.00 h)"] }],
  ])("is not made when only the %s changed", async (_, change) => {
    bill = ok({ ...value, ...change });
    await click("Create draft invoice");
    expect(asked()).toEqual(["preview"]);
    expect(message()).toBe(CHANGED);
  });

  it("is not made when the preview changes again", async () => {
    bill = ok(more);
    await click("Create draft invoice");
    await pass(1000);
    bill = ok(value);
    hold = true;
    await click("Create draft invoice");
    // Gone while it is asked, so that a screen reader says it a second time.
    expect(message()).toBeNull();
    await release();
    expect(asked()).toEqual(["preview", "preview"]);
    expect(message()).toBe(CHANGED);
    expect(preview()!.textContent).toContain("900.00");
  });

  it("does not take a second quick press for a yes to the new preview", async () => {
    bill = ok(more);
    await click("Create draft invoice");
    await pass(900);
    await click("Create draft invoice");
    act(() => document.querySelector<HTMLFormElement>(".prj-bill-form")!.requestSubmit());
    await pass(0);
    expect(asked()).toEqual(["preview"]);
    expect(dialog()).not.toBeNull();
  });

  it("has a button of its own, so that a press that began on the old one does not count", async () => {
    hold = true;
    const old = button("Create draft invoice");
    await click("Create draft invoice");
    expect(button("Create draft invoice")).toBe(old);
    bill = ok(more);
    await release();
    expect(button("Create draft invoice")).toBeDefined();
    expect(button("Create draft invoice")).not.toBe(old);
    expect(old.isConnected).toBe(false);
  });

  it("is made once at two presses, also while the preview is asked again", async () => {
    hold = true;
    await click("Create draft invoice");
    await click("Create draft invoice");
    await release();
    await click("Create draft invoice");
    await release();
    expect(asked()).toEqual(["preview", "create"]);
  });

  it.each([
    ["a colleague billed the time first", BILLED, "All approved, billable time is billed already."],
    ["the connection is lost", "no answer", "no answer"],
  ])("is not asked for when %s", async (_, raw, text) => {
    type("bill-rate", "80");
    await click("Preview");
    await pass(1000);
    data.run.mockClear();
    bill = refused(raw);
    await click("Create draft invoice");
    expect(asked()).toEqual(["preview"]);
    expect(message()).toContain(text);
    expect(preview()).toBeNull();
    expect(button("Preview").disabled).toBe(false);
    expect(document.querySelector<HTMLInputElement>("#bill-rate")!.value).toBe("80");
  });

  it("links the entries that wait for approval by then", async () => {
    bill = refused(
      "1 billable time entry of this project in the period waits for approval; approve it or take Billable off it (nothing was written)",
    );
    await click("Create draft invoice");
    expect(asked()).toEqual(["preview"]);
    expect(links().map((a) => a.textContent)).toEqual(["Open the entries waiting for approval"]);
  });

  it("is not made after a change of a field while the preview is asked again", async () => {
    hold = true;
    await click("Create draft invoice");
    type("bill-rate", "120");
    await release();
    expect(asked()).toEqual(["preview"]);
    expect(message()).toBeNull();
    expect(preview()).toBeNull();
    expect(button("Preview").disabled).toBe(false);
    expect(document.querySelector<HTMLInputElement>("#bill-rate")!.value).toBe("120");
    expect(data.notify.mock.calls).toEqual([[EDITED, "info"]]);
  });

  it("says no longer that the preview changed once a field is changed", async () => {
    bill = ok(more);
    await click("Create draft invoice");
    type("bill-rate", "120");
    expect(message()).toBeNull();
    expect(preview()).toBeNull();
  });

  it("says that it was sent for approval, and is not sent twice", async () => {
    hold = true;
    await click("Create draft invoice");
    await release();
    bill = { kind: "approval", planId: "p1" };
    await release();
    expect(asked()).toEqual(["preview", "create"]);
    expect(message()).toBe("Sent for approval");
    expect(button("Create draft invoice")).toBeUndefined();
  });

  it("keeps the dialog open while it is asked", async () => {
    hold = true;
    await click("Create draft invoice");
    act(() => void dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    expect(button("Cancel").disabled).toBe(true);
    expect(dialog()).not.toBeNull();
  });

  it("is made for the period that a refusal offered", async () => {
    type("bill-rate", "80");
    bill = refused(
      "no approved, billable, unbilled time entries of this project in the period; there is unbilled time from 2026-12-14 to 2026-12-23",
    );
    await click("Preview");
    bill = ok(value);
    data.run.mockClear();
    await click(`Use ${formatDate("2026-12-14")} to ${formatDate("2026-12-23")}`);
    await click("Create draft invoice");
    expect(asked()).toEqual(["preview"]);
    await pass(1000);
    await click("Create draft invoice");
    expect(asked()).toEqual(["preview", "preview", "create"]);
    for (const [, b] of data.run.mock.calls)
      expect(b).toMatchObject({ from: "2026-12-14", to: "2026-12-23", hourly_rate_minor: 8000 });
  });

  const submit = async () => {
    act(() => document.querySelector<HTMLFormElement>(".prj-bill-form")!.requestSubmit());
    await pass(0);
  };
  const notReady = () => button("Create draft invoice").getAttribute("aria-disabled") === "true";

  it("is not made by the second of two quick presses on Preview, or of two Enters", async () => {
    type("bill-rate", "80");
    await click("Preview");
    data.run.mockClear();
    await pass(900);
    await click("Create draft invoice");
    await submit();
    expect(asked()).toEqual([]);
    expect(notReady()).toBe(true);
    await pass(100);
    expect(notReady()).toBe(false);
    await submit();
    expect(asked()).toEqual(["preview", "create"]);
  });

  it("waits for the moment of its own preview, not of one before a change", async () => {
    type("bill-rate", "80");
    await click("Preview");
    await pass(600);
    type("bill-rate", "85");
    expect(button("Preview").disabled).toBe(false);
    await click("Preview");
    data.run.mockClear();
    await pass(600);
    await click("Create draft invoice");
    expect(asked()).toEqual([]);
    await pass(400);
    await click("Create draft invoice");
    expect(asked()).toEqual(["preview", "create"]);
  });

  it("leaves the focus on its button while that gets ready", async () => {
    type("bill-rate", "80");
    await click("Preview");
    const create = button("Create draft invoice");
    act(() => create.focus());
    expect(document.activeElement).toBe(create);
    await pass(1000);
    expect(document.activeElement).toBe(create);
  });

  it("can be closed in that moment", async () => {
    type("bill-rate", "80");
    await click("Preview");
    await click("Cancel");
    expect(dialog()).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
    expect(asked()).toEqual(["preview"]);
  });

  it("is not asked for again while the lists are read after it was made", async () => {
    let read!: () => void;
    data.changed.mockImplementationOnce(() => new Promise((done) => (read = done)));
    await click("Create draft invoice");
    await click("Create draft invoice");
    await submit();
    expect(asked()).toEqual(["preview", "create"]);
    await act(async () => read());
    expect(dialog()).toBeNull();
    expect(data.notify).toHaveBeenCalledTimes(1);
  });

  it("brings into view that the preview changed, each time, and leaves the focus", async () => {
    const scrolled: [string | null, unknown][] = [];
    Object.defineProperty(Element.prototype, "scrollIntoView", {
      configurable: true,
      value(this: Element, how: unknown) {
        scrolled.push([this.textContent, how]);
      },
    });
    try {
      type("bill-rate", "80");
      await click("Preview");
      await pass(1000);
      expect(scrolled).toEqual([]);
      const rate = document.getElementById("bill-rate")!;
      act(() => rate.focus());
      for (const [times, next] of [more, value].entries()) {
        bill = ok(next);
        await click("Create draft invoice");
        await pass(1000);
        expect(scrolled).toEqual(Array(times + 1).fill([CHANGED, { block: "nearest" }]));
      }
      expect(document.activeElement).toBe(rate);
    } finally {
      delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
    }
  });

  describe("when the page is left while the preview is asked again", () => {
    const leave = () => {
      act(() => root.render(null));
      location.hash = "#/crm/lead";
    };
    beforeEach(async () => {
      data.linkTo.mockReturnValue("#/invoicing/invoice?id=i1");
      hold = true;
      await click("Create draft invoice");
    });

    it.each(["before", "after"])("is made, said and linked (left %s the check)", async (when) => {
      if (when === "before") leave();
      await release();
      if (when === "after") leave();
      await release();
      expect(asked()).toEqual(["preview", "create"]);
      expect(data.notify.mock.calls).toEqual([
        [
          "Draft invoice created",
          "ok",
          { action: { label: "Open", href: "#/invoicing/invoice?id=i1" } },
        ],
      ]);
      expect(location.hash).toBe("#/crm/lead");
    });

    it.each([
      ["the preview changed", () => (bill = ok(more)), CHANGED, "info"],
      ["a field was changed", () => type("bill-rate", "120"), EDITED, "info"],
      ["the server refuses", () => (bill = refused("the project is closed")), "closed", "error"],
      ["the connection is lost", () => (bill = refused("no answer")), "no answer", "error"],
    ])("is not made when %s, and that is said", async (_, change, text, tone) => {
      change();
      leave();
      await release();
      expect(asked()).toEqual(["preview"]);
      expect(data.notify.mock.calls).toEqual([[expect.stringContaining(text), tone]]);
      expect(location.hash).toBe("#/crm/lead");
    });

    it.each(["", "another"])("says nothing to the next person (session: %j)", async (token) => {
      leave();
      sessionStorage.setItem("obop-token", token);
      await release();
      expect(asked()).toEqual(["preview"]);
      expect(data.notify).not.toHaveBeenCalled();
    });

    it.each([
      ["made", () => {}],
      ["refused", () => (bill = refused("the project is closed"))],
    ])("says nothing to the next person once it is %s", async (_, change) => {
      await release();
      change();
      leave();
      sessionStorage.clear();
      await release();
      expect(asked()).toEqual(["preview", "create"]);
      expect(data.notify).not.toHaveBeenCalled();
      expect(location.hash).toBe("#/crm/lead");
    });

    describe("in a browser that blocks storage", () => {
      beforeEach(() => {
        vi.spyOn(globalThis, "sessionStorage", "get").mockImplementation(() => {
          throw new DOMException("denied", "SecurityError");
        });
        // What the app does at a sign-in, and with "" at a sign-out.
        write("obop-token", "t");
      });
      afterEach(() => {
        vi.restoreAllMocks();
        write("obop-token", "");
      });

      it("is made, said and linked", async () => {
        leave();
        await release();
        await release();
        expect(asked()).toEqual(["preview", "create"]);
        expect(data.notify.mock.calls).toEqual([
          [
            "Draft invoice created",
            "ok",
            { action: { label: "Open", href: "#/invoicing/invoice?id=i1" } },
          ],
        ]);
        expect(location.hash).toBe("#/crm/lead");
      });

      it.each(["check", "invoice"])("says that the %s was refused", async (what) => {
        leave();
        if (what === "invoice") await release();
        bill = refused("the project is closed");
        await release();
        expect(asked()).toEqual(what === "check" ? ["preview"] : ["preview", "create"]);
        expect(data.notify.mock.calls).toEqual([[expect.stringContaining("closed"), "error"]]);
      });

      it.each(["", "another"])("says nothing to the next person (session: %j)", async (token) => {
        leave();
        write("obop-token", token);
        await release();
        expect(asked()).toEqual(["preview"]);
        expect(data.notify).not.toHaveBeenCalled();
      });

      it.each([
        ["made", () => {}],
        ["refused", () => (bill = refused("the project is closed"))],
      ])("says nothing to the next person once it is %s", async (_, change) => {
        await release();
        change();
        leave();
        write("obop-token", "");
        await release();
        expect(asked()).toEqual(["preview", "create"]);
        expect(data.notify).not.toHaveBeenCalled();
      });
    });
  });

  it("says nothing of a first preview that nobody waits for any more", async () => {
    type("bill-rate", "80");
    hold = true;
    await click("Preview");
    bill = refused("the project is closed");
    act(() => root.render(null));
    await release();
    expect(data.notify).not.toHaveBeenCalled();
  });
});
