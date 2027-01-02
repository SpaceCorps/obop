// @vitest-environment jsdom
// A customer made from the customer box of Bill time ("Create and edit…"), with the real picker and
// the real form of a new record. That form is drawn above the dialog, and its submit reaches the
// dialog through React: it saves the customer and nothing else. It neither asks for a preview nor
// makes the invoice, which would be for the customer chosen before. "Create draft invoice" asks for
// the preview once more before it makes the invoice.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta, Row } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { BillTimeAction } from "./BillTime.tsx";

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
const model = (name: string, fields: FieldMeta[], actions: string[] = []): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields,
  actions: actions.map((id) => ({ id, description: "", needs_approval: false })),
});
const project = model("projects_project", [
  field("name"),
  field("customer_id", { kind: "ref", to: "party" }),
]);
const modules: ModuleMeta[] = [
  {
    id: "projects",
    name: "Projects",
    models: [
      model("party", [field("name", { required: true })]),
      project,
      model("invoice", [field("number")]),
      model("timesheets_entry", [field("state")], ["timesheets_entry.approve"]),
    ],
  },
];

let parties: Row[];
/** What was sent to be written or worked out, in order. */
let sent: string[];
/** Set to leave a real "create" of the invoice without an answer until `release`. */
let hold: boolean;
let release: () => void;
let container: HTMLDivElement;
let root: Root;

async function reply(command: string, body: Record<string, unknown>): Promise<unknown> {
  if (command.endsWith("/search")) {
    const rows = command.startsWith("party/") ? parties : [];
    return { rows, total: rows.length };
  }
  if (command === "party/create") {
    sent.push(`new customer ${String(body.name)}`);
    const row = { ...body, id: `c${parties.length + 1}` } as Row;
    parties.push(row);
    return row;
  }
  if (command === "time_billing/create_invoice") {
    sent.push(`${body.dry_run ? "preview" : "create"} for ${String(body.customer)}`);
    if (hold && !body.dry_run) await new Promise<void>((done) => (release = done));
    return { entries: 1, hours: "1.00", net: 9000, lines: [], notes: [] };
  }
  return null;
}

const button = (text: string) =>
  [...document.body.querySelectorAll("button")].find((b) => b.textContent?.trim() === text);
const preview = () => document.querySelector(".prj-bill-preview");
const customer = () => document.querySelector<HTMLInputElement>("#bill-customer")!;
const newForm = () => document.querySelector<HTMLFormElement>(".rp-stack form");

const settle = async () => {
  for (let i = 0; i < 5; i++)
    await act(async () => {
      await new Promise((done) => setTimeout(done, 0));
    });
};
/** The form of a new record is loaded when it is first opened, which takes a while. */
const until = async (ready: () => boolean) => {
  for (let i = 0; i < 1500 && !ready(); i++)
    await act(async () => {
      await new Promise((done) => setTimeout(done, 20));
    });
  expect(ready()).toBe(true);
};
const press = async (text: string) => {
  await act(async () => button(text)!.click());
  await settle();
};

/** Preview, and wait until a press counts for it. */
const look = async () => {
  vi.useFakeTimers();
  act(() => button("Preview")!.click());
  // First the answer, then the moment that begins once it is on the screen.
  for (const ms of [0, 1000]) await act(async () => void (await vi.advanceTimersByTimeAsync(ms)));
  vi.useRealTimers();
};

/** Type a name nobody has, choose "Create and edit…" and save the form that opens. */
async function makeCustomer(name: string) {
  await act(async () => {
    customer().focus();
    customer().click();
  });
  await settle();
  act(() => {
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    set.call(customer(), name);
    customer().dispatchEvent(new Event("input", { bubbles: true }));
  });
  await settle();
  const edit = [...document.querySelectorAll<HTMLElement>('[role="option"]')].find((o) =>
    o.textContent?.includes("Create and edit"),
  )!;
  await act(async () => {
    edit.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
    edit.click();
  });
  await until(() => !!newForm());
  await act(async () =>
    document.querySelector<HTMLButtonElement>('.rp-stack button[type="submit"]')!.click(),
  );
  await until(() => !newForm());
  await settle();
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  parties = [
    { id: "c1", name: "Alpha" },
    { id: "c2", name: "Beta" },
  ];
  sent = [];
  hold = false;
  release = () => {};
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const command = /\/api\/([\w/]+)/.exec(String(url))![1]!;
      const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      return new Response(JSON.stringify({ value: await reply(command, body) }));
    }),
  );
  container = document.body.appendChild(document.createElement("div"));
  root = createRoot(container);
  const props = {
    model: project,
    row: { id: "p1", customer_id: "c1", hourly_rate: 9000 },
    fields: project.fields,
    busy: false,
  } as unknown as Parameters<typeof BillTimeAction>[0];
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <BillTimeAction {...props} />
      </DataProvider>,
    ),
  );
  await press("Bill time");
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

describe("a new customer made from the customer box", () => {
  it("before a preview, saves the customer and asks for nothing", async () => {
    await makeCustomer("Gamma");
    expect(sent).toEqual(["new customer Gamma"]);
    expect(customer().value).toBe("Gamma");
    expect(preview()).toBeNull();
  }, 60_000);

  it("with the preview shown, makes no invoice, and the old preview goes", async () => {
    await press("Preview");
    expect(preview()).not.toBeNull();
    await makeCustomer("Gamma");
    expect(sent).toEqual(["preview for c1", "new customer Gamma"]);
    expect(customer().value).toBe("Gamma");
    expect(preview()).toBeNull();
    expect(button("Create draft invoice")).toBeUndefined();
    expect(button("Preview")).toBeDefined();
  }, 60_000);

  it("while the invoice is made, makes no second one", async () => {
    await look();
    hold = true;
    await press("Create draft invoice");
    await makeCustomer("Gamma");
    expect(sent).toEqual([
      "preview for c1",
      "preview for c1",
      "create for c1",
      "new customer Gamma",
    ]);
    await act(async () => release());
    await until(() => !document.querySelector('[role="dialog"]'));
    expect(sent.filter((s) => s.startsWith("create"))).toHaveLength(1);
  }, 60_000);

  it("is billed once, after a preview of its own", async () => {
    await press("Preview");
    await makeCustomer("Gamma");
    await look();
    expect(preview()).not.toBeNull();
    await press("Create draft invoice");
    expect(sent).toEqual([
      "preview for c1",
      "new customer Gamma",
      "preview for c3",
      "preview for c3",
      "create for c3",
    ]);
  }, 60_000);
});

describe("Bill time", () => {
  it("makes one invoice, for the customer on the screen", async () => {
    await look();
    await press("Create draft invoice");
    expect(sent).toEqual(["preview for c1", "preview for c1", "create for c1"]);
  });

  it("does nothing at a submit of its own form while the invoice is made", async () => {
    await look();
    hold = true;
    await press("Create draft invoice");
    expect(button("Create draft invoice")!.disabled).toBe(true);
    await act(async () =>
      document.querySelector<HTMLFormElement>(".prj-bill-form")!.requestSubmit(),
    );
    await settle();
    expect(sent).toEqual(["preview for c1", "preview for c1", "create for c1"]);
    await act(async () => release());
  });
});
