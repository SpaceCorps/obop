// @vitest-environment jsdom
// The command palette before anything is typed (U111): what was opened lately, then "New ..." and
// the lists of the open app, then one row per app of the launcher. An app that has no tile on the
// launcher gives no rows of its own.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta } from "./api.ts";
import { Palette, type App } from "./Chrome.tsx";
import { rememberRecord } from "./recent.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let aiOn = true;
vi.mock("./ai/AiEntry.tsx", async (orig) => ({
  ...((await orig()) as object),
  useAiStatus: () => [aiOn ? { enabled: true } : null, () => {}, true, ""],
}));

const model = (name: string): ModelMeta => ({
  name,
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  actions: [],
  fields: [
    {
      name: "name",
      kind: "text",
      description: "",
      class: "none",
      personal_data: false,
      required: true,
    },
  ],
});
const app = (id: string, name: string, models: string[], launcher?: boolean): App => ({
  id,
  name,
  color: "#444",
  module: { id, name, models: models.map(model), launcher } as ModuleMeta,
});
const accounting = app("accounting", "Accounting", ["accounting_journal"]);
const contacts = app("base", "Contacts", ["partner"]);
const assistant = app("ai", "AI assistant", ["ai_session"], false);
const connector = app("sign_docuseal", "Sign with DocuSeal", ["sign_docuseal_event"], false);

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  aiOn = true;
  localStorage.clear();
  provideCatalogue("en", {});
  await setLanguage("en", false);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  localStorage.clear();
});

/** The titles of the rows, after typing `words` into the palette opened at `route`. */
async function rows(apps: App[], route?: string, words = ""): Promise<string[]> {
  await act(async () =>
    root.render(
      <Palette
        apps={apps}
        onClose={vi.fn()}
        route={route ? ({ app: route } as never) : undefined}
      />,
    ),
  );
  if (words) {
    const input = document.querySelector<HTMLInputElement>(".palette input")!;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      set.call(input, words);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }
  return [...document.querySelectorAll('[role="option"] .pal-title')].map(
    (el) => el.textContent ?? "",
  );
}

const all = [accounting, assistant, contacts, connector];
const opened = () =>
  rememberRecord({
    app: "accounting",
    model: "accounting_journal",
    id: "j1",
    title: "Bank journal",
  });

describe("the command palette before anything is typed", () => {
  it("lists what was opened lately, the open app, then the apps of the launcher", async () => {
    opened();
    expect(await rows(all, "base")).toEqual([
      "Bank journal",
      "New partner",
      "Contacts › Partners",
      "Accounting",
      "Contacts",
      "AI assistant",
    ]);
  });

  it("shows the apps after the records when no app is open", async () => {
    opened();
    expect(await rows(all)).toEqual(["Bank journal", "Accounting", "Contacts", "AI assistant"]);
  });

  it("offers only Contacts to a person who has nothing else", async () => {
    aiOn = false;
    expect(await rows([contacts, assistant], "base")).toEqual([
      "New partner",
      "Contacts › Partners",
      "Contacts",
    ]);
  });

  it("offers a new quotation by that word, not by the menu's name (U201)", async () => {
    const sales = app("sales", "Sales", ["sale_order"]);
    expect(await rows([sales], "sales")).toContain("New quotation");
  });

  it("gives an app without a tile no rows, also when words are typed", async () => {
    expect(await rows(all, undefined, "docuseal")).toEqual([]);
    expect(await rows(all, undefined, "session")).toEqual([]);
    expect(await rows(all, undefined, "assist")).toEqual(["AI assistant"]);
  });
});
