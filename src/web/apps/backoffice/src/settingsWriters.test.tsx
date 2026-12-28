// @vitest-environment jsdom
// The writers of the instance settings (D110, audit API1 and UI10). The settings are one object that
// holds the theme, the apps, the language, the sign-in policy and more, and a save replaces all of
// it. A writer that saved what its page loaded earlier undid what was changed since: a theme set for
// everyone took the whole `ai` key away, when the assistant's switches were still kept in it. Every
// writer now reads the object afresh, changes only its own keys and saves, and a read that fails
// stops it. The assistant's settings have a row and commands of their own (D118), and its screen does
// not write this object at all; an `ai` key that an instance still has goes back as it was, because
// the server refuses to have it changed here. The server is a stub of `fetch` that holds the one
// settings text; the pages are given an empty copy, as a page is that loaded before the change.
import { act, useState } from "react";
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
import { buildApps, type App } from "./Chrome.tsx";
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
/** What `instance_brand.get` answers: whether a brand exists. */
let brandSet: boolean;
/** What `ai.status` answers for `configured`. */
let aiConfigured: boolean;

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

/** What an administrator left on the server; `ai` is where the assistant's settings used to be. */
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
  brandSet = false;
  aiConfigured = true;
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
        case "instance_brand.get":
          return json(200, { value: { name: brandSet ? "Tidewerk" : "", set: brandSet } });
        case "user_account.list":
          return json(200, { value: [] });
        case "ai.status":
        case "ai.configure":
          return json(200, {
            value: {
              enabled: true,
              switched_on: true,
              configured: aiConfigured,
              autonomy: 0,
              model: "model-a",
              models: ["model-a", "model-b"],
            },
          });
        case "ai.autonomy_set":
          return json(200, { value: {} });
        case "ai.autonomy_get":
          return json(200, { value: { level: 2, stored: false } });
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

const MODULES = [
  { id: "crm", name: "CRM", models: [] },
  { id: "helpdesk", name: "Helpdesk", models: [] },
  { id: "ai", name: "AI assistant", models: [], launcher: false },
] as unknown as ModuleMeta[];

/** The Apps tab the way the shell holds it: the apps follow the settings after every save. */
function Shell(p: { notify: (t: string, k?: string) => void; start: Settings }) {
  const [settings, setSettings] = useState<Settings>(p.start);
  return (
    <Customize
      token="tok"
      tab="apps"
      section=""
      anchor=""
      apps={buildApps(MODULES, settings, true)}
      modules={MODULES}
      settings={settings}
      isAdmin
      me="ann@example.test"
      modulesRoute={{ tab: "installed", id: "", panel: "overview" }}
      goModules={none}
      go={none}
      goSection={none}
      goAnchor={none}
      onSettings={setSettings}
      onModulesChanged={none}
      notify={p.notify}
    />
  );
}

/** The name field of an app, found by its own label. */
const nameField = (name: string) =>
  document.querySelector<HTMLInputElement>(`input[aria-label="Name of ${name}"]`)!;
const nameFields = () =>
  [...document.querySelectorAll<HTMLInputElement>('input[aria-label^="Name of "]')].map(
    (i) => i.value,
  );
const typeInto = async (input: HTMLInputElement, value: string) => {
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  await act(async () => {
    input.focus();
    set.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
};
const press = async (input: HTMLInputElement, key: string) => {
  await act(async () => {
    input.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  });
  await settled();
};
const leave = async (input: HTMLInputElement) => {
  await act(async () => input.blur());
  await settled();
};
const layoutNow = () => (JSON.parse(stored) as Settings).apps ?? {};

describe("Customize, Apps, the name of an app", () => {
  const open = async (names: Record<string, string> = {}, notify = vi.fn()) => {
    stored = JSON.stringify({ ...held(), apps: { names } });
    await mount(<Shell notify={notify} start={{ apps: { names } }} />);
    return notify;
  };

  it("goes back to the app's own name when the field is emptied, blanked or typed again", async () => {
    for (const typed of ["", "   ", "CRM"]) {
      const notify = await open({ crm: "Customers" });
      await typeInto(nameField("Customers"), typed);
      await leave(nameField("Customers"));
      expect(layoutNow().names).toEqual({});
      expect(nameField("CRM").value).toBe("CRM");
      expect(notify).toHaveBeenCalledWith("CRM has its own name again");
      act(() => root.unmount());
      root = createRoot(container);
    }
  });

  it("saves once for Enter, says so, and keeps the row where it was", async () => {
    const notify = await open();
    expect(nameFields()).toEqual(["CRM", "Helpdesk"]);
    await typeInto(nameField("CRM"), "  Zeta ");
    await press(nameField("CRM"), "Enter");
    expect(updates()).toHaveLength(1);
    expect(layoutNow().names).toEqual({ crm: "Zeta" });
    expect(notify).toHaveBeenCalledWith("Saved");
    // The launcher sorts by name, the open tab does not move rows about.
    expect(nameFields()).toEqual(["Zeta", "Helpdesk"]);
  });

  it("puts the old name back on Escape and saves nothing", async () => {
    await open();
    await typeInto(nameField("CRM"), "Nothing");
    await press(nameField("CRM"), "Escape");
    expect(nameField("CRM").value).toBe("CRM");
    await leave(nameField("CRM"));
    expect(updates()).toEqual([]);
  });

  it("lists only the apps that are on the launcher", async () => {
    await open();
    expect(nameFields()).toEqual(["CRM", "Helpdesk"]);
  });

  it("reorders with the arrows and restores the default order on a reset", async () => {
    await open();
    await click(button("Move Helpdesk up"));
    expect(nameFields()).toEqual(["Helpdesk", "CRM"]);
    expect(layoutNow().order).toEqual(["helpdesk", "crm"]);
    await click(button("Reset the launcher"));
    expect(nameFields()).toEqual(["CRM", "Helpdesk"]);
  });

  it("shows the app's own name when the stored name is empty", async () => {
    const [app] = buildApps(MODULES, { apps: { names: { helpdesk: "" } } }, false).filter(
      (a) => a.id === "helpdesk",
    );
    expect(app!.name).toBe("Helpdesk");
  });
});

describe("Customize, Theme, my own colour", () => {
  afterEach(() => localStorage.clear());

  it("is kept the moment it is clicked, and says so, without a button to save", async () => {
    const notify = vi.fn();
    await openCustomize("theme", { notify });
    await click(button("Green"));
    const mine = JSON.parse(localStorage.getItem("obop-theme") ?? "{}") as { accent?: string };
    expect(mine.accent).toBeTruthy();
    expect(mine.accent).not.toBe("#6d3fd0");
    expect(notify).toHaveBeenCalledWith("Saved for you");
    expect(button("Save for me")).toBeUndefined();
    expect(button("Reset mine")).toBeTruthy();
  });

  it("keeps only what was chosen, so the rest goes on following the instance", async () => {
    await openCustomize("theme", { notify: vi.fn() });
    await click(button("Dark"));
    expect(JSON.parse(localStorage.getItem("obop-theme") ?? "{}")).toEqual({ mode: "dark" });
    await click(button("Green"));
    expect(Object.keys(JSON.parse(localStorage.getItem("obop-theme") ?? "{}")).sort()).toEqual([
      "accent",
      "mode",
    ]);
  });

  it("says it once for a colour picked in the colour picker, not at every step of a drag", async () => {
    const notify = vi.fn();
    await openCustomize("theme", { notify });
    const colour = document.querySelector<HTMLInputElement>('input[type="color"]')!;
    const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    for (const step of ["#111111", "#222222"]) {
      await act(async () => {
        set.call(colour, step);
        colour.dispatchEvent(new Event("input", { bubbles: true }));
      });
    }
    expect(JSON.parse(localStorage.getItem("obop-theme") ?? "{}")).toMatchObject({
      accent: "#222222",
    });
    expect(notify).not.toHaveBeenCalled();
    await act(async () => void colour.dispatchEvent(new Event("change", { bubbles: true })));
    expect(notify).toHaveBeenCalledTimes(1);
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

  /** Whether the step of this title is ticked off, and the address it links to. */
  const step = (title: string) => {
    const li = [...document.querySelectorAll(".setup-steps li")].find((x) =>
      x.textContent?.includes(title),
    );
    if (!li) return undefined;
    return {
      done: li.classList.contains("is-done"),
      href: li.querySelector("a")?.getAttribute("href"),
    };
  };
  const withSettings = (settings: Settings) =>
    mount(<SetupCard token="tok" settings={settings} onSettings={none} hasContacts={false} />);

  it("ticks 'Choose your apps' for a hidden app, not for a reset or a renamed one", async () => {
    for (const apps of [{}, { names: { crm: "Customers" } }, { hidden: [] }]) {
      await withSettings({ apps } as Settings);
      expect(step("Choose your apps")?.done, JSON.stringify(apps)).toBe(false);
      act(() => root.unmount());
      root = createRoot(container);
    }
    await withSettings({ apps: { hidden: ["crm"] } } as Settings);
    expect(step("Choose your apps")?.done).toBe(true);
  });

  it("ticks 'Name and logo' from the brand the server holds now", async () => {
    await withSettings({});
    expect(step("Name and logo")?.done).toBe(false);
    act(() => root.unmount());
    root = createRoot(container);
    brandSet = true;
    await withSettings({});
    expect(step("Name and logo")?.done).toBe(true);
  });

  it("has the AI step only once the assistant has a model", async () => {
    await withSettings({});
    expect(step("Choose how much the agent does")).toBeTruthy();
    act(() => root.unmount());
    root = createRoot(container);
    aiConfigured = false;
    await withSettings({});
    expect(step("Choose how much the agent does")).toBeUndefined();
  });

  it("keeps a link on a finished step", async () => {
    brandSet = true;
    await withSettings({});
    expect(step("Name and logo")).toEqual({
      done: true,
      href: "#/customize/identity?tab=identity",
    });
  });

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
  it("saves the switch, the model and the level with the assistant's own commands and never touches the shared object", async () => {
    await mount(<AiSettings token="tok" apps={[]} modules={[]} notify={none} />);
    await click(toggle("Turn the AI assistant on"));
    const pick = document.querySelector<HTMLSelectElement>("select")!;
    await act(async () => {
      pick.value = "model-b";
      pick.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settled();
    await click(button("Save"));
    // What the page reads is left out: only what it writes is counted here.
    const reads = ["ai.status", "ai.reach", "module.list", "auth.groups"];
    expect(calls.filter((c) => !reads.includes(c.command)).map((c) => [c.command, c.body])).toEqual(
      [
        ["ai.configure", { enabled: false }],
        ["ai.configure", { model: "model-b" }],
        ["ai.autonomy_set", { level: 0 }],
      ],
    );
    expect(JSON.parse(stored)).toEqual(held());
  });
});
