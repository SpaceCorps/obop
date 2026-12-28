// extensions.ts and the registrations that moved out of RecordPanel, App and ModelPage (F3).
import { describe, expect, it } from "vite-plus/test";
import type { App } from "./Chrome.tsx";
import {
  appHomeOf,
  appPages,
  modelPageOf,
  recordExtensionOf,
  registerRecordExtension,
  withoutOverridden,
} from "./extensions.ts";
import type { Command, ModelMeta } from "./api.ts";
import type { Route } from "./route.ts";
import { runnableOn } from "./views/bulkActions.ts";
import "./registrations.ts";

const app = (id: string, models: string[]): App => ({
  id,
  name: id,
  color: "",
  module: {
    id,
    name: id,
    models: models.map((name) => ({
      name,
      description: "",
      can_create: false,
      can_update: false,
      can_delete: false,
      fields: [],
      actions: [],
    })),
  },
});

describe("registrations", () => {
  it("are loaded from src/registrations", () => {
    expect(recordExtensionOf("sign_request").actions).toHaveLength(2);
    expect(recordExtensionOf("sign_request").panels).toHaveLength(2);
    expect(modelPageOf("documents_document")).toBeTypeOf("function");
    // Every app's registration file adds to this; the test names some, not all of them.
    expect(Object.keys(appPages)).toEqual(
      expect.arrayContaining(["connectors", "dashboards", "documents"]),
    );
  });
  it("a model without one gets empty lists", () => {
    expect(recordExtensionOf("no_such_model")).toEqual({
      actions: [],
      panels: [],
      sections: [],
      overrides: [],
      oneAtATime: [],
      confirmSave: [],
    });
    expect(modelPageOf("no_such_model")).toBeUndefined();
  });
  it("merges registrations for one model in order", () => {
    const A = () => null;
    const B = () => null;
    registerRecordExtension("test_model", { sections: [A] });
    registerRecordExtension("test_model", { sections: [B], actions: [A] });
    expect(recordExtensionOf("test_model").sections).toEqual([A, B]);
    expect(recordExtensionOf("test_model").actions).toEqual([A]);
  });
  it("keeps an action whose screen does more off the ticked records of a list", () => {
    const models = ["field_service_job", "manufacturing_order", "purchase_order"];
    expect(models.flatMap((m) => recordExtensionOf(m).oneAtATime)).toEqual([
      "field_service_job.sign",
      "manufacturing_order.finish",
      "purchase_order.receive",
    ]);
    const state = { name: "state", kind: "select", options: ["confirmed", "received"] };
    const po = {
      name: "purchase_order",
      fields: [state],
      actions: ["receive", "print"].map((a) => ({ id: `purchase_order.${a}`, field: "state" })),
    } as unknown as ModelMeta;
    const row = { id: "p1", state: "confirmed" };
    expect(runnableOn(po, row).map((a) => a.id)).toEqual(["purchase_order.print"]);
  });
  it("an action an extension draws itself is left out of the next actions", () => {
    const cmd = (id: string): Command => ({ id, description: "", needs_approval: false });
    const [receive, cancel, send] = [cmd("po.receive"), cmd("po.cancel"), cmd("po.send")];
    const next = { primary: receive, secondary: [send], danger: [cancel] };
    expect(withoutOverridden(next, [])).toBe(next);
    expect(withoutOverridden(next, ["po.receive", "po.cancel"])).toEqual({
      secondary: [send],
      danger: [],
    });
  });
  it("Dashboards opens on its overview only when it has dashboards", () => {
    expect(appHomeOf(app("dashboards", ["dashboards_dashboard"]))).toBe("#/dashboards/board");
    expect(appHomeOf(app("dashboards", ["dashboards_widget"]))).toBeUndefined();
    expect(appHomeOf(app("crm", ["lead"]))).toBeUndefined();
  });
  it("an app's own overview page says so, so the sidebar marks Overview", () => {
    const ctx = (appId: string, models: string[], model: string) => ({
      app: app(appId, models),
      route: { app: appId, model, view: "", id: "", tab: "", st: "", page: "" } as Route,
      go: () => {},
      token: "",
      email: "",
      ready: true,
    });
    const journals = ["accounting_journal", "accounting_move"];
    const home = appPages.accounting.use(ctx("accounting", journals, "overview"));
    expect(home.page).toBeTruthy();
    expect(home.overview).toBe(true);
    expect(appPages.accounting.use(ctx("accounting", journals, "accounting_move")).overview).toBe(
      undefined,
    );
    expect(appPages.inventory.use(ctx("inventory", ["inventory_item"], "overview")).overview).toBe(
      true,
    );
    // The launcher opens Inventory at its own address: the warehouse home, not the generic one.
    const stock = ["inventory_item", "inventory_move"];
    expect(appPages.inventory.use(ctx("inventory", stock, "")).page).toBeTruthy();
    expect(appPages.inventory.use(ctx("inventory", stock, "inventory_move")).page).toBe(undefined);
  });
});
