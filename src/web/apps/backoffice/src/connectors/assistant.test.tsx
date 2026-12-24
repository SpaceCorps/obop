// @vitest-environment jsdom
// The assistant's model service in the catalogue (D117), mounted for real over a stand-in for the
// data layer: there is nothing to connect, an administrator has its policy, and the dialog says
// what a policy without an agreement does.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { App } from "../Chrome.tsx";
import { Catalog } from "./Catalog.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const world = vi.hoisted(() => ({
  tables: {} as Record<string, Record<string, unknown>[]>,
  run: vi.fn(),
}));
vi.mock("../data.tsx", () => ({
  useData: () => ({ run: world.run, bump: () => {}, invalidate: () => {} }),
  useRows: (model: string) => ({
    rows: world.tables[model] ?? [],
    loaded: true,
    reload: () => {},
  }),
}));

const service = (id: string, engine: string) => ({
  id,
  name: id === "ai_model" ? "AI assistant (model)" : "Webhook (send)",
  category: "generic",
  maturity: "generic_adapter",
  engine,
  auth_kind: "none",
  direction: "outbound",
  description: "What it is",
  max_classes: "none,internal",
  legal_name: "The company that runs it",
  country: "verify",
  eu_adequate: "verify",
  enabled: true,
});

let container: HTMLDivElement;
let root: Root;

const show = (isAdmin: boolean) =>
  act(async () =>
    root.render(
      <Catalog
        app={{ notify: () => {} } as unknown as App}
        isAdmin={isAdmin}
        onConnect={() => {}}
        onSetup={() => {}}
      />,
    ),
  );
const buttons = (provider: string) =>
  [...container.querySelectorAll(`[data-provider="${provider}"] button`)].map((b) =>
    b.textContent?.trim(),
  );
const STOPS = "Saved without one, the assistant stops.";

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  world.tables = {
    connector_provider: [service("ai_model", "assistant"), service("webhook_out", "webhook_out")],
    egress_policy: [{ id: "instance", require_dpa: true }],
  };
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
});

it("offers no connection to the assistant's service, and its policy to administrators only", async () => {
  await show(false);
  expect(buttons("webhook_out")).toContain("Connect");
  expect(buttons("ai_model")).toEqual([]);
  await show(true);
  expect(buttons("ai_model")).toEqual(["Policy"]);
});

it("says what a policy without an agreement does, while the instance requires one", async () => {
  const open = async () => {
    await show(true);
    const b = container.querySelector<HTMLButtonElement>('[data-provider="ai_model"] button')!;
    await act(async () => b.click());
  };
  await open();
  expect(document.body.textContent).toContain(STOPS);
  expect(document.body.textContent).toContain("The assistant may send data to this service");
  expect(document.body.textContent).not.toContain("People may connect their own accounts");
  const agreement = [...document.querySelectorAll("label")].find((l) =>
    l.textContent?.includes("The agreement with the provider is in place"),
  )!;
  const box = agreement.querySelector("input") ?? document.getElementById(agreement.htmlFor)!;
  await act(async () => box.click());
  expect(document.body.textContent).not.toContain(STOPS);
});

it("says nothing of the kind where no agreement is required", async () => {
  world.tables.egress_policy = [{ id: "instance", require_dpa: false }];
  await show(true);
  const b = container.querySelector<HTMLButtonElement>('[data-provider="ai_model"] button')!;
  await act(async () => b.click());
  expect(document.body.textContent).toContain("The assistant may send data to this service");
  expect(document.body.textContent).not.toContain(STOPS);
});
