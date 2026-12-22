// @vitest-environment jsdom
// The sign-up app mounted for real, with a fake `fetch` that answers like the control plane and,
// where the point is a lost request, does not answer at all. The page must not freeze on "Loading
// plans…", stay busy after a rejected request, sign the person out because the network blinked,
// or hide from them what a name will become (D110, audit SGN9 and SGN12).
import { act } from "react";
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
  signup: "lost" | "limit" | "ok";
  rows: Record<string, unknown>[];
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
        return server.plans === "lost" ? lost() : json({ plans: [PLAN], billing: false });
      }
      if (path === "/api/platform/instances" && method === "GET") {
        if (server.instances === "lost") return lost();
        if (server.instances === "signed-out") return json({ error: "not signed in" }, 401);
        return json({ instances: server.rows });
      }
      if (path === "/api/platform/instances" && method === "POST") {
        if (server.create === "lost") return lost();
        if (server.create === "refuse")
          return json({ error: "that name is reserved, choose another" }, 400);
        const made = row({
          name: (body as { name: string }).name,
          status: "provisioning",
          phase: "Queued",
          url: "",
        });
        server.rows = [...server.rows, made];
        return json({ ...made, checkout_url: null });
      }
      if (path === "/api/platform/signup") {
        if (server.signup === "lost") return lost();
        if (server.signup === "limit")
          return json({ error: "too many sign-ups from this address, try again later" }, 429);
        return json({ token: "fresh" });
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
  server = { plans: "ok", instances: "ok", create: "ok", signup: "ok", rows: [] };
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
    expect(text()).toContain("too many sign-ups from this address, try again later");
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

describe("the back office of an instance that runs", () => {
  const backOfficeLink = () =>
    [...container.querySelectorAll<HTMLAnchorElement>("a")].find((a) =>
      (a.textContent ?? "").includes("Open back office"),
    );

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
