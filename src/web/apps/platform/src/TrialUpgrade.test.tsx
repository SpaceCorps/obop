// @vitest-environment jsdom
// A free trial that becomes a plan (D115) in the sign-up app, mounted for real against a fake
// control plane: when the offer is there and when it is not, what is sent, what a person reads
// before, during and after the payment, and that it is read in the person's language.
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, type Lang } from "@obop/ui";
import { App } from "./App.tsx";
import { readStripeReturn } from "./TrialUpgrade.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const here = dirname(fileURLToPath(import.meta.url));
const read = (lang: Lang): Record<string, string> =>
  JSON.parse(readFileSync(resolve(here, "../locales", lang, "messages.json"), "utf8"));

const PLAN = (id: string, name: string, price: number) => ({
  id,
  name,
  price_eur: price,
  currency: "EUR",
  instances: 1,
  ai_cap_usd: 4,
  approx_tokens: 1_000_000,
  models: ["claude-haiku-5-5"],
  rpm: 20,
});
const PLANS = [PLAN("solo", "Solo", 19), PLAN("team", "Team", 49)];
const ENDS = Date.UTC(2027, 0, 9, 12, 0, 0) / 1000;
const TRIAL = {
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
};

let billing: boolean;
let row: Record<string, unknown>;
let refuse: string | null;
let sent: { path: string; body: unknown }[];
let container: HTMLDivElement;
let root: Root;

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" },
  });
const settle = () =>
  act(async () => {
    await new Promise((done) => setTimeout(done, 0));
  });
async function mount(address = "/") {
  history.replaceState(null, "", address);
  await act(async () => {
    root.render(<App />);
  });
  await settle();
}
const text = () => document.body.textContent ?? "";
const button = (name: string) =>
  [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => (b.textContent ?? "").trim() === name,
  );
const dialog = () => document.body.querySelector<HTMLElement>('[role="dialog"]');
const click = async (el: Element | null | undefined) => {
  await act(async () => {
    (el as HTMLElement).click();
  });
  await settle();
};

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sessionStorage.clear();
  sessionStorage.setItem("obop-platform-token", "session");
  billing = true;
  row = { ...TRIAL };
  refuse = null;
  sent = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url);
      if (init?.method === "POST") {
        sent.push({ path, body: JSON.parse(String(init.body)) });
        return refuse
          ? json({ error: refuse, code: "error" }, 400)
          : json({ checkout_url: "https://checkout.stripe.test/c/1" });
      }
      if (path === "/api/platform/plans")
        return json({
          plans: PLANS,
          billing,
          plans_open: billing,
          trial: { days: 14, open: true },
        });
      if (path === "/api/platform/instances") return json({ instances: [row] });
      if (path === "/api/platform/me") return json({ email: "ada@example.test", password: true });
      return json({}, 404);
    }),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  await setLanguage("en", false);
});

describe("the offer on the trial's card", () => {
  it("is not there on a server with no payment provider", async () => {
    billing = false;
    await mount();
    expect(text()).toContain("The trial ends on");
    expect(button("Choose a plan")).toBeUndefined();
  });

  it("is for a running trial only, and not for one whose payment is on its way", async () => {
    for (const over of [
      { plan: "solo", trial_ends_at: 0, billing: true },
      { status: "provisioning" },
      { status: "deleting" },
      { status: "failed" },
      { billing: true },
    ]) {
      row = { ...TRIAL, ...over };
      await mount();
      expect(button("Choose a plan"), JSON.stringify(over)).toBeUndefined();
      await act(async () => root.unmount());
      root = createRoot(container);
    }
    row = { ...TRIAL };
    await mount();
    expect(button("Choose a plan")!.getAttribute("aria-label")).toBe("Choose a plan for Tryout");
  });

  it("shows the plans, sends the one picked and shows a refusal where the person is", async () => {
    await mount();
    await click(button("Choose a plan"));
    expect(dialog()!.textContent).toContain("Choose a plan for Tryout");
    expect(dialog()!.textContent).toContain("€19 a month");
    const radios = [...dialog()!.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
    // The plans and no second trial; Solo is chosen until the person picks.
    expect(radios.map((r) => [r.value, r.checked])).toEqual([
      ["solo", true],
      ["team", false],
    ]);
    await click(radios[1]);
    refuse =
      "a payment for this instance is already on its way; it becomes your plan when the payment arrives";
    await click(button("Continue to payment"));
    expect(sent).toEqual([
      { path: "/api/platform/instances/t1/subscribe", body: { plan: "team" } },
    ]);
    // The app shows the server's English sentence with a capital.
    expect(dialog()!.textContent).toContain(refuse!.charAt(0).toUpperCase() + refuse!.slice(1));
    // The dialog is still there, and the button can be used again.
    expect(button("Continue to payment")!.disabled).toBe(false);
    await click(button("Cancel"));
    expect(dialog()).toBeNull();
  });
});

describe("back from the payment page", () => {
  it("reads what came of it and for which instance", () => {
    expect(readStripeReturn("?checkout=plan&instance=t1")).toEqual({
      what: "plan",
      instance: "t1",
    });
    expect(readStripeReturn("?checkout=success")).toEqual({ what: "success", instance: "" });
    expect(readStripeReturn("?lang=de")).toBeNull();
  });

  it("does not say that the plan is there before the payment is confirmed", async () => {
    await mount("/?checkout=plan&instance=t1");
    expect(text()).toContain("Waiting for the payment to be confirmed.");
    expect(text()).not.toContain("Payment received");
    // The address is clean, so that a reload or a copied link does not say it again.
    expect(location.search).toBe("");
  });

  it("says that a bank debit is on its way, and no longer that the trial is deleted on a date", async () => {
    row = { ...TRIAL, billing: true };
    await mount("/?checkout=plan&instance=t1");
    expect(text()).toContain("A payment for this instance is on its way.");
    expect(text()).not.toContain("Waiting for the payment to be confirmed.");
    expect(text()).not.toContain("The trial ends on");
  });

  it("says that the instance is on its plan, and that it restarts", async () => {
    row = {
      ...TRIAL,
      plan: "team",
      trial_ends_at: 0,
      billing: true,
      phase: "Setting up your plan",
    };
    await mount("/?checkout=plan&instance=t1");
    expect(text()).toContain("Payment received. The instance is on its plan now");
    expect(text()).toContain("The instance restarts with the settings of its plan.");
    expect(text()).toContain("Team");
    expect(text()).not.toContain("Free trial" + "Tryout");
  });

  it("says that nothing was charged when the person went back", async () => {
    await mount("/?checkout=kept&instance=t1");
    expect(text()).toContain("Payment was cancelled. Nothing was charged.");
    expect(text()).toContain("The trial ends on");
    expect(button("Choose a plan")).toBeDefined();
  });
});

describe("in the person's language", () => {
  const LANGS: Lang[] = ["de", "fr", "pl", "fi", "sv", "es"];
  for (const lang of LANGS) {
    it(`${lang}: the offer and the way back say nothing in English`, async () => {
      const words = read(lang);
      provideCatalogue(lang, words);
      await setLanguage(lang, false);
      await mount("/?checkout=plan&instance=t1");
      await click(button(words["Choose a plan"]!));
      const said = text();
      for (const english of [
        "Choose a plan",
        "Continue to payment",
        "The instance stays as it is",
        "Waiting for the payment",
      ])
        expect(said, english).not.toContain(english);
      expect(button(words["Cancel"]!)).toBeDefined();
      expect(dialog()!.textContent).toContain("Tryout");
      expect(/[{}]/.test(said), said).toBe(false);
    });
  }
});
