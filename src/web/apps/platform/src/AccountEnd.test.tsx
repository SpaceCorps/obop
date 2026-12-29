// @vitest-environment jsdom
// A person deletes their account (D115) in the sign-up app, mounted for real against a fake control
// plane: what they read before, what they are asked, what is sent, what they read afterwards, and
// that all of it is in their language.
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage, type Lang } from "@obop/ui";
import { App } from "./App.tsx";
import { readProviderReturn } from "./google.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const here = dirname(fileURLToPath(import.meta.url));
const read = (lang: Lang): Record<string, string> =>
  JSON.parse(readFileSync(resolve(here, "../locales", lang, "messages.json"), "utf8"));

const TOKEN_KEY = "obop-platform-token";
const EMAIL = "ada@example.test";
const instance = (over: Record<string, unknown>) => ({
  slug: "x",
  status: "running",
  url: "https://obop-x.fake.test",
  error: "",
  phase: "",
  plan: "trial",
  autonomy: 2,
  paid_until: 0,
  trial_ends_at: 0,
  ai: false,
  billing: false,
  ...over,
});

let server: {
  password: boolean;
  factor: boolean;
  /** What the deletion answers: the status and the body. */
  answer: [number, unknown];
  instances: Record<string, unknown>[];
};
let sent: { path: string; body: Record<string, unknown> }[];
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
const dialog = () => document.body.querySelector<HTMLElement>('[role="dialog"]');
const button = (name: string, within: ParentNode = document.body) =>
  [...within.querySelectorAll<HTMLButtonElement>("button")].find(
    (b) => (b.textContent ?? "").trim() === name,
  );
const click = async (el: Element | null | undefined) => {
  await act(async () => {
    (el as HTMLElement).click();
  });
  await settle();
};
const field = (name: string) =>
  dialog()!.querySelector<HTMLInputElement>(`input[name="${name}"]`) ?? undefined;
const type = (name: string, value: string) => {
  field(name)!.value = value;
};
/** From the page to the dialog, in the words of a language. */
async function open(words: Record<string, string> = {}) {
  const w = (s: string) => words[s] ?? s;
  await click(button(w("Security")));
  await click(button(w("Delete account"), dialog()!));
}

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  sessionStorage.clear();
  sessionStorage.setItem(TOKEN_KEY, "session");
  server = {
    password: true,
    factor: false,
    answer: [200, { deleted: false, instances: 2 }],
    instances: [
      instance({ id: "a", name: "Engines", plan: "solo", billing: true }),
      instance({ id: "b", name: "Tryout", trial_ends_at: 1_900_000_000 }),
    ],
  };
  sent = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const path = String(url);
      if (init?.method === "POST") {
        sent.push({ path, body: JSON.parse(String(init.body)) });
        return json(server.answer[1], server.answer[0]);
      }
      if (path === "/api/platform/plans")
        return json({
          plans: [],
          billing: false,
          plans_open: false,
          trial: { days: 14, open: true },
          google: true,
        });
      if (path === "/api/platform/instances") return json({ instances: server.instances });
      if (path === "/api/platform/me") return json({ email: EMAIL, password: server.password });
      if (path === "/api/platform/mfa")
        return json({
          available: true,
          enabled: server.factor,
          pending: false,
          recovery_remaining: server.factor ? 8 : 0,
          limited: false,
        });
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

describe("an account with a password", () => {
  it("puts the keyboard where the password is typed, and back where it was", async () => {
    await mount();
    // As a click does: the button has the focus, and gets it back when the first dialog makes way
    // for the second one.
    const opener = button("Security")!;
    opener.focus();
    await open();
    expect(document.activeElement).toBe(field("password"));
    await click(button("Cancel"));
    expect(document.activeElement).toBe(opener);
  });

  it("lists what goes and what stays, and cancelling changes nothing", async () => {
    await mount();
    await open();
    const goes = [...dialog()!.querySelectorAll("li")].map((l) => l.textContent);
    expect(goes).toEqual([
      `Your account ${EMAIL}. You are signed out everywhere.`,
      "The instance Engines with everything in it. Its subscription is cancelled.",
      "The instance Tryout with everything in it.",
    ]);
    expect(dialog()!.textContent).toContain("This cannot be undone.");
    expect(dialog()!.textContent).toContain("Backups hold your data until they are replaced.");
    expect(field("password")!.required).toBe(true);
    expect(field("code"), "no second factor is on").toBeUndefined();
    await click(button("Cancel"));
    expect(dialog()).toBeNull();
    expect(sent).toEqual([]);
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("session");
  });

  it("sends the password, signs out, and says that the instances go first", async () => {
    await mount();
    await open();
    type("password", "correct horse battery");
    await click(button("Delete account", dialog()!));
    expect(sent).toEqual([
      { path: "/api/platform/account/delete", body: { password: "correct horse battery" } },
    ]);
    expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
    expect(text()).toContain("Your account is being deleted.");
    expect(text()).toContain("Its instances are taken down first");
    expect(text()).toContain("Create your account");
  });

  it("says that the account is gone when nothing had to be taken down", async () => {
    server.instances = [];
    server.answer = [200, { deleted: true, instances: 0 }];
    await mount();
    await open();
    expect(dialog()!.querySelectorAll("li")).toHaveLength(1);
    type("password", "correct horse battery");
    await click(button("Delete account", dialog()!));
    expect(text()).toContain("Your account is deleted.");
    expect(text()).not.toContain("Its instances are taken down first");
  });

  it("keeps the person and the account when the password is wrong", async () => {
    server.answer = [401, { error: "that password is not right", code: "invalid_password" }];
    await mount();
    await open();
    type("password", "guess");
    await click(button("Delete account", dialog()!));
    expect(dialog()!.textContent).toContain("That password is not right.");
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("session");
    expect(button("Delete account", dialog()!)!.disabled).toBe(false);
  });

  it("words what the server says about an account that cannot go", async () => {
    server.answer = [
      400,
      { error: "an administrator account cannot be deleted here", code: "invalid_input" },
    ];
    await mount();
    await open();
    type("password", "correct horse battery");
    await click(button("Delete account", dialog()!));
    // English shows the server's own sentence, every other language the app's words for it.
    expect(dialog()!.textContent).toContain("An administrator account cannot be deleted here");
    provideCatalogue("de", read("de"));
    await act(async () => setLanguage("de", false));
    expect(dialog()!.textContent).toContain("Ein Administratorkonto kann hier nicht");
  });

  it("asks for the second factor too, a code or a recovery code", async () => {
    server.factor = true;
    await mount();
    await open();
    type("password", "pw");
    act(() => {
      type("code", "123 456");
      field("code")!.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click(button("Delete account", dialog()!));
    await mount();
    expect(sent.at(-1)!.body).toEqual({ password: "pw", code: "123456" });

    sessionStorage.setItem(TOKEN_KEY, "session");
    await act(async () => root.unmount());
    root = createRoot(container);
    await mount();
    await open();
    await click(button("Use a recovery code", dialog()!));
    type("password", "pw");
    type("code", "abcd-efgh");
    await click(button("Delete account", dialog()!));
    expect(sent.at(-1)!.body).toEqual({ password: "pw", recovery_code: "abcd-efgh" });
  });
});

describe("an account that signs in with Google", () => {
  beforeEach(() => {
    server.password = false;
  });

  it("goes to Google first: no password is asked for, and nothing can be deleted yet", async () => {
    await mount();
    await open();
    expect(field("password")).toBeUndefined();
    expect(button("Delete account", dialog()!)).toBeUndefined();
    const link = [...dialog()!.querySelectorAll("a")].find((a) =>
      (a.textContent ?? "").includes("Confirm with Google"),
    )!;
    expect(link.getAttribute("href")).toBe("/api/platform/google/confirm");
  });

  it("comes back to the same question, and only the button deletes", async () => {
    await mount("/#google_confirm=proof_1");
    expect(window.location.hash, "the proof is not left in the address").toBe("");
    expect(sessionStorage.getItem(TOKEN_KEY), "still signed in").toBe("session");
    expect(sent).toEqual([]);
    expect(dialog()!.textContent).toContain("Delete your account?");
    expect(dialog()!.textContent).toContain("Google confirmed that it is you.");
    await click(button("Delete account", dialog()!));
    expect(sent).toEqual([
      { path: "/api/platform/google/delete-account", body: { proof: "proof_1" } },
    ]);
    expect(sessionStorage.getItem(TOKEN_KEY)).toBeNull();
    expect(text()).toContain("Your account is being deleted.");
  });

  it("goes to Google again when the proof is used up", async () => {
    server.answer = [401, { error: "expired", code: "mfa_expired" }];
    await mount("/#google_confirm=proof_1");
    await click(button("Delete account", dialog()!));
    expect(dialog()!.textContent).toContain("Confirm with Google again.");
    expect(button("Delete account", dialog()!)).toBeUndefined();
    expect(dialog()!.textContent).toContain("Confirm with Google");
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("session");
  });

  it("says so when it was another Google account", async () => {
    await mount("/#google_error=not_yours");
    expect(text()).toContain("That is not the Google account you sign in with here.");
    expect(dialog()).toBeNull();
    expect(sessionStorage.getItem(TOKEN_KEY)).toBe("session");
  });

  it("does nothing with a proof when the session ended meanwhile", async () => {
    sessionStorage.clear();
    await mount("/#google_confirm=proof_1");
    expect(text()).toContain("You are not signed in");
    expect(sent).toEqual([]);
    expect(button("Create account")).toBeDefined();
  });

  it("reads a proof for what it is and not for a sign-in", () => {
    expect(readProviderReturn("#google_confirm=abc-1_2")).toEqual({
      provider: "google",
      confirm: "abc-1_2",
    });
    expect(readProviderReturn("#google=abc")).toEqual({ provider: "google", code: "abc" });
    expect(readProviderReturn("#google_confirm=")).toBeNull();
    expect(readProviderReturn("#google_confirm=a b")).toBeNull();
  });
});

describe("in the person's language", () => {
  const LANGS: Lang[] = ["de", "fr", "pl", "fi", "sv", "es"];
  for (const lang of LANGS) {
    it(`${lang}: the question and the end say nothing in English`, async () => {
      const words = read(lang);
      provideCatalogue(lang, words);
      await setLanguage(lang, false);
      await mount();
      await open(words);
      const asked = dialog()!.textContent ?? "";
      for (const english of ["Delete", "This is", "Your account", "with everything", "Backups"])
        expect(asked, english).not.toContain(english);
      expect(asked).toContain("Engines");
      expect(asked).toContain(EMAIL);
      expect(/[{}]/.test(asked), asked).toBe(false);
      type("password", "pw");
      await click(button(words["Delete account"]!, dialog()!));
      expect(text()).toContain(words["Your account is being deleted."]!);
      expect(text()).not.toContain("Your account is being deleted.");
    });
  }
});
