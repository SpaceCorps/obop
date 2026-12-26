// @vitest-environment jsdom
// The shop settings page mounted with a fake `fetch` that keeps the settings like the server does:
// only what was changed is written, the rest of the settings stays, a value the server would not
// use is refused on the page, and someone who may not change settings cannot.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { App } from "../../Chrome.tsx";
import type { ModuleMeta } from "../../api.ts";
import { DataProvider } from "../../data.tsx";
import { ShopSettings } from "./ShopSettings.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let said: string[];
/** The stored instance settings. */
let settings: Record<string, unknown>;
let writes: Record<string, unknown>[];
let stripeConnected: boolean;

const answer = (value: unknown, status = 200) =>
  new Response(JSON.stringify(status === 200 ? { value, denied: [] } : { error: value }), {
    status,
    headers: { "content-type": "application/json" },
  });

function serve(command: string, body: Record<string, unknown>): Response {
  switch (command) {
    case "setting.get":
      return answer({ id: "instance", value: JSON.stringify(settings) });
    case "setting.update":
      settings = JSON.parse(String(body.value));
      writes.push(settings);
      return answer({ id: "instance" });
    case "connection.search":
      return answer({ rows: [], total: stripeConnected ? 1 : 0 });
    default:
      return answer("not found", 404);
  }
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  said = [];
  writes = [];
  stripeConnected = false;
  settings = {
    theme: { accent: "#112233" },
    site: { title: "Nordic Tea", payment_methods: "manual,fake", noindex: true },
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const command = String(url).replace(/\?.*$/, "").replace("/api/", "").replace("/", ".");
      return serve(command, init?.body ? JSON.parse(String(init.body)) : {});
    }),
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

const tick = (ms = 20) => act(async () => void (await new Promise((r) => setTimeout(r, ms))));
async function until<R>(what: string, f: () => R | null | undefined | false): Promise<R> {
  for (let i = 0; i < 200; i++) {
    const r = f();
    if (r) return r;
    await tick();
  }
  throw new Error(`${what} did not come: ${document.body.textContent}`);
}
const input = (label: string) =>
  [...document.querySelectorAll<HTMLInputElement>("input, textarea")].find((i) =>
    [...(i.labels ?? [])].some((l) => l.textContent?.startsWith(label)),
  );
const save = () =>
  [...document.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Save");

/** Type `value` into the field labelled `label`, the way React sees typing. */
async function type(label: string, value: string) {
  const field = await until(label, () => input(label));
  const proto = field instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
  await act(async () => {
    Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
async function click(el: HTMLElement) {
  await act(async () => el.click());
  await tick();
}

const shop: ModuleMeta = {
  id: "ecommerce",
  name: "eCommerce",
  models: [
    {
      name: "ecommerce_listing",
      description: "",
      can_create: true,
      can_update: true,
      can_delete: true,
      actions: [],
      fields: [],
    },
  ],
};

async function open(admin: boolean, modules: ModuleMeta[] = [shop]) {
  await act(async () => {
    root.render(
      <DataProvider
        token="t"
        modules={modules}
        apps={admin ? [{ id: "customize" } as unknown as App] : []}
        notify={(m) => void said.push(String(m))}
        confirm={async () => true}
        linkFor={() => null}
      >
        <ShopSettings />
      </DataProvider>,
    );
  });
  await until("the form", () => input("Site name"));
}

describe("the shop settings", () => {
  it("writes only what was changed and keeps the other settings", async () => {
    await open(true);
    expect(input("Site name")!.value).toBe("Nordic Tea");
    expect(save()!.disabled).toBe(true);
    await type("Footer text", "  Tea from the north.  ");
    await type("Default country", "se");
    await type("Days an unpaid order is held", "3");
    await type("Terms and conditions", "/terms");
    await click(save()!);
    await until("the save", () => said.includes("Settings saved"));
    expect(writes).toEqual([
      {
        theme: { accent: "#112233" },
        site: {
          title: "Nordic Tea",
          payment_methods: "manual,fake",
          noindex: true,
          footer_text: "Tea from the north.",
          default_country: "SE",
          payment_hold_days: 3,
          terms_url: "/terms",
        },
      },
    ]);
  });

  it("offers card payment only with a connected Stripe connection", async () => {
    await open(true);
    const card = () => input("Card (Stripe)")!;
    await until("the hint", () => document.body.textContent?.includes("Connect Stripe"));
    expect(card().disabled).toBe(true);
    act(() => root.unmount());
    stripeConnected = true;
    root = createRoot(container);
    await open(true);
    await until("the card", () => card() && !card().disabled);
    await click(card());
    await click(save()!);
    await until("the save", () => said.includes("Settings saved"));
    // A method this page does not show, such as the demo's, stays.
    expect((settings.site as Record<string, unknown>).payment_methods).toBe("manual,fake,stripe");
  });

  it("refuses on the page what the server would silently drop", async () => {
    await open(true);
    await type("Terms and conditions", "example.com/terms");
    expect(document.body.textContent).toContain("starts with https://");
    expect(save()!.disabled).toBe(true);
    await type("Terms and conditions", "https://example.com/terms");
    await type("Shop currency", "Euro");
    expect(document.body.textContent).toContain("three-letter currency code");
    expect(save()!.disabled).toBe(true);
    await type("Shop currency", "sek");
    await type("Days an unpaid order is held", "90");
    expect(save()!.disabled).toBe(true);
    await type("Days an unpaid order is held", "14");
    await click(input("Bank transfer or invoice")!);
    expect(save()!.disabled).toBe(false);
    expect(writes).toEqual([]);
  });

  it("is read only for someone who may not change settings", async () => {
    await open(false);
    expect(input("Site name")!.disabled).toBe(true);
    expect(save()).toBeUndefined();
    expect(document.body.textContent).toContain("An administrator can change these settings.");
  });

  it("shows a website without a shop only its own part", async () => {
    await open(true, []);
    expect(document.querySelector("h1")!.textContent).toBe("Site settings");
    expect(input("Footer text")).toBeDefined();
    expect(input("Shop currency")).toBeUndefined();
  });
});
