// @vitest-environment jsdom
// The notice of an instance that calls nobody (D117): a free trial and a server whose operator
// switched it off say so, a server that may call out says nothing, and a person who may not read
// the setting is not made to ask for it.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import type { ModuleMeta } from "./api.ts";
import { OutboundNotice } from "./outbound.tsx";
import { registerMeta } from "./serverMessage.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const META = [
  {
    id: "connectors",
    models: [{ name: "egress_policy", fields: [{ name: "outbound", kind: "select" }] }],
  },
] as unknown as ModuleMeta[];

let container: HTMLDivElement;
let root: Root;
let asked: string[];

beforeEach(() => {
  asked = [];
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  registerMeta([]);
  vi.unstubAllGlobals();
});

async function shown(outbound: string): Promise<string> {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      asked.push(new URL(url, "http://localhost").pathname);
      return new Response(JSON.stringify({ value: [{ id: "instance", outbound }], denied: [] }), {
        status: 200,
      });
    }),
  );
  act(() => root.render(<OutboundNotice token="tok" />));
  for (let i = 0; i < 4; i++) await act(async () => await new Promise((r) => setTimeout(r, 0)));
  return container.textContent ?? "";
}

it("says that a free trial calls nobody", async () => {
  registerMeta(META);
  expect(await shown("trial")).toContain("Not in a free trial");
  expect(container.textContent).toContain("sends no mail, calls no webhooks");
  expect(asked).toEqual(["/api/egress_policy/list"]);
});

it("says that the operator switched it off", async () => {
  registerMeta(META);
  expect(await shown("off")).toContain("Switched off on this server");
});

it("says nothing where the instance may call out", async () => {
  registerMeta(META);
  expect(await shown("on")).toBe("");
});

it("asks nothing for a person who may not read the setting", async () => {
  expect(await shown("trial")).toBe("");
  expect(asked).toEqual([]);
});
