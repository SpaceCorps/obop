// @vitest-environment jsdom
// The home screen shows an app's short line, not its long summary, and the filter still finds the
// app by the words of the summary (U053).
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { App } from "./App.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const lead = { name: "lead", fields: [], operations: ["list", "get"], actions: [] };
const crm = {
  id: "crm",
  name: "CRM",
  summary: "Track leads from the first contact until they are won or lost.",
  models: [lead],
};
const own = { id: "my_module", name: "Mine", summary: "Made here.", models: [lead] };

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  history.replaceState(null, "", "/#/");
  sessionStorage.setItem("obop-token", "tok");
  sessionStorage.setItem("obop-user", "sam@example.test");
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      const path = new URL(url, "http://localhost").pathname;
      const reply = (json: unknown) => new Response(JSON.stringify(json), { status: 200 });
      if (path === "/api/meta") return reply({ modules: [crm, own] });
      if (path === "/api/setting/get") return reply({ value: { value: "{}" } });
      if (path === "/api/instance_brand/get") return reply({ value: { set: false } });
      return reply({ value: [], denied: [] });
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => root.render(<App />));
  for (let i = 0; i < 8; i++)
    await act(async () => void (await new Promise((next) => setTimeout(next, 0))));
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  sessionStorage.clear();
  localStorage.clear();
  history.replaceState(null, "", "/");
  vi.unstubAllGlobals();
});

const tiles = () =>
  [...container.querySelectorAll(".home .app-tile-text")].map((t) =>
    [...t.children].map((c) => c.textContent),
  );

describe("the tiles of the home screen", () => {
  it("show the short line, and the summary for an app without one", () => {
    expect(tiles()).toContainEqual(["CRM", "Follow your sales leads"]);
    expect(tiles()).toContainEqual(["Mine", "Made here."]);
  });

  it("are found by the words of the summary too", async () => {
    const input = container.querySelector<HTMLInputElement>('input[aria-label="Filter apps"]')!;
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    await act(async () => {
      set.call(input, "first contact");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(tiles()).toEqual([["CRM", "Follow your sales leads"]]);
  });
});
