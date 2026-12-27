// @vitest-environment jsdom
// The form of a record panel against a faked server: what an action's question does while the
// server answers.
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
/** What the server says to a command, by its path; anything else answers with an empty page. */
let answers: Record<string, () => Response>;

const ok = (value: unknown) => () => new Response(JSON.stringify({ value }));
const refused = (error: string) => () => new Response(JSON.stringify({ error }), { status: 400 });

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  notified = [];
  answers = {};
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const path = String(url).replace(/\?.*$/, "");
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

async function open(model: ModelMeta, row: Row | null) {
  const modules: ModuleMeta[] = [{ id: "m", name: "M", models: [model] }];
  markActionOnly(modules);
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={[]}
        notify={(text) => notified.push(text)}
        confirm={async () => true}
        linkFor={() => null}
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
    expect(notified).toEqual([]);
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
