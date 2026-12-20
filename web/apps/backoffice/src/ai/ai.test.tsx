// @vitest-environment jsdom
// The AI assistant (D110): the top-bar button and its sheet, the history, the send flow, the refusals,
// the autonomy slider and the first-run step. The server is a stub of `fetch` that answers the
// commands of aiApi.ts, so the shapes assumed there are what the tests pin.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { SignIn } from "../SignIn.tsx";
import { AiEntry } from "./AiEntry.tsx";
import { AutonomySlider } from "./AutonomySlider.tsx";
import { AutonomyStep } from "./AutonomyStep.tsx";
import { dayHeading, groupByDay } from "./words.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let calls: { command: string; body: Record<string, unknown> }[];
let status: Record<string, unknown> | null;
let sessions: Record<string, unknown>[];
let messages: Record<string, unknown>[];
let sendAnswer: () => Response;
/** The commands the signed-in person may call (`GET /api/commands`); null: the catalogue cannot be read. */
let catalogue: string[] | null;
/** The status `ai.autonomy_set` answers with. */
let autonomySetStatus: number;
/** The instance settings text the server holds (`setting.get`). */
let settingsText: string;

const json = (code: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status: code,
    headers: { "content-type": "application/json" },
  });
const now = () => new Date().toISOString();

beforeEach(async () => {
  calls = [];
  status = { enabled: true, configured: true, model: "m", autonomy: 2 };
  sessions = [
    { id: "s1", title: "Overdue invoices", modified_at: now(), archived: false },
    { id: "s2", title: "Old plan", modified_at: "2020-01-02T10:00:00Z", archived: false },
  ];
  messages = [
    { id: "m1", role: "user", content: "Which invoices are overdue?", recorded_at: now() },
    {
      id: "m2",
      role: "assistant",
      content: "Three are overdue.",
      tool_calls: [{ name: "invoice__list", input: { state: "open" } }],
      recorded_at: now(),
    },
  ];
  sendAnswer = () =>
    json(200, {
      value: {
        messages: [
          { id: "m4", role: "assistant", content: "Done, I proposed it.", plan_ids: ["plan-9"] },
        ],
        plan_ids: ["plan-9"],
      },
    });
  catalogue = null;
  autonomySetStatus = 200;
  settingsText = "{}";
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      if (String(url) === "/api/commands")
        return catalogue ? json(200, { commands: catalogue.map((id) => ({ id })) }) : json(404, {});
      const m = /^\/api\/([a-z_]+)\/([a-z_]+)/.exec(String(url));
      if (!m) return json(404, {});
      const command = `${m[1]}.${m[2]}`;
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      calls.push({ command, body });
      switch (command) {
        case "ai.status":
          return status ? json(200, { value: status }) : json(404, {});
        case "ai_session.list":
          return json(200, { value: sessions });
        case "ai_session.search":
          return json(200, {
            value: {
              rows: sessions.filter((s) =>
                String(s.title).toLowerCase().includes(String(body.q).toLowerCase()),
              ),
            },
          });
        case "ai_session.create":
          return json(200, { value: { id: "s-new", title: "", modified_at: now() } });
        case "ai_message.list":
          return json(200, { value: messages });
        case "ai.send":
          return sendAnswer();
        case "ai.autonomy_set":
          return autonomySetStatus === 200
            ? json(200, { value: {} })
            : json(autonomySetStatus, { error: "needs platform.admin" });
        case "ai.autonomy_get":
          return json(200, { value: { level: 2, stored: false } });
        case "setting.get":
          return json(200, { value: { id: "instance", value: settingsText } });
        default:
          return json(404, {});
      }
    }),
  );
  provideCatalogue("en", {});
  await setLanguage("en", false);
  location.hash = "#/";
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  container.remove();
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));
const mount = async (el: React.ReactNode) => {
  await act(async () => root.render(el));
  await settle();
};
const q = <T extends Element>(sel: string) => document.querySelector<T>(sel);
const button = (name: string) =>
  [...document.querySelectorAll<HTMLElement>("button, a")].find(
    (b) => b.getAttribute("aria-label") === name || b.textContent?.trim() === name,
  );
const openSheet = async () => {
  await mount(<AiEntry token="tok" />);
  await act(async () => button("AI assistant")!.click());
  await settle();
};
function typeInto(el: HTMLTextAreaElement | HTMLInputElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
  Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}
const press = (el: Element, key: string, init: KeyboardEventInit = {}) =>
  act(async () => {
    el.dispatchEvent(
      new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }),
    );
  });

describe("the top-bar button", () => {
  it("is drawn with its name when AI is on", async () => {
    await mount(<AiEntry token="tok" />);
    expect(button("AI assistant")).toBeTruthy();
    expect(q("[role=dialog]")).toBeNull();
  });

  it("is not drawn when AI is disabled, or the server has no AI", async () => {
    status = { enabled: false, configured: false, autonomy: 2 };
    await mount(<AiEntry token="tok" />);
    expect(button("AI assistant")).toBeUndefined();
    status = null;
    await mount(<AiEntry token="tok2" />);
    expect(button("AI assistant")).toBeUndefined();
  });

  it("opens the sheet, and Escape closes it", async () => {
    await openSheet();
    expect(q("[role=dialog].ai-sheet")).toBeTruthy();
    expect(q("[aria-label='Search your chats']")).toBeTruthy();
    await press(document.body, "Escape");
    expect(q("[role=dialog]")).toBeNull();
  });

  it("gives way when the address changes, so a card's link to the approvals inbox shows its page", async () => {
    await openSheet();
    expect(q("[role=dialog]")).toBeTruthy();
    await act(async () => {
      location.hash = "#/approvals?id=plan-9";
      dispatchEvent(new HashChangeEvent("hashchange"));
    });
    expect(q("[role=dialog]")).toBeNull();
    // The button is still there to open it again.
    await act(async () => button("AI assistant")!.click());
    await settle();
    expect(q("[role=dialog]")).toBeTruthy();
  });

  it("is toggled by Ctrl+J and Cmd+J", async () => {
    await mount(<AiEntry token="tok" />);
    await press(document.body, "j", { ctrlKey: true });
    await settle();
    expect(q("[role=dialog]")).toBeTruthy();
    await press(document.body, "j", { metaKey: true });
    expect(q("[role=dialog]")).toBeNull();
  });
});

describe("the history", () => {
  it("asks the server for the list and the messages in the shape it takes", async () => {
    await openSheet();
    await act(async () => button("Chat history")!.click());
    await act(async () => button("Overdue invoices")!.click());
    await settle();
    const of = (c: string) => calls.find((x) => x.command === c)?.body;
    // `order` is a list of {field, dir}; a string is refused with a 400 by the real server.
    expect(of("ai_session.list")?.order).toEqual([{ field: "modified_at", dir: "desc" }]);
    expect(of("ai_message.list")?.order).toEqual([{ field: "seq", dir: "asc" }]);
  });

  it("lists the chats under day headings and opens one", async () => {
    await openSheet();
    await act(async () => button("Chat history")!.click());
    const text = document.body.textContent ?? "";
    expect(text).toContain("Today");
    expect(text).toContain("Overdue invoices");
    expect(text).toContain("Old plan");
    await act(async () => button("Overdue invoices")!.click());
    await settle();
    expect(
      calls.some(
        (c) => c.command === "ai_message.list" && JSON.stringify(c.body.filter).includes("s1"),
      ),
    ).toBe(true);
    expect(document.body.textContent).toContain("Three are overdue.");
    // The steps of a turn are folded.
    expect(q("details.ai-steps")?.hasAttribute("open")).toBe(false);
  });

  it("searches after the typing pauses", async () => {
    await openSheet();
    await act(async () => button("Chat history")!.click());
    vi.useFakeTimers();
    typeInto(q<HTMLInputElement>("input[type=search]")!, "old");
    await act(async () => void vi.advanceTimersByTime(400));
    vi.useRealTimers();
    await settle();
    expect(calls.some((c) => c.command === "ai_session.search" && c.body.q === "old")).toBe(true);
    expect(document.body.textContent).toContain("Old plan");
    expect(document.body.textContent).not.toContain("Overdue invoices");
  });

  it("asks before it deletes a chat for good", async () => {
    await openSheet();
    await act(async () => button("Chat history")!.click());
    await act(async () => button("Chat actions: Overdue invoices")!.click());
    await act(async () => button("Delete")!.click());
    expect(document.body.textContent).toContain("deleted for good");
    expect(calls.some((c) => c.command === "ai_session.delete")).toBe(false);
    const confirm = [...document.querySelectorAll("[role=alertdialog] button")].find(
      (b) => b.textContent === "Delete",
    ) as HTMLElement;
    await act(async () => confirm.click());
    expect(calls.find((c) => c.command === "ai_session.delete")?.body).toEqual({ id: "s1" });
  });

  it("names the days", () => {
    const today = new Date("2026-12-19T12:00:00");
    expect(dayHeading("2026-12-19T08:00:00", today)).toBe("Today");
    expect(dayHeading("2026-12-18T23:00:00", today)).toBe("Yesterday");
    expect(
      groupByDay(
        [
          { updated_at: "2026-12-19T08:00:00" },
          { updated_at: "2026-12-19T07:00:00" },
          { updated_at: "2026-12-18T07:00:00" },
        ],
        today,
      ).map((g) => g.rows.length),
    ).toEqual([2, 1]);
  });
});

describe("sending", () => {
  async function say(text: string) {
    typeInto(q<HTMLTextAreaElement>(".ai-composer textarea")!, text);
    await press(q(".ai-composer textarea")!, "Enter");
    await settle();
  }

  it("makes a chat, sends on Enter and shows the answer with a proposal card", async () => {
    await openSheet();
    messages = [
      { id: "m1", role: "user", content: "Raise the price" },
      {
        id: "m4",
        role: "assistant",
        content: "Done, I proposed it.",
        plan_ids: ["plan-9", "plan-9"],
      },
    ];
    await say("Raise the price");
    expect(calls.find((c) => c.command === "ai_session.create")).toBeTruthy();
    expect(calls.find((c) => c.command === "ai.send")?.body).toEqual({
      session: "s-new",
      text: "Raise the price",
    });
    expect(document.body.textContent).toContain("Done, I proposed it.");
    const cards = document.querySelectorAll<HTMLAnchorElement>("a.ai-proposal");
    expect(cards).toHaveLength(1);
    expect(cards[0]!.getAttribute("href")).toBe("#/approvals?id=plan-9");
    expect(cards[0]!.textContent).toContain("Waiting for your approval");
    // The plan's id is never shown as text.
    expect(document.body.textContent).not.toContain("plan-9");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.value).toBe("");
  });

  it("keeps Shift+Enter for a new line and sends nothing for an empty message", async () => {
    await openSheet();
    const box = q<HTMLTextAreaElement>(".ai-composer textarea")!;
    typeInto(box, "line one");
    await press(box, "Enter", { shiftKey: true });
    expect(calls.some((c) => c.command === "ai.send")).toBe(false);
    typeInto(box, "   ");
    await press(box, "Enter");
    expect(calls.some((c) => c.command === "ai.send")).toBe(false);
  });

  it("shows the person's words at once and disables the composer while the turn runs", async () => {
    await openSheet();
    let release: (r: Response) => void = () => {};
    sendAnswer = () => new Promise<Response>((r) => (release = r)) as unknown as Response;
    const box = q<HTMLTextAreaElement>(".ai-composer textarea")!;
    typeInto(box, "Hello there");
    await press(box, "Enter");
    await settle();
    expect(document.body.textContent).toContain("Hello there");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(true);
    expect(q("[role=status]")?.textContent).toBeTruthy();
    messages = [
      { id: "m1", role: "user", content: "Hello there" },
      { id: "m2", role: "assistant", content: "Hi!" },
    ];
    await act(async () => release(json(200, { value: { messages: [], plan_ids: [] } })));
    await settle();
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(false);
    expect(document.body.textContent).toContain("Hi!");
  });

  it("says the allowance is used, and gives the words back", async () => {
    await openSheet();
    sendAnswer = () => json(429, { code: "ai_allowance_used", error: "budget exceeded" });
    await say("Please help");
    expect(document.body.textContent).toContain("This month's AI allowance is used");
    expect(document.body.textContent).not.toContain("budget exceeded");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.value).toBe("Please help");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(true);
  });

  it("says AI is not set up when the server is not configured", async () => {
    status = { enabled: true, configured: false, autonomy: 2 };
    await openSheet();
    expect(document.body.textContent).toContain("AI is not set up");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(true);
  });

  it("shows the allowance meter when the server reports one", async () => {
    status = {
      enabled: true,
      configured: true,
      autonomy: 2,
      allowance: { used_tokens: 2500, cap_tokens: 10000, resets_at: "2027-01-01T00:00:00Z" },
    };
    await openSheet();
    expect(q("[role=meter]")?.getAttribute("aria-valuenow")).toBe("2500");
    expect(document.body.textContent).toContain("25% of this month's AI allowance used.");
  });
});

describe("the autonomy slider", () => {
  const harness = (start: 0 | 1 | 2 | 3 = 2) => {
    const seen: number[] = [];
    const el = <AutonomySlider value={start} onChange={(n) => seen.push(n)} />;
    return { seen, el };
  };

  it("is a slider with four stops, a spoken value and the sentence of the stop", async () => {
    const { el } = harness();
    await mount(el);
    const s = q("[role=slider]")!;
    expect(s.getAttribute("aria-valuemin")).toBe("0");
    expect(s.getAttribute("aria-valuemax")).toBe("3");
    expect(s.getAttribute("aria-valuenow")).toBe("2");
    expect(s.getAttribute("aria-valuetext")).toBe(
      "Assistant. Proposes changes. Each one waits in your approvals inbox until you approve it.",
    );
    expect(document.body.textContent).toContain("Most restricted");
    expect(document.body.textContent).toContain("Most freedom");
  });

  it("moves with the arrow keys, Home and End, and stops at the ends", async () => {
    const { el, seen } = harness(3);
    await mount(el);
    const s = q("[role=slider]")!;
    await press(s, "ArrowRight"); // already Full: nothing
    await press(s, "ArrowLeft");
    await press(s, "Home");
    await press(s, "ArrowDown");
    expect(seen).toEqual([2, 0, 2]);
  });

  it("says the four sentences", async () => {
    const said: string[] = [];
    for (const level of [0, 1, 2, 3] as const) {
      await mount(<AutonomySlider value={level} onChange={() => {}} />);
      said.push(q(".ai-slider-meaning")!.textContent!);
    }
    expect(said[0]).toBe("Read only. Reads and answers. Changes nothing.");
    expect(said[1]).toBe("Read and draft. Also drafts records. Nothing is posted, sent or paid.");
    expect(said[3]).toContain("It can never approve anything or touch users and keys.");
  });

  it("is changed in the chip of the panel and saved", async () => {
    await openSheet();
    await act(async () => button("Autonomy: Assistant. Change")!.click());
    await press(q("[role=slider]")!, "ArrowRight");
    await press(q("[role=slider]")!, "Enter");
    await settle();
    expect(calls.find((c) => c.command === "ai.autonomy_set")?.body).toEqual({ level: 3 });
    expect(button("Autonomy: Full. Change")).toBeTruthy();
  });
});

// The chip changes the level of the whole instance (audit UI9): only the people who may call
// `ai.autonomy_set` are given it, and a level is sent once, when the choice is made.
describe("the autonomy chip", () => {
  const writes = () => calls.filter((c) => c.command === "ai.autonomy_set").map((c) => c.body);
  const slider = () => q<HTMLElement>("[role=slider]")!;
  const openChip = async (token = "tok") => {
    await mount(<AiEntry token={token} />);
    await act(async () => button("AI assistant")!.click());
    await settle();
    await act(async () => button("Autonomy: Assistant. Change")!.click());
  };
  const focusOut = (el: Element, to: Element | null = null) =>
    act(async () => {
      el.dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: to }));
    });

  it("moves with the keys and sends nothing until the choice is made, then sends it once", async () => {
    await openChip();
    for (const key of ["ArrowRight", "ArrowLeft", "ArrowLeft", "ArrowLeft"])
      await press(slider(), key); // 3, 2, 1, 0: four presses, four stops
    await settle();
    expect(slider().getAttribute("aria-valuenow")).toBe("0");
    expect(writes()).toEqual([]);
    // The chip still says what the instance has, not what is being chosen.
    expect(button("Autonomy: Assistant. Change")).toBeTruthy();
    await press(slider(), "Enter");
    await settle();
    expect(writes()).toEqual([{ level: 0 }]);
    expect(button("Autonomy: Read only. Change")).toBeTruthy();
    // Nothing else sends it again: not another Enter, not the slider losing focus.
    await press(slider(), "Enter");
    await focusOut(slider());
    await settle();
    expect(writes()).toEqual([{ level: 0 }]);
  });

  it("sends the level when the slider loses focus, once", async () => {
    await openChip();
    await press(slider(), "ArrowRight");
    expect(writes()).toEqual([]);
    await focusOut(slider());
    await settle();
    expect(writes()).toEqual([{ level: 3 }]);
  });

  it("does not send while focus only moves inside the panel", async () => {
    await openChip();
    await press(slider(), "ArrowRight");
    await focusOut(slider(), q(".ai-slider-stop"));
    await settle();
    expect(writes()).toEqual([]);
  });

  it("sends a click on a stop at once, and only that level", async () => {
    await openChip();
    await press(slider(), "ArrowLeft"); // not made yet
    await act(async () =>
      document.querySelectorAll<HTMLElement>("button.ai-slider-stop")[3]!.click(),
    );
    await settle();
    expect(writes()).toEqual([{ level: 3 }]);
    expect(button("Autonomy: Full. Change")).toBeTruthy();
  });

  it("sends nothing when the level is the one the instance has", async () => {
    await openChip();
    await press(slider(), "Enter");
    await focusOut(slider());
    await act(async () =>
      document.querySelectorAll<HTMLElement>("button.ai-slider-stop")[2]!.click(),
    );
    await settle();
    expect(writes()).toEqual([]);
  });

  it("drops a choice that was not made when the panel is closed with Escape", async () => {
    await openChip();
    await press(slider(), "ArrowRight");
    await press(document.body, "Escape");
    await settle();
    expect(writes()).toEqual([]);
  });

  it("says so when the server refuses it, and the slider goes back to the level it has", async () => {
    autonomySetStatus = 403;
    await openChip();
    await press(slider(), "ArrowRight");
    await press(slider(), "Enter");
    await settle();
    expect(writes()).toEqual([{ level: 3 }]);
    expect(document.body.textContent).toContain("The choice could not be saved. Try again.");
    expect(slider().getAttribute("aria-valuenow")).toBe("2");
    expect(button("Autonomy: Assistant. Change")).toBeTruthy();
    // A new choice is a new try.
    autonomySetStatus = 200;
    await press(slider(), "ArrowLeft");
    await press(slider(), "Enter");
    await settle();
    expect(writes()).toEqual([{ level: 3 }, { level: 1 }]);
    expect(document.body.textContent).not.toContain("The choice could not be saved");
  });

  it("is not drawn for a person who may not call ai.autonomy_set, so there is nothing to move and nothing that snaps back", async () => {
    catalogue = ["ai.status", "ai.send", "ai.autonomy_get", "ai_session.list"];
    await mount(<AiEntry token="sam-tok" />);
    await act(async () => button("AI assistant")!.click());
    await settle();
    expect(q("[role=dialog].ai-sheet")).toBeTruthy();
    expect(q(".ai-chip")).toBeNull();
    expect(q("[role=slider]")).toBeNull();
    expect(
      [...document.querySelectorAll("button")].some((b) =>
        b.getAttribute("aria-label")?.startsWith("Autonomy:"),
      ),
    ).toBe(false);
    expect(writes()).toEqual([]);
  });

  it("is drawn for a person whose catalogue has the command", async () => {
    catalogue = ["ai.status", "ai.autonomy_get", "ai.autonomy_set"];
    await openChip("root-tok");
    expect(slider()).toBeTruthy();
  });

  it("hands the settings the server holds on after the level is saved", async () => {
    settingsText = JSON.stringify({ ai: { autonomy: 3 }, theme: { accent: "#123456" } });
    const onSettings = vi.fn();
    await mount(<AiEntry token="tok" onSettings={onSettings} />);
    await act(async () => button("AI assistant")!.click());
    await settle();
    await act(async () => button("Autonomy: Assistant. Change")!.click());
    await press(slider(), "ArrowRight");
    expect(onSettings).not.toHaveBeenCalled();
    await press(slider(), "Enter");
    await settle();
    expect(onSettings).toHaveBeenCalledTimes(1);
    expect(onSettings).toHaveBeenCalledWith({ ai: { autonomy: 3 }, theme: { accent: "#123456" } });
  });

  it("does not hand on what it could not read", async () => {
    settingsText = "not json";
    const onSettings = vi.fn();
    await mount(<AiEntry token="tok" onSettings={onSettings} />);
    await act(async () => button("AI assistant")!.click());
    await settle();
    await act(async () => button("Autonomy: Assistant. Change")!.click());
    await press(slider(), "ArrowRight");
    await press(slider(), "Enter");
    await settle();
    expect(writes()).toEqual([{ level: 3 }]);
    expect(onSettings).not.toHaveBeenCalled();
  });
});

describe("the first-run step", () => {
  it("starts on Assistant and saves the level that was chosen", async () => {
    const saved = vi.fn();
    await mount(<AutonomyStep token="tok" onSaved={saved} />);
    expect(q("[role=slider]")!.getAttribute("aria-valuenow")).toBe("2");
    await press(q("[role=slider]")!, "ArrowLeft");
    await act(async () => button("Save")!.click());
    await settle();
    expect(calls.find((c) => c.command === "ai.autonomy_set")?.body).toEqual({ level: 1 });
    expect(saved).toHaveBeenCalledWith(1);
  });

  it("is shown by the set-up page after the administrator exists, and decides nothing by itself", async () => {
    const answers = vi.mocked(fetch).getMockImplementation()!;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (url === "/api/auth/setup" && init?.method === "POST")
          return json(200, { token: "obop_t" });
        if (url === "/api/auth/setup")
          return json(200, { open: true, code_active: true, needs_secret_key: false });
        return answers(url, init);
      }),
    );
    const done = vi.fn();
    await mount(<SignIn onDone={done} />);
    const set = (name: string, v: string) =>
      typeInto(document.querySelector<HTMLInputElement>(`[name="${name}"]`)!, v);
    set("code", "abcde-fghjk-lmnpq-rstuv");
    set("username", "root");
    set("password", "a long enough password 1");
    set("repeat", "a long enough password 1");
    await act(async () => void document.querySelector("form")!.requestSubmit());
    await settle();
    expect(document.querySelector("h2")?.textContent).toBe(
      "How much should your agents do for you?",
    );
    expect(done).not.toHaveBeenCalled();
    await act(async () => button("Save and continue")!.click());
    await settle();
    expect(calls.find((c) => c.command === "ai.autonomy_set")?.body).toEqual({ level: 2 });
    expect(done).toHaveBeenCalledWith("obop_t", "root", false);
  });
});
