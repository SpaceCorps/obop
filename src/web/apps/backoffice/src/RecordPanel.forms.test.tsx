// @vitest-environment jsdom
// The form of a record panel against a faked server: what an action's question does while the
// server answers, what a save does with a name typed into a picker but not chosen, and where a
// refused save leads.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import {
  markActionOnly,
  type FieldMeta,
  type ModelMeta,
  type ModuleMeta,
  type Row,
} from "./api.ts";
import { DataProvider } from "./data.tsx";
import { RecordPanel } from "./RecordPanel.tsx";
import { nav } from "./route.ts";
import "./registrations/sales.tsx";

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
const invoice: ModelMeta = {
  name: "invoice",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [
    field("subject"),
    field("state", { kind: "select", required: true, options: ["draft", "posted"] }),
  ],
  actions: [
    {
      id: "invoice.post",
      description: "Post",
      needs_approval: false,
      field: "state",
      from: "draft",
      to: "posted",
      ui: { confirm: "Post this invoice? It can no longer be changed.", primary: true },
    },
  ],
};

let container: HTMLDivElement;
let root: Root;
let notified: string[];
/** The notes a later success takes back. */
let untilOk: string[];
/** What the server says to a command, by its path; anything else answers with an empty page. */
let answers: Record<string, () => Response>;
/** The bodies of the writes sent to the server, by path. */
let writes: { path: string; body: unknown }[];

const ok = (value: unknown) => () => new Response(JSON.stringify({ value }));
const refused = (error: string) => () => new Response(JSON.stringify({ error }), { status: 400 });

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  notified = [];
  untilOk = [];
  answers = {};
  writes = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url).replace(/\?.*$/, "");
      if (/\/(create|update)$/.test(path))
        writes.push({ path, body: JSON.parse(String(init?.body ?? "{}")) });
      const answer = Object.entries(answers).find(([p]) => path.endsWith(p))?.[1];
      return answer ? answer() : new Response(JSON.stringify({ value: { rows: [], total: 0 } }));
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

const settle = async () => {
  for (let i = 0; i < 4; i++)
    await act(async () => {
      await new Promise((done) => setTimeout(done, 0));
    });
};

async function open(
  model: ModelMeta,
  row: Row | null,
  others: ModelMeta[] = [],
  linkFor: (model: string, opts?: { id?: string }) => string | null = () => null,
) {
  const modules: ModuleMeta[] = [{ id: "m", name: "M", models: [model, ...others] }];
  markActionOnly(modules);
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={(text, _tone, opts) => {
          notified.push(text);
          if (opts?.untilOk) untilOk.push(text);
        }}
        confirm={async () => true}
        linkFor={linkFor}
      >
        <RecordPanel
          model={model}
          fields={model.fields}
          row={row}
          defaults={{}}
          withheld={[]}
          title="Invoice"
          onClose={() => {}}
          onSaved={() => {}}
        />
      </DataProvider>,
    );
  });
  await settle();
}

/** Wait for an answer of the server to be drawn, however busy the machine is. */
const until = async (done: () => boolean) => {
  for (let i = 0; i < 300 && !done(); i++)
    await act(async () => {
      await new Promise((next) => setTimeout(next, 20));
    });
};

const byText = (scope: ParentNode, text: string) =>
  [...scope.querySelectorAll<HTMLElement>("button")].find((b) => b.textContent?.trim() === text);
const click = async (el: HTMLElement | undefined) => {
  expect(el).toBeTruthy();
  await act(async () => el!.click());
  await settle();
};
const question = () => document.body.querySelector<HTMLElement>('[role="alertdialog"]');

describe("an action that asks first", () => {
  const draft: Row = { id: "i1", subject: "Bells", state: "draft" };

  it("keeps the question open and says why the server refused it", async () => {
    answers["/invoice/post"] = refused("Choose a customer before posting the invoice.");
    await open(invoice, draft);
    await click(byText(container.querySelector(".actionrow")!, "Post"));
    await click(byText(question()!, "Post"));
    await until(() => !!question()?.textContent?.includes("Choose a customer"));
    expect(question()!.textContent).toContain("Choose a customer before posting the invoice.");
    expect(container.querySelector("p.error.banner")).toBeNull();
    // A toast says it too, as for every refusal.
    expect(notified).toEqual(["Choose a customer before posting the invoice."]);
    await click(byText(question()!, "Cancel"));
    expect(question()).toBeNull();
  });

  it("closes the question when the server says yes", async () => {
    answers["/invoice/post"] = ok({ id: "i1", state: "posted" });
    await open(invoice, draft);
    await click(byText(container.querySelector(".actionrow")!, "Post"));
    await click(byText(question()!, "Post"));
    await until(() => !question());
    expect(question()).toBeNull();
  });
});

describe("a name typed into a picker and not chosen", () => {
  const partner: ModelMeta = {
    ...invoice,
    name: "partner",
    fields: [field("name", { required: true })],
    actions: [],
  };
  const lead: ModelMeta = {
    ...invoice,
    name: "lead",
    fields: [field("title", { required: true }), field("party_id", { kind: "ref", to: "partner" })],
    actions: [],
  };
  const partners = [
    { id: "a", name: "Zweirad Berlin" },
    { id: "b", name: "Zweirad Hamburg" },
  ];

  const box = () => container.querySelector<HTMLInputElement>('input[role="combobox"]')!;
  const title = () => container.querySelector<HTMLInputElement>("#f-lead-title")!;
  const create = () => container.querySelector<HTMLButtonElement>('button[type="submit"]')!;
  const fieldError = () => container.querySelector("#f-lead-party_id-err")?.textContent;

  async function type(input: HTMLInputElement, text: string) {
    await act(async () => {
      input.focus();
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(input, text);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await settle();
  }
  /** A click as a browser makes it: the press first, then the click. */
  async function press(el: HTMLElement) {
    await act(async () => {
      el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    });
    await act(async () => {
      el.focus();
      el.click();
    });
    await settle();
  }
  async function key(el: HTMLElement, init: KeyboardEventInit) {
    await act(async () => {
      el.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, ...init }));
    });
    await settle();
  }

  async function newLead() {
    answers["/partner/search"] = ok({ rows: partners, total: 2 });
    answers["/lead/create"] = ok({ id: "l1", title: "Bikes" });
    await open(lead, null, [partner]);
    await type(title(), "Bikes");
    await until(() => !!box().placeholder.startsWith("Search"));
  }

  it("holds Create until a record is chosen, and keeps what was typed", async () => {
    await newLead();
    await type(box(), "Zweirad");
    await press(create());
    expect(writes).toEqual([]);
    expect(box().value).toBe("Zweirad");
    expect(fieldError()).toBe("“Zweirad” is not chosen yet: pick it from the list or create it");
  });

  it("holds Ctrl+S pressed in the picker too", async () => {
    await newLead();
    await type(box(), "Zweirad");
    await key(box(), { key: "s", ctrlKey: true });
    expect(writes).toEqual([]);
    expect(box().value).toBe("Zweirad");
    expect(fieldError()).toContain("is not chosen yet");
  });

  it("picks the one record of exactly that name when the picker is left", async () => {
    await newLead();
    await type(box(), "zweirad berlin");
    await key(box(), { key: "Tab" });
    expect(box().value).toBe("Zweirad Berlin");
    await press(create());
    expect(writes.map((w) => w.body)).toEqual([{ title: "Bikes", party_id: "a" }]);
  });

  it("drops the text at Escape", async () => {
    await newLead();
    await type(box(), "Zweirad");
    await key(box(), { key: "Escape" });
    expect(box().value).toBe("");
    await press(create());
    expect(writes.map((w) => w.body)).toEqual([{ title: "Bikes" }]);
  });
});

describe("a slug follows the title that a picked record fills in (U016)", () => {
  const product: ModelMeta = {
    ...invoice,
    name: "product",
    fields: [field("name", { required: true })],
    actions: [],
  };
  const listing: ModelMeta = {
    ...invoice,
    name: "listing",
    fields: [
      field("product_id", { kind: "ref", to: "product", required: true }),
      field("title", { required: true, fill_from: "product_id.name" }),
      field("slug", { required: true }),
    ],
    actions: [],
  };
  const input = (name: string) => container.querySelector<HTMLInputElement>(`#f-listing-${name}`)!;
  const box = () => container.querySelector<HTMLInputElement>('input[role="combobox"]')!;
  const set = async (el: HTMLInputElement, text: string) => {
    await act(async () => {
      el.focus();
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(el, text);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await settle();
  };
  const pickBell = async () => {
    await set(box(), "brass");
    await act(async () => {
      box().dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, key: "Enter" }));
    });
    await settle();
  };

  async function newListing() {
    answers["/product/search"] = ok({ rows: [{ id: "p1", name: "Brass bell" }], total: 1 });
    await open(listing, null, [product]);
    await until(() => !!box().placeholder.startsWith("Search"));
  }

  it("makes the slug from the picked product's name", async () => {
    await newListing();
    await pickBell();
    expect(input("title").value).toBe("Brass bell");
    expect(input("slug").value).toBe("brass-bell");
  });

  it("leaves a slug the person typed", async () => {
    await newListing();
    await set(input("slug"), "my-own");
    await pickBell();
    expect(input("slug").value).toBe("my-own");
  });
});

describe("a refused save", () => {
  const lead: ModelMeta = {
    ...invoice,
    name: "lead",
    fields: [field("title", { required: true }), field("note")],
    actions: [],
  };
  const title = () => container.querySelector<HTMLInputElement>("#f-lead-title")!;
  const note = () => container.querySelector<HTMLInputElement>("#f-lead-note")!;
  const create = () => container.querySelector<HTMLButtonElement>('button[type="submit"]')!;

  it("names the one missing field in a toast and goes to it", async () => {
    await open(lead, null);
    note().focus();
    await click(create());
    await until(() => document.activeElement === title());
    expect(document.activeElement).toBe(title());
    expect(notified).toEqual(["Title is required"]);
  });

  it("shows the server's refusal of a field in a toast too and goes to it", async () => {
    answers["/lead/create"] = refused(
      'lead.title must be unique: "Bikes" is already used by another record',
    );
    await open(lead, null);
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(title(), "Bikes");
      title().dispatchEvent(new Event("input", { bubbles: true }));
    });
    note().focus();
    await click(create());
    await until(() => document.activeElement === title());
    expect(document.activeElement).toBe(title());
    expect(notified).toEqual(["Title: Bikes is already used by another record."]);
    expect(container.querySelector("#f-lead-title-err")?.textContent).toBe(notified[0]);
  });
});

describe("a new record", () => {
  const lead: ModelMeta = {
    ...invoice,
    name: "lead",
    fields: [field("party_id", { kind: "ref", to: "partner" }), field("title")],
    actions: [],
  };
  const partner: ModelMeta = { ...invoice, name: "partner", fields: [field("name")], actions: [] };

  it("has the cursor in its first field, with a picker's list shut", async () => {
    await open(lead, null, [partner]);
    const first = container.querySelector<HTMLInputElement>('input[role="combobox"]')!;
    expect(document.activeElement).toBe(first);
    expect(container.querySelector('[role="listbox"]')).toBeNull();
    expect(first.dataset.quiet).toBeUndefined();
  });

  it("leaves the cursor out on a touch screen, and on a saved record", async () => {
    let touch = true;
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: touch && query === "(pointer: coarse)",
      addEventListener: () => {},
      removeEventListener: () => {},
    }));
    await open(lead, null, [partner]);
    expect(document.activeElement?.classList.contains("record")).toBe(true);
    await act(async () => root.unmount());
    touch = false;
    root = createRoot(container);
    await open(lead, { id: "l1", title: "Bikes" }, [partner]);
    expect(document.activeElement?.tagName).not.toBe("INPUT");
  });
});

describe("the banner of a locked record", () => {
  const order: ModelMeta = {
    ...invoice,
    name: "sale_order",
    fields: [
      field("subject"),
      field("state", { kind: "select", required: true, options: ["confirmed", "cancelled"] }),
    ],
    guard: {
      immutable_when: { field: "state", values: ["confirmed", "cancelled"] },
      exit_to: [{ to: "cancelled", action: "cancel" }],
    },
    actions: [
      {
        id: "sale_order.cancel",
        description: "Cancel the order",
        needs_approval: false,
        field: "state",
        from: "confirmed",
        to: "cancelled",
        ui: { danger: true },
      },
    ],
  };
  const banner = () => container.querySelector<HTMLElement>(".rec-lock")!;

  it("offers the way out it names, which asks before it runs", async () => {
    await open(order, { id: "o1", state: "confirmed" });
    await click(byText(banner(), "Cancel sales order"));
    expect(question()).not.toBeNull();
  });

  it("offers none for a record with no way out left", async () => {
    await open(order, { id: "o1", state: "cancelled" });
    expect(banner().querySelector("button")).toBeNull();
  });
});

it("draws a document's lines before its notes and what the system set (U142)", async () => {
  const line: ModelMeta = {
    name: "invoice_line",
    description: "",
    can_create: true,
    can_update: true,
    can_delete: true,
    fields: [field("invoice_id", { kind: "ref", to: "invoice", required: true }), field("text")],
    actions: [],
  };
  const withLines: ModelMeta = {
    ...invoice,
    fields: [
      field("subject", { required: true }),
      field("memo", { kind: "longtext" }),
      field("number", { readonly: true }),
    ],
    actions: [],
  };
  await open(withLines, { id: "i1", subject: "Gloves", number: "INV-1" }, [line]);
  await until(() => !!container.querySelector(".lines"));
  const at = (el: Element | null | undefined) => {
    expect(el).toBeTruthy();
    return el!;
  };
  const lines = at(container.querySelector(".lines"));
  const follows = (a: Element, b: Element) =>
    !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
  const heading = (name: string) =>
    at([...container.querySelectorAll(".fsec-head button")].find((b) => b.textContent === name));
  expect(follows(at(container.querySelector("input[type=text]")), lines)).toBe(true);
  expect(follows(lines, heading("Notes"))).toBe(true);
  expect(follows(lines, at(container.querySelector("textarea")))).toBe(true);
});

it("marks personal data with a shield at the head of its section, and no sentence (U236)", async () => {
  const person: ModelMeta = {
    ...invoice,
    fields: [field("email", { personal_data: true })],
    actions: [],
  };
  const shield = () => container.querySelector<HTMLElement>(".shield")!;
  const says = () => [
    shield().title,
    shield().querySelector("svg")!.getAttribute("aria-label"),
    shield().textContent,
  ];
  await open(person, { id: "p1", email: "kim@example.com" });
  expect(says()).toEqual(["Contains personal data", "Contains personal data", ""]);
  // A form of one unnamed group has it by the model's name in the header, not on a row of its
  // own (D13).
  expect(shield().closest(".rec-name")?.textContent).toBe("Invoice");
  expect(container.querySelector(".fields")!.textContent).not.toContain("masked");

  await open(
    { ...person, ui: { section: [{ label: "Contact", fields: ["email"] }] } },
    { id: "p1", email: "kim@example.com" },
  );
  expect(container.querySelectorAll(".shield")).toHaveLength(1);
  expect(shield().closest(".fsec-head")?.textContent).toBe("Contact");
});

it("says it is an AI agent whose action needs a person's approval (U075)", async () => {
  const gated: ModelMeta = {
    ...invoice,
    actions: [{ ...invoice.actions[0]!, needs_approval: true }],
  };
  await open(gated, { id: "i1", subject: "Bells", state: "draft" });
  expect(container.querySelector(".approval-mark")?.getAttribute("aria-label")).toBe(
    "An AI agent needs a person's approval for this",
  );
});

it("saves the changes for someone who leaves and keeps them (U106)", async () => {
  answers["invoice/update"] = ok({ id: "i1" });
  await open(invoice, { id: "i1", subject: "Bells", state: "draft" });
  expect(nav.dirty?.()).toBe(false);
  const subject = container.querySelector<HTMLInputElement>("#f-invoice-subject")!;
  await act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(subject, "Gloves");
    subject.dispatchEvent(new Event("input", { bubbles: true }));
  });
  let saved: boolean | undefined;
  await act(async () => {
    saved = await nav.save?.();
  });
  expect(saved).toBe(true);
  expect(writes).toEqual([{ path: "/api/invoice/update", body: { id: "i1", subject: "Gloves" } }]);
});

it("has nothing left to save once the record is deleted", async () => {
  answers["invoice/delete"] = ok({ id: "i1" });
  await open({ ...invoice, can_delete: true }, { id: "i1", subject: "Bells", state: "draft" });
  const subject = container.querySelector<HTMLInputElement>("#f-invoice-subject")!;
  await act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(subject, "Gloves");
    subject.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(nav.dirty?.()).toBe(true);
  await click(document.body.querySelector<HTMLElement>('[aria-label="More actions"]')!);
  await click(
    [...document.body.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
      (b) => b.textContent?.trim() === "Delete",
    ),
  );
  await click(byText(question()!, "Delete"));
  await until(() => !question());
  expect(nav.dirty?.()).toBe(false);
});

it("links the record that already has a unique value (U135)", async () => {
  answers["invoice/create"] = refused(
    'invoice.subject must be unique: "Bells" is already used by another record',
  );
  answers["invoice/search"] = ok({ rows: [{ id: "i9", subject: "Bells" }], total: 1 });
  await open(invoice, null, [], (name, o) => `#/sales/${name}?id=${o?.id}`);
  await act(async () => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    const subject = container.querySelector<HTMLInputElement>("#f-invoice-subject")!;
    set.call(subject, "Bells");
    subject.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () =>
    container.querySelector<HTMLButtonElement>('button[type="submit"]')!.click(),
  );
  const link = () => container.querySelector<HTMLAnchorElement>("#f-invoice-subject-err a");
  await until(() => !!link());
  expect([link()?.textContent, link()?.getAttribute("href")]).toEqual([
    "Bells",
    "#/sales/invoice?id=i9",
  ]);
});

describe("who goes on, when it is not the person (U136)", () => {
  const stateful = (name: string, options: string[], actions: ModelMeta["actions"] = []) => ({
    ...invoice,
    name,
    fields: [
      field("subject"),
      field("state", { kind: "select", required: true, governed: true, options }),
    ],
    actions,
  });
  const says = async (model: ModelMeta, state: string) => {
    await open(model, { id: "r1", subject: "Bells", state });
    return container.textContent ?? "";
  };
  const NEXT = "The next step is not yours; someone with more rights takes it.";

  it("says so on a state that waits for a decision", async () => {
    const expense = stateful("expenses_expense", ["draft", "submitted", "approved"]);
    expect(await says(expense, "submitted")).toContain(NEXT);
    // In the gutter of the blocks around it (D15, D16).
    expect(container.querySelector(".rec-note")?.textContent).toBe(NEXT);
  });

  it("says so to a claimant who may only take it back, lock and all (D16)", async () => {
    const move = (id: string, to: string): ModelMeta["actions"][number] => ({
      id: `expenses_expense.${id}`,
      description: "",
      needs_approval: false,
      field: "state",
      from: "submitted",
      to,
    });
    const claim = (actions: ModelMeta["actions"]) => ({
      ...stateful("expenses_expense", ["draft", "submitted", "approved"], actions),
      guard: { immutable_when: { field: "state", values: ["submitted", "approved"] } },
    });
    expect(await says(claim([move("withdraw", "draft")]), "submitted")).toContain(NEXT);
    const both = [move("withdraw", "draft"), move("approve", "approved")];
    expect(await says(claim(both), "submitted")).not.toContain(NEXT);
  });

  it("is silent on a state that just lasts", async () => {
    const article = stateful("knowledge_article", ["draft", "published"]);
    expect(await says(article, "published")).not.toContain(NEXT);
  });

  it.each([
    [
      "purchase_order",
      ["draft", "sent", "confirmed"],
      "sent",
      "A purchase manager confirms this order.",
    ],
    [
      "inventory_move",
      ["draft", "done"],
      "draft",
      "A stock manager validates it before the stock changes.",
    ],
  ])("names who goes on with a %s", async (name, options, state, sentence) => {
    expect(await says(stateful(name, options), state)).toContain(sentence);
    expect(container.querySelector(".rec-note")?.textContent).toBe(sentence);
  });
});

describe("a file keeps the place its package gave it (U156)", () => {
  const withSection = (name: string, fields: FieldMeta[]): ModelMeta => ({
    ...invoice,
    name,
    fields,
    actions: [],
    ui: { section: [{ label: "Document", fields: fields.map((f) => f.name) }] },
  });
  const attachment = field("attachment", { kind: "file", model: "documents_document" });
  const at = (selector: string) => container.querySelector(selector)!;
  const before = (a: Element, b: Element) =>
    !!(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);

  it("first where the package says first, with its preview after the fields", async () => {
    const doc = withSection("documents_document", [attachment, field("title")]);
    await open(doc, { id: "d1", attachment: "b1", title: "Lease" });
    const file = at("#f-documents_document-attachment");
    const title = at("#f-documents_document-title");
    expect(before(file, title)).toBe(true);
    expect(before(title, at(".filepreview"))).toBe(true);
  });

  it("last where the package says last", async () => {
    const receipt = field("receipt", { kind: "file", model: "expenses_expense" });
    await open(withSection("expenses_expense", [field("title"), receipt]), null);
    expect(before(at("#f-expenses_expense-title"), at("#f-expenses_expense-receipt"))).toBe(true);
  });
});

it("marks the note of its own check as one a success takes back (U202)", async () => {
  const lead = {
    ...invoice,
    name: "lead",
    fields: [field("title", { required: true })],
    actions: [],
  };
  await open(lead, null);
  await act(async () =>
    container.querySelector<HTMLButtonElement>('button[type="submit"]')!.click(),
  );
  await settle();
  expect(untilOk).toEqual(["Title is required"]);
});

it("draws an empty time as a pattern, from the start of the box (U190)", async () => {
  const shift = {
    ...invoice,
    name: "shift",
    fields: [field("start_minute", { kind: "number" })],
    actions: [],
  };
  await open(shift, null);
  const box = container.querySelector<HTMLInputElement>("#f-shift-start_minute")!;
  expect([box.placeholder, box.classList.contains("num")]).toEqual(["hh:mm", false]);
});

it("does not repeat in the body the number that is the title (U216)", async () => {
  const order: ModelMeta = {
    ...invoice,
    name: "order",
    fields: [field("number", { sequence: true }), field("note")],
    actions: [],
  };
  await open(order, { id: "o1", number: "SO-0007", note: "" });
  expect(container.querySelector("h2")?.textContent).toContain("SO-0007");
  const fields = [...container.querySelectorAll(".fields label, .fields .label")].map(
    (l) => l.textContent,
  );
  expect(fields.join()).not.toContain("Number");
  expect(container.querySelector(".fields")?.textContent).not.toContain("SO-0007");
});

it("says what moves a new record on, not the name in the code (U082)", async () => {
  await open(invoice, null);
  const words = container.textContent ?? "";
  expect(words).toContain(
    "A new invoice starts as Draft. Once it is created, the buttons under its title move it on.",
  );
  expect(words).not.toContain("actions");
});

it("calls an order by what it is, not by its menu name (U201)", async () => {
  const order: ModelMeta = {
    ...invoice,
    name: "sale_order",
    fields: [field("state", { kind: "select", options: ["draft", "confirmed", "cancelled"] })],
    actions: [],
  };
  const panel = () => container.querySelector("aside")!.getAttribute("aria-label");
  await open(order, null);
  expect(panel()).toBe("Quotation record");
  await open(order, { id: "o1", state: "confirmed" });
  expect(panel()).toBe("Sales order record");
});

it("says on the form that a date is past or near, of the saved value only (U210)", async () => {
  const lead: ModelMeta = {
    ...invoice,
    name: "lead",
    fields: [
      field("title"),
      field("expected_close", { kind: "date", ui: { warn_before_days: 7 } }),
      field("state", { kind: "select", options: ["new", "lost"], ui: { tones: { lost: "bad" } } }),
    ],
    actions: [],
  };
  const hint = () => container.querySelector<HTMLElement>(".hint.due");
  const input = () => container.querySelector<HTMLInputElement>("#f-lead-expected_close")!;
  await open(lead, { id: "l1", title: "Bikes", expected_close: "2020-01-15", state: "new" });
  expect(hint()?.textContent).toBe("overdue");
  expect(hint()!.classList.contains("past")).toBe(true);
  expect(input().getAttribute("aria-describedby")).toBe(hint()!.id);
  // A date being changed says nothing until it is saved.
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(
      input(),
      "2099-01-15",
    );
    input().dispatchEvent(new Event("input", { bubbles: true }));
    input().dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
  });
  await settle();
  expect(hint()).toBeNull();
});

it("does not say it of a record that is over, or of one the person only reads (U210)", async () => {
  const lead: ModelMeta = {
    ...invoice,
    name: "lead",
    can_update: false,
    fields: [
      field("title"),
      field("expected_close", { kind: "date", ui: { warn_before_days: 7 } }),
      field("state", { kind: "select", options: ["new", "lost"], ui: { tones: { lost: "bad" } } }),
    ],
    actions: [],
  };
  await open(lead, { id: "l1", title: "Bikes", expected_close: "2020-01-15", state: "new" });
  const shown = container.querySelector(".field.ro .due.past");
  expect(shown?.querySelector(".sr-only")?.textContent).toContain("overdue");
  await open(lead, { id: "l2", title: "Bells", expected_close: "2020-01-15", state: "lost" });
  expect(container.querySelector(".due")).toBeNull();
});
