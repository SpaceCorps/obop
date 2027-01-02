// @vitest-environment jsdom
// "New quotation" on a lead: the quotation is made and opened. Whoever went elsewhere while the
// server worked stays there and hears what became of it, and after a sign-out nobody is told. Two
// quick presses make one quotation.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { write } from "../../sessionGuard.ts";
import { QuoteFromLead } from "./QuoteFromLead.tsx";

const data = vi.hoisted(() => ({
  token: "t",
  models: new Map([["sale_order", { model: { can_create: true, fields: [{ name: "lead_id" }] } }]]),
  run: vi.fn(),
  linkTo: vi.fn(),
  notify: vi.fn(),
}));
vi.mock("../../data.tsx", () => ({ useData: () => data }));
// The customer is a plain box here; the picker has its own tests.
vi.mock("../../fields.tsx", () => ({
  RefPicker: (p: { id: string; value: unknown; onChange: (v: string) => void }) => (
    <input id={p.id} value={String(p.value)} onChange={(e) => p.onChange(e.currentTarget.value)} />
  ),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const QUOTE = "#/sales/sale_order?id=q1";
const ELSEWHERE = "#/parties/party?id=c9";
const made = { kind: "ok", value: { id: "q1" } };
const refused = { kind: "error", message: "the lead is closed" };
const create = (lead: string) => ["sale_order.create", { lead_id: lead }];
const keep = ["lead.update", { id: "l2", party_id: "c1" }];

let root: Root;
let container: HTMLDivElement;
/** The requests the server has not answered yet, the oldest first. */
let open: ((reply: unknown) => void)[];

const button = (text: string) =>
  [...document.body.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);
const dialog = () => document.querySelector('[role="dialog"]');
const press = (text: string) => act(() => button(text)!.click());
const answer = (reply: unknown) => act(async () => open.shift()!(reply));
/** Show a lead as the page does: a panel of its own for each, or another page. */
const show = (lead: { id: string; party_id?: string } | null) =>
  act(() =>
    root.render(
      lead && (
        <QuoteFromLead
          key={lead.id}
          {...({ row: lead, fields: [{ name: "party_id" }], busy: false } as unknown as Parameters<
            typeof QuoteFromLead
          >[0])}
        />
      ),
    ),
  );
const choose = () => {
  press("New quotation");
  const box = document.getElementById("quote-customer") as HTMLInputElement;
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  act(() => {
    set.call(box, "c1");
    box.dispatchEvent(new Event("input", { bubbles: true }));
  });
};
const leave = () => {
  show(null);
  location.hash = ELSEWHERE;
};

beforeEach(() => {
  sessionStorage.setItem("obop-token", "t");
  location.hash = "#/crm/lead";
  open = [];
  data.run.mockReset().mockImplementation(() => new Promise((done) => open.push(done)));
  data.notify.mockReset();
  data.linkTo.mockReset().mockReturnValue(QUOTE);
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  sessionStorage.clear();
  location.hash = "";
});

describe("a quotation from a lead that stays open", () => {
  it("is opened, and two quick presses make one", async () => {
    show({ id: "l1", party_id: "c1" });
    press("New quotation");
    press("New quotation");
    await answer(made);
    expect(data.run.mock.calls).toEqual([create("l1")]);
    expect(data.notify.mock.calls).toEqual([["Quotation created", "ok"]]);
    expect(location.hash).toBe(QUOTE);
  });

  it("asks for the customer first, and two quick presses make one", async () => {
    show({ id: "l2" });
    choose();
    press("Create quotation");
    press("Create quotation");
    await answer({ kind: "ok", value: {} });
    press("Create quotation");
    await answer(made);
    expect(data.run.mock.calls).toEqual([keep, create("l2")]);
    expect(data.notify.mock.calls).toEqual([["Quotation created", "ok"]]);
    expect(dialog()).toBeNull();
    expect(location.hash).toBe(QUOTE);
  });

  it("keeps the dialog when the second request is refused", async () => {
    show({ id: "l2" });
    choose();
    press("Create quotation");
    await answer({ kind: "ok", value: {} });
    await answer(refused);
    expect(data.notify).toHaveBeenCalledWith(
      expect.stringContaining("the lead is closed"),
      "error",
    );
    expect(dialog()).not.toBeNull();
    expect(button("Create quotation")!.disabled).toBe(false);
    expect(location.hash).toBe("#/crm/lead");
  });
});

describe("a lead that was left while the server works", () => {
  const LINKED = ["Quotation created", "ok", { action: { label: "Open", href: QUOTE } }];

  it("links the quotation and leaves the person where they are", async () => {
    show({ id: "l1", party_id: "c1" });
    press("New quotation");
    leave();
    await answer(made);
    expect(data.notify.mock.calls).toEqual([LINKED]);
    expect(location.hash).toBe(ELSEWHERE);
  });

  it("makes the quotation also when it was left during the first of two requests", async () => {
    show({ id: "l2" });
    choose();
    press("Create quotation");
    leave();
    await answer({ kind: "ok", value: {} });
    await answer(made);
    expect(data.run.mock.calls).toEqual([keep, create("l2")]);
    expect(data.notify.mock.calls).toEqual([LINKED]);
    expect(location.hash).toBe(ELSEWHERE);
  });

  it("does not take the person away from another lead, whose button is free", async () => {
    show({ id: "l2" });
    choose();
    press("Create quotation");
    show({ id: "l3" });
    expect(dialog()).toBeNull();
    expect(button("New quotation")!.disabled).toBe(false);
    await answer({ kind: "ok", value: {} });
    await answer(made);
    expect(data.notify.mock.calls).toEqual([LINKED]);
    expect(location.hash).toBe("#/crm/lead");
  });

  it("gives no link to somebody who may not open quotations", async () => {
    data.linkTo.mockReturnValue(null);
    show({ id: "l1", party_id: "c1" });
    press("New quotation");
    leave();
    await answer(made);
    expect(data.notify.mock.calls).toEqual([["Quotation created", "ok", undefined]]);
  });

  it.each([
    ["a refusal", refused, "the lead is closed"],
    ["a lost connection", { kind: "error", message: "Failed to fetch" }, ""],
    ["an approval", { kind: "approval", planId: "p1" }, "Sent for approval"],
  ])("still says %s", async (_, reply, text) => {
    show({ id: "l1", party_id: "c1" });
    press("New quotation");
    leave();
    await answer(reply);
    expect(data.notify.mock.calls).toEqual([[expect.stringContaining(text), "error"]]);
    expect(location.hash).toBe(ELSEWHERE);
  });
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

  it.each([
    ["a quotation", made, ["Quotation created", "ok", { action: { label: "Open", href: QUOTE } }]],
    ["a refusal", refused, [expect.stringContaining("the lead is closed"), "error"]],
  ])("says %s to a person who left the lead", async (_, reply, said) => {
    show({ id: "l2" });
    choose();
    press("Create quotation");
    leave();
    await answer({ kind: "ok", value: {} });
    await answer(reply);
    expect(data.run.mock.calls).toEqual([keep, create("l2")]);
    expect(data.notify.mock.calls).toEqual([said]);
    expect(location.hash).toBe(ELSEWHERE);
  });

  it.each([
    ["a quotation", "", made],
    ["a refusal", "", refused],
    ["a quotation", "other", made],
    ["a refusal", "other", refused],
  ])("says nothing about %s after a sign-out (session: %j)", async (_, token, reply) => {
    show({ id: "l1", party_id: "c1" });
    press("New quotation");
    leave();
    write("obop-token", token);
    await answer(reply);
    expect(data.notify).not.toHaveBeenCalled();
    expect(location.hash).toBe(ELSEWHERE);
  });
});

describe.each([
  ["nobody", ""],
  ["somebody else", "other"],
])("after a sign-out, with %s signed in", (_, token) => {
  const signOut = () => {
    leave();
    sessionStorage.setItem("obop-token", token);
  };

  it.each([
    ["a quotation", made],
    ["a refusal", refused],
  ])("says nothing about %s and moves nobody", async (_what, reply) => {
    show({ id: "l1", party_id: "c1" });
    press("New quotation");
    signOut();
    await answer(reply);
    expect(data.notify).not.toHaveBeenCalled();
    expect(location.hash).toBe(ELSEWHERE);
  });

  it.each([
    ["was stored", { kind: "ok", value: {} }],
    ["was refused", refused],
  ])("asks for no quotation once the customer %s", async (_what, reply) => {
    show({ id: "l2" });
    choose();
    press("Create quotation");
    signOut();
    await answer(reply);
    expect(data.run.mock.calls).toEqual([keep]);
    expect(data.notify).not.toHaveBeenCalled();
    expect(location.hash).toBe(ELSEWHERE);
  });
});
