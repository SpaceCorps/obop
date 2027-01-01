// @vitest-environment jsdom
// The free trial (OR-53) in the sign-up app, mounted for real against a fake control plane: what
// a stranger is told before the account exists, what the form offers when there is no payment
// provider (the trial and nothing else), what it offers beside plans, what a trial in the list
// says about its end, and that the sentences of a refused trial are read in the person's language.
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, type Lang } from "@obop/ui";
import { App } from "./App.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const TOKEN_KEY = "obop-platform-token";
const here = dirname(fileURLToPath(import.meta.url));
const read = (lang: Lang): Record<string, string> =>
  JSON.parse(readFileSync(resolve(here, "../locales", lang, "messages.json"), "utf8"));

const PLAN = (id: string, name: string, price: number, cap: number) => ({
  id,
  name,
  price_eur: price,
  currency: "EUR",
  instances: 1,
  ai_cap_usd: cap,
  approx_tokens: 1_000_000,
  models: ["claude-haiku-5-5"],
  rpm: 20,
});
const PLANS = [PLAN("solo", "Solo", 19, 4), PLAN("team", "Team", 49, 12)];

/** The plans reply of a control plane: no Stripe and a 14-day trial, unless a test says otherwise. */
type Reply = {
  billing: boolean;
  plans_open: boolean;
  trial: { days: number; open: boolean } | null;
};
const NO_STRIPE: Reply = { billing: false, plans_open: false, trial: { days: 14, open: true } };

const ENDS = Date.UTC(2027, 0, 9, 12, 0, 0) / 1000;
const trialRow = (over: Record<string, unknown> = {}) => ({
  id: "t1",
  name: "Tryout",
  slug: "tryout",
  status: "running",
  url: "https://obop-tryout.fake.test",
  error: "",
  phase: "",
  plan: "trial",
  autonomy: 2,
  paid_until: 0,
  trial_ends_at: ENDS,
  ai: false,
  billing: false,
  ...over,
});

type Call = { method: string; path: string; body: Record<string, unknown> | undefined };
let reply: Reply;
let rows: Record<string, unknown>[];
let refuse: string | null;
let calls: Call[];
let container: HTMLDivElement;
let root: Root;

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" },
  });

function fakeServer() {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url);
      const method = init?.method ?? "GET";
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      calls.push({ method, path, body });
      if (path === "/api/platform/plans") return json({ plans: PLANS, ...reply });
      if (path === "/api/platform/instances" && method === "GET") return json({ instances: rows });
      if (path === "/api/platform/instances" && method === "POST") {
        if (refuse) return json({ error: refuse }, 400);
        const made = trialRow({
          name: body!.name,
          status: "provisioning",
          phase: "Queued",
          url: "",
        });
        rows = [...rows, made];
        return json({ ...made, checkout_url: null });
      }
      return json({}, 404);
    }),
  );
}

const settle = () =>
  act(async () => {
    await new Promise((done) => setTimeout(done, 0));
  });
async function mount() {
  await act(async () => {
    root.render(<App />);
  });
  await settle();
}
const text = () => container.textContent ?? "";
const button = (name: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => (b.textContent ?? "").trim() === name,
  );
const radios = () => [...container.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
const type = (input: HTMLInputElement, value: string) =>
  act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
const click = async (el: Element | null | undefined) => {
  await act(async () => {
    (el as HTMLElement).click();
  });
  await settle();
};
const posted = () =>
  calls.filter((c) => c.method === "POST" && c.path === "/api/platform/instances");

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sessionStorage.clear();
  history.replaceState(null, "", "/");
  calls = [];
  rows = [];
  refuse = null;
  reply = { ...NO_STRIPE };
  fakeServer();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

describe("before there is an account", () => {
  it("says the trial is free and needs no card, and where the terms are", async () => {
    await mount();
    expect(text()).toContain("Try it free for 14 days. No card needed.");
    const links = [...container.querySelectorAll("a")].map((a) => a.getAttribute("href"));
    expect(links).toContain("/terms/");
    expect(links).toContain("/privacy/");
    expect(text()).toContain("By creating an account you accept the terms and the privacy notice.");
  });

  it("promises nothing when the trial is full or not offered", async () => {
    reply = { ...NO_STRIPE, trial: { days: 14, open: false } };
    await mount();
    expect(text()).not.toContain("Try it free");
    await act(async () => root.unmount());
    root = createRoot(container);
    reply = { billing: false, plans_open: true, trial: null };
    await mount();
    expect(text()).not.toContain("Try it free");
  });

  it("says one day in the singular", async () => {
    reply = { ...NO_STRIPE, trial: { days: 1, open: true } };
    await mount();
    expect(text()).toContain("Try it free for 1 day. No card needed.");
  });
});

describe("with no payment provider, the trial is the only thing offered", () => {
  beforeEach(() => sessionStorage.setItem(TOKEN_KEY, "session"));

  it("sends the displayed industry once and clears it after success", async () => {
    history.replaceState(null, "", "/app/?industry=book-store");
    await mount();
    expect(text()).toContain("Book Store trial");
    expect(text()).toContain("Point of Sale");
    expect(text()).not.toContain("every module");
    await type(container.querySelector<HTMLInputElement>('input[name="name"]')!, "Paperbacks");
    await click(button("Start free trial"));
    expect(posted()[0]!.body).toMatchObject({ plan: "trial", industry: "book-store" });
    expect(location.search).toBe("");
    expect(sessionStorage.getItem("obop-industry")).toBeNull();
  });

  it("shows the trial and no plan, no choice and no autonomy slider", async () => {
    await mount();
    expect(text()).toContain("Free trial");
    expect(text()).toContain("Free for 14 days");
    expect(text()).toContain("No payment details needed");
    expect(text()).toContain("The instance and everything in it is deleted after 14 days");
    expect(text()).toContain("The AI agent is not part of the trial");
    expect(text()).toContain("not for real customer data or personal data");
    // Nothing that cannot be bought is shown.
    expect(text()).not.toContain("Choose a plan");
    expect(text()).not.toContain("€19");
    expect(radios()).toHaveLength(0);
    expect(container.querySelector(".autonomy")).toBeNull();
    expect(button("Pay and create")).toBeUndefined();
    expect(button("Create")).toBeUndefined();
  });

  it("starts the trial with the plan `trial` and the default autonomy", async () => {
    await mount();
    await type(container.querySelector<HTMLInputElement>('input[name="name"]')!, "Tryout");
    await click(button("Start free trial"));
    expect(posted()).toHaveLength(1);
    expect(posted()[0]!.body).toMatchObject({ name: "Tryout", plan: "trial", autonomy: 2 });
    // The instance is on the page, marked as a trial with its end.
    expect(text()).toContain("Tryout");
  });

  it("waits when the trial is full, and says so before a name is typed", async () => {
    reply = { ...NO_STRIPE, trial: { days: 14, open: false } };
    await mount();
    expect(text()).toContain("Free trials are full right now. Try again later.");
    expect(button("Start free trial")!.disabled).toBe(true);
    expect(posted()).toHaveLength(0);
  });

  it("says that the trial is full before an account is made, unless there is a plan to buy", async () => {
    const FULL = "Free trials are full right now. Try again later.";
    sessionStorage.removeItem(TOKEN_KEY);
    reply = { ...NO_STRIPE, trial: { days: 14, open: false } };
    await mount();
    expect(text()).toContain("Create your account");
    expect(text()).toContain(FULL);
    expect(text()).not.toContain("Try it free");
    // A person who has an account is not told what does not concern them.
    await click(button("I already have an account"));
    expect(text()).not.toContain(FULL);
    await act(async () => root.unmount());
    root = createRoot(container);
    reply = { billing: true, plans_open: true, trial: { days: 14, open: false } };
    await mount();
    expect(text()).toContain("Create your account");
    expect(text()).not.toContain(FULL);
  });

  it("shows what the server says when it refuses a second trial", async () => {
    await mount();
    refuse = "you already have a free trial; delete it to start another";
    await type(container.querySelector<HTMLInputElement>('input[name="name"]')!, "Another");
    await click(button("Start free trial"));
    expect(text()).toContain("You already have a free trial; delete it to start another");
    // The button is usable again.
    expect(button("Start free trial")!.disabled).toBe(false);
  });
});

describe("a trial in the list", () => {
  beforeEach(() => sessionStorage.setItem(TOKEN_KEY, "session"));

  it("offers no second trial while the first is being provisioned", async () => {
    rows = [trialRow({ status: "provisioning", url: "" })];
    await mount();
    expect(text()).toContain("You already have a free trial.");
    expect(container.querySelector("form.create")).toBeNull();
  });

  it("can retry a failed setup with no service", async () => {
    rows = [trialRow({ status: "failed", url: "" })];
    await mount();
    expect(button("Start free trial")).toBeDefined();
  });

  it("is badged as a free trial and says when it ends and what happens then", async () => {
    rows = [trialRow()];
    await mount();
    expect(text()).toContain("Tryout");
    expect(text()).toContain("Free trial");
    // A date in the page's language; the day depends on the viewer's zone, the year does not.
    expect(text()).toMatch(
      /The trial ends on .*2027\. Then the instance and everything in it is deleted\./,
    );
    expect(text()).not.toContain("Billing");
    expect(container.querySelector(".allowance")).toBeNull();
  });

  it("does not promise an end to an instance that is not a trial", async () => {
    rows = [trialRow({ plan: "solo", trial_ends_at: 0, name: "Shop" })];
    await mount();
    expect(text()).not.toContain("The trial ends");
  });
});

describe("beside the plans", () => {
  beforeEach(() => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    reply = { billing: true, plans_open: true, trial: { days: 14, open: true } };
  });

  it("is the first card and the one chosen until the person picks a plan", async () => {
    await mount();
    expect(radios().map((r) => r.value)).toEqual(["trial", "solo", "team"]);
    expect(radios()[0]!.checked).toBe(true);
    expect(button("Start free trial")).toBeDefined();
    expect(container.querySelector(".autonomy")).toBeNull();
    // Choosing a plan brings the plan's button and the slider back.
    await click(radios()[1]);
    expect(button("Pay and create")).toBeDefined();
    expect(container.querySelector(".autonomy")).not.toBeNull();
    // And choosing the trial again takes them away.
    await click(radios()[0]);
    expect(button("Start free trial")).toBeDefined();
    expect(container.querySelector(".autonomy")).toBeNull();
  });

  it("cannot be chosen when it is full, and Solo is what is chosen instead", async () => {
    reply = { billing: true, plans_open: true, trial: { days: 14, open: false } };
    await mount();
    expect(radios()[0]!.disabled).toBe(true);
    expect(radios()[1]!.checked).toBe(true);
    expect(button("Pay and create")!.disabled).toBe(false);
    expect(text()).toContain("Free trials are full right now. Try again later.");
  });
});

describe("a control plane with no trial", () => {
  it("is what it was: the plans, Solo chosen, the slider, Create", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    reply = { billing: false, plans_open: true, trial: null };
    await mount();
    expect(radios().map((r) => r.value)).toEqual(["solo", "team"]);
    expect(radios()[0]!.checked).toBe(true);
    expect(container.querySelector(".autonomy")).not.toBeNull();
    expect(button("Create")).toBeDefined();
    expect(text()).not.toContain("Free trial");
  });

  it("is also what an older control plane that sends no trial and no plans_open is", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) =>
        String(url) === "/api/platform/plans"
          ? json({ plans: PLANS, billing: false })
          : json({ instances: [] }),
      ),
    );
    await mount();
    expect(radios().map((r) => r.value)).toEqual(["solo", "team"]);
    expect(button("Create")).toBeDefined();
  });
});

describe("in the person's language", () => {
  const LANGS: Lang[] = ["de", "fr", "pl", "fi", "sv", "es"];
  for (const lang of LANGS) {
    it(`${lang}: the trial card and the list say nothing in English`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      sessionStorage.setItem(TOKEN_KEY, "session");
      rows = [trialRow()];
      await mount();
      const said = text();
      for (const english of [
        "Free trial",
        "No payment details needed",
        "The AI agent is not part of the trial",
        "Start free trial",
        "The trial ends on",
        "everything in it is deleted",
      ])
        expect(said, english).not.toContain(english);
      // An existing trial has no second signup form in any language.
      expect(container.querySelector("form.create")).toBeNull();
      expect(/[{}]/.test(said), said).toBe(false);
      await setLanguage("en", false);
    });
  }
});
