// @vitest-environment jsdom
// Actions on ticked rows (U109, U239): each with the records it fits, asked once, run one by one,
// and what was not done stays ticked.
import { act, useState, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { Command, FieldMeta, ModelMeta, ModuleMeta, Row } from "../api.ts";
import { DataProvider } from "../data.tsx";
import { emptyState } from "../query.ts";
import { ListView } from "./ListView.tsx";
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
const move = (id: string, from: string, to: string, ui?: Command["ui"]): Command => ({
  id: `order.${id}`,
  description: "",
  needs_approval: false,
  field: "state",
  from,
  to,
  ...(ui && { ui }),
});
const order: ModelMeta = {
  name: "order",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: false,
  fields: [
    field("title", { required: true }),
    field("state", {
      kind: "select",
      options: ["draft", "confirmed", "done", "held"],
      governed: true,
    }),
    field("reason"),
  ],
  actions: [
    move("confirm", "draft", "confirmed", { primary: true }),
    move("finish", "confirmed", "done"),
    move("hold", "draft", "held", { needs: ["reason"] }),
  ],
};
const modules: ModuleMeta[] = [{ id: "sales", name: "Sales", models: [order] }];
const rows: Row[] = [
  { id: "o1", title: "One", state: "draft" },
  { id: "o2", title: "Two", state: "confirmed" },
  { id: "o3", title: "Three", state: "draft" },
];

let container: HTMLDivElement;
let root: Root;
let ran: { url: string; body: Record<string, unknown> }[];
/** The ids the server refuses. */
let refused: Set<string>;

function Host() {
  const [dialog, setDialog] = useState<ReactNode>(null);
  const props: ViewProps = {
    model: order,
    title: "Orders",
    fields: order.fields,
    rows,
    state: emptyState(),
    setState: () => {},
    selectedId: "",
    onOpen: () => {},
    canCreate: true,
    canUpdate: true,
    update: async () => null,
    create: async () => null,
    moveState: async () => null,
    total: rows.length,
    fetchAll: async () => ({ rows: [], total: 0, complete: true }) as never,
    canDelete: false,
    setDialog,
    newWith: () => {},
    drill: () => {},
  };
  return (
    <>
      <ListView {...props} />
      {dialog}
    </>
  );
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  ran = [];
  refused = new Set();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      if (/\/api\/order\/(confirm|hold|finish)/.test(url)) {
        ran.push({ url, body });
        if (refused.has(String(body.id)))
          return new Response(JSON.stringify({ error: "order.confirm: no lines" }), {
            status: 409,
          });
      }
      return new Response(JSON.stringify({ value: { rows: [], total: 0 } }));
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Host />
      </DataProvider>,
    );
  });
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

const settle = async () => {
  for (let i = 0; i < 5; i++)
    await act(async () => {
      await new Promise((done) => setTimeout(done, 0));
    });
};
const button = (name: string | RegExp) =>
  [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
    typeof name === "string"
      ? (b.textContent ?? "").trim() === name
      : name.test((b.textContent ?? "").trim()),
  );
const press = async (name: string | RegExp) => {
  await act(async () => button(name)!.click());
  await settle();
};
const tickAll = async () => {
  await act(async () =>
    container.querySelector<HTMLInputElement>('thead input[type="checkbox"]')!.click(),
  );
};
const ticked = () =>
  [...container.querySelectorAll<HTMLInputElement>('tbody input[type="checkbox"]')].map(
    (i) => i.checked,
  );
const dialog = () => document.body.querySelector<HTMLElement>('[role$="dialog"]');

describe("actions on the ticked rows", () => {
  it("offers each with the records it fits, and runs the one chosen on those", async () => {
    await tickAll();
    expect(button("Confirm 2")).toBeTruthy();
    await press("Actions");
    expect(button("Finish 1")).toBeTruthy();
    expect(button("Hold 2")).toBeTruthy();
    await press("Confirm 2");
    expect(dialog()!.textContent).toContain("Confirm 2 records?");
    expect(ran).toEqual([]);
    await act(async () => {
      [...dialog()!.querySelectorAll("button")].find((b) => b.textContent === "Confirm 2")!.click();
    });
    await settle();
    expect(ran.map((r) => [/\/(\w+)\?/.exec(r.url)![1], r.body.id])).toEqual([
      ["confirm", "o1"],
      ["confirm", "o3"],
    ]);
    expect(document.body.textContent).toContain("2 done, 0 waiting for approval, 0 failed.");
    // What it did not fit stays ticked.
    expect(ticked()).toEqual([false, true, false]);
  });

  it("asks once for what the action needs, and keeps a refused row ticked", async () => {
    refused.add("o3");
    await tickAll();
    await press("Actions");
    await press("Hold 2");
    const input = dialog()!.querySelector<HTMLInputElement>("input")!;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(input, "Out of stock");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      [...dialog()!.querySelectorAll("button")].find((b) => b.textContent === "Hold 2")!.click();
    });
    await settle();
    expect(ran.map((r) => [r.body.id, r.body.reason])).toEqual([
      ["o1", "Out of stock"],
      ["o3", "Out of stock"],
    ]);
    expect(document.body.textContent).toContain("1 done, 0 waiting for approval, 1 failed.");
    expect(ticked()).toEqual([false, true, true]);
  });
});
