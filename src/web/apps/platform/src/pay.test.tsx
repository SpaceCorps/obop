// @vitest-environment jsdom
// Paying for an instance from the sign-up app (D114, ISSUES Z31): an instance that waits for its
// payment has "Pay now", which asks the control plane for Stripe's page at the click; one whose
// money is on its way has none; and a plan that cannot be bought is not shown. The app is mounted
// for real, with a fake `fetch` that answers like the control plane.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { setLanguage } from "@obop/ui";
import { App } from "./App.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const TOKEN_KEY = "obop-platform-token";
const ON_ITS_WAY =
  "Your payment is on its way. A bank payment can take a few days; your instance is set up when it arrives.";

const plan = (id: string, name: string, price_eur: number, offered?: boolean) => ({
  id,
  name,
  price_eur,
  currency: "EUR",
  instances: 1,
  ai_cap_usd: 4,
  approx_tokens: 1_000_000,
  models: ["claude-haiku-5-5"],
  rpm: 20,
  ...(offered === undefined ? {} : { offered }),
});

const row = (over: Record<string, unknown>) => ({
  id: "i1",
  name: "Acme",
  slug: "acme",
  status: "awaiting_payment",
  url: "",
  error: "",
  phase: "",
  plan: "solo",
  autonomy: 2,
  paid_until: 0,
  ai: false,
  billing: false,
  payment: "due",
  pending_plan: "",
  ...over,
});

let server: {
  plans: ReturnType<typeof plan>[];
  rows: Record<string, unknown>[];
  /** What asking to pay answers. */
  pay: () => Response;
};
let calls: string[];
let container: HTMLDivElement;
let root: Root;
/** Where the page was sent. */
let sentTo: string[];

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" },
  });

beforeEach(() => {
  calls = [];
  sentTo = [];
  server = {
    plans: [plan("solo", "Solo", 19), plan("team", "Team", 49), plan("business", "Business", 129)],
    rows: [row({})],
    pay: () => json({ ...server.rows[0], pay_url: "https://checkout.stripe.test/c/cs_1" }),
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url);
      calls.push(`${init?.method ?? "GET"} ${path}`);
      if (path === "/api/platform/plans") return json({ plans: server.plans, billing: true });
      if (path === "/api/platform/me") return json({ email: "ada@example.test", password: true });
      if (path === "/api/platform/instances") return json({ instances: server.rows });
      if (path === "/api/platform/instances/i1/pay") return server.pay();
      return json({ error: "not found" }, 404);
    }),
  );
  sessionStorage.setItem(TOKEN_KEY, "tok");
  localStorage.setItem(TOKEN_KEY, "tok");
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  sessionStorage.clear();
  localStorage.clear();
  vi.unstubAllGlobals();
  await setLanguage("en", false);
});

async function open(search = "") {
  // The page is sent to Stripe with `location.assign`, which jsdom does not do.
  vi.stubGlobal("location", {
    hash: "",
    pathname: "/app/",
    search,
    assign: (to: string) => void sentTo.push(to),
  });
  await act(async () => {
    root.render(<App />);
  });
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
}

const button = (label: string) =>
  [...container.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => b.textContent?.trim() === label,
  );
const text = () => container.textContent ?? "";
async function press(label: string) {
  await act(async () => {
    button(label)!.click();
    await new Promise((r) => setTimeout(r, 0));
  });
}

describe("an instance that waits for its payment", () => {
  it("can be paid: the page is asked for at the click, and the person is sent there", async () => {
    await open();
    expect(text()).toContain("The instance is created when the payment goes through.");
    expect(button("Pay now")!.getAttribute("aria-label")).toBe("Pay now: Acme");
    expect(calls.some((c) => c.endsWith("/pay"))).toBe(false);
    await press("Pay now");
    expect(calls).toContain("POST /api/platform/instances/i1/pay");
    expect(sentTo).toEqual(["https://checkout.stripe.test/c/cs_1"]);
  });

  it("shows what became of it when it was paid in the meantime, and goes nowhere", async () => {
    await open();
    server.pay = () => {
      server.rows = [row({ status: "provisioning", phase: "Queued", payment: "" })];
      return json({ ...server.rows[0], pay_url: null });
    };
    await press("Pay now");
    expect(sentTo).toEqual([]);
    expect(text()).toContain("Setting up");
    expect(button("Pay now")).toBeUndefined();
  });

  it("says why it cannot be paid, and the button can be used again", async () => {
    await open();
    server.pay = () =>
      json({ error: "payment could not be started, try again in a minute", code: "error" }, 400);
    await press("Pay now");
    expect(text()).toContain("Payment could not be started, try again in a minute");
    expect(sentTo).toEqual([]);
    expect(button("Pay now")!.disabled).toBe(false);
    server.pay = () => json({ ...server.rows[0], pay_url: "https://checkout.stripe.test/c/cs_2" });
    await press("Pay now");
    expect(sentTo).toEqual(["https://checkout.stripe.test/c/cs_2"]);
  });

  it("has nothing to press while a bank payment is on its way, and nothing says it was received", async () => {
    server.rows = [row({ payment: "on_its_way", billing: true })];
    await open("?checkout=success");
    expect(text()).toContain(ON_ITS_WAY);
    expect(button("Pay now")).toBeUndefined();
    expect(text()).not.toContain("Payment received");
  });

  it("has no button on a control plane that does not say what is to be paid (an older one)", async () => {
    server.rows = [row({ payment: undefined })];
    await open();
    expect(text()).toContain("The instance is created when the payment goes through.");
    expect(button("Pay now")).toBeUndefined();
  });
});

describe("a change of plan that waits for its payment", () => {
  it("is said on an instance that runs, with the page to pay it on", async () => {
    server.rows = [
      row({
        status: "running",
        url: "https://acme.fake.test",
        billing: true,
        pending_plan: "team",
      }),
    ];
    await open();
    expect(text()).toContain("The change to the Team plan waits for its payment.");
    await press("Pay now");
    expect(sentTo).toEqual(["https://checkout.stripe.test/c/cs_1"]);
  });

  it("is said without a button when the money is on its way", async () => {
    server.rows = [
      row({
        status: "running",
        url: "https://acme.fake.test",
        payment: "on_its_way",
        pending_plan: "business",
      }),
    ];
    await open();
    expect(text()).toContain(
      "The change to the Business plan takes effect when its payment arrives.",
    );
    expect(button("Pay now")).toBeUndefined();
  });
});

describe("a plan whose price is not right", () => {
  const cards = () => [...container.querySelectorAll(".plan-name")].map((n) => n.textContent);
  const chosen = () => container.querySelector<HTMLInputElement>("input[name=plan]:checked")?.value;

  it("is not shown, and the first plan that is offered is the chosen one", async () => {
    server.plans = [
      plan("solo", "Solo", 19, false),
      plan("team", "Team", 49, true),
      plan("business", "Business", 129, true),
    ];
    server.rows = [row({ status: "running", url: "https://acme.fake.test", payment: "" })];
    await open();
    expect(cards()).toEqual(["Team", "Business"]);
    expect(chosen()).toBe("team");
    // An instance that is on the plan keeps its name on its badge.
    expect(container.querySelector(".inst-title")!.textContent).toContain("Solo");
  });

  it("leaves nothing to create when it is every plan", async () => {
    server.plans = [plan("solo", "Solo", 19, false)];
    server.rows = [];
    await open();
    expect(text()).toContain("Plans are not available.");
    expect(button("Pay and create")!.disabled).toBe(true);
  });
});
