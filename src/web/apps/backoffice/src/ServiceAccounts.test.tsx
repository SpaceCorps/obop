// @vitest-environment jsdom
// The service accounts section of Customize > Security (D102), mounted for real with a fake
// `fetch` that answers the commands like the server. The tests drive it the way an administrator
// does and read the requests, the page and the browser's state afterwards.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { ServiceAccountsSection } from "./ServiceAccounts.tsx";
import type { Notify } from "./SecurityAccount.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const KEY = `obop_svc_${"k".repeat(64)}`;
const NOW = 1731600000;

type Call = { path: string; auth: string; body: Record<string, unknown> };
let container: HTMLDivElement;
let root: Root;
let notify: ReturnType<typeof vi.fn<Notify>>;
let calls: Call[];
let keys: Array<Record<string, unknown>>;
let refuse: string | null;

const account = (over: Record<string, unknown> = {}) => ({
  id: "report",
  description: "The nightly report",
  groups: "reports.read",
  disabled: false,
  retired: false,
  per_minute: 600,
  bulk_per_minute: 12,
  uploads_per_10_minutes: 40,
  live_keys: keys.filter((k) => k.status === "live").length,
  last_used_at: null,
  ...over,
});

const ok = (value: unknown) =>
  new Response(JSON.stringify({ value, denied: [] }), {
    status: 200,
    headers: { "content-type": "application/json" },
  });

function fakeServer() {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url).split("?")[0]!;
      const auth = (init?.headers as Record<string, string> | undefined)?.authorization ?? "";
      const body = init?.body ? JSON.parse(String(init.body)) : {};
      calls.push({ path, auth, body });
      if (path === "/api/auth/groups")
        return new Response(
          JSON.stringify({ groups: ["platform.admin", "reports.read", "sales.user", "hr.admin"] }),
          { status: 200, headers: { "content-type": "application/json" } },
        );
      if (refuse && path !== "/api/service_account/list" && path !== "/api/service_key/list")
        return new Response(JSON.stringify({ error: refuse }), { status: 400 });
      if (path === "/api/service_account/list") return ok([account()]);
      if (path === "/api/service_key/list") return ok(keys);
      if (path === "/api/service_key/issue") {
        keys = [
          ...keys,
          {
            id: "0a1b2c3d4e5f",
            account: "report",
            label: String(body.label),
            contracts: "",
            imported: false,
            expires_at: NOW + 90 * 86_400,
            days_left: 90,
            status: "live",
            expiring_soon: false,
            last_used_at: null,
          },
        ];
        return ok({ ...keys[keys.length - 1], key: KEY });
      }
      if (path === "/api/service_key/revoke") {
        keys = keys.map((k) => (k.id === body.id ? { ...k, status: "revoked" } : k));
        return ok({});
      }
      return new Response("{}", { status: 404 });
    }),
  );
}

const settle = () =>
  act(async () => {
    await new Promise((done) => setTimeout(done, 0));
  });
const text = () => container.textContent ?? "";
const button = (name: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => (b.textContent ?? "").trim() === name || b.getAttribute("aria-label") === name,
  );
const click = async (el: Element | null | undefined) => {
  await act(async () => {
    (el as HTMLElement).click();
  });
  await settle();
};
const type = (input: HTMLInputElement, value: string) =>
  act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
const input = (label: string) => {
  const l = [...container.querySelectorAll<HTMLLabelElement>("label")].find((x) =>
    (x.textContent ?? "").startsWith(label),
  )!;
  return (l.control ?? l.querySelector("input")) as HTMLInputElement;
};

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  localStorage.clear();
  sessionStorage.clear();
  notify = vi.fn<Notify>();
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText: vi.fn(async () => {}) },
    configurable: true,
  });
  calls = [];
  refuse = null;
  keys = [];
  fakeServer();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () => {
    root.render(<ServiceAccountsSection token="session-token" notify={notify} />);
  });
  await settle();
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the service accounts section", () => {
  it("lists the accounts with their groups and status, as the signed-in administrator", async () => {
    const row = container.querySelector("tbody tr")!;
    expect(row.textContent).toContain("report");
    expect(row.textContent).toContain("The nightly report");
    expect(row.textContent).toContain("reports.read");
    expect(row.textContent).toContain("Active");
    expect(calls[0]!.auth).toBe("Bearer session-token");
    expect(container.querySelector("caption")?.textContent).toBe("Service accounts");
  });

  it("shows a key once, and keeps it out of the notice, the storage and the next listing", async () => {
    await click(button("Keys"));
    expect(text()).toContain("No keys.");
    await type(input("Label"), "nightly job");
    await click(button("Make a key"));
    const shown = container.querySelector<HTMLInputElement>('[data-testid="service-key"]')!;
    expect(shown.value).toBe(KEY);
    // The days are asked for, and the request carries them.
    const issued = calls.find((c) => c.path === "/api/service_key/issue")!;
    expect(issued.body).toMatchObject({ account: "report", label: "nightly job", days: "90" });
    // Not in a notification, not in the browser's storage.
    expect(JSON.stringify(notify.mock.calls)).not.toContain(KEY);
    expect(JSON.stringify({ ...localStorage })).not.toContain(KEY);
    expect(JSON.stringify({ ...sessionStorage })).not.toContain(KEY);
    // Done puts it away, and the list that follows never has it.
    await click(button("Done"));
    expect(container.querySelector('[data-testid="service-key"]')).toBeNull();
    expect(text()).not.toContain(KEY);
    expect(text()).toContain("nightly job");
  });

  it("offers no third key while two work, and revokes one", async () => {
    keys = ["a", "b"].map((id) => ({
      id: id.repeat(12),
      account: "report",
      label: `key ${id}`,
      contracts: "",
      imported: false,
      expires_at: NOW + 20 * 86_400,
      days_left: 20,
      status: "live",
      expiring_soon: false,
      last_used_at: null,
    }));
    await click(button("Keys"));
    expect(text()).toContain("Two keys work already.");
    expect(button("Make a key")!.disabled).toBe(true);
    await click(button("Revoke key a"));
    expect(calls.some((c) => c.path === "/api/service_key/revoke")).toBe(true);
    expect(text()).toContain("Revoked");
    expect(notify).toHaveBeenCalledWith("Key key a revoked.");
  });

  it("says when a key is about to end", async () => {
    keys = [
      {
        id: "c".repeat(12),
        account: "report",
        label: "soon",
        contracts: "reports@1",
        imported: true,
        expires_at: NOW + 5 * 86_400,
        days_left: 5,
        status: "live",
        expiring_soon: true,
        last_used_at: NOW,
      },
    ];
    await click(button("Keys"));
    expect(text()).toContain("Ends in 5 days");
    expect(text()).toContain("reports@1");
    expect(text()).toContain("imported");
  });

  it("does not offer the groups of the platform or one named admin to a service", async () => {
    await click(button("New service account"));
    const offered = [...document.querySelectorAll<HTMLLabelElement>(".group-list label")].map(
      (l) => l.textContent,
    );
    expect(offered).toEqual(["reports.read", "sales.user"]);
  });

  it("marks a name that does not fit or is taken at its field, and sends nothing (U034)", async () => {
    await click(button("New service account"));
    const dialog = document.querySelector<HTMLElement>('[role="dialog"]')!;
    const said = () => dialog.textContent ?? "";
    const inDialog = (label: string) =>
      [...dialog.querySelectorAll("button")].find((b) => b.textContent?.trim() === label);
    const name = dialog.querySelector<HTMLInputElement>("input")!;
    await type(name, "Lager Süd");
    await click(inDialog("Create service account"));
    expect(calls.some((c) => c.path === "/api/service_account/add")).toBe(false);
    expect(name.getAttribute("aria-invalid")).toBe("true");
    expect(document.activeElement).toBe(name);
    expect(said()).toContain(
      "Use up to 48 lower case letters, digits and . _ -, and start with a letter or a digit.",
    );
    await click(inDialog("Use “lager-sud”"));
    expect(name.value).toBe("lager-sud");
    expect(name.getAttribute("aria-invalid")).toBeNull();
    await type(name, "Report");
    await click(inDialog("Create service account"));
    expect(calls.some((c) => c.path === "/api/service_account/add")).toBe(false);
    expect(said()).toContain("There is already a service account with this name.");
  });

  it("shows the refusal of the server in the dialog and does not close it", async () => {
    refuse = "hr.admin is an administrative group";
    await click(button("Keys"));
    await type(input("Label"), "x");
    await click(button("Make a key"));
    expect(text()).toContain("hr.admin is an administrative group");
    expect(container.querySelector('[data-testid="service-key"]')).toBeNull();
  });
});
