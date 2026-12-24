// @vitest-environment jsdom
// The writers of the instance settings (D110, audit API1 and UI10). The settings are one object that
// holds the theme, the apps, the language, the sign-in policy, the AI switches and more, and a save
// replaces all of it. A writer that saved what its page loaded earlier undid what was changed since:
// turn the assistant off or set Read only in Customize, AI, then set a theme for everyone, and the
// whole `ai` key was gone. Every writer now reads the object afresh, changes only its own keys and
// saves, and a read that fails stops it. The server here is a stub of `fetch` that holds the one
// settings text; the pages are given an empty copy, as a page is that loaded before the change.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import {
  resetDamagedSettings,
  settingsLimit,
  updateSettings,
  type ModuleMeta,
  type Settings,
} from "./api.ts";
import type { App } from "./Chrome.tsx";
import { Customize } from "./Customize.tsx";
import { AiSettings } from "./ai/AiSettings.tsx";
import { SetupCard } from "./SetupCard.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type Call = { command: string; body: Record<string, unknown> };

let container: HTMLDivElement;
let root: Root;
let calls: Call[];
/** The settings text the stub server holds. */
let stored: string;
/** A status makes `setting.get` answer with that error. */
let readFails: number | null;
/** A status makes `setting.update` answer with that error. */
let writeFails: number | null;
/** The server takes a turn of the event loop to answer `setting.get`, so two readers can overlap. */
let slowRead: boolean;
/** So many calls are taken and never answered: only the caller can end them. */
let hangs: number;

/** What a server that hangs gives: nothing, until the caller gives up. */
const never = (init?: RequestInit) =>
  new Promise<Response>((_, reject) =>
    init?.signal?.addEventListener("abort", () => reject(new Error("aborted"))),
  );

const json = (code: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status: code,
    headers: { "content-type": "application/json" },
  });

/** What an administrator left on the server: the AI switches are the ones that must survive. */
const AI = { enabled: false, autonomy: 0, disabled_modules: ["hr"] };
const held = () => ({
  ai: AI,
  theme: { accent: "#0a7a3c" },
  security: { require_mfa_for_all: true },
  // A key this code has never heard of: a later version, an operator, another tool.
  mystery: { keep: ["me"] },
});

beforeEach(async () => {
  calls = [];
  stored = JSON.stringify(held());
  readFails = null;
  writeFails = null;
  slowRead = false;
  hangs = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const m = /^\/api\/([a-z_]+)\/([a-z_]+)/.exec(String(url));
      if (!m) return json(404, {});
      const command = `${m[1]}.${m[2]}`;
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      calls.push({ command, body });
      if (hangs > 0) {
        hangs--;
        return never(init);
      }
      switch (command) {
        case "setting.get":
          if (slowRead) await new Promise((r) => setTimeout(r, 0));
          return readFails
            ? json(readFails, { error: "the server is down" })
            : json(200, { value: { id: "instance", value: stored } });
        case "setting.update":
          if (writeFails) return json(writeFails, { error: "refused" });
          stored = String(body.value);
          return json(200, { value: { id: "instance", value: stored } });
        case "user_account.list":
          return json(200, { value: [] });
        case "ai.status":
          return json(200, { value: { enabled: true, configured: true, autonomy: 0 } });
        case "ai.autonomy_get":
          return json(200, { value: { level: 0, stored: true } });
        case "ai.autonomy_set":
          return json(200, { value: {} });
        default:
          return json(404, {});
      }
    }),
  );
  provideCatalogue("en", {});
  await setLanguage("en", false);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));
/** Let the pending requests finish: the chains are microtasks, a turn of the event loop drains them. */
const settled = async () => {
  for (let i = 0; i < 4; i++) await settle();
};
const mount = async (el: React.ReactNode) => {
  await act(async () => root.render(el));
  await settled();
};
const button = (name: string) =>
  [...document.querySelectorAll<HTMLElement>("button")].find(
    (b) => b.getAttribute("aria-label") === name || b.textContent?.trim() === name,
  );
const click = async (el: Element | null | undefined) => {
  expect(el, "the control is on the screen").toBeTruthy();
  await act(async () => (el as HTMLElement).click());
  await settled();
};
/** The switch or checkbox whose label reads `text`. */
const toggle = (text: string) =>
  [...document.querySelectorAll<HTMLLabelElement>("label")]
    .find((l) => l.textContent?.trim() === text)
    ?.querySelector<HTMLInputElement>("input");

const updates = () => calls.filter((c) => c.command === "setting.update");
/** The object the one `setting.update` of a test sent. */
const sent = (): Record<string, unknown> => {
  expect(updates()).toHaveLength(1);
  return JSON.parse(String(updates()[0]!.body.value)) as Record<string, unknown>;
};

describe("updateSettings", () => {
  it("changes the keys the caller owns and keeps every other key as the server holds it", async () => {
    const r = await updateSettings("tok", () => ({ language: "sv" }));
    expect(r.kind).toBe("ok");
    expect(sent()).toEqual({ ...held(), language: "sv" });
    // What it hands on is what was saved.
    expect(r.kind === "ok" && r.settings).toEqual({ ...held(), language: "sv" });
    expect(JSON.parse(stored)).toEqual({ ...held(), language: "sv" });
  });

  it("gives the caller the settings as they are now, not as a page loaded them", async () => {
    stored = JSON.stringify({ ...held(), currency: "SEK" });
    let seen: Settings | undefined;
    await updateSettings("tok", (fresh) => {
      seen = fresh;
      return {};
    });
    expect(seen).toEqual({ ...held(), currency: "SEK" });
  });

  it("sends nothing when the read fails, whatever the status", async () => {
    for (const status of [429, 500, 401, 404]) {
      calls = [];
      readFails = status;
      const r = await updateSettings("tok", () => ({ language: "sv" }));
      expect(r.kind, String(status)).toBe("error");
      expect(updates(), String(status)).toEqual([]);
    }
    expect(JSON.parse(stored)).toEqual(held());
  });

  it("sends nothing when what it read is not a JSON object", async () => {
    for (const text of ["not json at all", "[]", "null", "7", '"text"', ""]) {
      calls = [];
      stored = text;
      const r = await updateSettings("tok", () => ({ language: "sv" }));
      expect(r.kind, text).toBe("error");
      expect(updates(), text).toEqual([]);
    }
  });

  it("gives up on a call that is never answered, so the next save is not held back", async () => {
    const usual = settingsLimit.ms;
    settingsLimit.ms = 30;
    try {
      hangs = 1; // the read of the first
      const first = updateSettings("tok", () => ({ language: "sv" }));
      const second = updateSettings("tok", () => ({ language: "fi" }));
      expect((await first).kind).toBe("error");
      expect((await second).kind).toBe("ok");
      expect(JSON.parse(stored).language).toBe("fi");
      calls = [];
      slowRead = false;
      const third = updateSettings("tok", () => {
        hangs = 1; // the save of the third
        return { language: "es" };
      });
      const fourth = updateSettings("tok", () => ({ currency: "SEK" }));
      expect((await third).kind).toBe("error");
      expect((await fourth).kind).toBe("ok");
      // It was asked once: a call that ran out of time is not repeated.
      expect(calls.map((c) => c.command)).toEqual([
        "setting.get",
        "setting.update",
        "setting.get",
        "setting.update",
      ]);
    } finally {
      settingsLimit.ms = usual;
    }
  });

  it("says so when the save is refused, and changes nothing it did not send", async () => {
    writeFails = 403;
    const r = await updateSettings("tok", () => ({ language: "sv" }));
    expect(r.kind).toBe("error");
    expect(JSON.parse(stored)).toEqual(held());
  });

  it("runs two calls of one tab one after the other, so the second reads what the first saved", async () => {
    slowRead = true;
    const first = updateSettings("tok", (fresh) => ({ apps: { ...fresh.apps, order: ["a"] } }));
    const second = updateSettings("tok", (fresh) => ({ currency: "SEK", apps: fresh.apps }));
    const [a, b] = await Promise.all([first, second]);
    expect([a.kind, b.kind]).toEqual(["ok", "ok"]);
    expect(calls.map((c) => c.command)).toEqual([
      "setting.get",
      "setting.update",
      "setting.get",
      "setting.update",
    ]);
    // Neither undid the other.
    expect(JSON.parse(stored)).toEqual({ ...held(), apps: { order: ["a"] }, currency: "SEK" });
  });

  it("goes on after a call that failed", async () => {
    readFails = 500;
    expect((await updateSettings("tok", () => ({}))).kind).toBe("error");
    readFails = null;
    expect((await updateSettings("tok", () => ({ language: "fi" }))).kind).toBe("ok");
    expect(JSON.parse(stored).language).toBe("fi");
  });
});

describe("settings that cannot be read", () => {
  it("are replaced by the defaults when an administrator asks for it", async () => {
    for (const text of ["not json at all", "[]", "null", '"text"', ""]) {
      stored = text;
      const r = await resetDamagedSettings("tok");
      expect(r, text).toEqual({ kind: "ok", settings: {} });
      expect(stored, text).toBe("{}");
    }
    // Every writer works again.
    expect((await updateSettings("tok", () => ({ language: "fi" }))).kind).toBe("ok");
    expect(JSON.parse(stored)).toEqual({ language: "fi" });
  });

  it("are never emptied when they turn out to be readable, or when nobody knows", async () => {
    expect(await resetDamagedSettings("tok")).toEqual({ kind: "ok", settings: held() });
    readFails = 500;
    expect((await resetDamagedSettings("tok")).kind).toBe("error");
    readFails = null;
    expect(updates()).toEqual([]);
    expect(JSON.parse(stored)).toEqual(held());
  });

  it("are said in Customize, with the way out, and it asks first", async () => {
    stored = "not json at all";
    const onSettings = vi.fn();
    await openCustomize("theme", { onSettings, damaged: true });
    expect(document.body.textContent).toContain("The settings of this instance cannot be read");
    await click(button("Start again from the defaults"));
    expect(updates()).toEqual([]);
    writeFails = 500;
    await click(button("Start again"));
    expect(document.querySelector("[role=alertdialog] [role=alert]")?.textContent).toBe(
      "Could not save",
    );
    writeFails = null;
    calls = [];
    await click(button("Start again"));
    expect(sent()).toEqual({});
    expect(onSettings).toHaveBeenCalledWith({});
    expect(document.querySelector("[role=alertdialog]")).toBeNull();
  });
});

const none = () => {};

/** Customize on one tab, as an administrator, with a copy of the settings that knows nothing. */
async function openCustomize(
  tab: string,
  extra: {
    apps?: App[];
    damaged?: boolean;
    onSettings?: (s: Settings) => void;
    notify?: (t: string, k?: string) => void;
  } = {},
) {
  await mount(
    <Customize
      token="tok"
      tab={tab}
      section=""
      anchor=""
      apps={extra.apps ?? []}
      modules={[]}
      settings={{}}
      settingsDamaged={extra.damaged}
      isAdmin
      me="ann@example.test"
      modulesRoute={{ tab: "installed", id: "", panel: "overview" }}
      goModules={none}
      go={none}
      goSection={none}
      goAnchor={none}
      onSettings={extra.onSettings ?? none}
      onModulesChanged={none}
      notify={extra.notify ?? none}
    />,
  );
}

const crm: App = {
  id: "crm",
  name: "CRM",
  color: "#112233",
  module: { id: "crm", name: "CRM", models: [] } as ModuleMeta,
};

describe("Customize, with a page that loaded the settings before the AI was changed", () => {
  it("'Set for everyone' (Theme) keeps the AI switches, the policy and unknown keys", async () => {
    const onSettings = vi.fn();
    await openCustomize("theme", { onSettings });
    await click(button("Set for everyone"));
    const body = sent();
    expect(body.ai).toEqual(AI);
    expect(body.security).toEqual({ require_mfa_for_all: true });
    expect(body.mystery).toEqual({ keep: ["me"] });
    expect(body.theme).toBeTruthy();
    // The page's own copy follows what the server holds now.
    expect(onSettings).toHaveBeenCalledTimes(1);
    expect(onSettings.mock.calls[0]![0]).toEqual(body);
  });

  it("'Set instance default' (language and currency) keeps them too", async () => {
    const onSettings = vi.fn();
    await openCustomize("theme", { onSettings });
    await click(button("Set instance default"));
    const body = sent();
    expect(body).toMatchObject({
      ai: AI,
      language: "en",
      currency: "EUR",
      theme: { accent: "#0a7a3c" },
    });
    expect(body.mystery).toEqual({ keep: ["me"] });
    expect(onSettings.mock.calls[0]![0]).toEqual(body);
  });

  it("the Apps tab keeps them, and changes a layout the server holds now, not the page's", async () => {
    stored = JSON.stringify({
      ...held(),
      // Another administrator coloured the app after this page loaded.
      apps: { colors: { crm: "#abcdef" }, names: { crm: "Customers" } },
    });
    await openCustomize("apps", { apps: [crm] });
    await click(toggle("Shown"));
    const body = sent();
    expect(body.ai).toEqual(AI);
    expect(body.apps).toEqual({
      colors: { crm: "#abcdef" },
      names: { crm: "Customers" },
      hidden: ["crm"],
    });
    expect(body.mystery).toEqual({ keep: ["me"] });
  });

  it("a colour is saved once, when the choice is made, and shown on the way", async () => {
    await openCustomize("apps", { apps: [crm] });
    const colour = document.querySelector<HTMLInputElement>('input[type="color"]')!;
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!;
    // A drag through the picker: the browser sends `input` for each step, and `change` at the end.
    for (const step of ["#111111", "#222222", "#333333"]) {
      await act(async () => {
        setValue.set!.call(colour, step);
        colour.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await settled();
      expect(colour.value).toBe(step);
    }
    expect(updates()).toEqual([]);
    await act(async () => void colour.dispatchEvent(new Event("change", { bubbles: true })));
    await settled();
    expect(sent()).toEqual({ ...held(), apps: { colors: { crm: "#333333" } } });
  });

  it("'Reset the launcher' empties the layout and nothing else", async () => {
    stored = JSON.stringify({ ...held(), apps: { order: ["crm"], hidden: ["x"] } });
    await openCustomize("apps", { apps: [crm] });
    await click(button("Reset the launcher"));
    expect(sent()).toEqual({ ...held(), apps: {} });
  });

  it("does not save, and says so, when the settings cannot be read", async () => {
    readFails = 500;
    const notify = vi.fn();
    await openCustomize("theme", { notify });
    await click(button("Set for everyone"));
    await click(button("Set instance default"));
    expect(updates()).toEqual([]);
    expect(notify).toHaveBeenCalledTimes(2);
    expect(notify).toHaveBeenCalledWith("Could not save", "error");
    expect(JSON.parse(stored)).toEqual(held());
  });

  it("the Apps tab does not save either", async () => {
    readFails = 500;
    const notify = vi.fn();
    await openCustomize("apps", { apps: [crm], notify });
    await click(toggle("Shown"));
    await click(button("Reset the launcher"));
    expect(updates()).toEqual([]);
    expect(notify).toHaveBeenCalledWith("Could not save", "error");
  });
});

describe("Customize, Security, the sign-in policy", () => {
  it("keeps the AI switches and the other keys of a policy, and the one that was set elsewhere", async () => {
    const onSettings = vi.fn();
    await openCustomize("security", { onSettings });
    await click(toggle("Require 2FA for admins"));
    const body = sent();
    expect(body.ai).toEqual(AI);
    expect(body.theme).toEqual({ accent: "#0a7a3c" });
    expect(body.mystery).toEqual({ keep: ["me"] });
    // The switch that moved wins; the other is what the server holds (true), not what the page showed.
    expect(body.security).toEqual({ require_mfa_for_admins: false, require_mfa_for_all: true });
    expect(onSettings.mock.calls[0]![0]).toEqual(body);
  });

  it("does not save when the settings cannot be read", async () => {
    readFails = 500;
    const notify = vi.fn();
    await openCustomize("security", { notify });
    await click(toggle("Require 2FA for everyone"));
    expect(updates()).toEqual([]);
    expect(notify).toHaveBeenCalledWith("Could not save", "error");
  });
});

describe("the set-up card", () => {
  const card = (onSettings: (s: Settings) => void, notify?: (t: string, k?: string) => void) =>
    mount(
      <SetupCard
        token="tok"
        settings={{}}
        onSettings={onSettings}
        hasContacts={false}
        notify={notify}
      />,
    );

  it("hides itself without touching the AI switches", async () => {
    const onSettings = vi.fn();
    await card(onSettings);
    await click(button("Hide"));
    const body = sent();
    expect(body).toEqual({ ...held(), setup: { dismissed: true } });
    expect(onSettings.mock.calls[0]![0]).toEqual(body);
  });

  it("saves nothing, and says so, when the settings cannot be read", async () => {
    const onSettings = vi.fn();
    const notify = vi.fn();
    await card(onSettings, notify);
    readFails = 500;
    await click(button("Hide"));
    expect(updates()).toEqual([]);
    expect(onSettings).not.toHaveBeenCalled();
    expect(notify).toHaveBeenCalledWith("Could not save", "error");
  });
});

describe("Customize, AI", () => {
  const screen = (onSettings: (s: Settings) => void, notify: (t: string, k?: string) => void) =>
    mount(<AiSettings token="tok" notify={notify} onSettings={onSettings} />);

  it("turns the assistant on without touching the level, the modules kept from it or any other setting", async () => {
    const onSettings = vi.fn();
    await screen(onSettings, none);
    expect(toggle("Turn the AI assistant on")?.checked).toBe(false);
    await click(toggle("Turn the AI assistant on"));
    const body = sent();
    expect(body).toEqual({ ...held(), ai: { ...AI, enabled: true } });
    expect(onSettings.mock.calls[0]![0]).toEqual(body);
    expect(toggle("Turn the AI assistant on")?.checked).toBe(true);
  });

  it("sends nothing, and says so, when the settings cannot be read when the switch is flipped", async () => {
    const onSettings = vi.fn();
    const notify = vi.fn();
    await screen(onSettings, notify);
    readFails = 500;
    await click(toggle("Turn the AI assistant on"));
    expect(updates()).toEqual([]);
    expect(onSettings).not.toHaveBeenCalled();
    expect(notify).toHaveBeenCalledWith("The setting could not be saved. Try again.", "error");
    // Nothing was saved, so the switch still says what the server holds.
    expect(toggle("Turn the AI assistant on")?.checked).toBe(false);
    expect(JSON.parse(stored)).toEqual(held());
  });

  it("shows an error with a retry instead of a switch drawn from defaults when the first read failed, and saves nothing", async () => {
    readFails = 500;
    const notify = vi.fn();
    await screen(none, notify);
    // No switch is drawn "on" from a read that failed: there is nothing to flip over the object.
    expect(toggle("Turn the AI assistant on")).toBeUndefined();
    expect(document.body.textContent).toContain("The AI settings could not be read.");
    expect(updates()).toEqual([]);
    readFails = null;
    await click(button("Try again"));
    // Read again, the screen shows what the server holds (off), and still nothing was written.
    expect(toggle("Turn the AI assistant on")?.checked).toBe(false);
    expect(updates()).toEqual([]);
  });

  it("hands the settings on after the level is saved, which lives in them", async () => {
    const onSettings = vi.fn();
    await screen(onSettings, none);
    // The server stores the level in the `ai` key itself; the stub does as the server does.
    const answer = vi.mocked(fetch).getMockImplementation()!;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (String(url).startsWith("/api/ai/autonomy_set")) {
          const level = (JSON.parse(String(init?.body)) as { level: number }).level;
          const now = JSON.parse(stored) as { ai: Record<string, unknown> };
          stored = JSON.stringify({ ...now, ai: { ...now.ai, autonomy: level } });
        }
        return answer(url, init);
      }),
    );
    const slider = document.querySelector<HTMLElement>("[role=slider]")!;
    await act(async () =>
      slider.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }),
      ),
    );
    await click(button("Save"));
    expect(onSettings).toHaveBeenCalledTimes(1);
    expect(onSettings.mock.calls[0]![0]).toEqual({ ...held(), ai: { ...AI, autonomy: 1 } });
  });
});
