// @vitest-environment jsdom
// What a person who does not look at the page is told after each step of the sign-up app, and where the
// focus is then (AA22). The app is mounted for real over a small control plane; a browser walks the same
// way with the keyboard in `web/packages/e2e/tests/signup-steps.spec.ts`.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { App } from "./App.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type Row = Record<string, unknown> & { id: string; name: string };
const row = (over: Partial<Row>): Row => ({
  id: "i1",
  name: "Acme",
  slug: "acme",
  status: "running",
  url: "https://acme.fake.test",
  error: "",
  phase: "",
  plan: "solo",
  autonomy: 2,
  paid_until: 0,
  ai: false,
  billing: false,
  ...over,
});
const PLAN = {
  id: "solo",
  name: "Solo",
  price_eur: 19,
  currency: "EUR",
  instances: 1,
  ai_cap_usd: 4,
  approx_tokens: 1_000_000,
  models: ["claude-haiku-5-5"],
  rpm: 20,
};

let rows: Row[];
/** The list gets no answer. */
let lost: boolean;
/** What the creation of an instance and the deletion of one are refused with. */
let refused: string;
let container: HTMLDivElement;
let root: Root;
/** Everything the live region of the page said, in order. */
let heard: string[];
let ear: MutationObserver;

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" },
  });

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sessionStorage.clear();
  history.replaceState(null, "", "/");
  rows = [];
  lost = false;
  refused = "";
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url);
      const method = init?.method ?? "GET";
      if (path === "/api/platform/plans") return json({ plans: [PLAN], billing: false });
      if (path === "/api/platform/me") return json({ email: "ada@example.test", password: true });
      if (path === "/api/platform/signup") return json({ token: "fresh" });
      if (path === "/api/platform/instances" && method === "GET") {
        if (lost) throw new TypeError("Failed to fetch");
        return json({ instances: rows });
      }
      if (refused) return json({ error: refused }, 400);
      if (path === "/api/platform/instances") {
        const { name } = JSON.parse(String(init!.body)) as { name: string };
        const made = row({ id: "i9", name, status: "provisioning", phase: "Queued", url: "" });
        rows = [...rows, made];
        return json({ ...made, checkout_url: null });
      }
      if (path.endsWith("/delete")) {
        rows = rows.map((r) => ({ ...r, status: "deleting", phase: "Queued" }));
        return json(rows[0]);
      }
      return json({}, 404);
    }),
  );
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"],
  });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  heard = [];
  ear = new MutationObserver(() => {
    const said = container.querySelector('main > [role="status"].sr-only')?.textContent ?? "";
    if (said) heard.push(said);
  });
});

afterEach(async () => {
  ear.disconnect();
  await act(async () => root.unmount());
  container.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const wait = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
/** The app, with the session of a person who is signed in unless `signedIn` is false. */
async function mount(signedIn = true) {
  if (signedIn) sessionStorage.setItem("obop-platform-token", "session");
  await act(async () => {
    root.render(<App />);
  });
  await wait(1);
  listen();
}
/** Hear the region that is there now (the sign-in page and the list have one each). */
function listen() {
  ear.disconnect();
  const region = container.querySelector('main > [role="status"].sr-only');
  if (region) ear.observe(region, { childList: true, subtree: true, characterData: true });
}
const text = () => container.textContent ?? "";
const field = (name: string) => container.querySelector<HTMLInputElement>(`input[name="${name}"]`)!;
const type = (input: HTMLInputElement, value: string) =>
  act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
const button = (name: string) =>
  [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => (b.textContent ?? "").trim() === name,
  )!;
const press = async (name: string) => {
  await act(async () => {
    button(name).focus();
    button(name).click();
  });
  await wait(1);
};
/** The name of a control as a screen reader says it. */
const nameOf = (el: Element) =>
  (el.getAttribute("aria-labelledby") ?? "")
    .split(" ")
    .map((id) => document.getElementById(id)?.textContent ?? "")
    .join(" ")
    .trim() || el.textContent;
const focused = () => document.activeElement?.textContent;

describe("the focus after each step", () => {
  it("starts at the title for a person who just signed up, and is left alone on a reload", async () => {
    await mount(false);
    await type(field("email"), "ada@example.test");
    await type(field("password"), "correct horse battery");
    await type(field("confirm"), "correct horse battery");
    await press("Create account");
    expect(focused()).toBe("Your instances");
    await act(async () => root.unmount());
    root = createRoot(container);
    await mount();
    expect(document.activeElement).toBe(document.body);
  });

  it("is in the first field of the other form when the person changes it", async () => {
    await mount(false);
    await press("I already have an account");
    expect(document.activeElement).toBe(field("email"));
  });

  it("goes to the instance that was made, to the one that is deleted, and to the title when it is gone", async () => {
    await mount();
    await type(field("name"), "Acme Trading");
    await press("Create");
    expect(document.activeElement?.tagName).toBe("H3");
    expect(focused()).toBe("Acme Trading");
    rows = [row({ id: "i9", name: "Acme Trading" })];
    await wait(2100);
    // It is still there while the instance comes up: nothing moves the person.
    expect(focused()).toBe("Acme Trading");
    await press("Delete");
    await press("Delete instance");
    await wait(400);
    expect(focused()).toBe("Acme Trading");
    rows = [];
    await wait(2100);
    expect(focused()).toBe("Your instances");
  });

  it("stays with a person who went on to something else while the list changed", async () => {
    rows = [row({}), row({ id: "i2", name: "Beta" })];
    await mount();
    await press("Delete");
    await press("Delete instance");
    await act(async () => field("name").focus());
    rows = [row({ id: "i2", name: "Beta" })];
    await wait(2100);
    expect(document.activeElement).toBe(field("name"));
  });
});

describe("what is said without the focus moving", () => {
  it("is each new step of a set-up once, with the name, and never a clock", async () => {
    const at = (phase: string) => {
      rows = [row({ status: "provisioning", phase, url: "" })];
    };
    at("Creating the database");
    await mount();
    // The clock ticks and the page asks again: nothing new, so nothing is said.
    await wait(5000);
    expect(text()).toContain("Creating the database · 0m 05s elapsed.");
    expect(heard).toEqual([]);
    // The phase that takes longest comes with a clock of its own, another one each time.
    for (const seconds of ["0m 00s", "0m 10s", "0m 20s"]) {
      at(`Building and starting the service (${seconds})`);
      await wait(4100);
    }
    rows = [row({})];
    await wait(4100);
    expect(heard).toEqual(["Acme: Building and starting the service", "Acme: Running"]);
    // Nothing else on the page is a live region that holds the clock.
    for (const live of container.querySelectorAll("[role=status], [aria-live]"))
      expect(live.textContent).not.toMatch(/\d+m \d\ds/);
  });

  it("is that an instance is deleted, when its row has gone", async () => {
    rows = [row({})];
    await mount();
    await press("Delete");
    await press("Delete instance");
    rows = [];
    await wait(2100);
    expect(heard).toEqual(["Acme: Deleting", "Acme is deleted."]);
  });

  it("is why a form was not sent, each time it is tried", async () => {
    await mount(false);
    await type(field("email"), "ada@example.test");
    await type(field("password"), "correct horse battery");
    await type(field("confirm"), "correct horse batterx");
    await press("Create account");
    await press("Create account");
    expect(heard).toEqual(["The passwords do not match.", "The passwords do not match."]);
    expect(document.activeElement).toBe(field("confirm"));
    await type(field("confirm"), "correct horse battery");
    await press("Create account");
    listen();
    heard.length = 0;
    await type(field("name"), "a");
    await press("Create");
    expect(heard).toEqual(["The name must be 3 to 30 letters, digits or hyphens"]);
    expect(document.activeElement).toBe(field("name"));
  });
});

describe("where the person is on the page", () => {
  it("the buttons of an instance say which one they are for", async () => {
    rows = [
      row({ billing: true }),
      row({ id: "i2", name: "Beta", status: "suspended", billing: true }),
    ];
    await mount();
    const names = [...container.querySelectorAll("li[data-instance] button")].map(nameOf);
    expect(names).toEqual(["Billing Acme", "Delete Acme", "Invoices Beta", "Delete Beta"]);
  });

  it("a set-up shows one clock, and one that is right after the page was opened again", async () => {
    rows = [
      row({
        status: "provisioning",
        phase: "Building and starting the service (4m 05s)",
        url: "",
      }),
    ];
    await mount();
    expect(text()).toContain(
      "Building and starting the service · 4m 05s elapsed. A first build takes a few minutes.",
    );
    expect(text().match(/\dm \d\ds/g)).toHaveLength(1);
  });

  it("a set-up says which step is the current one", async () => {
    rows = [row({ status: "provisioning", phase: "Creating the service", url: "" })];
    await mount();
    const steps = container.querySelector("ol.steps-live")!;
    expect(steps.getAttribute("aria-label")).toBe("Setting up");
    expect(steps.querySelectorAll("[aria-current]")).toHaveLength(1);
    expect(steps.querySelector("[aria-current=step]")!.textContent).toBe("Service");
  });

  it("an error of the form is in the form, above its button; one of the list is above the list", async () => {
    rows = [row({})];
    await mount();
    refused = "the server is busy, try again";
    await type(field("name"), "Beta Trading");
    await press("Create");
    const form = container.querySelector("form.create")!;
    const alert = form.querySelector('[role="alert"]')!;
    expect(alert.compareDocumentPosition(button("Create"))).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    await press("Delete");
    await press("Delete instance");
    const list = container.querySelector("ul.instances")!;
    const above = container.querySelector('main > [role="alert"]')!;
    expect(above.compareDocumentPosition(list)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  });

  it("does not say that there are no instances before the list has come, and asks until it has", async () => {
    lost = true;
    await mount();
    expect(text()).toContain("Your instances");
    expect(text()).not.toContain("You have no instances yet.");
    lost = false;
    await wait(2100);
    expect(text()).toContain("You have no instances yet.");
  });
});

describe("the return from Stripe", () => {
  const back = async (came: string, over: Partial<Row>) => {
    history.replaceState(null, "", `/?checkout=${came}&instance=i1`);
    rows = [row({ url: "", ...over })];
    await mount();
  };
  const WAITS = "Thank you. Your instance is set up as soon as the payment is confirmed.";

  it("says that the payment came only when the instance is started with it", async () => {
    await back("success", { status: "awaiting_payment" });
    expect(text()).toContain(WAITS);
    expect(text()).toContain("The instance is created when the payment goes through.");
    expect(text()).not.toContain("Payment received");
    expect(focused()).toBe("Your instances");
    rows = [row({ status: "provisioning", phase: "Queued", url: "" })];
    await wait(2100);
    expect(text()).toContain("Payment received. Your instance is being set up.");
    expect(text()).not.toContain(WAITS);
    rows = [row({})];
    await wait(2100);
    expect(text()).toContain("Payment received.");
    expect(text()).not.toContain("is being set up");
  });

  it("does not say that an instance is set up when its set-up failed", async () => {
    await back("success", { status: "failed", error: "Setup failed. Delete this instance." });
    expect(text()).not.toContain("Payment received");
    expect(text()).toContain("Setup failed. Delete this instance.");
  });

  it("says that nothing was charged to a person who went back, and does not wait for a payment", async () => {
    await back("cancelled", { status: "awaiting_payment" });
    expect(text()).toContain("Payment was cancelled. Nothing was charged.");
    expect(text()).not.toContain(WAITS);
    rows = [];
    await wait(4100);
    expect(text()).toContain("Waiting for payment");
  });
});
