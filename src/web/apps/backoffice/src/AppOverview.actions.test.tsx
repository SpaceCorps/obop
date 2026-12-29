// @vitest-environment jsdom
// The main button of the shop's and the till's overview (U015): a new listing, not a new payment;
// the register, not a blank sale form. Their lists offer no generic New either.
import { Suspense, act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { markActionOnly, type ModuleMeta } from "./api.ts";
import { AppOverview } from "./AppOverview.tsx";
import type { App } from "./Chrome.tsx";
import { DataProvider } from "./data.tsx";
import { useAppPages, type AppCtx } from "./extensions.ts";
import "./registrations.ts";
import { OVERVIEW, type Route } from "./route.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const model = (name: string, more: object = {}) => ({
  name,
  description: "",
  can_create: true,
  can_bulk_create: true,
  can_update: true,
  can_delete: true,
  ui: { menu: "main" },
  fields: [{ name: "total", kind: "money", class: "none", description: "" }],
  actions: [],
  ...more,
});
const state = { name: "state", kind: "select", options: ["open", "done"], class: "none" };

const moduleOf = (id: string, names: string[]) =>
  ({
    id,
    name: id,
    models: names.map((n) =>
      model(n, { fields: [state, { name: "total", kind: "money", class: "none" }] }),
    ),
  }) as unknown as ModuleMeta;

let container: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  location.hash = "";
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json({ value: { rows: [], total: 0, groups: [] }, denied: [] })),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

// As the shell draws it: an app's own page, else the generated overview.
function Page({ ctx }: { ctx: AppCtx }) {
  const ext = useAppPages(ctx);
  return (
    <Suspense fallback="loading">
      {ext.page ?? <AppOverview app={ctx.app} route={ctx.route} go={ctx.go} />}
    </Suspense>
  );
}

async function overview(module: ModuleMeta): Promise<string[]> {
  markActionOnly([module]);
  const app: App = { id: module.id, name: module.name, color: "#000000", module };
  const route: Route = {
    app: module.id,
    model: OVERVIEW,
    view: "",
    id: "",
    tab: "",
    st: "",
    page: "",
    section: "",
    full: "",
    field: "",
    week: "",
  };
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
        <Page ctx={{ app, route, go: () => {}, token: "t", email: "ann", ready: true }} />
      </DataProvider>,
    ),
  );
  await vi.waitFor(() => expect(container.querySelector(".ov-actions")).not.toBeNull(), {
    timeout: 15_000,
  });
  return [...container.querySelectorAll(".ov-actions button")].map((b) => b.textContent ?? "");
}

describe("the main button of an overview", () => {
  it("of the shop makes a listing, never a payment", async () => {
    const shop = moduleOf("ecommerce", [
      "ecommerce_order",
      "ecommerce_payment",
      "ecommerce_listing",
    ]);
    expect(await overview(shop)).toEqual(["New listing"]);
    const payment = shop.models.find((m) => m.name === "ecommerce_payment")!;
    expect(payment.can_create).toBe(false);
  });

  it("of Events makes an event, not a guest of one", async () => {
    const move = (id: string) => ({
      id,
      description: "",
      needs_approval: false,
      field: "state",
      from: "open",
      to: "done",
    });
    const eventRef = { name: "event_id", kind: "ref", to: "events_event", class: "none" };
    const events = {
      id: "events",
      name: "events",
      models: [
        model("events_event", { fields: [state], actions: [move("events_event.mark_done")] }),
        model("events_attendee", {
          fields: [state, eventRef],
          actions: [move("events_attendee.check_in")],
          guard: { children_of: "event_id" },
        }),
      ],
    } as unknown as ModuleMeta;
    expect(await overview(events)).toEqual(["New event"]);
  });

  it("of the till opens the register, and a sale has no blank form", async () => {
    const pos = moduleOf("pos", [
      "pos_session",
      "pos_order",
      "pos_order_line",
      "pos_payment",
      "pos_config",
    ]);
    expect(await overview(pos)).toEqual(["Open the register"]);
    await act(async () =>
      container.querySelector<HTMLButtonElement>(".ov-actions button")!.click(),
    );
    expect(location.hash).toBe("#/pos/register");
    expect(pos.models.find((m) => m.name === "pos_order")!.can_create).toBe(false);
  });
});
