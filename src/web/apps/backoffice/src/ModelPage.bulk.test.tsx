// @vitest-environment jsdom
// "Select all N matching" on the real list page: the records that are changed or deleted are those
// of the search that was counted, also when the search changes while a list is loading.
import { act, useEffect, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelMeta, ModuleMeta } from "./api.ts";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { ModelPage } from "./ModelPage.tsx";
import { encodeState } from "./query.ts";
import type { Route } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const field = (name: string, options?: string[]) => ({
  name,
  kind: options ? "select" : "text",
  options,
  required: !options,
  class: "none",
  description: "",
});
const model = {
  name: "thing",
  description: "",
  fields: [
    field("title"),
    field("age", ["old", "new"]),
    field("color", ["red", "blue"]),
    field("state", ["draft", "sent"]),
  ],
  actions: [
    {
      id: "thing.send",
      description: "",
      needs_approval: false,
      field: "state",
      from: "draft",
      to: "sent",
    },
  ],
  can_create: true,
  can_update: true,
  can_delete: true,
} as unknown as ModelMeta;
const module = { id: "x", name: "X", models: [model] } as unknown as ModuleMeta;
const app: App = { id: "x", name: "X", color: "#000000", module };

const old = encodeState({ facets: [{ op: "is", f: "age", v: ["old"] }], group: [] });
const start = { app: "x", model: "thing", view: "list", id: "", page: "", st: old } as Route;

type Thing = { id: string; title: string; age: string; color: string; state: string };
let things: Thing[];
/** The records each command that writes was sent for. */
let written: string[];
/** Set while the answers to a search are held back. */
let held: Promise<void> | null;
let release: () => void;
let go: (r: Partial<Route>) => void;
/** Runs once when the address has changed, while what the list had open is still on screen. */
let meanwhile: (() => void) | undefined;
let host: HTMLDivElement;
let root: Root;

async function server(url: string, init?: RequestInit): Promise<Response> {
  const body = JSON.parse(String(init?.body ?? "{}"));
  const command = /\/api\/thing\/(\w+)/.exec(url)?.[1];
  const answer = (value: unknown) => Response.json({ value, denied: [] });
  if (command !== "search") {
    written.push(body.id);
    if (command === "delete") things = things.filter((r) => r.id !== body.id);
    return answer({});
  }
  const found = things.filter(
    (r) => !JSON.stringify(body.filter ?? "").includes("old") || r.age === "old",
  );
  await held;
  if (body.aggregate) return answer({ groups: [], total: found.length });
  const from = body.offset ?? 0;
  return answer({ rows: found.slice(from, from + body.limit), total: found.length });
}

function Page() {
  const [route, setRoute] = useState(start);
  go = (r) => setRoute({ ...start, ...r });
  useEffect(() => {
    const then = meanwhile;
    meanwhile = undefined;
    then?.();
  }, [route]);
  return <ModelPage app={app} model={model} route={route} go={go} />;
}

const settle = async (times = 6) => {
  for (let i = 0; i < times; i++) await act(async () => vi.advanceTimersByTimeAsync(1));
};
const hold = () => {
  held = new Promise((done) => (release = done));
};
const answerNow = async () => {
  held = null;
  release();
  await settle();
};
const button = (name: RegExp) =>
  [...document.querySelectorAll("button")]
    .filter((b) => name.test(b.textContent?.trim() || b.getAttribute("aria-label") || ""))
    .at(-1);
const press = async (name: RegExp) => {
  await act(async () => button(name)!.click());
  await settle();
};
const tickPage = async () => {
  await act(async () =>
    host.querySelector<HTMLInputElement>("thead input[type=checkbox]")!.click(),
  );
  await settle();
};
const offer = () => button(/^Select all/)?.textContent;
const dialog = () => document.querySelector("[role=dialog], [role=alertdialog]");
/** Everything the search matches is chosen, and the question of a delete is open. */
const askDelete = async () => {
  await tickPage();
  await press(/^Select all/);
  await press(/^Delete$/);
};
const ids = (age?: string) => things.filter((r) => !age || r.age === age).map((r) => r.id);

beforeEach(async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  localStorage.setItem("obop-pagesize", "25");
  things = Array.from({ length: 70 }, (_, i) => ({
    id: `r${i}`,
    title: `T${i}`,
    age: i < 30 ? "old" : "new",
    color: "red",
    state: "draft",
  }));
  written = [];
  held = null;
  meanwhile = undefined;
  vi.stubGlobal("fetch", server);
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () =>
    root.render(
      <DataProvider
        token="t"
        modules={[module]}
        apps={[app]}
        notify={() => {}}
        confirm={async () => true}
        linkFor={() => null}
      >
        <Page />
      </DataProvider>,
    ),
  );
  await settle();
});
afterEach(async () => {
  await act(async () => root.unmount());
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("all matching records", () => {
  it.each<[string, () => Promise<void>, RegExp, RegExp]>([
    ["Delete", () => press(/^Delete$/), /Delete 70 records/, /^Delete 70 records/],
    [
      "Set a field",
      async () => {
        await press(/^Set…/);
        await press(/^Blue$/);
      },
      /on 70 records/,
      /^Change 70 records/,
    ],
    ["an action", () => press(/^Send$/), /every record of this search/, /^Send$/],
  ])("are offered to %s only once they are counted", async (_, choose, question, confirm) => {
    hold();
    await press(/^Remove filter/);
    await tickPage();
    // The 30 old ones are still listed and counted.
    expect(host.textContent).toContain("25 selected");
    expect(offer()).toBeUndefined();
    await answerNow();
    expect(offer()).toBe("Select all 70 matching");
    const all = ids();
    await press(/^Select all/);
    await choose();
    expect(dialog()!.textContent).toMatch(question);
    await press(confirm);
    await settle(40);
    expect(written.toSorted()).toEqual(all.toSorted());
  });

  it("are offered while another page of the same search is loading", async () => {
    hold();
    await act(async () => go({ page: "2" }));
    await settle();
    await tickPage();
    expect(offer()).toBe("Select all 30 matching");
    await answerNow();
  });

  it("are not chosen any more in another search", async () => {
    await tickPage();
    await press(/^Select all/);
    expect(host.textContent).toContain("All 30 matching records are selected.");
    hold();
    await press(/^Remove filter/);
    expect(host.textContent).not.toMatch(/selected/);
    await answerNow();
    expect(host.textContent).not.toMatch(/selected/);
  });

  it("are not deleted when the search changes while the question is open", async () => {
    await askDelete();
    expect(dialog()!.textContent).toContain("Delete 30 records");
    hold();
    await act(async () => go({ st: "" }));
    await settle();
    expect(dialog()).toBeNull();
    await answerNow();
    expect(written).toEqual([]);
  });

  it.each([
    ["Delete", /^Delete$/, /^Delete 30 records/],
    ["an action", /^Send$/, /^Send$/],
  ])(
    "are never those of another search when %s is confirmed as the search changes",
    async (_name, choose, confirm) => {
      const asked = ids("old");
      await tickPage();
      await press(/^Select all/);
      await press(choose);
      expect(dialog()).not.toBeNull();
      meanwhile = () => button(confirm)!.click();
      await act(async () => go({ st: "" }));
      await settle(40);
      expect(meanwhile).toBeUndefined();
      expect(written.filter((id) => !asked.includes(id))).toEqual([]);
      expect([0, asked.length]).toContain(written.length);
    },
  );
  it("are those the question was about when the page behind it turns into a board", async () => {
    await askDelete();
    const asked = ids("old");
    await act(async () => go({ st: "", view: "kanban" }));
    await settle();
    await press(/^Delete 30 records/);
    await settle(40);
    expect(written.toSorted()).toEqual(asked.toSorted());
  });
});
