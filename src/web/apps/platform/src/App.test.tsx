// @vitest-environment jsdom
// The sign-up app mounted for real, with a fake `fetch` that answers like the control plane and,
// where the point is a lost request, does not answer at all. The page must not freeze on "Loading
// plans…", stay busy after a rejected request, sign the person out because the network blinked,
// or hide from them what a name will become (D110, audit SGN9 and SGN12).
import { StrictMode, act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { App, backOfficeUrl } from "./App.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const TOKEN_KEY = "obop-platform-token";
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

/** An instance as the control plane lists it. */
const row = (over: Record<string, unknown>) => ({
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

type Call = { method: string; path: string; body: unknown };
/** How the fake control plane answers; a value that is `"lost"` is a request that gets no answer. */
let server: {
  plans: "lost" | "ok";
  instances: "lost" | "ok" | "signed-out";
  create: "lost" | "ok" | "refuse";
  signup: "lost" | "limit" | "taken" | "ok";
  rows: Record<string, unknown>[];
  /** Google sign-in is set up on this control plane (the plans reply says so). */
  google: boolean;
  microsoft?: boolean;
  ownerLogin?: boolean;
  /** What the exchange of the code of the return from Google answers. */
  exchange: "session" | "second-factor" | "refused" | "busy" | "lost";
  /** The exchange answers when this is done, when it is set. */
  exchangeAfter: Promise<void> | null;
  /** `GET /api/platform/me` answers when this is done, when it is set. */
  meAfter: Promise<void> | null;
  /** `password` of `GET /api/platform/me`: false is an account that signs in with Google. */
  password: boolean | "unsaid";
  /** How often `GET /api/platform/me` fails before it answers: 0 is no answer, else a status. */
  meFails: number[];
  /** The address each session belongs to; any other is Ada's. */
  emails: Record<string, string>;
};
let calls: Call[];
let container: HTMLDivElement;
let root: Root;

const json = (value: unknown, status = 200) =>
  new Response(JSON.stringify(value), {
    status,
    headers: { "content-type": "application/json" },
  });
const lost = () => {
  throw new TypeError("Failed to fetch");
};

function fakeServer() {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url);
      const method = init?.method ?? "GET";
      const body = init?.body ? JSON.parse(String(init.body)) : undefined;
      calls.push({ method, path, body });
      if (path === "/api/platform/plans") {
        return server.plans === "lost"
          ? lost()
          : json({
              plans: [PLAN],
              billing: false,
              microsoft: server.microsoft,
              ...(server.google ? { google: true } : {}),
            });
      }
      if (path === "/api/platform/me") {
        await server.meAfter;
        const failed = server.meFails.shift();
        if (failed === 0) return lost();
        if (failed) return json({ error: "the account could not be read, try again" }, failed);
        const token = new Headers(init?.headers).get("authorization")?.replace("Bearer ", "") ?? "";
        return json({
          email: server.emails[token] ?? "ada@example.test",
          owner_login: server.ownerLogin,
          ...(server.password === "unsaid" ? {} : { password: server.password }),
        });
      }
      if (path === "/api/platform/microsoft/exchange") return json({ token: "from-microsoft" });
      if (path === "/api/platform/google/exchange") {
        await server.exchangeAfter;
        if (server.exchange === "lost") return lost();
        if (server.exchange === "refused") return json({ error: "this sign-in has expired" }, 401);
        if (server.exchange === "busy")
          return json({ error: "the server is busy, try again", code: "unavailable" }, 503);
        if (server.exchange === "second-factor")
          return json({ mfa_required: true, mfa_token: "obopmfa_x" });
        return json({ token: "from-google" });
      }
      if (path === "/api/platform/instances/i1/launch")
        return json({
          action: "https://acme.fake.test/api/auth/oidc/hosted",
          ticket: "signed-once",
        });
      if (path === "/api/platform/instances" && method === "GET") {
        if (server.instances === "lost") return lost();
        if (server.instances === "signed-out") return json({ error: "not signed in" }, 401);
        return json({ instances: server.rows });
      }
      if (path === "/api/platform/instances" && method === "POST") {
        if (server.create === "lost") return lost();
        if (server.create === "refuse")
          return json({ error: "that name is reserved, choose another" }, 400);
        if (
          server.password === false &&
          !server.ownerLogin &&
          !("admin_password" in (body as object))
        )
          return json(
            {
              error: "choose a password for the instance: your account has no password",
            },
            400,
          );
        const made = row({
          name: (body as { name: string }).name,
          status: "provisioning",
          phase: "Queued",
          url: "",
        });
        server.rows = [...server.rows, made];
        return json({ ...made, checkout_url: null });
      }
      if (path === "/api/platform/mfa")
        return json({ available: true, enabled: false, pending: false, recovery_remaining: 0 });
      if (path === "/api/platform/mfa/begin")
        return json({
          secret: "JBSWY3DPEHPK3PXP",
          uri: "otpauth://totp/obop:ada?secret=JBSWY3DPEHPK3PXP&issuer=obop",
          issuer: "obop",
          account: "ada@example.test",
        });
      if (path === "/api/platform/mfa/confirm")
        return json({ recovery_codes: ["first-code", "second-code"] });
      if (path === "/api/platform/signup") {
        if (server.signup === "lost") return lost();
        if (server.signup === "limit")
          return json({ error: "too many sign-ups from this address, try again later" }, 429);
        if (server.signup === "taken") return json({ error: "user ada@example.test exists" }, 400);
        return json({ token: "fresh" });
      }
      // Nobody signs in with a password here: what a person with a Google account finds.
      if (path === "/api/platform/login")
        return json({ error: "invalid username or password" }, 401);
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
const leave = (input: HTMLInputElement) =>
  act(async () => {
    input.focus();
    input.blur();
  });
const field = (name: string) => container.querySelector<HTMLInputElement>(`input[name="${name}"]`)!;
const posted = (path: string) => calls.filter((c) => c.method === "POST" && c.path === path);

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sessionStorage.clear();
  history.replaceState(null, "", "/");
  calls = [];
  server = {
    plans: "ok",
    instances: "ok",
    create: "ok",
    signup: "ok",
    rows: [],
    google: false,
    exchange: "session",
    exchangeAfter: null,
    meAfter: null,
    password: true,
    meFails: [],
    emails: {},
  };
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

describe("the plans", () => {
  it("say so when they could not be fetched, and can be asked for again", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    server.plans = "lost";
    await mount();
    expect(text()).toContain("The plans could not be loaded.");
    expect(text()).not.toContain("Loading plans");
    // Without plans nothing can be created: the person is not offered a blind choice.
    expect(button("Create")!.disabled).toBe(true);
    server.plans = "ok";
    await click(button("Try again"));
    expect(text()).toContain("Choose a plan");
    expect(text()).not.toContain("could not be loaded");
    expect(button("Create")!.disabled).toBe(false);
  });
});

describe("a request that gets no answer", () => {
  it("leaves the Create button usable and says it is not known whether the instance exists", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    await mount();
    server.create = "lost";
    await type(field("name"), "Acme Trading");
    await click(button("Create"));
    expect(posted("/api/platform/instances")).toHaveLength(1);
    expect(text()).toContain(
      "Could not tell whether the instance was created. Check the list above.",
    );
    // Not stuck busy, and the name is still there to send again.
    expect(button("Create")!.disabled).toBe(false);
    expect(button("Create")!.getAttribute("aria-busy")).toBeNull();
    expect(field("name").value).toBe("Acme Trading");
    // The list is read again, so an instance the server did make is on the page.
    expect(
      calls.filter((c) => c.method === "GET" && c.path === "/api/platform/instances").length,
    ).toBeGreaterThanOrEqual(2);
  });

  it("leaves the sign-up button usable and words the failure", async () => {
    server.signup = "lost";
    await mount();
    await type(field("email"), "ada@example.test");
    await type(field("password"), "correct horse battery");
    await type(field("confirm"), "correct horse battery");
    await click(button("Create account"));
    expect(text()).toContain("The server cannot be reached. Check your connection and try again.");
    expect(button("Create account")!.disabled).toBe(false);
    expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
  });

  it("does not sign a person out; only an ended session does", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    server.instances = "lost";
    await mount();
    expect(text()).toContain("Your instances");
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("session");
    server.instances = "signed-out";
    await act(async () => {
      root.unmount();
      root = createRoot(container);
    });
    await mount();
    expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
    expect(text()).toContain("Create your account");
  });
});

describe("signing up from too many places", () => {
  it("says so, and the button is usable again", async () => {
    server.signup = "limit";
    await mount();
    await type(field("email"), "ada@example.test");
    await type(field("password"), "correct horse battery");
    await type(field("confirm"), "correct horse battery");
    await click(button("Create account"));
    expect(text()).toContain("Too many sign-ups from this address, try again later");
    expect(button("Create account")!.disabled).toBe(false);
  });
});

describe("the password, asked for twice when an account is made", () => {
  const fill = async (password: string, again: string) => {
    await type(field("email"), "ada@example.test");
    await type(field("password"), password);
    await type(field("confirm"), again);
  };
  const MISMATCH = "The passwords do not match.";

  it("sends nothing while the two boxes differ, says so and puts the cursor in the second one", async () => {
    await mount();
    await fill("correct horse battery", "correct horse batterx");
    await click(button("Create account"));
    expect(posted("/api/platform/signup")).toHaveLength(0);
    expect(text()).toContain(MISMATCH);
    expect(document.activeElement).toBe(field("confirm"));
    expect(field("confirm").getAttribute("aria-invalid")).toBe("true");
    // The first box is left as it was typed, so only the second needs mending.
    expect(field("password").value).toBe("correct horse battery");
    expect(button("Create account")!.disabled).toBe(false);
  });

  it("signs the person up with the one password when both boxes agree", async () => {
    await mount();
    await fill("correct horse battery", "correct horse battery");
    await click(button("Create account"));
    expect(posted("/api/platform/signup")).toEqual([
      {
        method: "POST",
        path: "/api/platform/signup",
        body: { email: "ada@example.test", password: "correct horse battery" },
      },
    ]);
    expect(text()).not.toContain(MISMATCH);
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("fresh");
  });

  it("does not complain while the second box is still being typed, only when it is left", async () => {
    await mount();
    await type(field("password"), "correct horse battery");
    await type(field("confirm"), "correct");
    expect(text()).not.toContain(MISMATCH);
    await leave(field("confirm"));
    expect(text()).toContain(MISMATCH);
    await type(field("confirm"), "correct horse battery");
    expect(text()).not.toContain(MISMATCH);
    // A second box that was left empty says nothing: the browser asks for it when the form is sent.
    await type(field("confirm"), "");
    await leave(field("confirm"));
    expect(text()).not.toContain(MISMATCH);
  });

  it("notices a first box changed after the second was filled in", async () => {
    await mount();
    await type(field("password"), "correct horse battery");
    await type(field("confirm"), "correct horse battery");
    await leave(field("confirm"));
    expect(text()).not.toContain(MISMATCH);
    await type(field("password"), "correct horse battery staple");
    expect(text()).toContain(MISMATCH);
  });

  it("is asked at sign-up only, and starts empty when the sign-up form comes back", async () => {
    await mount();
    expect(container.querySelector('input[name="confirm"]')).not.toBeNull();
    await type(field("confirm"), "something");
    await click(button("I already have an account"));
    expect(container.querySelector('input[name="confirm"]')).toBeNull();
    expect(button("Sign in")).toBeDefined();
    await click(button("Create an account"));
    expect(field("confirm").value).toBe("");
    expect(text()).not.toContain(MISMATCH);
  });
});

describe("the return from Stripe", () => {
  const PAID = "Payment received. Your instance is being set up.";
  const BACK = "/?checkout=success&instance=i1";
  beforeEach(() => {
    server.rows = [row({ status: "provisioning", phase: "Queued", url: "" })];
  });
  const signUp = async () => {
    await type(field("email"), "ada@example.test");
    await type(field("password"), "correct horse battery");
    await type(field("confirm"), "correct horse battery");
    await click(button("Create account"));
  };

  it("is said on the page and taken out of the address", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    history.replaceState(null, "", BACK);
    await mount();
    expect(text()).toContain(PAID);
    expect(location.search).toBe("");
  });

  it("is still said when the session had ended and the person signs in again first", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    history.replaceState(null, "", BACK);
    server.instances = "signed-out";
    await mount();
    expect(text()).toContain("Create your account");
    server.instances = "ok";
    await signUp();
    expect(text()).toContain(PAID);
    // A person who signs out is done with it: whoever signs in next paid for nothing.
    await click(button("Sign out"));
    await signUp();
    expect(text()).toContain("Your instances");
    expect(text()).not.toContain(PAID);
  });
});

describe("the back office of an instance that runs", () => {
  const backOfficeLink = () =>
    [...container.querySelectorAll<HTMLAnchorElement>("a")].find((a) =>
      (a.textContent ?? "").includes("Open back office"),
    );

  it("posts only the one-time launch to the owner's new instance", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    server.rows = [row({ owner_login: true })];
    await mount();
    const submit = vi.spyOn(HTMLFormElement.prototype, "submit").mockImplementation(function (
      this: HTMLFormElement,
    ) {
      expect(this.method).toBe("post");
      expect(this.action).toBe("https://acme.fake.test/api/auth/oidc/hosted");
      expect(Array.from(new FormData(this).entries())).toEqual([["ticket", "signed-once"]]);
    });
    try {
      await click(button("Open back office"));
      expect(submit).toHaveBeenCalledTimes(1);
      expect(document.querySelector('input[name="ticket"]')).toBeNull();
    } finally {
      submit.mockRestore();
    }
  });

  it("is one click away, at /admin/ of the instance and not on its empty public site", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    server.rows = [row({ plan: "trial", url: "https://acme.fake.test/" })];
    await mount();
    const link = backOfficeLink();
    expect(link?.getAttribute("href")).toBe("https://acme.fake.test/admin/");
    expect(link?.getAttribute("target")).toBe("_blank");
    expect(link?.getAttribute("rel")).toBe("noreferrer");
    // Said out loud with the instance's name, since an account may hold several instances.
    expect(link?.getAttribute("aria-label")).toBe("Open back office: Acme");
  });

  it("is where the control plane says it is, for an instance that does not keep it under /admin/", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    // An instance started on the control plane's own machine has its back office at the root.
    server.rows = [
      row({ plan: "trial", url: "http://127.0.0.1:4100", admin_url: "http://127.0.0.1:4100/" }),
    ];
    await mount();
    expect(backOfficeLink()?.getAttribute("href")).toBe("http://127.0.0.1:4100/");
  });

  it("is not offered while the instance is being set up or has failed", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    server.rows = [
      row({ id: "i2", status: "provisioning", phase: "Queued", url: "" }),
      row({
        id: "i3",
        status: "failed",
        url: "",
        error: "Setup failed. Delete this instance and create it again.",
      }),
    ];
    await mount();
    expect(backOfficeLink()).toBeUndefined();
  });

  it("is the address with /admin/ added, whether or not the address ends in a slash", () => {
    expect(backOfficeUrl("https://acme.fake.test")).toBe("https://acme.fake.test/admin/");
    expect(backOfficeUrl("https://acme.fake.test/")).toBe("https://acme.fake.test/admin/");
    expect(backOfficeUrl("https://acme.fake.test//")).toBe("https://acme.fake.test/admin/");
  });
});

describe("the name of a new instance", () => {
  beforeEach(async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    await mount();
  });

  it("shows the address it becomes, as it is typed", async () => {
    expect(field("name").value).toBe("Example");
    await type(field("name"), "");
    expect(field("name").value).toBe("");
    expect(text()).toContain("3 to 30 characters. It becomes part of the address.");
    await type(field("name"), "Müller GmbH");
    expect(text()).toContain("Name in its address: muller-gmbh");
    await type(field("name"), "Acme  Trading");
    expect(text()).toContain("Name in its address: acme-trading");
  });

  it("says why a name is refused, and sends nothing", async () => {
    await type(field("name"), "日本語の会社");
    await leave(field("name"));
    expect(text()).toContain("The name can only use the letters a to z");
    await click(button("Create"));
    expect(posted("/api/platform/instances")).toHaveLength(0);
    await type(field("name"), "Status");
    expect(text()).toContain("That name is reserved. Choose another.");
    await click(button("Create"));
    expect(posted("/api/platform/instances")).toHaveLength(0);
  });

  it("sends a name that passes, as typed, and clears the field", async () => {
    await type(field("name"), "Müller GmbH");
    await click(button("Create"));
    expect(posted("/api/platform/instances").map((c) => (c.body as { name: string }).name)).toEqual(
      ["Müller GmbH"],
    );
    expect(field("name").value).toBe("");
  });
});

describe("a suggested name that comes late", () => {
  it("makes way for what is typed by a person who is already in the empty field", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    let answer = () => {};
    server.meAfter = new Promise((done) => (answer = done));
    await mount();
    const name = field("name");
    expect(name.value).toBe("");
    await act(async () => name.focus());
    await act(async () => answer());
    await settle();
    expect(name.value).toBe("Example");
    // Typed text takes the place of what is selected, or goes where the cursor is.
    await act(async () => {
      name.setRangeText("Müller GmbH", name.selectionStart!, name.selectionEnd!, "end");
      name.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(name.value).toBe("Müller GmbH");
  });
});

describe("the steps of a set-up", () => {
  const now = () => container.querySelector(".steps-live li.now")?.textContent;
  const say = async (phase: string) => {
    server.rows = [row({ status: "provisioning", url: "", phase })];
    // The page asks again every two seconds.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2100);
    });
  };

  it("follow the phases, the own address included, and stay where they are for one the app does not know", async () => {
    vi.useFakeTimers();
    try {
      sessionStorage.setItem(TOKEN_KEY, "session");
      server.rows = [row({ status: "provisioning", url: "", phase: "Creating the AI key" })];
      await act(async () => {
        root.render(<App />);
        await vi.advanceTimersByTimeAsync(1);
      });
      expect(now()).toBe("Database");
      await say("Building and starting the service (1m 10s)");
      expect(now()).toBe("Build and start");
      await say("Something a later version does");
      expect(now()).toBe("Build and start");
      await say("Waiting for acme.example.test to resolve");
      expect(now()).toBe("Address");
      expect(text()).toContain("Waiting for acme.example.test to resolve");
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("the page of Stripe for an instance", () => {
  // `billing` says that the instance has a customer at Stripe.
  it("is called Billing while there is a subscription, and Invoices when it has ended", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    server.rows = [row({ billing: true })];
    await mount();
    expect(text()).toContain("Billing");
    expect(text()).not.toContain("Invoices");
    // Stripe's page cannot start a subscription that has ended: nothing here may promise that.
    server.rows = [row({ status: "suspended", billing: true })];
    await act(async () => root.unmount());
    root = createRoot(container);
    await mount();
    expect(text()).toContain("The subscription ended.");
    expect(text()).toContain("Invoices");
    expect(text()).not.toContain("Billing");
  });
});

describe("an instance whose setup was given up", () => {
  it("shows the sentence the server wrote, not a reason wrapped in 'Failed:'", async () => {
    sessionStorage.setItem(TOKEN_KEY, "session");
    server.rows = [
      row({
        status: "failed",
        url: "",
        error:
          "Setup failed. Your subscription was cancelled, so nothing more is charged. The first payment has to be refunded by the operator; this is flagged.",
      }),
    ];
    await mount();
    expect(text()).toContain("Setup failed. Your subscription was cancelled");
    expect(text()).not.toContain("Failed: ");
  });
});

describe("the form a person arrives at", () => {
  const heading = () => container.querySelector("h2")?.textContent;

  it("is the sign-up form", async () => {
    await mount();
    expect(heading()).toBe("Create your account");
  });

  it("is the sign-in form from the website's Sign in link, and the other form is a click away", async () => {
    history.replaceState(null, "", "/#sign-in");
    await mount();
    expect(heading()).toBe("Sign in");
    expect(field("confirm")).toBeNull();
    await click(button("Create an account"));
    expect(heading()).toBe("Create your account");
  });

  it("is the sign-in form when Google brought them back to an account that has a password", async () => {
    server.google = true;
    history.replaceState(null, "", "/#google_error=exists");
    await mount();
    expect(heading()).toBe("Sign in");
    expect(text()).toContain("Sign in with its email and password.");
  });

  it("is the sign-in form too when the account signs in with another Google account", async () => {
    server.google = true;
    history.replaceState(null, "", "/#google_error=another");
    await mount();
    expect(heading()).toBe("Sign in");
    expect(text()).toContain("This email is already in use.");
    expect(text()).not.toContain("Sign in with its email and password.");
  });

  it("stays the sign-up form after any other word from Google", async () => {
    server.google = true;
    history.replaceState(null, "", "/#google_error=cancelled");
    await mount();
    expect(heading()).toBe("Create your account");
  });
});

describe("Microsoft sign-in", () => {
  it("offers both providers on both forms with one separator", async () => {
    server.google = true;
    server.microsoft = true;
    await mount();
    const links = () =>
      Array.from(container.querySelectorAll("a[href$='/start']"), (a) => a.textContent);
    expect(links()).toEqual(["Continue with Google", "Continue with Microsoft"]);
    expect(container.querySelectorAll(".auth-or")).toHaveLength(1);
    await click(button("I already have an account"));
    expect(links()).toEqual(["Continue with Google", "Continue with Microsoft"]);
  });
  it("offers Microsoft independently", async () => {
    server.microsoft = true;
    await mount();
    expect(text()).toContain("Continue with Microsoft");
    expect(text()).not.toContain("Continue with Google");
  });
  it("exchanges a Microsoft callback exactly once, only with Microsoft", async () => {
    history.replaceState(null, "", "/#microsoft=one_time");
    await mount();
    expect(posted("/api/platform/microsoft/exchange")).toHaveLength(1);
    expect(posted("/api/platform/google/exchange")).toHaveLength(0);
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("from-microsoft");
    expect(location.hash).toBe("");
  });
});

describe("signing in with Google", () => {
  const exchange = "/api/platform/google/exchange";
  const googleLink = () =>
    container.querySelector<HTMLAnchorElement>('a[href="/api/platform/google/start"]');

  it("is offered only where the control plane says Google is set up", async () => {
    await mount();
    expect(googleLink()).toBeNull();
    expect(text()).not.toContain("Continue with Google");
    expect(container.querySelector(".auth-or")).toBeNull();
  });

  it("is a link above the form, on the sign-up form and on the sign-in form", async () => {
    server.google = true;
    await mount();
    const link = googleLink();
    expect(link?.textContent).toContain("Continue with Google");
    // A link, not a button: going to Google is a navigation (a new tab and a copied address work).
    expect(link?.tagName).toBe("A");
    expect(link!.compareDocumentPosition(field("email")) & Node.DOCUMENT_POSITION_FOLLOWING).toBe(
      Node.DOCUMENT_POSITION_FOLLOWING,
    );
    expect(text()).toContain("By creating an account you accept the terms");
    await click(button("I already have an account"));
    expect(googleLink()).not.toBeNull();
    // The button makes an account here too, so the person is told what they accept with it.
    expect(text()).toContain("Using a sign-in provider creates an account if you have none.");
    expect(container.querySelector('form a[href="/terms/"]')).not.toBeNull();
    expect(container.querySelector('form a[href="/privacy/"]')).not.toBeNull();
    // The decorative mark says nothing to a screen reader; the words on the link do.
    expect(link?.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
  });

  it("comes when the control plane answers again: without it such an account has no way in", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      server.google = true;
      server.plans = "lost";
      await act(async () => root.render(<App />));
      await act(async () => vi.advanceTimersByTimeAsync(5000));
      expect(calls.filter((c) => c.path === "/api/platform/plans")).toHaveLength(2);
      expect(googleLink()).toBeNull();
      server.plans = "ok";
      await act(async () => vi.advanceTimersByTimeAsync(5000));
      expect(googleLink()).not.toBeNull();
      await act(async () => vi.advanceTimersByTimeAsync(60_000));
      expect(calls.filter((c) => c.path === "/api/platform/plans")).toHaveLength(3);
    } finally {
      vi.useRealTimers();
    }
  });

  // Such an account has no password: both refusals below are all its owner gets on this form.
  it.each([
    ["Create account", "User ada@example.test exists"],
    ["Sign in", "Invalid username or password"],
  ])("is pointed at when the email form is refused (%s)", async (send, refusal) => {
    const hint = "Use the same sign-in method you used to create your account.";
    server.google = true;
    server.signup = "taken";
    await mount();
    if (send === "Sign in") await click(button("I already have an account"));
    const fill = async () => {
      await type(field("email"), "ada@example.test");
      await type(field("password"), "correct horse battery");
      if (send === "Create account") await type(field("confirm"), "correct horse battery");
    };
    await fill();
    expect(text()).not.toContain(hint);
    await click(button(send));
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(`${refusal}${hint}`);
    // Another refusal does not keep it.
    if (send === "Create account") {
      server.signup = "limit";
      await click(button(send));
      expect(text()).toContain("Too many sign-ups from this address");
      expect(text()).not.toContain(hint);
    }
  });

  it("is not pointed at where there is no such button", async () => {
    server.signup = "taken";
    await mount();
    await type(field("email"), "ada@example.test");
    await type(field("password"), "correct horse battery");
    await type(field("confirm"), "correct horse battery");
    await click(button("Create account"));
    expect(container.querySelector('[role="alert"]')?.textContent).toBe(
      "User ada@example.test exists",
    );
  });

  describe("the return from Google", () => {
    const comeBackWith = async (hash: string) => {
      history.replaceState(null, "", `/${hash}`);
      await mount();
    };

    it("spends the code once, signs the person in and takes it out of the address", async () => {
      server.google = true;
      await comeBackWith("#google=abc_DEF-123");
      expect(posted(exchange)).toEqual([
        { method: "POST", path: exchange, body: { code: "abc_DEF-123" } },
      ]);
      expect(sessionStorage.getItem(TOKEN_KEY)).toBe("from-google");
      expect(window.location.hash).toBe("");
      expect(text()).toContain("Your instances");
    });

    it("says it is signing the person in while the code is spent, and shows no form meanwhile", async () => {
      server.google = true;
      let answer = () => {};
      server.exchangeAfter = new Promise((done) => {
        answer = done;
      });
      await comeBackWith("#google=abc");
      expect(text()).toContain("Signing you in with Google…");
      expect(container.querySelector('input[name="email"]')).toBeNull();
      expect(googleLink()).toBeNull();
      answer();
      await settle();
      expect(text()).toContain("Your instances");
      expect(text()).not.toContain("Signing you in with Google…");
    });

    it("spends it once even where React runs an effect twice", async () => {
      server.google = true;
      history.replaceState(null, "", "/#google=once_only");
      await act(async () => {
        root.render(
          <StrictMode>
            <App />
          </StrictMode>,
        );
      });
      await settle();
      expect(posted(exchange)).toHaveLength(1);
      expect(sessionStorage.getItem(TOKEN_KEY)).toBe("from-google");
    });

    it("does not spend the same code again when the person signs out in the same page", async () => {
      server.google = true;
      await comeBackWith("#google=spent_once");
      expect(text()).toContain("Your instances");
      await click(button("Sign out"));
      // Back at the sign-up form, and the dead code was not sent a second time (that would be a
      // refusal, and an error about a sign-in nobody asked for).
      expect(posted(exchange)).toHaveLength(1);
      expect(text()).not.toContain("Google sign-in did not work");
      expect(field("email")).not.toBeNull();
      expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
    });

    it("is the account just chosen at Google, also in a tab that still holds another session", async () => {
      server.google = true;
      sessionStorage.setItem(TOKEN_KEY, "another-account");
      await comeBackWith("#google=second_account");
      expect(posted(exchange)).toHaveLength(1);
      expect(sessionStorage.getItem(TOKEN_KEY)).toBe("from-google");
      expect(text()).toContain("Your instances");
    });

    it("ends the session the tab held even when the code gives none, so a reload does not bring it back", async () => {
      server.google = true;
      server.exchange = "refused";
      sessionStorage.setItem(TOKEN_KEY, "another-account");
      await comeBackWith("#google=expired");
      expect(text()).toContain("Google sign-in did not work.");
      expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
    });

    it("leaves a session alone when nothing came of going to Google, says so there, and not again later", async () => {
      server.google = true;
      sessionStorage.setItem(TOKEN_KEY, "another-account");
      await comeBackWith("#google_error=cancelled");
      expect(posted(exchange)).toHaveLength(0);
      expect(sessionStorage.getItem(TOKEN_KEY)).toBe("another-account");
      expect(text()).toContain("Your instances");
      expect(text()).toContain("Google sign-in was cancelled.");
      await click(button("Sign out"));
      expect(text()).not.toContain("Google sign-in was cancelled");
    });

    it("goes on to the second factor when the account has one, and keeps no session before it", async () => {
      server.google = true;
      server.exchange = "second-factor";
      await comeBackWith("#google=needs_second_factor");
      expect(text()).toContain("Two-factor authentication");
      expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
    });

    it("words a code that was refused, and leaves the form to try again or to use a password", async () => {
      server.google = true;
      server.exchange = "refused";
      await comeBackWith("#google=expired");
      expect(text()).toContain(
        "Google sign-in did not work. Try again, or use your email and password.",
      );
      expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
      expect(field("email")).toBeDefined();
      expect(button("Create account")!.disabled).toBe(false);
      expect(googleLink()).not.toBeNull();
    });

    it.each(["lost", "busy"] as const)(
      "words an exchange that is %s as 'not available', not as a refusal",
      async (how) => {
        server.google = true;
        server.exchange = how;
        await comeBackWith("#google=nobody_answers");
        expect(text()).toContain("Google sign-in is not available right now.");
        expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
      },
    );

    it.each([
      ["cancelled", "Google sign-in was cancelled."],
      [
        "exists",
        "An account with this email address already exists. Sign in with its email and password.",
      ],
      ["another", "This email is already in use. Sign in the way you first created your account."],
      ["limited", "Too many sign-ups from this address. Try again later."],
      ["unavailable", "Google sign-in is not available right now."],
      ["address", "This email address cannot be used for an account here."],
      ["unverified", "Google has not confirmed this email address"],
      ["failed", "Google sign-in did not work."],
      ["a_word_from_a_later_version", "Google sign-in did not work."],
    ])(
      "says what '%s' means, spends nothing and takes it out of the address",
      async (word, said) => {
        server.google = true;
        await comeBackWith(`#google_error=${word}`);
        expect(text()).toContain(said);
        expect(posted(exchange)).toHaveLength(0);
        expect(window.location.hash).toBe("");
        expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
      },
    );

    it("leaves a fragment that is not Google's alone, and a code of the wrong shape unspent", async () => {
      server.google = true;
      for (const hash of [
        "#something_else=1",
        `#google=${"a".repeat(129)}`,
        "#google=a b",
        "#google=",
      ]) {
        calls = [];
        history.replaceState(null, "", `/${hash}`);
        await mount();
        expect(posted(exchange), hash).toHaveLength(0);
        expect(window.location.hash, hash).not.toBe("");
        await act(async () => root.unmount());
        root = createRoot(container);
      }
    });
  });

  describe("an account that has no password of its own", () => {
    beforeEach(() => {
      sessionStorage.setItem(TOKEN_KEY, "session");
      server.password = false;
    });
    const instances = () => posted("/api/platform/instances");

    it("drops the optional password when direct sign-in is deselected", async () => {
      server.ownerLogin = true;
      await mount();
      expect(field("admin_password")).toBeNull();
      const toggle = container.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
      await click(toggle);
      await type(field("admin_password"), "discard this password");
      await click(toggle);
      expect(field("admin_password")).toBeNull();
      await click(button("Create"));
      expect(instances().map((c) => c.body)).toEqual([
        { name: "Example", plan: "solo", autonomy: 2 },
      ]);
    });

    it("is asked for the password to give its instance, twice, and says what it is for", async () => {
      await mount();
      expect(text()).toContain("Password for the instance");
      expect(text()).toContain(
        "Sign in to an instance with your email and the password you chose for it.",
      );
      expect(text()).not.toContain("with the same email and password");
      await type(field("name"), "Acme Trading");
      await type(field("admin_password"), "a long enough secret");
      await type(field("admin_confirm"), "a long enough secret");
      await click(button("Create"));
      expect(instances()).toHaveLength(1);
      expect(instances()[0]!.body).toEqual({
        name: "Acme Trading",
        plan: "solo",
        autonomy: 2,
        admin_password: "a long enough secret",
      });
      // Not kept in the page once it is sent.
      expect(field("admin_password").value).toBe("");
      expect(field("admin_confirm").value).toBe("");
    });

    it("sends nothing while the two boxes differ, says so and puts the cursor in the second one", async () => {
      await mount();
      await type(field("name"), "Acme Trading");
      await type(field("admin_password"), "a long enough secret");
      await type(field("admin_confirm"), "a long enough secreT");
      await click(button("Create"));
      expect(instances()).toHaveLength(0);
      expect(text()).toContain("The passwords do not match.");
      expect(document.activeElement).toBe(field("admin_confirm"));
      expect(field("name").value).toBe("Acme Trading");
    });

    it("is asked again when the server could not say, so the boxes come", async () => {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
      try {
        server.meFails = [0, 503];
        await act(async () => root.render(<App />));
        expect(field("admin_password")).toBeNull();
        await act(async () => vi.advanceTimersByTimeAsync(2000));
        expect(field("admin_password")).toBeNull();
        await act(async () => vi.advanceTimersByTimeAsync(4000));
        expect(field("admin_password")).not.toBeNull();
        await act(async () => vi.advanceTimersByTimeAsync(120_000));
        expect(calls.filter((c) => c.path === "/api/platform/me")).toHaveLength(3);
      } finally {
        vi.useRealTimers();
      }
    });

    it("gets the boxes when the server refuses for want of a password before the page knew", async () => {
      server.meFails = [0];
      await mount();
      expect(field("admin_password")).toBeNull();
      await type(field("name"), "Acme Trading");
      await click(button("Create"));
      expect(text()).toContain("Choose a password for the instance: your account has no password");
      expect(field("admin_password")).not.toBeNull();
      expect(field("name").value).toBe("Acme Trading");
      // Whose account it is was not said yet, and the page does not say "Signed in as ." for it.
      expect(text()).not.toContain("Signed in as");
      expect(text()).toContain(
        "Sign in to an instance with your email and the password you chose for it.",
      );
    });

    it("sends what a password manager put into the boxes without a keystroke", async () => {
      await mount();
      await type(field("name"), "Acme Trading");
      // The value alone changes, as when a browser fills a field: React hears nothing.
      const fill = (name: string, value: string) => {
        const box = field(name);
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(box, value);
      };
      fill("admin_password", "a long enough secret");
      fill("admin_confirm", "a long enough secret");
      await click(button("Create"));
      expect(instances()).toHaveLength(1);
      expect(instances()[0]!.body).toMatchObject({ admin_password: "a long enough secret" });
    });

    it("tells a password manager whose password it is", async () => {
      await mount();
      const user = field("username");
      expect(user.value).toBe("ada@example.test");
      expect(user.autocomplete).toBe("username");
      expect(user.hidden).toBe(true);
    });

    it("is not offered a second factor it could never turn off, and is told where its own is", async () => {
      await mount();
      await click(button("Security"));
      expect(document.body.textContent).toContain(
        "Turn on 2-Step Verification in your Google Account",
      );
      expect(calls.some((c) => c.path.startsWith("/api/platform/mfa"))).toBe(false);
    });

    it("does not complain about the second box while it is still being typed", async () => {
      await mount();
      await type(field("admin_password"), "a long enough secret");
      await type(field("admin_confirm"), "a long");
      expect(text()).not.toContain("The passwords do not match.");
      await leave(field("admin_confirm"));
      expect(text()).toContain("The passwords do not match.");
    });
  });

  describe("another account in the same page", () => {
    it("finds nothing of the one before it: no instance, no typed name, no error", async () => {
      server.emails = { session: "ada@example.test", fresh: "bob@example.test" };
      server.rows = [row({ name: "Adas Shop" })];
      sessionStorage.setItem(TOKEN_KEY, "session");
      await mount();
      expect(text()).toContain("Signed in as ada@example.test.");
      expect(text()).toContain("Adas Shop");
      server.create = "refuse";
      await type(field("name"), "status page");
      await click(button("Create"));
      expect(text()).toContain("reserved");
      await click(button("Sign out"));
      // Bob signs up in the same tab, and his list does not come (the server is restarting).
      server.instances = "lost";
      await type(field("email"), "bob@example.test");
      await type(field("password"), "a long enough secret");
      await type(field("confirm"), "a long enough secret");
      await click(button("Create account"));
      expect(text()).toContain("Signed in as bob@example.test.");
      expect(text()).not.toContain("Adas Shop");
      expect(text()).not.toContain("reserved");
      expect(container.querySelector("form.create")).toBeNull();
    });
  });

  describe("an account that has a password", () => {
    it("is not asked for another one, and sends none", async () => {
      sessionStorage.setItem(TOKEN_KEY, "session");
      await mount();
      expect(container.querySelector('input[name="admin_password"]')).toBeNull();
      expect(text()).toContain("Sign in to an instance with the same email and password.");
      await type(field("name"), "Acme Trading");
      await click(button("Create"));
      expect(posted("/api/platform/instances")[0]!.body).toEqual({
        name: "Acme Trading",
        plan: "solo",
        autonomy: 2,
      });
    });

    it("keeps the QR code and the recovery codes on the page while the page polls and says something", async () => {
      sessionStorage.setItem(TOKEN_KEY, "session");
      // An instance is being set up, so the page asks for the list every two seconds.
      server.rows = [row({ status: "provisioning", phase: "Queued", url: "" })];
      await mount();
      const lists = () =>
        calls.filter((c) => c.method === "GET" && c.path === "/api/platform/instances").length;
      const press = (name: string) =>
        click(
          [...document.body.querySelectorAll("button")].find(
            (b) => (b.textContent ?? "").trim() === name,
          ),
        );
      const page = () => document.body.textContent ?? "";
      await click(button("Security"));
      await press("Set up two-factor");
      expect(page()).toContain("Scan this code with an authenticator app");
      const before = lists();
      await act(async () => {
        await new Promise((done) => setTimeout(done, 2300));
      });
      expect(lists()).toBeGreaterThan(before);
      expect(page()).toContain("Scan this code with an authenticator app");
      const code = document.body.querySelector<HTMLInputElement>('input[name="code"]')!;
      await type(code, "123456");
      await press("Turn on");
      expect(page()).toContain("first-code");
      // The page says that they were copied (or could not be): they are shown only now, and stay.
      await press("Copy");
      expect(page()).toMatch(/Recovery codes copied|Could not copy/);
      expect(page()).toContain("first-code");
      expect(page()).toContain("second-code");
    });

    it("is taken to have one when the control plane does not say (an older control plane)", async () => {
      sessionStorage.setItem(TOKEN_KEY, "session");
      server.password = "unsaid";
      await mount();
      expect(container.querySelector('input[name="admin_password"]')).toBeNull();
    });
  });
});
