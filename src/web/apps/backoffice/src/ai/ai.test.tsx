// @vitest-environment jsdom
// The AI assistant (D110): the top-bar button and its sheet, the history, the send flow, the refusals,
// the autonomy slider and the first-run step. The server is a stub of `fetch` that answers the
// commands of aiApi.ts, so the shapes assumed there are what the tests pin.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { SignIn } from "../SignIn.tsx";
import { Palette, TopBar } from "../Chrome.tsx";
import { AiEntry, AiPage } from "./AiEntry.tsx";
import { MESSAGE_PAGE, SESSION_PAGE } from "./aiApi.ts";
import { AiSettings } from "./AiSettings.tsx";
import { AutonomySlider } from "./AutonomySlider.tsx";
import { AutonomyStep } from "./AutonomyStep.tsx";
import { dayHeading, groupByDay, welcome } from "./words.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let calls: { command: string; body: Record<string, unknown> }[];
let status: Record<string, unknown> | null;
let sessions: Record<string, unknown>[];
let messages: Record<string, unknown>[];
/** The rows of a chat by its id, where a test wants a chat of its own; any other chat has `messages`. */
let messagesBy: Record<string, Record<string, unknown>[]>;
/** The status of each plan the cards ask about (`plan.get`). */
let plans: Record<string, string>;
/** While set, `ai_message.list` waits for it (a chat that is slow to load). */
let gate: Promise<void> | null;
/** A status makes `ai.status` answer with that error. */
let statusFail: number | null;
/** What `ai.configure` answers: 200 changes the status as the server does, another refuses. */
let configureStatus: number;
let sendAnswer: () => Response | Promise<Response>;
/** The commands the signed-in person may call (`GET /api/commands`); null: the catalogue cannot be read. */
let catalogue: string[] | null;
/** The status `ai.autonomy_set` answers with. */
let autonomySetStatus: number;
/** `ai.stop` does not work. */
let stopFail: boolean;

const json = (code: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status: code,
    headers: { "content-type": "application/json" },
  });
const now = () => new Date().toISOString();

/**
 * The options a `list` takes (`obop-commands/src/query.rs`), and, on the messages, `session` and
 * `before`, which the chat commands read before the query does. The real server answers 400 to
 * any other, `cursor` among them (checked against the built binary), so the stub does too: a panel
 * that pages by a cursor of its own is refused here as it would be there.
 */
const LIST_OPTIONS = ["filter", "order", "limit", "offset", "aggregate", "lang"];
const refusedOption = (body: Record<string, unknown>, more: string[] = []) => {
  const bad = Object.keys(body).find((k) => ![...LIST_OPTIONS, ...more].includes(k));
  return bad
    ? json(400, {
        error: `unknown option "${bad}" (use filter, order, limit, offset, aggregate and lang)`,
      })
    : null;
};

// An update of the screen outside `act` is a test that did not wait for what it started: what it then
// looks at is whatever happened to be drawn. React only reports it, so the reports are collected and
// the test that caused them fails.
const realError = console.error;
let unwaited: string[] = [];

beforeEach(async () => {
  unwaited = [];
  console.error = (...args: unknown[]) => {
    if (String(args[0]).includes("was not wrapped in act")) unwaited.push(String(args[1]));
    else realError(...args);
  };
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
      tool_calls: [{ id: "c1", name: "invoice__list", input: { state: "open" }, status: "ok" }],
      recorded_at: now(),
    },
  ];
  messagesBy = {};
  plans = { "plan-9": "waiting" };
  gate = null;
  statusFail = null;
  configureStatus = 200;
  sendAnswer = () =>
    json(200, {
      value: {
        status: "ok",
        messages: [
          { id: "m4", role: "assistant", content: "Done, I proposed it.", plan_ids: ["plan-9"] },
        ],
        plan_ids: ["plan-9"],
      },
    });
  catalogue = null;
  autonomySetStatus = 200;
  stopFail = false;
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
          if (statusFail) return json(statusFail, { error: "down" });
          return status ? json(200, { value: status }) : json(404, {});
        case "ai_session.list": {
          const refused = refusedOption(body);
          if (refused) return refused;
          // The filter says which half: the live chats or the archived ones. The page is cut as the
          // server cuts it: `offset` rows are skipped, then `limit` are taken; the answer is a plain array.
          const archived = JSON.stringify(body.filter ?? []).includes('"value":true');
          const rows = sessions.filter((s) => Boolean(s.archived) === archived);
          const from = typeof body.offset === "number" ? body.offset : 0;
          const take = typeof body.limit === "number" ? body.limit : rows.length;
          return json(200, { value: rows.slice(from, from + take) });
        }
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
        case "ai_message.list": {
          if (gate) await gate;
          const refused = refusedOption(body, ["session", "before"]);
          if (refused) return refused;
          const chat = String((body.filter as { value?: unknown }[] | undefined)?.[0]?.value);
          let rows = [...(messagesBy[chat] ?? messages)];
          // `before` keeps the rows below a `seq`; the newest page is cut after ordering by `seq`.
          const seqOf = (m: Record<string, unknown>) => m.seq as number;
          const numbered = rows.every((m) => typeof m.seq === "number");
          if (typeof body.before === "number")
            rows = rows.filter((m) => numbered && seqOf(m) < (body.before as number));
          if (numbered && JSON.stringify(body.order ?? []).includes('"desc"'))
            rows.sort((a, b) => seqOf(b) - seqOf(a));
          if (typeof body.limit === "number") rows = rows.slice(0, body.limit);
          return json(200, { value: rows });
        }
        case "plan.get":
          return plans[String(body.id)]
            ? json(200, { value: { id: body.id, status: plans[String(body.id)] } })
            : json(404, {});
        case "ai.send":
          return sendAnswer();
        case "ai.stop":
          return stopFail
            ? json(503, { error: "down" })
            : json(200, { value: { session: body.session, stopping: true } });
        case "ai.autonomy_set":
          return autonomySetStatus === 200
            ? json(200, { value: {} })
            : json(autonomySetStatus, { error: "needs platform.admin" });
        case "ai.autonomy_get":
          return json(200, { value: { level: 2, stored: false } });
        case "ai.configure":
          if (configureStatus !== 200) return json(configureStatus, { error: "refused" });
          status = { ...status, ...body };
          if ("enabled" in body) status.switched_on = body.enabled;
          return json(200, { value: status });
        default:
          return json(404, {});
      }
    }),
  );
  provideCatalogue("en", {});
  await setLanguage("en", false);
  location.hash = "#/";
  localStorage.clear();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(() => {
  act(() => root.unmount());
  console.error = realError;
  container.remove();
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
  vi.useRealTimers();
  expect(unwaited, "components that changed outside act").toEqual([]);
});

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));
/** A few rounds, for work that starts more work (a send, the re-read after it, the plan cards). */
const settleAll = async () => {
  for (let i = 0; i < 4; i++) await settle();
};
const mount = async (el: React.ReactNode) => {
  await act(async () => root.render(el));
  await settle();
};
const q = <T extends Element>(sel: string) => document.querySelector<T>(sel);
const button = (name: string) =>
  [...document.querySelectorAll<HTMLElement>("button, a")].find(
    (b) => b.getAttribute("aria-label") === name || b.textContent?.trim() === name,
  );
/** The top-bar button, whose name also says what waits ("AI assistant (working)"). */
const entry = () => q<HTMLButtonElement>(".ai-entry")!;
/** A chat of the history by its title; the row's name also says what goes on in it. */
const chatRow = (title: string) =>
  [...document.querySelectorAll<HTMLButtonElement>(".ai-session")].find(
    (b) => b.querySelector(".ai-session-title")?.textContent === title,
  );
const openSheet = async () => {
  await mount(<AiEntry token="tok" />);
  await act(async () => entry().click());
  await settle();
};
function typeInto(el: HTMLTextAreaElement | HTMLInputElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
  act(() => {
    Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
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
    await act(async () => entry().click());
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

  it("on the assistant's page, leaves the message box behind an open dialog alone", async () => {
    location.hash = "#/ai";
    const page = (dialog: boolean) => (
      <>
        <AiEntry token="tok" />
        <div className="ai-composer">
          <textarea aria-label="Message" />
        </div>
        {dialog && (
          <div className="overlay">
            <button type="button">In the dialog</button>
          </div>
        )}
      </>
    );
    await mount(page(true));
    const held = q<HTMLButtonElement>(".overlay button")!;
    held.focus();
    await press(held, "j", { ctrlKey: true });
    expect(document.activeElement).toBe(held);
    await mount(page(false));
    await press(document.body, "j", { ctrlKey: true });
    expect(document.activeElement).toBe(q("textarea"));
  });
});

describe("the history", () => {
  it("asks the server for the list and the messages in the shape it takes", async () => {
    await openSheet();
    await act(async () => button("Chats")!.click());
    await act(async () => button("Overdue invoices")!.click());
    await settle();
    const of = (c: string) => calls.find((x) => x.command === c)?.body;
    // `order` is a list of {field, dir}; a string is refused with a 400 by the real server.
    expect(of("ai_session.list")?.order).toEqual([{ field: "modified_at", dir: "desc" }]);
    // The live chats only: the archived ones are asked for on their own.
    expect(of("ai_session.list")?.filter).toEqual([{ field: "archived", op: "eq", value: false }]);
    // The newest messages first, so a long chat shows its end; the panel puts them in order.
    expect(of("ai_message.list")?.order).toEqual([{ field: "seq", dir: "desc" }]);
    // The first read of each is the first page: a limit, and no place to start from. The server
    // has no cursor (it answers 400 to the option); the pages after the first go by `offset` and `before`.
    expect(of("ai_session.list")?.limit).toBe(SESSION_PAGE);
    expect(of("ai_message.list")?.limit).toBe(MESSAGE_PAGE);
    for (const c of ["ai_session.list", "ai_message.list"])
      for (const key of ["cursor", "offset", "before"]) expect(of(c)).not.toHaveProperty(key);
  });

  it("lists the chats under day headings and opens one", async () => {
    await openSheet();
    await act(async () => button("Chats")!.click());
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
    await act(async () => button("Chats")!.click());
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
    await act(async () => button("Chats")!.click());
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
    await settleAll();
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

  it("shows the person's words at once; while the turn runs the next words can be typed and the button stops it", async () => {
    await openSheet();
    let release: (r: Response) => void = () => {};
    sendAnswer = () => new Promise<Response>((r) => (release = r)) as unknown as Response;
    const box = q<HTMLTextAreaElement>(".ai-composer textarea")!;
    typeInto(box, "Hello there");
    await press(box, "Enter");
    await settle();
    expect(document.body.textContent).toContain("Hello there");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(false);
    expect(button("Send")).toBeUndefined();
    expect(button("Stop")).toBeTruthy();
    expect(q(".ai-working [role=status]")?.textContent).toBe(WORKING);
    typeInto(box, "And then this");
    messages = [
      { id: "m1", role: "user", content: "Hello there" },
      { id: "m2", role: "assistant", content: "Hi!" },
    ];
    await act(async () => release(json(200, { value: { messages: [], plan_ids: [] } })));
    await settle();
    expect(button("Stop")).toBeUndefined();
    expect(button("Send")).toBeTruthy();
    // What was typed meanwhile is still there.
    expect(box.value).toBe("And then this");
    expect(document.body.textContent).toContain("Hi!");
  });

  it("says the allowance is used, and gives the words back", async () => {
    await openSheet();
    sendAnswer = () => json(429, { code: "ai_allowance_used", error: "budget exceeded" });
    await say("Please help");
    expect(document.body.textContent).toContain("This month's AI allowance is used");
    expect(document.body.textContent).toContain("answers again when the allowance starts again");
    expect(document.body.textContent).not.toContain("budget exceeded");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.value).toBe("Please help");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(true);
  });

  it("says AI is not set up when the server is not configured", async () => {
    status = { enabled: true, configured: false, autonomy: 2 };
    await openSheet();
    expect(document.body.textContent).toContain("AI is not set up");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(true);
    // A person who may set the assistant up is shown the way to the settings page (U040).
    expect(document.body.textContent).toContain("The assistant is not set up on this instance.");
    expect(q<HTMLAnchorElement>(".ai-problem a")?.getAttribute("href")).toBe(
      "#/customize/ai?tab=ai",
    );
  });

  it("tells a person who cannot set it up to ask their administrator", async () => {
    status = { enabled: true, configured: false, autonomy: 2 };
    catalogue = ["ai.status", "ai.send", "ai_session.list", "ai_message.list"];
    // A token of its own: the catalogue is read once for each.
    await mount(<AiEntry token="reader" />);
    await act(async () => entry().click());
    await settle();
    expect(document.body.textContent).toContain(
      "The assistant is not set up on this instance. Ask your administrator to set it up.",
    );
    expect(q(".ai-problem a")).toBeNull();
  });

  it("shows what the allowance has spent of its limit, and the day it starts again", async () => {
    status = {
      enabled: true,
      configured: true,
      autonomy: 2,
      allowance: { spent_usd: 1, limit_usd: 4, resets_at: "2027-01-15T12:00:00Z" },
    };
    await openSheet();
    const meter = q("[role=meter]")!;
    expect(meter.getAttribute("aria-valuenow")).toBe("1");
    expect(meter.getAttribute("aria-valuemax")).toBe("4");
    expect(meter.getAttribute("aria-valuetext")).toBe("25% of this month's AI allowance used");
    expect(document.body.textContent).toContain(
      "$1.00 of $4.00 of this month's AI allowance used.",
    );
    expect(document.body.textContent).toContain("Starts again on January 15.");
    // Not spent yet: the person can still ask.
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(false);
  });

  it("draws no meter when the server does not know the allowance, and no wrong zero", async () => {
    status = { enabled: true, configured: true, autonomy: 2, allowance: null };
    await openSheet();
    expect(q("[role=meter]")).toBeNull();
    status = {
      enabled: true,
      configured: true,
      autonomy: 2,
      allowance: { spent_usd: null, limit_usd: 4 },
    };
    await mount(<AiEntry token="tok2" />);
    expect(q("[role=meter]")).toBeNull();
  });

  it("blocks the composer while the allowance is spent, and not after the day it renewed", async () => {
    status = {
      enabled: true,
      configured: true,
      autonomy: 2,
      allowance: { spent_usd: 4, limit_usd: 4, resets_at: "2999-01-01T00:00:00Z" },
    };
    await openSheet();
    expect(document.body.textContent).toContain("This month's AI allowance is used");
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(true);
    expect(q("[role=meter]")?.getAttribute("aria-valuetext")).toBe(
      "100% of this month's AI allowance used",
    );
  });

  it("does not block on a spent allowance whose day has passed", async () => {
    status = {
      enabled: true,
      configured: true,
      autonomy: 2,
      allowance: { spent_usd: 4, limit_usd: 4, resets_at: "2020-01-01T00:00:00Z" },
    };
    await openSheet();
    expect(q<HTMLTextAreaElement>(".ai-composer textarea")!.disabled).toBe(false);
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
    expect(said[1]).toBe(
      "Read and draft. Also creates and edits records, and they apply at once. It cannot post, send, pay or delete.",
    );
    expect(said[3]).toContain("It can never approve anything or touch users and keys.");
  });

  it("is changed in the chip of the panel and saved", async () => {
    await openSheet();
    await act(async () => button("Autonomy: Assistant. Change")!.click());
    await press(q("[role=slider]")!, "ArrowLeft");
    await act(async () => button("Set for everyone")!.click());
    await settle();
    expect(calls.find((c) => c.command === "ai.autonomy_set")?.body).toEqual({ level: 1 });
    expect(button("Autonomy: Read and draft. Change")).toBeTruthy();
  });
});

// The chip changes the level of the whole instance (audit UI9, Z33): a level is sent once, when the
// person makes the choice with the button that says whom it is for, or with Enter on the slider.
// Nothing else is a decision, and Full is asked about first.
describe("the autonomy chip", () => {
  const writes = () => calls.filter((c) => c.command === "ai.autonomy_set").map((c) => c.body);
  const slider = () => q<HTMLElement>("[role=slider]")!;
  const question = () => q<HTMLElement>("[role=alertdialog]");
  const inQuestion = (name: string) =>
    [...question()!.querySelectorAll<HTMLElement>("button")].find(
      (b) => b.textContent?.trim() === name,
    )!;
  const openChip = async (token = "tok", name = "Autonomy: Assistant. Change") => {
    await mount(<AiEntry token={token} />);
    await act(async () => entry().click());
    await settle();
    await act(async () => button(name)!.click());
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
    // The choice is made: the popover closes, and the chip, which has the focus again, names it.
    expect(q("[role=slider]")).toBeNull();
    expect(document.activeElement).toBe(button("Autonomy: Read only. Change"));
  });

  it("says that the level is for everyone, and the button that sends it says so too", async () => {
    await openChip();
    const panel = q(".ai-chip-panel")!;
    expect(panel.textContent).toContain("This applies to everyone who uses this instance.");
    // Nothing is chosen yet, so there is nothing to set.
    expect((button("Set for everyone") as HTMLButtonElement).disabled).toBe(true);
    await press(slider(), "ArrowLeft");
    expect((button("Set for everyone") as HTMLButtonElement).disabled).toBe(false);
  });

  it("sends nothing when the focus leaves, whatever takes it: that is not a decision", async () => {
    await openChip();
    await press(slider(), "ArrowRight");
    await focusOut(slider(), q(".ai-slider-stop"));
    await focusOut(slider(), box());
    await focusOut(slider());
    // Nor when the chip's own button takes it, or another part of the page is pressed.
    for (const el of [button("Autonomy: Assistant. Change")!, box()]) {
      await act(async () => {
        el.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, cancelable: true }));
      });
      await focusOut(document.body);
    }
    await settle();
    expect(writes()).toEqual([]);
    expect(question()).toBeNull();
    expect(button("Autonomy: Assistant. Change")).toBeTruthy();
  });

  it("moves on a click on a stop or a name, and sends that level only with the button", async () => {
    await openChip();
    await act(async () =>
      document.querySelectorAll<HTMLElement>("button.ai-slider-stop")[0]!.click(),
    );
    await act(async () =>
      document.querySelectorAll<HTMLElement>(".ai-slider-names button")[1]!.click(),
    );
    await settle();
    expect(slider().getAttribute("aria-valuenow")).toBe("1");
    expect(writes()).toEqual([]);
    await act(async () => button("Set for everyone")!.click());
    await settle();
    expect(writes()).toEqual([{ level: 1 }]);
    expect(button("Autonomy: Read and draft. Change")).toBeTruthy();
  });

  it("asks before Full, and sends nothing until the person says yes", async () => {
    await openChip();
    await press(slider(), "ArrowRight");
    await press(slider(), "Enter");
    await settle();
    expect(writes()).toEqual([]);
    expect(question()!.textContent).toContain("Set the assistant to Full for everyone?");
    expect(question()!.textContent).toContain("without asking first");
    // The focus is on the way back, so a second Enter does not widen anything.
    expect(document.activeElement).toBe(inQuestion("Cancel"));
    await act(async () => inQuestion("Cancel").click());
    expect(question()).toBeNull();
    expect(writes()).toEqual([]);
    expect(document.activeElement).toBe(button("Autonomy: Assistant. Change"));
    // Asked again, and this time meant.
    await act(async () => button("Autonomy: Assistant. Change")!.click());
    await press(slider(), "End");
    await act(async () => button("Set for everyone")!.click());
    await act(async () => inQuestion("Set to Full").click());
    await settle();
    expect(writes()).toEqual([{ level: 3 }]);
    expect(question()).toBeNull();
    expect(button("Autonomy: Full. Change")).toBeTruthy();
  });

  it("says in the question that Full could not be saved, and stays open for another try", async () => {
    autonomySetStatus = 403;
    await openChip();
    await press(slider(), "ArrowRight");
    await press(slider(), "Enter");
    await act(async () => inQuestion("Set to Full").click());
    await settle();
    expect(writes()).toEqual([{ level: 3 }]);
    expect(question()!.textContent).toContain("The choice could not be saved. Try again.");
    expect(button("Autonomy: Assistant. Change")).toBeTruthy();
    autonomySetStatus = 200;
    await act(async () => inQuestion("Set to Full").click());
    await settle();
    expect(question()).toBeNull();
    expect(button("Autonomy: Full. Change")).toBeTruthy();
  });

  it("sends nothing when the level is the one the instance has", async () => {
    await openChip();
    await press(slider(), "Enter");
    await act(async () =>
      document.querySelectorAll<HTMLElement>("button.ai-slider-stop")[2]!.click(),
    );
    await press(slider(), "Enter");
    await settle();
    expect(writes()).toEqual([]);
  });

  it("opens on the slider; Escape and Cancel drop the choice and give the focus back to the chip", async () => {
    await openChip();
    for (const leave of [
      () => press(slider(), "Escape"),
      () => act(async () => button("Cancel")!.click()),
    ]) {
      expect(document.activeElement).toBe(slider());
      await press(slider(), "ArrowRight");
      await leave();
      await settle();
      expect(q("[role=slider]")).toBeNull();
      // The sheet the chip is in stays open.
      expect(q("[role=dialog].ai-sheet")).toBeTruthy();
      expect(document.activeElement).toBe(button("Autonomy: Assistant. Change"));
      // Opened again, it stands at the level the instance has.
      await act(async () => button("Autonomy: Assistant. Change")!.click());
      expect(slider().getAttribute("aria-valuenow")).toBe("2");
    }
    expect(writes()).toEqual([]);
  });

  it("says so when the server refuses it, and the slider goes back to the level it has", async () => {
    autonomySetStatus = 403;
    await openChip();
    await press(slider(), "ArrowLeft");
    await press(slider(), "Enter");
    await settle();
    expect(writes()).toEqual([{ level: 1 }]);
    expect(document.body.textContent).toContain("The choice could not be saved. Try again.");
    expect(slider().getAttribute("aria-valuenow")).toBe("2");
    expect(button("Autonomy: Assistant. Change")).toBeTruthy();
    // A new choice is a new try.
    autonomySetStatus = 200;
    await press(slider(), "Home");
    expect(document.body.textContent).not.toContain("The choice could not be saved");
    await press(slider(), "Enter");
    await settle();
    expect(writes()).toEqual([{ level: 1 }, { level: 0 }]);
    expect(button("Autonomy: Read only. Change")).toBeTruthy();
  });

  it("shows the level to a person who may not set it, with what it means and who sets it, and no slider", async () => {
    catalogue = ["ai.status", "ai.send", "ai.autonomy_get", "ai_session.list"];
    await openChip("sam-tok", "Autonomy: Assistant. What it means");
    const panel = q(".ai-chip-panel")!;
    expect(panel.textContent).toContain("Assistant. Proposes changes.");
    expect(panel.textContent).toContain(
      "An administrator sets this for everyone who uses this instance.",
    );
    // Nothing to move, nothing that snaps back, and nothing that claims it can be changed.
    expect(q("[role=slider]")).toBeNull();
    expect(button("Set for everyone")).toBeUndefined();
    expect(button("Autonomy: Assistant. Change")).toBeUndefined();
    expect(writes()).toEqual([]);
  });

  it("is changed by a person whose catalogue has the command", async () => {
    catalogue = ["ai.status", "ai.autonomy_get", "ai.autonomy_set"];
    await openChip("root-tok");
    expect(slider()).toBeTruthy();
  });

  it("frees the slider when the call throws, so the next choice can be made", async () => {
    await openChip();
    const answer = vi.mocked(fetch).getMockImplementation()!;
    let broken = true;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (broken && String(url).startsWith("/api/ai/autonomy_set"))
          return {
            status: 200,
            headers: new Headers(),
            json: async () => ({}),
            get ok(): boolean {
              throw new Error("boom");
            },
          } as unknown as Response;
        return answer(url, init);
      }),
    );
    await press(slider(), "ArrowLeft");
    await press(slider(), "Enter");
    await settle();
    expect(document.body.textContent).toContain("The choice could not be saved. Try again.");
    expect(slider().getAttribute("aria-disabled")).toBeNull();
    broken = false;
    await press(slider(), "ArrowLeft");
    await press(slider(), "Enter");
    await settle();
    expect(button("Autonomy: Read and draft. Change")).toBeTruthy();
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

  it("asks before it saves Full, and not again when the instance is at Full already", async () => {
    const writes = () => calls.filter((c) => c.command === "ai.autonomy_set").map((c) => c.body);
    const saved = vi.fn();
    await mount(<AutonomyStep key="a" token="tok" onSaved={saved} />);
    await press(q("[role=slider]")!, "End");
    await act(async () => button("Save")!.click());
    expect(q("[role=alertdialog]")?.textContent).toContain(
      "Set the assistant to Full for everyone?",
    );
    expect(writes()).toEqual([]);
    await act(async () => button("Set to Full")!.click());
    await settle();
    expect(writes()).toEqual([{ level: 3 }]);
    expect(saved).toHaveBeenCalledWith(3);
    expect(q("[role=alertdialog]")).toBeNull();
    await mount(<AutonomyStep key="b" token="tok" initial={3} onSaved={saved} />);
    await act(async () => button("Save")!.click());
    await settle();
    expect(q("[role=alertdialog]")).toBeNull();
    expect(writes()).toHaveLength(2);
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

// ---------------------------------------------------------------------------------------------
// The turn and the panel: what must outlive the sheet, and what is said when a turn does not answer
// (audit UI2, UI16, ABU8, ABU7, UI3).
// ---------------------------------------------------------------------------------------------

const box = () => q<HTMLTextAreaElement>(".ai-composer textarea")!;
/** The words that tell a person the assistant is at work (the composer is held while they show). */
const WORKING = "The assistant is working…";
const note = () => q<HTMLElement>(".ai-problem [role=status], .ai-problem [role=alert]");

describe("a turn that outlives the chat that is open", () => {
  let release: (r: Response) => void;
  const hold = () => {
    sendAnswer = () => new Promise<Response>((r) => (release = r));
  };
  const ask = async (text: string) => {
    typeInto(box(), text);
    await press(box(), "Enter");
    await settleAll();
  };
  const openChat = async (title: string) => {
    await act(async () => button("Chats")!.click());
    await settle();
    await act(async () => chatRow(title)!.click());
    await settleAll();
  };
  const answerOk = () =>
    act(async () => release(json(200, { value: { status: "ok", messages: [], plan_ids: [] } })));

  it("frees the composer in another chat and puts the late answer in its own chat only", async () => {
    messagesBy = { s2: [{ id: "o1", role: "user", content: "An old question" }] };
    await openSheet();
    hold();
    // The server makes the chat when the panel asks, and stores the question when the turn begins.
    sessions.unshift({ id: "s-new", title: "Slow question", modified_at: now(), archived: false });
    messagesBy["s-new"] = [{ id: "n1", role: "user", content: "Slow question" }];
    await ask("Slow question");
    expect(button("Stop")).toBeTruthy();
    expect(document.body.textContent).toContain(WORKING);
    await openChat("Old plan");
    // Another chat is free: it can be asked and nothing says "working" there; the history says it of
    // the chat that does.
    expect(button("Stop")).toBeUndefined();
    expect(button("Send")).toBeTruthy();
    expect(q(".ai-chat")!.textContent).not.toContain(WORKING);
    expect(chatRow("Slow question")!.textContent).toContain(WORKING);
    expect(document.body.textContent).toContain("An old question");
    messagesBy["s-new"] = [
      { id: "n1", role: "user", content: "Slow question" },
      { id: "n2", role: "assistant", content: "The slow answer" },
    ];
    await answerOk();
    await settleAll();
    // The answer is not drawn in the chat the person is in now, and nothing stays held.
    expect(document.body.textContent).not.toContain("The slow answer");
    expect(box().disabled).toBe(false);
    expect(document.body.textContent).not.toContain(WORKING);
    // It is in its own chat.
    await openChat("Slow question");
    expect(document.body.textContent).toContain("The slow answer");
    expect(box().disabled).toBe(false);
  });

  it("knows that the chat is still working when the person comes back to it", async () => {
    await openSheet();
    hold();
    sessions.unshift({ id: "s-new", title: "Slow question", modified_at: now(), archived: false });
    messagesBy["s-new"] = [{ id: "n1", role: "user", content: "Slow question" }];
    await ask("Slow question");
    await openChat("Old plan");
    expect(box().disabled).toBe(false);
    await openChat("Slow question");
    expect(document.body.textContent).toContain(WORKING);
    expect(button("Stop")).toBeTruthy();
    await answerOk();
    await settleAll();
    expect(button("Stop")).toBeUndefined();
    expect(document.body.textContent).not.toContain(WORKING);
  });

  it("keeps the turn running when the sheet is closed, and shows the answer when it is opened again", async () => {
    await openSheet();
    hold();
    await ask("Slow question");
    messagesBy["s-new"] = [{ id: "n1", role: "user", content: "Slow question" }];
    await press(document.body, "Escape");
    expect(q("[role=dialog]")).toBeNull();
    await act(async () => entry().click());
    await settleAll();
    // The same chat, with its question, still working: it does not look idle and it cannot be asked twice.
    expect(document.body.textContent).toContain("Slow question");
    expect(document.body.textContent).toContain(WORKING);
    expect(button("Stop")).toBeTruthy();
    messagesBy["s-new"] = [
      { id: "n1", role: "user", content: "Slow question" },
      { id: "n2", role: "assistant", content: "The slow answer" },
    ];
    await answerOk();
    await settleAll();
    expect(document.body.textContent).toContain("The slow answer");
    expect(box().disabled).toBe(false);
    expect(calls.filter((c) => c.command === "ai.send")).toHaveLength(1);
  });

  it("lets the answer of a closed sheet be there when it is opened later", async () => {
    await openSheet();
    hold();
    await ask("Slow question");
    messagesBy["s-new"] = [{ id: "n1", role: "user", content: "Slow question" }];
    await press(document.body, "Escape");
    messagesBy["s-new"] = [
      { id: "n1", role: "user", content: "Slow question" },
      { id: "n2", role: "assistant", content: "The slow answer" },
    ];
    await answerOk();
    await settleAll();
    await act(async () => entry().click());
    await settleAll();
    expect(document.body.textContent).toContain("The slow answer");
    expect(box().disabled).toBe(false);
    expect(document.body.textContent).not.toContain(WORKING);
  });

  it("does not start a second turn in a chat that is working", async () => {
    await openSheet();
    hold();
    await ask("Slow question");
    typeInto(box(), "A second one");
    await press(box(), "Enter");
    await settleAll();
    expect(calls.filter((c) => c.command === "ai.send")).toHaveLength(1);
  });

  it("does not leave the thread on its spinner when a new chat is started while a chat loads", async () => {
    await openSheet();
    let open: () => void = () => {};
    gate = new Promise<void>((r) => (open = r));
    await act(async () => button("Chats")!.click());
    await act(async () => button("Old plan")!.click());
    expect(q("[aria-label='Loading the chat']")).toBeTruthy();
    await act(async () => button("New chat")!.click());
    await act(async () => {
      gate = null;
      open();
    });
    await settleAll();
    expect(q("[aria-label='Loading the chat']")).toBeNull();
    expect(document.body.textContent).toContain("How can I help?");
  });

  // The turn of a chat ends while that chat is being read for the first time: the read that the end
  // of the turn makes takes the place of the one that was begun, and must also end the spinner of it.
  const SLOW_DONE = [
    { id: "n1", role: "user", content: "Slow question" },
    { id: "n2", role: "assistant", content: "The slow answer" },
  ];
  /** Holds every read of a chat's messages until the returned function is called. */
  const slowReads = () => {
    let open: () => void = () => {};
    gate = new Promise<void>((r) => (open = r));
    return () =>
      act(async () => {
        gate = null;
        open();
      });
  };

  it("does not leave the thread on its spinner when the turn ends while the sheet opens on its chat", async () => {
    await openSheet();
    hold();
    await ask("Slow question");
    messagesBy["s-new"] = [{ id: "n1", role: "user", content: "Slow question" }];
    await press(document.body, "Escape");
    expect(q("[role=dialog]")).toBeNull();
    // The sheet is opened again on its chat, whose read is slow, and the turn ends meanwhile.
    const letThrough = slowReads();
    await act(async () => entry().click());
    await settle();
    expect(q("[aria-label='Loading the chat']")).toBeTruthy();
    messagesBy["s-new"] = SLOW_DONE;
    await answerOk();
    await letThrough();
    await settleAll();
    expect(q("[aria-label='Loading the chat']")).toBeNull();
    expect(document.body.textContent).toContain("The slow answer");
    expect(box().disabled).toBe(false);
    expect(document.body.textContent).not.toContain(WORKING);
  });

  it("does not leave the thread on its spinner when the turn ends while its chat is opened from the history", async () => {
    await openSheet();
    hold();
    sessions.unshift({ id: "s-new", title: "Slow question", modified_at: now(), archived: false });
    messagesBy["s-new"] = [{ id: "n1", role: "user", content: "Slow question" }];
    await ask("Slow question");
    await openChat("Old plan");
    // The person goes back to the chat that is working, whose read is slow, and the turn ends meanwhile.
    const letThrough = slowReads();
    await act(async () => button("Chats")!.click());
    await act(async () => chatRow("Slow question")!.click());
    await settle();
    expect(q("[aria-label='Loading the chat']")).toBeTruthy();
    messagesBy["s-new"] = SLOW_DONE;
    await answerOk();
    await letThrough();
    await settleAll();
    expect(q("[aria-label='Loading the chat']")).toBeNull();
    expect(document.body.textContent).toContain("The slow answer");
    expect(box().disabled).toBe(false);
    expect(document.body.textContent).not.toContain(WORKING);
  });

  it("shows the question once when the chat cannot be read again after the turn", async () => {
    await openSheet();
    // The reply carries the person's row and the assistant's; the re-read of the chat fails.
    sendAnswer = () =>
      json(200, {
        value: {
          status: "ok",
          messages: [
            { id: "u1", role: "user", content: "Hello twice" },
            { id: "a1", role: "assistant", content: "Hi there" },
          ],
          plan_ids: [],
        },
      });
    const answer = vi.mocked(fetch).getMockImplementation()!;
    let sent = false;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (String(url).startsWith("/api/ai/send")) sent = true;
        if (sent && String(url).startsWith("/api/ai_message/list")) return json(500, {});
        return answer(url, init);
      }),
    );
    await ask("Hello twice");
    const bubbles = [...document.querySelectorAll(".ai-msg.mine .ai-bubble")];
    expect(bubbles.filter((b) => b.textContent?.includes("Hello twice"))).toHaveLength(1);
    expect(document.body.textContent).toContain("Hi there");
  });
});

describe("what the panel keeps while the sheet is closed", () => {
  it("keeps the draft and the open chat, and forgets them at sign-out", async () => {
    await openSheet();
    await act(async () => button("Chats")!.click());
    await act(async () => button("Overdue invoices")!.click());
    await settleAll();
    typeInto(box(), "half a thought");
    await settle();
    await press(document.body, "Escape");
    expect(q("[role=dialog]")).toBeNull();
    await act(async () => entry().click());
    await settleAll();
    expect(box().value).toBe("half a thought");
    expect(document.body.textContent).toContain("Three are overdue.");
    // Signing out takes the entry away; the next sign-in starts clean.
    await act(async () => root.render(<></>));
    await settle();
    await mount(<AiEntry token="tok" />);
    await act(async () => entry().click());
    await settleAll();
    expect(box().value).toBe("");
    expect(document.body.textContent).not.toContain("Three are overdue.");
  });

  it("lets go of an answer that comes after the person signed out", async () => {
    await openSheet();
    let release: (r: Response) => void = () => {};
    sendAnswer = () => new Promise<Response>((r) => (release = r));
    typeInto(box(), "Slow question");
    await press(box(), "Enter");
    await settleAll();
    await act(async () => root.render(<></>));
    await settle();
    await mount(<AiEntry token="tok" />);
    await act(async () =>
      release(
        json(200, {
          value: { status: "failed", notice: "Late news", messages: [], plan_ids: [] },
        }),
      ),
    );
    await settleAll();
    await act(async () => entry().click());
    await settleAll();
    expect(document.body.textContent).not.toContain("Late news");
    expect(document.body.textContent).not.toContain(WORKING);
    expect(box().value).toBe("");
  });

  it("ignores a held Ctrl+J, so the sheet does not open and close again and again", async () => {
    await mount(<AiEntry token="tok" />);
    await press(document.body, "j", { ctrlKey: true, repeat: true });
    await settle();
    expect(q("[role=dialog]")).toBeNull();
    await press(document.body, "j", { ctrlKey: true });
    await settle();
    expect(q("[role=dialog]")).toBeTruthy();
    await press(document.body, "j", { ctrlKey: true, repeat: true });
    await settle();
    expect(q("[role=dialog]")).toBeTruthy();
  });
});

describe("when a turn does not end in an answer", () => {
  const ask = async (text: string) => {
    typeInto(box(), text);
    await press(box(), "Enter");
    await settleAll();
  };
  /** A reply of the server that stored the person's message, as it does once a turn has begun. */
  const stored = (text: string, status: string, notice?: string) => () =>
    json(200, {
      value: {
        status,
        ...(notice === undefined ? {} : { notice }),
        messages: [{ id: `u-${status}`, role: "user", content: text, seq: 1 }],
        plan_ids: [],
      },
    });

  it("says busy, gives the words back and stores nothing", async () => {
    await openSheet();
    sendAnswer = () =>
      json(200, {
        value: {
          status: "busy",
          notice:
            "The assistant is still answering your last message in this chat. Wait for it to finish, then send this again.",
          messages: [],
          plan_ids: [],
        },
      });
    await ask("Again");
    expect(note()?.textContent).toContain("still answering your last message in this chat.");
    expect(box().value).toBe("Again");
    expect(box().disabled).toBe(false);
  });

  it.each(["rejected", "capped", "unavailable", "failed", "a_status_nobody_has_heard_of"])(
    "shows the server's sentence for %s where the person can read it, and keeps the stored message",
    async (status) => {
      await openSheet();
      sendAnswer = stored("Please help", status, `Notice for ${status}.`);
      await ask("Please help");
      const shown = note();
      expect(shown?.textContent).toContain(`Notice for ${status}.`);
      // A status or an alert, so a screen reader says it.
      expect(["status", "alert"]).toContain(shown?.getAttribute("role"));
      // The chat holds the question: it is not put back to be sent twice.
      expect(box().value).toBe("");
      expect(box().disabled).toBe(false);
    },
  );

  it("says something went wrong, in the person's language, when the server gave no sentence", async () => {
    await openSheet();
    sendAnswer = stored("Please help", "failed");
    await ask("Please help");
    expect(note()?.textContent).toContain("Something went wrong. Try again.");
  });

  it("gives the words back when the server did not begin the turn (disabled)", async () => {
    await openSheet();
    sendAnswer = () =>
      json(200, {
        value: {
          status: "disabled",
          notice:
            "Data flows could not be checked just now, so nothing was sent to the AI service. This is temporary: try again in a minute.",
          messages: [],
          plan_ids: [],
        },
      });
    await ask("Please help");
    expect(note()?.textContent).toContain("Data flows could not be checked just now, so nothing");
    expect(box().value).toBe("Please help");
    // A reply that may be transient does not shut the composer for good.
    expect(box().disabled).toBe(false);
  });

  it("reads the chat again, so the thread is what the server stored", async () => {
    await openSheet();
    sendAnswer = stored("Please help", "capped", "Stopped after eight steps.");
    messagesBy["s-new"] = [
      { id: "u-capped", role: "user", content: "Please help", seq: 1 },
      { id: "a-1", role: "assistant", content: "I got this far.", seq: 2 },
    ];
    await ask("Please help");
    expect(document.body.textContent).toContain("I got this far.");
    expect(document.querySelectorAll(".ai-msg.mine")).toHaveLength(1);
    expect(box().value).toBe("");
  });

  it("gives the words back only when the call never reached the server", async () => {
    await openSheet();
    sendAnswer = () => {
      throw new TypeError("Failed to fetch");
    };
    await ask("Please help");
    expect(note()?.textContent).toContain("The server could not be reached. Try again.");
    expect(box().value).toBe("Please help");
    // The words are not in the thread as well: they are in the composer, to be sent again.
    expect(q(".ai-thread")?.textContent).not.toContain("Please help");
  });

  it("does not give the words back when the call failed after the server stored them", async () => {
    await openSheet();
    sendAnswer = () => json(500, { error: "boom" });
    messagesBy["s-new"] = [{ id: "u1", role: "user", content: "Please help", seq: 1 }];
    await ask("Please help");
    expect(box().value).toBe("");
    expect(note()?.textContent).toContain("Your message was saved");
    expect(document.querySelectorAll(".ai-msg.mine")).toHaveLength(1);
  });

  it("says the allowance is used when the server answers that status, and keeps the stored message", async () => {
    await openSheet();
    sendAnswer = stored("Please help", "allowance_used", "The allowance is used.");
    await ask("Please help");
    expect(document.body.textContent).toContain("This month's AI allowance is used");
    expect(box().value).toBe("");
    expect(box().disabled).toBe(true);
  });
});

// ---------------------------------------------------------------------------------------------
// What the thread shows: the steps, the cards, the welcome (audit UI4, UI5, UI6).
// ---------------------------------------------------------------------------------------------

describe("the thread", () => {
  const openOld = async () => {
    await openSheet();
    await act(async () => button("Chats")!.click());
    await act(async () => button("Overdue invoices")!.click());
    await settleAll();
  };

  it("names the command behind call_tool, marks a refused or failed step and shows its answer", async () => {
    messagesBy.s1 = [
      { id: "a1", role: "user", content: "Do it", seq: 1 },
      {
        id: "a2",
        role: "assistant",
        content: "One done, one refused.",
        seq: 2,
        tool_calls: [
          { id: "c1", name: "search_tools", input: { query: "leads" }, status: "ok" },
          {
            id: "c2",
            name: "call_tool",
            input: { name: "lead__create", arguments: { name: "Acme" } },
            status: "ok",
          },
          {
            id: "c3",
            name: "call_tool",
            input: { name: "lead__delete", arguments: { id: "x" } },
            status: "refused",
          },
          { id: "c4", name: "lead__update", input: { id: "l1" }, status: "error" },
        ],
      },
      {
        id: "a3",
        role: "tool",
        content: '{"created":"lead 1"}',
        seq: 3,
        tool_calls: [{ id: "c2", name: "lead__create", status: "ok" }],
      },
    ];
    await openOld();
    const steps = q("details.ai-steps")!;
    const names = [...steps.querySelectorAll("ol > li > details > summary")].map(
      (el) => el.textContent ?? "",
    );
    expect(names[0]).toBe("Look for the right command");
    expect(names[1]).toBe("Create lead");
    expect(names[2]).toBe("Delete leadRefused");
    expect(names[3]).toBe("Change leadFailed");
    expect(steps.textContent).not.toContain("call tool");
    // The answer of a tool is the `tool` row of the chat, found by the call's id; that row is not a bubble.
    expect(steps.textContent).toContain('"created": "lead 1"');
    expect(document.querySelectorAll(".ai-msg")).toHaveLength(2);
  });

  it("says when the assistant gave no answer at all", async () => {
    messagesBy.s1 = [
      { id: "a1", role: "user", content: "Do it", seq: 1 },
      { id: "a2", role: "assistant", content: "", seq: 2 },
    ];
    await openOld();
    expect(document.body.textContent).toContain("The assistant gave no answer.");
  });

  it.each([
    ["waiting", "Waiting for your approval", "Review"],
    ["approved", "Approved", "Open"],
    ["rejected", "Rejected", "Open"],
    ["expired", "Expired", "Open"],
    ["failed", "Failed", "Open"],
  ])("tells a %s plan from one that still waits", async (state, title, go) => {
    const id = `plan-${state}`;
    plans = { [id]: state };
    messagesBy.s1 = [
      { id: "a1", role: "user", content: "Do it", seq: 1 },
      { id: "a2", role: "assistant", content: "Proposed.", seq: 2, plan_ids: [id] },
    ];
    await openOld();
    const card = q<HTMLAnchorElement>("a.ai-proposal")!;
    expect(card.getAttribute("href")).toBe(`#/approvals?id=${id}`);
    expect(card.querySelector("strong")?.textContent).toBe(title);
    expect(card.querySelector(".ai-proposal-go")?.textContent).toBe(go);
    // Only a plan that waits claims to wait.
    expect(card.textContent?.includes("Review it in your approvals inbox")).toBe(
      state === "waiting",
    );
  });

  it("makes no claim about a plan it cannot read", async () => {
    plans = {};
    messagesBy.s1 = [
      { id: "a1", role: "user", content: "Do it", seq: 1 },
      { id: "a2", role: "assistant", content: "Proposed.", seq: 2, plan_ids: ["plan-unknown"] },
    ];
    await openOld();
    const card = q<HTMLAnchorElement>("a.ai-proposal")!;
    expect(card.querySelector("strong")?.textContent).toBe("Proposed change");
    expect(card.textContent).not.toContain("Waiting");
  });

  it("finds the plan of a step whose message carries no plan ids", async () => {
    plans = { "plan-step": "approved" };
    messagesBy.s1 = [
      { id: "a1", role: "user", content: "Do it", seq: 1 },
      {
        id: "a2",
        role: "assistant",
        content: "",
        seq: 2,
        tool_calls: [
          { id: "c1", name: "lead__update", input: {}, status: "proposed", plan_id: "plan-step" },
        ],
      },
    ];
    await openOld();
    expect(q("a.ai-proposal strong")?.textContent).toBe("Approved");
  });
});

describe("the welcome", () => {
  it.each([0, 1, 2, 3] as const)(
    "shows what level %i does, as the words of that level",
    async (level) => {
      status = { enabled: true, configured: true, autonomy: level };
      await openSheet();
      expect(q(".ai-welcome .hint")?.textContent).toBe(welcome(level));
    },
  );

  it("says that records are saved at once where the level applies them, and not where it does not", () => {
    for (const level of [1, 3] as const) {
      expect(welcome(level)).toContain("saved at once");
      // The old text promised a review that does not happen at these levels.
      expect(welcome(level)).not.toContain("for your approval first");
    }
    expect(welcome(0)).toContain("only read");
    expect(welcome(2)).toContain("waits in your approvals inbox until you approve it");
    for (const level of [0, 1, 2, 3] as const) {
      expect(welcome(level)).not.toContain("setting");
      expect(welcome(level)).not.toContain("draft something");
    }
  });
});

// ---------------------------------------------------------------------------------------------
// The history and the long chat (audit UI13, UI15).
// ---------------------------------------------------------------------------------------------

describe("the history and the long chat", () => {
  it("asks for the archived chats on their own, and for earlier chats by offset when the first page was full", async () => {
    sessions.push({ id: "s3", title: "Archived thing", modified_at: now(), archived: true });
    // Two live chats are there already; with these the first page is full, and one lies beyond it.
    for (let i = 0; i < SESSION_PAGE - 2; i++)
      sessions.push({
        id: `f${i}`,
        title: `Filler chat ${i}`,
        modified_at: "2021-03-01T10:00:00Z",
        archived: false,
      });
    sessions.push({
      id: "s9",
      title: "Much older chat",
      modified_at: "2019-05-01T10:00:00Z",
      archived: false,
    });
    await openSheet();
    await act(async () => button("Chats")!.click());
    await settleAll();
    expect(document.body.textContent).not.toContain("Archived thing");
    expect(document.body.textContent).not.toContain("Much older chat");
    await act(async () => button("Show earlier chats")!.click());
    await settleAll();
    // The server pages the chats by `limit` and `offset`: the next page starts after the first.
    const more = calls.filter((c) => c.command === "ai_session.list").at(-1)!;
    expect(more.body.offset).toBe(SESSION_PAGE);
    expect(more.body.limit).toBe(SESSION_PAGE);
    expect(more.body).not.toHaveProperty("cursor");
    expect(document.body.textContent).toContain("Much older chat");
    expect(button("Show earlier chats")).toBeUndefined();
    await act(async () => button("Show archived chats")!.click());
    await settleAll();
    const asked = calls.filter((c) => c.command === "ai_session.list").at(-1)!;
    expect(asked.body.filter).toEqual([{ field: "archived", op: "eq", value: true }]);
    expect(document.body.textContent).toContain("Archived thing");
    expect(document.body.textContent).not.toContain("Overdue invoices");
    expect(button("Hide archived chats")).toBeTruthy();
    await act(async () => button("Hide archived chats")!.click());
    await settleAll();
    expect(document.body.textContent).toContain("Overdue invoices");
  });

  it("offers no 'earlier chats' button when the server has no more", async () => {
    await openSheet();
    await act(async () => button("Chats")!.click());
    await settleAll();
    expect(button("Show earlier chats")).toBeUndefined();
  });

  /** `n` rows of one chat, `seq` 1 to `n`; the first is "An earlier question". */
  const rowsOfChat = (n: number) =>
    Array.from({ length: n }, (_, i) => ({
      id: `r${i + 1}`,
      role: i % 2 ? "assistant" : "user",
      content: i === 0 ? "An earlier question" : `Row ${i + 1}`,
      seq: i + 1,
    }));

  it("loads older messages in front of the ones shown, asking below the oldest `seq` it has", async () => {
    // Two rows more than a page: the newest page holds seq 3 and up, and two lie before it.
    messagesBy.s1 = rowsOfChat(MESSAGE_PAGE + 2);
    await openSheet();
    await act(async () => button("Chats")!.click());
    await act(async () => button("Overdue invoices")!.click());
    await settleAll();
    expect(button("Load older messages")).toBeTruthy();
    expect(q(".ai-thread")!.textContent).not.toContain("An earlier question");
    await act(async () => button("Load older messages")!.click());
    await settleAll();
    // The server has no cursor; the older page is asked for below the oldest `seq` shown, 3.
    const asked = calls.filter((c) => c.command === "ai_message.list").at(-1)!;
    expect(asked.body.before).toBe(3);
    expect(asked.body).not.toHaveProperty("cursor");
    const text = q(".ai-thread")!.textContent ?? "";
    expect(text.indexOf("An earlier question")).toBeGreaterThanOrEqual(0);
    expect(text.indexOf("An earlier question")).toBeLessThan(text.indexOf("Row 3"));
    // Nothing lies below seq 1, so there is nothing more to load.
    expect(button("Load older messages")).toBeUndefined();
  });

  it("offers no older messages for a full page that starts at the first message of the chat", async () => {
    messagesBy.s1 = rowsOfChat(MESSAGE_PAGE);
    await openSheet();
    await act(async () => button("Chats")!.click());
    await act(async () => button("Overdue invoices")!.click());
    await settleAll();
    expect(q(".ai-thread")!.textContent).toContain("An earlier question");
    expect(button("Load older messages")).toBeUndefined();
  });

  it("keeps loading older pages until the first message of a long chat is shown", async () => {
    // Two and a half pages: three reads, each below the oldest `seq` of the one before.
    const total = MESSAGE_PAGE * 2 + MESSAGE_PAGE / 2;
    messagesBy.s1 = rowsOfChat(total);
    await openSheet();
    await act(async () => button("Chats")!.click());
    await act(async () => button("Overdue invoices")!.click());
    await settleAll();
    const reads = () => calls.filter((c) => c.command === "ai_message.list");
    expect(reads().map((c) => c.body.before)).toEqual([undefined]);
    await act(async () => button("Load older messages")!.click());
    await settleAll();
    await act(async () => button("Load older messages")!.click());
    await settleAll();
    // The first read shows seq 301 to 500, the second 101 to 300, the third 1 to 100.
    expect(reads().map((c) => c.body.before)).toEqual([
      undefined,
      total - MESSAGE_PAGE + 1,
      total - 2 * MESSAGE_PAGE + 1,
    ]);
    expect(button("Load older messages")).toBeUndefined();
    expect(q(".ai-thread")!.textContent).toContain("An earlier question");
    expect(q(".ai-thread")!.querySelectorAll(".ai-msg").length).toBe(total);
  });

  it("puts the rows of a page in the order of the chat, whatever order the server sends them in", async () => {
    messagesBy.s1 = [
      { id: "b2", role: "assistant", content: "The second", seq: 2 },
      { id: "b1", role: "user", content: "The first", seq: 1 },
    ];
    await openSheet();
    await act(async () => button("Chats")!.click());
    await act(async () => button("Overdue invoices")!.click());
    await settleAll();
    const text = q(".ai-thread")!.textContent ?? "";
    expect(text.indexOf("The first")).toBeLessThan(text.indexOf("The second"));
  });
});

describe("the model", () => {
  it("is named in the header when the instance offers several, and not when it offers one", async () => {
    status = {
      enabled: true,
      configured: true,
      autonomy: 2,
      model: "model-a",
      models: ["model-a", "model-b"],
    };
    await openSheet();
    expect(q(".ai-head .ai-model")?.textContent).toBe("model-a");
    status = {
      enabled: true,
      configured: true,
      autonomy: 2,
      model: "model-a",
      models: ["model-a"],
    };
    await mount(<AiEntry token="tok2" />);
    await act(async () => entry().click());
    await settleAll();
    expect(q(".ai-head .ai-model")).toBeNull();
  });
});

// ---------------------------------------------------------------------------------------------
// Customize, AI (audit UI6 and the settings leftovers).
// ---------------------------------------------------------------------------------------------

describe("Customize, AI", () => {
  const notify = vi.fn();
  const screen = async () => {
    notify.mockClear();
    await mount(<AiSettings token="tok" apps={[]} modules={[]} notify={notify} />);
    await settleAll();
  };
  const sw = () => q<HTMLInputElement>("input[role=switch]");
  const changes = () => calls.filter((c) => c.command === "ai.configure").map((c) => c.body);
  const saveFailed = () =>
    expect(notify).toHaveBeenCalledWith("The setting could not be saved. Try again.", "error");

  it("says the environment switched the assistant off, and shows the switch off and unusable", async () => {
    status = {
      enabled: false,
      switched_on: true,
      configured: true,
      autonomy: 2,
      reason: "The AI assistant is switched off on this instance.",
    };
    await screen();
    expect(document.body.textContent).toContain(
      "The assistant is switched off in this instance's environment.",
    );
    expect(sw()?.checked).toBe(false);
    expect(sw()?.disabled).toBe(true);
    expect(changes()).toEqual([]);
  });

  it("lets an administrator turn the assistant on again when it was the switch that turned it off", async () => {
    status = {
      enabled: false,
      switched_on: false,
      configured: true,
      autonomy: 2,
      reason: "off",
    };
    await screen();
    expect(document.body.textContent).not.toContain("in this instance's environment");
    expect(sw()?.checked).toBe(false);
    expect(sw()?.disabled).toBe(false);
    await act(async () => sw()!.click());
    await settleAll();
    // Only the switch is sent: the level, the model and the modules stay as the server has them.
    expect(changes()).toEqual([{ enabled: true }]);
    expect(sw()?.checked).toBe(true);
    expect(sw()?.disabled).toBe(false);
    expect(document.body.textContent).not.toContain("in this instance's environment");
  });

  it("says so when the switch could not be saved, and leaves it as the server has it", async () => {
    status = { enabled: true, switched_on: true, configured: true, autonomy: 2 };
    configureStatus = 500;
    await screen();
    await act(async () => sw()!.click());
    await settleAll();
    saveFailed();
    expect(sw()?.checked).toBe(true);
  });

  it("says that no model is connected, and where it is set up", async () => {
    status = {
      enabled: true,
      configured: false,
      autonomy: 2,
      reason: "AI is not set up on this instance.",
    };
    await screen();
    // Administrators are told what to set (U040).
    expect(document.body.textContent).toContain(
      "Set OBOP_AI_BASE_URL and OBOP_AI_KEY (and OBOP_AI_MODEL) where this instance runs, then start it again.",
    );
    expect(document.body.textContent).toContain("The assistant answers as soon as it is set up.");
  });

  it("offers the models the server lists and saves the choice alone", async () => {
    status = {
      enabled: true,
      switched_on: true,
      configured: true,
      autonomy: 1,
      model: "model-a",
      models: ["model-a", "model-b"],
    };
    await screen();
    const pick = () => q<HTMLSelectElement>("select")!;
    const choose = (model: string) =>
      act(async () => {
        pick().value = model;
        pick().dispatchEvent(new Event("change", { bubbles: true }));
      });
    expect([...pick().options].map((o) => o.value)).toEqual(["model-a", "model-b"]);
    expect(pick().value).toBe("model-a");
    await choose("model-b");
    await settleAll();
    expect(changes()).toEqual([{ model: "model-b" }]);
    expect(pick().value).toBe("model-b");
    expect(notify).toHaveBeenCalledWith("Saved.", "ok");
    // Refused: said, and the list shows the model that is still in use.
    notify.mockClear();
    configureStatus = 400;
    await choose("model-a");
    await settleAll();
    saveFailed();
    expect(notify).toHaveBeenCalledTimes(1);
    expect(pick().value).toBe("model-b");
  });

  it("offers no choice when the instance has one model", async () => {
    status = {
      enabled: true,
      configured: true,
      autonomy: 2,
      model: "model-a",
      models: ["model-a"],
    };
    await screen();
    expect(document.body.textContent).not.toContain("AI model");
  });

  it("shows the level the server has", async () => {
    status = { enabled: true, switched_on: true, configured: true, autonomy: 1 };
    await screen();
    expect(q("[role=slider]")?.getAttribute("aria-valuenow")).toBe("1");
  });

  it("shows an error with a retry, and no switch drawn from defaults, when the status cannot be read", async () => {
    statusFail = 500;
    await screen();
    expect(sw()).toBeNull();
    expect(document.body.textContent).toContain("The AI settings could not be read.");
    statusFail = null;
    await act(async () => button("Try again")!.click());
    await settleAll();
    expect(sw()).toBeTruthy();
    expect(document.body.textContent).not.toContain("could not be read");
  });

  it("says that a server without the assistant has none", async () => {
    statusFail = 404;
    await screen();
    expect(sw()).toBeNull();
    expect(document.body.textContent).toContain("AI is not available on this server.");
  });
});

// ---------------------------------------------------------------------------------------------
// The way into the page on the narrowest phones (audit UI7).
// ---------------------------------------------------------------------------------------------

describe("the account menu", () => {
  const none = () => {};
  const bar = (token?: string) => (
    <TopBar
      apps={[]}
      current={undefined}
      email="ann@example.test"
      menuOpen={false}
      hasMenu={false}
      onMenu={none}
      onLauncher={none}
      onPalette={none}
      onSignOut={none}
      onTheme={none}
      onBrand={none}
      onSecurity={none}
      token={token}
    />
  );
  const items = async (token?: string) => {
    await mount(bar(token));
    await act(async () => q<HTMLButtonElement>("button.avatar-btn")!.click());
    return [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
  };

  it("offers the assistant, which opens its page, where the top-bar button has no room", async () => {
    const all = await items("tok");
    const item = all.find((el) => el.textContent?.includes("AI assistant"));
    expect(item).toBeTruthy();
    await act(async () => item!.click());
    expect(location.hash).toBe("#/ai");
  });

  it("offers nothing when the assistant is off", async () => {
    status = { enabled: false, configured: false, autonomy: 2 };
    expect((await items("tok")).some((el) => el.textContent?.includes("AI assistant"))).toBe(false);
  });
});

// Every address of the assistant is its one page, so a link to a list of its tables, to a new chat or to
// a chat that the palette found would open that page and nothing else.
describe("the command palette", () => {
  it("offers no list of the assistant's tables and does not search them", async () => {
    const model = (name: string) => ({
      name,
      can_create: true,
      fields: [{ name: "title", kind: "text" }],
      actions: [],
    });
    const app = (id: string, name: string, model_: string) =>
      ({ id, name, color: "#000", module: { id, name, models: [model(model_)] } }) as never;
    await mount(
      <Palette
        apps={[app("ai", "AI assistant", "ai_session"), app("crm", "CRM", "lead")]}
        data={{ token: "tok", store: { cached: () => undefined, peek: () => undefined } } as never}
        onClose={() => {}}
      />,
    );
    const hits = () =>
      [...document.querySelectorAll(".palette [role=option]")].map((x) => x.textContent);
    typeInto(q<HTMLInputElement>(".palette input")!, "new");
    await act(async () => new Promise((r) => setTimeout(r, 200)));
    expect(hits().some((x) => /lead/i.test(x ?? ""))).toBe(true);
    expect(hits().filter((x) => /session|assistant/i.test(x ?? ""))).toEqual([]);
    expect(calls.some((c) => c.command === "ai_session.search")).toBe(false);
    expect(calls.some((c) => c.command === "lead.search")).toBe(true);
  });
});

describe("the page", () => {
  it("has the history beside the chat, and a button that switches between them on a narrow page", async () => {
    await mount(<AiPage token="tok" />);
    expect(q(".ai-page .ai-panel.ai-page")).toBeTruthy();
    expect(q(".ai-page .ai-history-btn")).toBeTruthy();
    await act(async () => button("Chats")!.click());
    expect(q(".ai-panel")?.getAttribute("data-view")).toBe("history");
    await act(async () => button("Chats")!.click());
    expect(q(".ai-panel")?.getAttribute("data-view")).toBe("chat");
  });
});

// ---------------------------------------------------------------------------------------------
// The gaps of Z51: what the panel says and does when the server is slow, refuses, or has moved on.
// ---------------------------------------------------------------------------------------------

const askNow = async (text: string) => {
  typeInto(box(), text);
  await press(box(), "Enter");
  await settleAll();
};
const openFromHistory = async (title: string) => {
  await act(async () => button("Chats")!.click());
  await settle();
  await act(async () => button(title)!.click());
  await settleAll();
};
const count = (command: string) => calls.filter((c) => c.command === command).length;
/** Answer one command otherwise than the stub does, from now on. */
const answerWith = (command: string, answer: () => Response) => {
  const before = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (url, init) =>
    String(url).split("?")[0] === `/api/${command.replace(".", "/")}`
      ? answer()
      : before(url as string, init),
  );
};

describe("a turn that is running", () => {
  let release: (r: Response) => void;
  const hold = () => {
    sendAnswer = () => new Promise<Response>((r) => (release = r));
  };

  it("is stopped by the button, which says that it is stopping until the turn ends", async () => {
    await openSheet();
    hold();
    await askNow("Slow question");
    await act(async () => button("Stop")!.click());
    await settle();
    expect(calls.filter((c) => c.command === "ai.stop").map((c) => c.body)).toEqual([
      { session: "s-new" },
    ]);
    expect(q<HTMLButtonElement>(".ai-send")!.disabled).toBe(true);
    expect(q(".ai-working [role=status]")?.textContent).toBe("Stopping…");
    // The turn's own answer says how it ended; the row the server wrote is told apart from an answer.
    messagesBy["s-new"] = [
      { id: "n1", role: "user", content: "Slow question", seq: 1 },
      {
        id: "n2",
        role: "assistant",
        content: "You stopped this answer. Nothing was changed.",
        note: "stopped",
        seq: 2,
      },
    ];
    await act(async () =>
      release(
        json(200, {
          value: {
            status: "stopped",
            notice: "You stopped this answer.",
            messages: messagesBy["s-new"],
            plan_ids: [],
          },
        }),
      ),
    );
    await settleAll();
    expect(q(".ai-working")).toBeNull();
    expect(q(".ai-note[data-status=stopped]")?.textContent).toContain("You stopped this answer.");
    expect(q(".ai-note")?.textContent).toContain("Nothing was changed.");
    // It is said once: in the thread, not again above the composer.
    expect(note()).toBeNull();
    expect(button("Send")).toBeTruthy();
  });

  it("says so when it could not be stopped, and can be asked again", async () => {
    await openSheet();
    hold();
    await askNow("Slow question");
    stopFail = true;
    await act(async () => button("Stop")!.click());
    await settle();
    expect(q(".ai-working [role=status]")?.textContent).toContain("It could not be stopped.");
    expect(q<HTMLButtonElement>(".ai-send")!.disabled).toBe(false);
    expect(button("Stop")).toBeTruthy();
  });

  it("shows the steps that are done while it goes on, asking only for what is new", async () => {
    await openSheet();
    hold();
    await askNow("List my leads");
    messagesBy["s-new"] = [
      { id: "n1", role: "user", content: "List my leads", seq: 1 },
      {
        id: "n2",
        role: "assistant",
        content: "",
        seq: 2,
        tool_calls: [{ id: "c1", name: "lead__list", input: {}, status: "ok" }],
      },
    ];
    await act(async () => new Promise((r) => setTimeout(r, 1700)));
    await settleAll();
    const reads = calls.filter((c) => c.command === "ai_message.list");
    expect(reads.at(-1)?.body.filter).toEqual([
      { field: "session", op: "eq", value: "s-new" },
      { field: "seq", op: "gt", value: 0 },
    ]);
    // Drawn open while the turn runs, and the question is there once.
    expect(q("details.ai-steps")?.hasAttribute("open")).toBe(true);
    expect(q("details.ai-steps")?.textContent).toContain("Look up lead");
    expect(document.querySelectorAll(".ai-msg.mine")).toHaveLength(1);
    expect(document.body.textContent).toContain(WORKING);
  });
});

describe("a turn that ended without an answer", () => {
  const failed = (note: string, content: string) => {
    messagesBy["s-new"] = [
      { id: "n1", role: "user", content: "Tidy up my leads", seq: 1 },
      { id: "n2", role: "assistant", content, note, seq: 2 },
    ];
    sendAnswer = () =>
      json(200, {
        value: { status: note, notice: content, messages: messagesBy["s-new"], plan_ids: [] },
      });
  };

  it("names what it did in the words of the menu and asks the same question again", async () => {
    await openSheet();
    failed(
      "failed",
      "The answer was cut off. Ask again with a smaller request. Changed before it stopped: lead__create, lead__update. Waiting for approval: invoice__post.",
    );
    await askNow("Tidy up my leads");
    const text = q(".ai-note")!.textContent!;
    expect(text).toContain("The answer was cut off. Ask again with a smaller request.");
    expect(text).toContain("Changed before it stopped: Create lead, Change lead.");
    expect(text).toContain("Waiting for approval: Post invoice.");
    expect(document.body.textContent).not.toContain("lead__create");
    await act(async () => button("Try again")!.click());
    await settleAll();
    expect(calls.filter((c) => c.command === "ai.send").map((c) => c.body.text)).toEqual([
      "Tidy up my leads",
      "Tidy up my leads",
    ]);
  });

  it("offers no second try where it could not help", async () => {
    await openSheet();
    failed(
      "capped",
      "I stopped before finishing: this request took more steps than one answer may (8 calls to the AI service). Ask me again with a narrower request. Nothing was changed.",
    );
    await askNow("Tidy up my leads");
    expect(q(".ai-note")?.textContent).toContain("took more steps than one answer may.");
    expect(q(".ai-note")?.textContent).not.toContain("8 calls");
    expect(button("Try again")).toBeUndefined();
  });

  it.each([
    [
      "rate_limited",
      "You are sending messages faster than the assistant takes them (at most 20 a minute). Wait about 12 seconds and send this again.",
      "Wait about 12 seconds and send this again.",
    ],
    [
      "read_only",
      "This chat was made before chats kept their own placeholders, so it can be read here but not continued. Start a new chat.",
      "This chat is from an older version of the assistant.",
    ],
  ])("gives the words back for %s and says why", async (status, notice, said) => {
    await openSheet();
    await openFromHistory("Overdue invoices");
    sendAnswer = () => json(200, { value: { status, notice, messages: [], plan_ids: [] } });
    const reads = count("ai_message.list");
    await askNow("And the rest?");
    expect(note()?.textContent).toContain(said);
    expect(box().value).toBe("And the rest?");
    // It is known not to be stored: the chat is read once after the turn, not searched for the words.
    expect(count("ai_message.list")).toBe(reads + 1);
    if (status !== "read_only") return;
    // The words go along into a new chat.
    const go = q<HTMLButtonElement>(".ai-problem-act")!;
    expect(go.textContent).toBe("New chat");
    await act(async () => go.click());
    await settleAll();
    expect(box().value).toBe("And the rest?");
    expect(document.body.textContent).toContain("How can I help?");
    expect(note()).toBeNull();
  });

  it.each([
    ["a refusal", () => json(400, { code: "record_not_found", error: "no ai_session s1" })],
    [
      "its own status",
      () => json(200, { value: { status: "gone", notice: "x", messages: [], plan_ids: [] } }),
    ],
  ])(
    "moves the words into a new chat when the chat was deleted elsewhere (%s)",
    async (_, answer) => {
      await openSheet();
      await openFromHistory("Overdue invoices");
      sendAnswer = answer;
      await askNow("One more thing");
      expect(note()?.textContent).toContain("This chat was deleted. Your message is still here");
      expect(document.body.textContent).not.toContain("no ai_session");
      expect(document.body.textContent).not.toContain("Three are overdue.");
      expect(box().value).toBe("One more thing");
      // Sent again, it starts a new chat, and what was said of the old one is over.
      sendAnswer = () => json(200, { value: { status: "ok", messages: [], plan_ids: [] } });
      await press(box(), "Enter");
      await settleAll();
      expect(count("ai_session.create")).toBe(1);
      expect(note()).toBeNull();
    },
  );
});

describe("what the panel knows of the server", () => {
  it("asks for the status when it opens and after every turn, so the meter is not that of the page load", async () => {
    status = { ...status, allowance: { spent_usd: 1, limit_usd: 4 } };
    await openSheet();
    await settleAll();
    const opened = count("ai.status");
    expect(opened).toBe(2);
    status = { ...status, allowance: { spent_usd: 2, limit_usd: 4 } };
    await askNow("Hello");
    expect(count("ai.status")).toBe(opened + 1);
    expect(document.body.textContent).toContain("$2.00 of $4.00");
  });

  it("keeps the panel when that read fails, and lets it go when the assistant is switched off", async () => {
    await openSheet();
    await settleAll();
    answerWith("ai.status", () => json(500, { error: "down" }));
    await askNow("Hello");
    expect(q("[role=dialog]")).toBeTruthy();
    answerWith("ai.status", () => json(200, { value: { enabled: false, autonomy: 2 } }));
    await askNow("Hello again");
    expect(q("[role=dialog]")).toBeNull();
  });

  it("asks again when the person does: the allowance may have been renewed", async () => {
    status = { ...status, allowance: { spent_usd: 4, limit_usd: 4 } };
    await openSheet();
    await settleAll();
    expect(box().disabled).toBe(true);
    status = { ...status, allowance: { spent_usd: 0, limit_usd: 4 } };
    await act(async () => button("Check again")!.click());
    await settleAll();
    expect(box().disabled).toBe(false);
    expect(note()).toBeNull();
  });

  it("says that a chat or the list could not be loaded, and tries again", async () => {
    let down = true;
    await mount(<AiEntry token="tok" />);
    for (const c of ["ai_session.list", "ai_message.list"]) {
      const before = vi.mocked(fetch).getMockImplementation()!;
      vi.mocked(fetch).mockImplementation(async (url, init) =>
        down && String(url).split("?")[0] === `/api/${c.replace(".", "/")}`
          ? json(500, { error: "down" })
          : before(url as string, init),
      );
    }
    await act(async () => entry().click());
    await settleAll();
    await act(async () => button("Chats")!.click());
    expect(q(".ai-sessions")?.textContent).toContain("Your chats could not be loaded.");
    expect(q(".ai-sessions")?.textContent).not.toContain("No chats yet.");
    down = false;
    await act(async () => button("Try again")!.click());
    await settleAll();
    down = true;
    await act(async () => button("Overdue invoices")!.click());
    await settleAll();
    expect(q(".ai-thread")?.textContent).toContain("The chat could not be loaded.");
    expect(q(".ai-thread")?.textContent).not.toContain("How can I help?");
    down = false;
    await act(async () => button("Try again")!.click());
    await settleAll();
    expect(q(".ai-thread")?.textContent).toContain("Three are overdue.");
  });

  it("says on the page why the assistant is not there", async () => {
    status = {
      enabled: false,
      autonomy: 2,
      reason: "The AI assistant is switched off on this instance.",
    };
    await mount(<AiPage token="tok" />);
    await settle();
    expect(document.body.textContent).toContain("AI is not available for this workspace.");
    expect(document.body.textContent).toContain(
      "The AI assistant is switched off on this instance.",
    );
  });

  it("suggests an available model without overriding the saved choice", async () => {
    status = {
      ...status,
      model: "custom",
      models: ["custom", "gpt-6-luna"],
      recommendation: { model: "gpt-6-luna", kind: "routine" },
    };
    await mount(<AiSettings token="tok" apps={[]} modules={[]} notify={() => {}} />);
    await settleAll();
    expect(document.body.textContent).toContain("Recommended for everyday tasks");
    expect(document.querySelector<HTMLSelectElement>(".ai-settings select")?.value).toBe("custom");
  });

  it("says in Customize why another model than the chosen one answers", async () => {
    status = {
      ...status,
      models: ["m", "n"],
      model_note:
        "The model that was chosen for this instance is not one it may use any more, so the default model is used. An administrator can choose another in Customize, AI agents.",
    };
    await mount(<AiSettings token="tok" apps={[]} modules={[]} notify={() => {}} />);
    await settleAll();
    expect(document.body.textContent).toContain("so the default model is used.");
  });
});

describe("the message field", () => {
  it("keeps what is typed in each chat apart", async () => {
    await openSheet();
    typeInto(box(), "for a new chat");
    await settle();
    await openFromHistory("Overdue invoices");
    expect(box().value).toBe("");
    typeInto(box(), "for the invoices");
    await settle();
    await openFromHistory("Old plan");
    expect(box().value).toBe("");
    await openFromHistory("Overdue invoices");
    expect(box().value).toBe("for the invoices");
    await act(async () => button("New chat")!.click());
    await settle();
    expect(box().value).toBe("for a new chat");
  });

  it("counts the characters near the limit and does not send more than the server takes", async () => {
    await openSheet();
    typeInto(box(), "a".repeat(100));
    await settle();
    expect(q(".ai-composer .counter")).toBeNull();
    // An emoji is one character for the server and two for the browser.
    typeInto(box(), "\u{1F600}".repeat(8000));
    await settle();
    expect(q(".ai-composer .counter")?.textContent).toBe("8,000 of 8,000 characters");
    expect(q<HTMLButtonElement>(".ai-send")!.disabled).toBe(false);
    typeInto(box(), "a".repeat(8001));
    await settle();
    expect(q(".ai-composer .counter.over")?.textContent).toBe("8,001 of 8,000 characters");
    expect(box().getAttribute("aria-invalid")).toBe("true");
    expect(q<HTMLButtonElement>(".ai-send")!.disabled).toBe(true);
    await press(box(), "Enter");
    await settle();
    expect(count("ai.send")).toBe(0);
    expect(count("ai_session.create")).toBe(0);
  });

  it("forgets that a chat could not be made once the person goes on", async () => {
    await openSheet();
    answerWith("ai_session.create", () => json(500, { error: "down" }));
    await askNow("Hello");
    expect(note()).toBeTruthy();
    expect(box().value).toBe("Hello");
    await openFromHistory("Overdue invoices");
    await act(async () => button("New chat")!.click());
    await settle();
    expect(note()).toBeNull();
    expect(box().value).toBe("Hello");
  });
});

// ---------------------------------------------------------------------------------------------
// Customize, AI agents: who may use AI and what agents may do (D124).
// ---------------------------------------------------------------------------------------------

describe("Customize, AI agents", () => {
  const changes = () => calls.filter((c) => c.command === "ai.configure").map((c) => c.body);
  const all = { read: true, edit: true, act: true };
  const screen = async (over: Record<string, unknown> = {}) => {
    status = {
      enabled: true,
      configured: true,
      autonomy: 2,
      disabled_modules: [],
      allowed_groups: null,
      module_levels: {},
      external_level: null,
      ...over,
    };
    answerWith("ai.reach", () =>
      json(200, {
        value: {
          apps: [
            { id: "crm", assistant: all, agents: all },
            { id: "hr", assistant: { read: false, edit: false, act: false }, agents: all },
          ],
        },
      }),
    );
    answerWith("module.list", () =>
      json(200, {
        value: [
          {
            id: "crm",
            name: "CRM",
            contents: { models: [{ name: "lead", read_group: "crm.user" }] },
          },
        ],
      }),
    );
    answerWith("auth.groups", () => json(200, { groups: ["crm.user", "base.user"] }));
    const apps = [{ id: "crm", name: "CRM", module: { id: "crm", name: "crm", models: [] } }];
    await mount(<AiSettings token="tok" apps={apps as never} modules={[]} notify={() => {}} />);
    await settleAll();
  };
  const choose = async (label: string, value: string) => {
    const pick = [...document.querySelectorAll<HTMLSelectElement>("select")].find((s) =>
      document.querySelector(`label[for="${s.id}"]`)?.textContent?.includes(label),
    )!;
    await act(async () => {
      pick.value = value;
      pick.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await settleAll();
  };
  const tick = async (group: string) => {
    const box = [...document.querySelectorAll<HTMLLabelElement>(".ai-groups label")].find(
      (l) => l.querySelector("code")?.textContent === group,
    )!;
    await act(async () => box.querySelector("input")!.click());
    await settleAll();
  };
  const press = async (name: string) => {
    await act(async () => button(name)!.click());
    await settleAll();
  };

  it("lets everyone use AI until a group is ticked, and saves only that", async () => {
    await screen();
    expect(q(".ai-groups")).toBeNull();
    await press("Only selected groups");
    expect(changes()).toEqual([]);
    expect(document.body.textContent).toContain("Until then everyone can still use AI.");
    await tick("crm.user");
    expect(changes()).toEqual([{ allowed_groups: ["crm.user"] }]);
    await tick("crm.user");
    expect(changes().at(-1)).toEqual({ allowed_groups: [] });
    expect(document.body.textContent).toContain("Only administrators can use AI now.");
    await press("Everyone");
    expect(changes().at(-1)).toEqual({ allowed_groups: null });
    expect(q(".ai-groups")).toBeNull();
  });

  it("holds one app tighter, closes it, and sets what connected agents may do", async () => {
    await screen({ module_levels: { crm: 1 }, disabled_modules: ["hr"] });
    expect(document.body.textContent).toContain("Never open to the built-in assistant");
    await choose("Access to CRM", "0");
    expect(changes().at(-1)).toEqual({ disabled_modules: ["hr"], module_levels: { crm: 0 } });
    await choose("Access to CRM", "off");
    expect(changes().at(-1)).toEqual({ disabled_modules: ["hr", "crm"], module_levels: {} });
    await choose("Access to CRM", "");
    expect(changes().at(-1)).toEqual({ disabled_modules: ["hr"], module_levels: {} });
    await choose("Most they can do", "off");
    expect(changes().at(-1)).toEqual({ external_level: "off" });
    await choose("Most they can do", "2");
    expect(changes().at(-1)).toEqual({ external_level: 2 });
    await choose("Most they can do", "token");
    expect(changes().at(-1)).toEqual({ external_level: "token" });
  });

  it("says when a stored setting cannot be read, and offers the strictest", async () => {
    await screen({
      settings_error: "the stored setting allowed_groups cannot be read",
      disabled_modules: ["invoicing"],
      module_levels: { crm: 1 },
    });
    await press("Start again with the strictest settings");
    // Every app is closed, the one that already was among them: nothing is opened by the repair.
    expect(changes()).toEqual([
      {
        allowed_groups: [],
        module_levels: { crm: 1 },
        disabled_modules: ["crm", "hr", "invoicing"],
        external_level: "off",
      },
    ]);
  });

  it("says by the slider that it holds the assistant alone", async () => {
    await screen({ module_levels: { crm: 3 } });
    const text = document.body.textContent!;
    const slider = text.indexOf("How much should the assistant do for you?");
    expect(slider).toBeGreaterThan(text.indexOf("Built-in assistant"));
    expect(slider).toBeLessThan(text.indexOf("Who can use AI"));
    expect(text).toContain("Agents you connect are set separately below.");
    // "Full" stored for an app limits nothing, and is shown as that.
    expect(
      [...document.querySelectorAll<HTMLSelectElement>(".ai-apps select")].map((s) => s.value),
    ).toEqual(["", ""]);
  });
});
