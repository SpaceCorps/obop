// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { ModelInfo } from "../data.tsx";
import type { App } from "../Chrome.tsx";
import { setProductDocsHidden } from "../productDocs.ts";
import { MessagingSetup } from "./MessagingSetup.tsx";
import type { Provider } from "./model.ts";
import {
  messagingRecipes,
  recipeAllowed,
  recipeFieldPolicy,
  type MessagingRecipe,
  PROVIDER_EXTENSIONS,
} from "./messagingRecipes.ts";
import { Wizard } from "./Wizard.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const world = vi.hoisted(() => ({ models: new Map(), run: vi.fn() }));
vi.mock("../data.tsx", () => ({
  useData: () => ({
    token: "synthetic-token",
    models: world.models,
    run: world.run,
    notify: vi.fn(),
  }),
  useRows: () => ({ rows: [], loaded: true, reload: () => {} }),
}));
vi.mock("./PrivacyPreview.tsx", () => ({ PrivacyPreview: () => null }));
const provider = (id: string): Provider => ({
  id,
  name: id,
  category: "generic",
  maturity: "working",
  engine: id,
  auth_kind: id,
  direction: id === "webhook_in" ? "inbound" : "outbound",
  max_classes: "none,internal",
  purpose: "synthetic",
  description: "synthetic",
  legal_name: "test",
  country: "verify",
  dpa_url: "",
  eu_adequate: "verify",
  verify_note: "",
  allowed_hosts: "",
  config_fields: JSON.stringify(
    id === "webhook_out"
      ? [
          { key: "url", label: "Endpoint URL", required: true, secret: false, help: "" },
          { key: "events", label: "Events", required: false, secret: false, help: "" },
          {
            key: "signing_secret",
            label: "Signing secret",
            required: true,
            secret: true,
            help: "",
          },
        ]
      : [
          { key: "target_model", label: "Target model", required: true, secret: false, help: "" },
          {
            key: "signing_secret",
            label: "Signing secret",
            required: true,
            secret: true,
            help: "",
          },
        ],
  ),
  setup: "",
  webhook_scheme: "",
  oauth_scopes: "",
  enabled: true,
  users_may_use: true,
  dpa_recorded: true,
  legal_basis_text: "",
});
function installMock(recipe: MessagingRecipe, readonly = false, publisher = true) {
  world.models.clear();
  world.models.set("connection", {
    module: { id: "connectors" },
    model: { name: "connection", can_create: true, fields: [] },
  });
  world.models.set(recipe.model, {
    module: { id: recipe.extension },
    model: {
      name: recipe.model,
      description: "",
      can_create: publisher,
      read_only: readonly,
      fields: recipe.fields.map((name) => ({
        name,
        kind: "text",
        description: "",
        class: name === "content" || name === "sender_name" ? "internal" : "none",
        personal_data: name === "content" || name === "sender_name",
        required: true,
      })),
      actions: [],
    },
  });
}
let dispose: (() => Promise<void>) | undefined;
afterEach(async () => {
  if (dispose) await dispose();
  dispose = undefined;
  world.run.mockReset();
  world.models.clear();
  setProductDocsHidden(false);
});
it("offers exact routes only and refuses unsupported public mirroring", () => {
  for (const id of PROVIDER_EXTENSIONS) {
    const rows = messagingRecipes(id);
    expect(rows.length).toBe(id === "discord_connector" || id === "telegram_connector" ? 7 : 5);
    expect(
      rows
        .filter((r) => r.provider === "webhook_out")
        .every((r) => !r.values.events.endsWith("_message.create") || r.kind === "publicOut"),
    ).toBe(true);
    expect(rows.find((r) => r.kind === "handoff")?.values.events).toBe(`${id}_handoff.approve`);
    expect(rows.find((r) => r.kind === "manual")?.values.events).toBe(`${id}_outbound.approve`);
  }
});
it("explicit publisher models may configure native ingress; absent permissions/model/provider fail closed", () => {
  const r = messagingRecipes("discord_connector").find((x) => x.kind === "inbox")!;
  installMock(r, true);
  expect(recipeAllowed(r, world.models as Map<string, ModelInfo>, provider("webhook_in"))).toBe(
    true,
  );
  expect(
    recipeAllowed(r, world.models as Map<string, ModelInfo>, {
      ...provider("webhook_in"),
      enabled: false,
    }),
  ).toBe(false);
  installMock(r, true, false);
  expect(recipeAllowed(r, world.models as Map<string, ModelInfo>, provider("webhook_in"))).toBe(
    false,
  );
  world.models.delete(r.model);
  expect(recipeAllowed(r, world.models as Map<string, ModelInfo>, provider("webhook_in"))).toBe(
    false,
  );
});
it("requires explicit per-field approval and never a broad class override", () => {
  const r = messagingRecipes("discord_connector").find((x) => x.kind === "publicOut")!;
  expect(recipeFieldPolicy(r, false)).toEqual({});
  expect(recipeFieldPolicy(r, true)).toEqual({
    "discord_connector_public_message.sender_name": "allow",
    "discord_connector_public_message.content": "allow",
  });
});
it("hides only the product setup guide when the instance disables product documents", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  dispose = async () => {
    await act(async () => root.unmount());
    host.remove();
  };
  const app = { id: "connectors", name: "Connectors" } as App;
  await act(async () =>
    root.render(
      <MessagingSetup
        app={app}
        extension="discord_connector"
        providers={[]}
        isAdmin={false}
        onRecipe={() => {}}
      />,
    ),
  );
  const labels = () => [...host.querySelectorAll("a")].map((a) => a.textContent);
  expect(labels()).toContain("Bridge setup guide");
  expect(labels()).toContain("Provider documentation");
  await act(async () => setProductDocsHidden(true));
  expect(labels()).not.toContain("Bridge setup guide");
  expect(labels()).toContain("Provider documentation");
  await act(async () => setProductDocsHidden(false));
  expect(labels()).toContain("Bridge setup guide");
});

it("opens the native wizard with fixed event and no automatic save or connect", async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  const r = messagingRecipes("discord_connector").find((x) => x.kind === "publicOut")!;
  installMock(r);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  dispose = async () => {
    await act(async () => root.unmount());
    host.remove();
  };
  await act(async () =>
    root.render(
      <Wizard
        providers={[provider("webhook_out")]}
        recipe={r}
        initial="webhook_out"
        isAdmin={false}
        onClose={() => {}}
        onDone={() => {}}
      />,
    ),
  );
  const inputs = [...document.querySelectorAll<HTMLInputElement>("[role=dialog] input")];
  const event = inputs.find((x) => x.value === "discord_connector_public_message.create");
  expect(event?.readOnly).toBe(true);
  expect(world.run).not.toHaveBeenCalled();
  const next = [...document.querySelectorAll<HTMLButtonElement>("[role=dialog] button")].find(
    (x) => x.textContent === "Next",
  );
  expect(next?.disabled).toBe(true);
});
