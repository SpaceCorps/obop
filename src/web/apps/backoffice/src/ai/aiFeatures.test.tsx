// @vitest-environment jsdom
// The assistant's model picker, voice input, question cards and chat status (D110). The server is a
// stub of `fetch` with the shapes of aiApi.ts; the recogniser is a fake Web Speech API.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import { AiEntry } from "./AiEntry.tsx";
import { titleOf } from "./aiState.ts";
import { cameBack, speechLang, withSpoken } from "./dictation.ts";
import { chosenModel, modelHint, modelName } from "./model.ts";
import { answerOf, askingOf, composeAnswers, questionsOf, type AiQuestion } from "./questions.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let container: HTMLDivElement;
let root: Root;
let calls: { command: string; body: Record<string, unknown> }[];
let status: Record<string, unknown>;
let sessions: Record<string, unknown>[];
/** The page of the history after the first one. */
let earlier: Record<string, unknown>[];
let messages: Record<string, Record<string, unknown>[]>;
let sendAnswer: () => Response | Promise<Response>;

const json = (code: number, body: unknown) =>
  new Response(JSON.stringify(body), {
    status: code,
    headers: { "content-type": "application/json" },
  });
const now = () => new Date().toISOString();
const reply = (rows: Record<string, unknown>[] = [], extra: Record<string, unknown> = {}) =>
  json(200, { value: { status: "ok", messages: rows, plan_ids: [], ...extra } });

beforeEach(async () => {
  calls = [];
  status = { enabled: true, configured: true, model: "m", autonomy: 2 };
  sessions = [
    { id: "s1", title: "Overdue invoices", modified_at: now(), archived: false },
    { id: "s2", title: "Old plan", modified_at: "2020-01-02T10:00:00Z", archived: false },
  ];
  earlier = [];
  messages = {};
  sendAnswer = () => reply();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const m = /^\/api\/([a-z_]+)\/([a-z_]+)/.exec(String(url));
      if (!m) return json(404, {});
      const command = `${m[1]}.${m[2]}`;
      const body = init?.body ? (JSON.parse(String(init.body)) as Record<string, unknown>) : {};
      calls.push({ command, body });
      switch (command) {
        case "ai.status":
          return json(200, { value: status });
        case "ai_session.list":
          return json(200, { value: body.offset ? earlier : sessions });
        case "ai_session.update":
          return json(200, { value: body });
        case "ai_session.create":
          return json(200, { value: { id: "s-new", title: "", modified_at: now() } });
        case "ai_message.list": {
          const chat = String((body.filter as { value?: unknown }[] | undefined)?.[0]?.value);
          return json(200, { value: messages[chat] ?? [] });
        }
        case "ai.send":
          return sendAnswer();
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
  container.remove();
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

const settle = () => act(async () => new Promise((r) => setTimeout(r, 0)));
const settleAll = async () => {
  for (let i = 0; i < 4; i++) await settle();
};
const q = <T extends Element>(sel: string) => document.querySelector<T>(sel);
const all = <T extends Element>(sel: string) => [...document.querySelectorAll<T>(sel)];
const named = <T extends HTMLElement>(sel: string, name: string) =>
  all<T>(sel).find((e) => (e.getAttribute("aria-label") ?? e.textContent?.trim()) === name) as T;
const button = (name: string) => named<HTMLButtonElement>("button", name);
const click = async (el: Element) => {
  await act(async () => (el as HTMLElement).click());
  await settle();
};
const entry = () => q<HTMLButtonElement>(".ai-entry")!;
const box = () => q<HTMLTextAreaElement>(".ai-composer textarea")!;
const chatRow = (title: string) =>
  all<HTMLButtonElement>(".ai-session").find(
    (b) => b.querySelector(".ai-session-title")?.textContent === title,
  )!;
const open = async (title: string) => {
  await click(button("Chat history"));
  await click(chatRow(title));
  await settleAll();
};
const openSheet = async () => {
  await act(async () => root.render(<AiEntry token="tok" />));
  await settle();
  await click(entry());
  await settleAll();
};
function type(el: HTMLTextAreaElement | HTMLInputElement, value: string) {
  const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement : HTMLInputElement;
  act(() => {
    Object.getOwnPropertyDescriptor(proto.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
const press = (el: Element, key: string) =>
  act(async () => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  });
const say = async (text: string) => {
  type(box(), text);
  await press(box(), "Enter");
  await settleAll();
};
const sent = () => calls.filter((c) => c.command === "ai.send").map((c) => c.body);
/** Holds `ai.send` until the returned function answers it. */
const hold = () => {
  let release: (r: Response) => void = () => {};
  sendAnswer = () => new Promise<Response>((r) => (release = r));
  return async (r: Response = reply()) => {
    await act(async () => release(r));
    await settleAll();
  };
};

const QUESTIONS: AiQuestion[] = [
  {
    header: "Colour",
    question: "Which colour should the sign be?",
    options: [{ label: "Blue", description: "The one in use" }, { label: "Green" }],
  },
  {
    header: "Extras",
    question: "What should come with it?",
    multiple: true,
    options: [{ label: "A frame" }, { label: "A light" }],
  },
];
type Row = { id: string; role: string; content: string } & Record<string, unknown>;
const asked = (questions: AiQuestion[], rows: Row[] = []): Row[] => [
  { id: "m1", role: "user", content: "Order a sign", recorded_at: now() },
  {
    id: "m2",
    role: "assistant",
    content: "",
    questions,
    tool_calls: [{ id: "c1", name: "ask_user", input: {}, status: "ok" }],
    recorded_at: now(),
  },
  ...rows,
];

describe("the model of a chat", () => {
  const MODELS = ["claude-sonnet-5-5", "claude-haiku-5-5", "claude-opus-5-5"];
  beforeEach(() => {
    status = { ...status, model: MODELS[0], models: MODELS };
  });
  const picker = () => q<HTMLButtonElement>(".ai-head .ai-model")!;
  const choose = async (name: string) => {
    await click(picker());
    const item = all<HTMLButtonElement>('[role="menuitemradio"]').find((e) =>
      e.textContent!.startsWith(name),
    )!;
    await click(item);
  };

  it("names the models and tells the families apart", () => {
    expect(MODELS.map(modelName)).toEqual([
      "Claude Sonnet 5.5",
      "Claude Haiku 5.5",
      "Claude Opus 5.5",
    ]);
    expect(modelName("claude-3-5-sonnet-20241022")).toBe("claude-3-5-sonnet-20241022");
    expect(modelName("model-a")).toBe("model-a");
    expect(MODELS.map(modelHint)).toEqual([
      "Balanced",
      "Fastest, lowest cost",
      "Most capable, uses more of the allowance",
    ]);
    expect(modelHint("model-a")).toBeUndefined();
  });

  it("takes the pick of this chat, then the chat's model, then the last pick", () => {
    const offered = ["a", "b", "c"];
    expect(chosenModel(offered, "b", "c", "a")).toBe("b");
    expect(chosenModel(offered, undefined, "c", "a")).toBe("c");
    expect(chosenModel(offered, undefined, "gone", "a")).toBe("a");
    expect(chosenModel(offered, undefined, undefined, undefined)).toBeUndefined();
    expect(chosenModel(["a"], "a", "a", "a")).toBeUndefined();
  });

  it("sends no model until one is chosen, then the chosen one, and remembers it", async () => {
    await openSheet();
    expect(picker().textContent).toBe("Claude Sonnet 5.5");
    expect(picker().getAttribute("aria-label")).toBe("AI model: Claude Sonnet 5.5");
    await say("First");
    expect(sent()[0]).toEqual({ session: "s-new", text: "First" });
    await click(picker());
    const items = all('[role="menuitemradio"]').map((e) => [
      e.textContent,
      e.getAttribute("aria-checked"),
    ]);
    expect(items).toEqual([
      ["Claude Sonnet 5.5Balanced", "true"],
      ["Claude Haiku 5.5Fastest, lowest cost", "false"],
      ["Claude Opus 5.5Most capable, uses more of the allowance", "false"],
    ]);
    await press(document.activeElement!, "Escape");
    await choose("Claude Opus");
    expect(picker().textContent).toBe("Claude Opus 5.5");
    await say("Second");
    expect(sent()[1]).toEqual({ session: "s-new", text: "Second", model: "claude-opus-5-5" });
    expect(localStorage.getItem("obop-ai-model")).toBe("claude-opus-5-5");
  });

  it("shows the model of an opened chat, and offers it to a new chat as the last pick", async () => {
    localStorage.setItem("obop-ai-model", "claude-haiku-5-5");
    sessions[0]!.model = "claude-opus-5-5";
    await openSheet();
    // A new chat: the last pick.
    expect(picker().textContent).toBe("Claude Haiku 5.5");
    await open("Overdue invoices");
    expect(picker().textContent).toBe("Claude Opus 5.5");
    await say("Go on");
    expect(sent()[0]).toMatchObject({ session: "s1", model: "claude-opus-5-5" });
  });

  it("does not take a remembered model the instance no longer offers", async () => {
    localStorage.setItem("obop-ai-model", "claude-gone-4-0");
    await openSheet();
    expect(picker().textContent).toBe("Claude Sonnet 5.5");
    await say("Hello");
    expect(sent()[0]).toEqual({ session: "s-new", text: "Hello" });
  });

  it("cannot be changed while a turn runs", async () => {
    await openSheet();
    const answer = hold();
    await say("Slow");
    expect(picker().disabled).toBe(true);
    await answer();
    expect(picker().disabled).toBe(false);
  });

  it("shows the model of a chat from a later page of the history", async () => {
    localStorage.setItem("obop-ai-model", "claude-haiku-5-5");
    sessions = Array.from({ length: 200 }, (_, i) => ({
      id: `p${i}`,
      title: `Chat ${i}`,
      modified_at: now(),
      archived: false,
    }));
    earlier = [{ id: "old", title: "Older chat", modified_at: now(), model: "claude-opus-5-5" }];
    await openSheet();
    await click(button("Chat history"));
    await click(button("Show earlier chats"));
    await settleAll();
    await click(chatRow("Older chat"));
    await settleAll();
    expect(picker().textContent).toBe("Claude Opus 5.5");
  });

  it("is not drawn where there is one model", async () => {
    status = { ...status, models: ["claude-sonnet-5-5"] };
    await openSheet();
    expect(q(".ai-head .ai-model")).toBeNull();
  });
});

describe("questions with options", () => {
  const radios = () => all<HTMLButtonElement>('[role="radio"]');
  const option = (name: string) =>
    all<HTMLButtonElement>(".ai-option[type=button]").find(
      (e) => e.querySelector(".ai-option-label")?.textContent === name,
    )!;

  it("reads them from a row and words the answers", () => {
    expect(questionsOf({ questions: "no" })).toEqual([]);
    expect(questionsOf({ questions: [{ question: "Which?", options: [] }] })).toEqual([]);
    const [colour, extras] = questionsOf({ questions: QUESTIONS });
    expect(answerOf(colour!, { picked: [1], other: "Red" })).toBe("Green");
    expect(answerOf(colour!, { picked: [], other: " Red " })).toBe("Red");
    expect(answerOf(extras!, { picked: [1, 0], other: "A hook" })).toBe("A frame, A light, A hook");
    expect(composeAnswers(QUESTIONS, [{ picked: [0], other: "" }])).toBeNull();
    expect(
      composeAnswers(QUESTIONS, [
        { picked: [0], other: "" },
        { picked: [0, 1], other: "" },
      ]),
    ).toBe("Colour: Blue\nExtras: A frame, A light");
    expect(askingOf(asked(QUESTIONS))).toBe("m2");
    expect(askingOf(asked(QUESTIONS, [{ id: "m3", role: "user", content: "Blue" }]))).toBeNull();
  });

  it("answers one single choice by the click itself, and does not count the question as a tool", async () => {
    messages.s1 = asked([QUESTIONS[0]!]);
    await openSheet();
    await open("Overdue invoices");
    expect(q(".ai-steps")).toBeNull();
    expect(q(".ai-silent")).toBeNull();
    const card = q(".ai-questions")!;
    expect(card.textContent).toContain("Colour");
    expect(card.textContent).toContain("Which colour should the sign be?");
    expect(q('[role="radiogroup"]')!.getAttribute("aria-labelledby")).toBeTruthy();
    // No "Send answers" for one click.
    expect(button("Send answers")).toBeUndefined();
    // Arrows look around and send nothing.
    radios()[0]!.focus();
    await press(radios()[0]!, "ArrowDown");
    expect(document.activeElement).toBe(radios()[1]);
    expect(sent()).toEqual([]);
    await click(option("Green"));
    expect(sent()[0]).toMatchObject({ session: "s1", text: "Green" });
  });

  it("takes an answer in the person's own words", async () => {
    messages.s1 = asked([QUESTIONS[0]!]);
    await openSheet();
    await open("Overdue invoices");
    const other = q<HTMLInputElement>(".ai-other input")!;
    type(other, "Bright red");
    await press(other, "Enter");
    await settleAll();
    expect(sent()[0]).toMatchObject({ text: "Bright red" });
    // The words in the message field were not taken.
    expect(box().value).toBe("");
  });

  it("sends the choices of several questions together, once each has one", async () => {
    messages.s1 = asked(QUESTIONS);
    await openSheet();
    await open("Overdue invoices");
    const send = () => button("Send answers");
    expect(send().disabled).toBe(true);
    await click(option("Blue"));
    expect(sent()).toEqual([]);
    expect(send().disabled).toBe(true);
    await click(option("A frame"));
    await click(option("A light"));
    expect(all('[role="checkbox"]').map((e) => e.getAttribute("aria-checked"))).toEqual([
      "true",
      "true",
    ]);
    await click(send());
    await settleAll();
    expect(sent()[0]).toMatchObject({ text: "Colour: Blue\nExtras: A frame, A light" });
  });

  it("only shows questions that were answered", async () => {
    messages.s1 = asked(QUESTIONS, [
      { id: "m3", role: "user", content: "Colour: Blue\nExtras: A frame", recorded_at: now() },
    ]);
    await openSheet();
    await open("Overdue invoices");
    expect(q(".ai-questions")!.textContent).toContain("Which colour should the sign be?");
    expect(q(".ai-questions button")).toBeNull();
    expect(q(".ai-questions input")).toBeNull();
  });

  it("cannot be answered while a turn runs", async () => {
    messages.s1 = asked([QUESTIONS[0]!]);
    await openSheet();
    await open("Overdue invoices");
    const answer = hold();
    await say("Something else");
    expect(q(".ai-questions button")).toBeNull();
    await answer();
  });
});

describe("which chats are busy or have news", () => {
  it("marks a chat that runs here, and then its unread answer, also on the top-bar button", async () => {
    await openSheet();
    await open("Overdue invoices");
    const answer = hold();
    await say("Slow question");
    await click(button("Chat history"));
    expect(chatRow("Overdue invoices").querySelector(".ai-state .spinner")).toBeTruthy();
    expect(chatRow("Overdue invoices").textContent).toContain("The assistant is working…");
    expect(entry().getAttribute("aria-label")).toBe("AI assistant (working)");
    await answer(reply([{ id: "m9", role: "assistant", content: "Done", recorded_at: now() }]));
    // The history hides the chat, so the answer is news.
    expect(chatRow("Overdue invoices").textContent).toContain("New answer");
    expect(entry().getAttribute("aria-label")).toBe("AI assistant (new answer)");
    await click(chatRow("Overdue invoices"));
    await settleAll();
    expect(entry().getAttribute("aria-label")).toBe("AI assistant");
    await click(button("Chat history"));
    expect(chatRow("Overdue invoices").textContent).not.toContain("New answer");
  });

  it("says on the button that an answer came while the sheet was closed", async () => {
    await openSheet();
    const answer = hold();
    await say("Slow question");
    await press(document.body, "Escape");
    expect(q("[role=dialog]")).toBeNull();
    await answer();
    expect(entry().getAttribute("aria-label")).toBe("AI assistant (new answer)");
    expect(entry().dataset.unread).toBe("true");
    await click(entry());
    await settleAll();
    expect(entry().getAttribute("aria-label")).toBe("AI assistant");
  });

  it("marks a chat that runs elsewhere, asks again meanwhile, and says when it has its answer", async () => {
    status = { ...status, running: ["s2"] };
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    await openSheet();
    await click(button("Chat history"));
    expect(chatRow("Old plan").querySelector(".ai-state .spinner")).toBeTruthy();
    // The top-bar button tells of this tab's turns only.
    expect(entry().getAttribute("aria-label")).toBe("AI assistant");
    const reads = () => calls.filter((c) => c.command === "ai.status").length;
    const before = reads();
    status = { ...status, running: [] };
    const lists = calls.filter((c) => c.command === "ai_session.list").length;
    await act(async () => void vi.advanceTimersByTime(5000));
    await settleAll();
    expect(reads()).toBeGreaterThan(before);
    expect(calls.filter((c) => c.command === "ai_session.list").length).toBeGreaterThan(lists);
    expect(chatRow("Old plan").querySelector(".spinner")).toBeNull();
    expect(chatRow("Old plan").textContent).toContain("New answer");
    // Nothing runs any more: nothing more is asked.
    const after = reads();
    await act(async () => void vi.advanceTimersByTime(15000));
    await settleAll();
    expect(reads()).toBe(after);
  });

  it("keeps asking after a call with no answer, while the server is still at work", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    await openSheet();
    await open("Overdue invoices");
    const answer = hold();
    await say("Slow question");
    // A gateway gives up on the call; the server has the message and goes on answering it.
    const question = { id: "m8", role: "user", content: "Slow question", seq: 1 };
    messages.s1 = [question];
    status = { ...status, running: ["s1"] };
    await click(button("Chat history"));
    await answer(json(504, {}));
    expect(chatRow("Overdue invoices").querySelector(".ai-state .spinner")).toBeTruthy();
    expect(chatRow("Overdue invoices").textContent).not.toContain("New answer");
    messages.s1 = [question, { id: "m9", role: "assistant", content: "Done", seq: 2 }];
    status = { ...status, running: [] };
    await act(async () => void vi.advanceTimersByTime(5000));
    await settleAll();
    expect(chatRow("Overdue invoices").querySelector(".spinner")).toBeNull();
    expect(chatRow("Overdue invoices").textContent).toContain("New answer");
    await click(chatRow("Overdue invoices"));
    await settleAll();
    // The answer is shown, and what was said of the call that failed is over with it.
    expect(q("[role=dialog]")!.textContent).toContain("Done");
    expect(q("[role=dialog]")!.textContent).not.toContain("The answer did not arrive");
  });

  it("does not call a refused message an answer", async () => {
    await openSheet();
    await open("Overdue invoices");
    const answer = hold();
    await say("Too fast");
    await click(button("Chat history"));
    await answer(
      json(200, {
        value: { status: "rate_limited", notice: "Slow down.", messages: [], plan_ids: [] },
      }),
    );
    expect(chatRow("Overdue invoices").textContent).not.toContain("New answer");
    expect(entry().getAttribute("aria-label")).toBe("AI assistant");
    await click(chatRow("Overdue invoices"));
    await settleAll();
    expect(box().value).toBe("Too fast");
  });

  it("names a new chat after its first message while it is answered", async () => {
    expect(titleOf("  What\n is   overdue? ")).toBe("What is overdue?");
    expect(titleOf("x".repeat(70))).toBe(`${"x".repeat(60)}...`);
    await openSheet();
    const answer = hold();
    // The list holds the new chat without a name until the server has stored the message.
    sessions = [{ id: "s-new", title: "", modified_at: now() }, ...sessions];
    await say("What   is overdue?");
    await click(button("Chat history"));
    expect(chatRow("What is overdue?").querySelector(".ai-state .spinner")).toBeTruthy();
    sessions = [{ id: "s-new", title: "Overdue", modified_at: now() }, ...sessions.slice(1)];
    await answer();
    expect(chatRow("Overdue")).toBeTruthy();
    expect(chatRow("What is overdue?")).toBeUndefined();
  });

  it("drops the news of a chat that is archived, or that the list no longer has", async () => {
    status = { ...status, running: ["s2", "deleted-elsewhere"] };
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    await openSheet();
    status = { ...status, running: [] };
    await act(async () => void vi.advanceTimersByTime(5000));
    await settleAll();
    expect(entry().getAttribute("aria-label")).toBe("AI assistant (new answer)");
    await click(button("Chat history"));
    await click(button("Chat actions: Old plan"));
    sessions = sessions.filter((s) => s.id !== "s2");
    await click(named<HTMLButtonElement>('[role="menuitem"]', "Archive"));
    await settleAll();
    expect(entry().getAttribute("aria-label")).toBe("AI assistant");
  });
});

class FakeRecognition {
  static made: FakeRecognition[] = [];
  static local: string | null = null;
  static available?: (o: { langs: string[] }) => Promise<string>;
  lang = "";
  continuous = false;
  interimResults = false;
  processLocally?: boolean;
  onresult: ((e: unknown) => void) | null = null;
  onerror: ((e: { error: string }) => void) | null = null;
  onend: (() => void) | null = null;
  state: "new" | "on" | "stopped" | "aborted" = "new";
  constructor() {
    FakeRecognition.made.push(this);
  }
  start() {
    this.state = "on";
  }
  stop() {
    this.state = "stopped";
  }
  abort() {
    this.state = "aborted";
  }
}
const recognition = () => FakeRecognition.made.at(-1)!;
/** The recogniser hears these, each final or not. */
const hear = (...parts: [string, boolean][]) =>
  act(async () => {
    recognition().onresult?.({
      results: parts.map(([transcript, isFinal]) => Object.assign([{ transcript }], { isFinal })),
    });
  });

describe("voice input", () => {
  const mic = () => button("Voice input");
  const listening = () => q(".ai-listening")!.textContent!;
  beforeEach(() => {
    FakeRecognition.made = [];
    delete FakeRecognition.available;
    vi.stubGlobal("webkitSpeechRecognition", FakeRecognition);
  });

  it("is offered only where the browser has speech recognition", async () => {
    vi.stubGlobal("webkitSpeechRecognition", undefined);
    await openSheet();
    expect(mic()).toBeUndefined();
  });

  it("maps the language and cuts at the message limit", () => {
    expect(speechLang("de", "en-US")).toBe("de-DE");
    expect(speechLang("sv", "en-US")).toBe("sv-SE");
    expect(speechLang("en", "en-IN")).toBe("en-IN");
    expect(speechLang("en", "de-DE")).toBe("en-US");
    expect(withSpoken("Hello", "there", 20)).toEqual({ text: "Hello there", full: false });
    expect(withSpoken("Hello", "there you", 8)).toEqual({ text: "Hello th", full: true });
    expect(withSpoken("", "a b", 8)).toEqual({ text: "a b", full: false });
  });

  it("writes what is heard into the box and never sends by itself", async () => {
    await openSheet();
    type(box(), "Please");
    await click(mic());
    expect(recognition()).toMatchObject({
      state: "on",
      lang: "en-US",
      continuous: true,
      interimResults: true,
    });
    expect(recognition().processLocally).toBeUndefined();
    expect(mic().getAttribute("aria-pressed")).toBe("true");
    expect(listening()).toContain("may send the audio to its maker");
    await hear(["call the", false]);
    expect(box().value).toBe("Please call the");
    await hear(["call the supplier", true], [" tomorrow", false]);
    expect(box().value).toBe("Please call the supplier tomorrow");
    await click(mic());
    expect(recognition().state).toBe("stopped");
    expect(mic().getAttribute("aria-pressed")).toBe("false");
    expect(listening()).toBe("");
    // The words said before the button was pressed still arrive.
    await hear(["call the supplier", true], ["tomorrow", true]);
    expect(box().value).toBe("Please call the supplier tomorrow");
    expect(sent()).toEqual([]);
  });

  it("recognises on the device where the browser can", async () => {
    FakeRecognition.available = async () => "available";
    await openSheet();
    await click(mic());
    expect(recognition().processLocally).toBe(true);
    expect(listening()).toBe("Listening. Speech is turned into text on your device.");
  });

  it("stops on Escape and keeps the sheet open", async () => {
    await openSheet();
    await click(mic());
    // The key goes no further: in a browser React redraws between two listeners on the window, and
    // one that ran after would no longer see that the composer took the key.
    const later = vi.fn();
    addEventListener("keydown", later);
    await press(box(), "Escape");
    expect(later).not.toHaveBeenCalled();
    removeEventListener("keydown", later);
    expect(recognition().state).toBe("stopped");
    expect(q("[role=dialog]")).toBeTruthy();
    await press(box(), "Escape");
    expect(q("[role=dialog]")).toBeNull();
  });

  it("stops when the person types, sends or opens another chat", async () => {
    await openSheet();
    await click(mic());
    await hear(["draft", false]);
    type(box(), "draft typed");
    expect(recognition().state).toBe("aborted");
    await hear(["draft more", true]);
    expect(box().value).toBe("draft typed");

    await click(mic());
    await hear(["and said", true]);
    await press(box(), "Enter");
    await settleAll();
    expect(recognition().state).toBe("aborted");
    expect(sent()[0]).toMatchObject({ text: "draft typed and said" });
    await hear(["late words", true]);
    expect(box().value).toBe("");

    await click(mic());
    await open("Old plan");
    expect(recognition().state).toBe("aborted");
  });

  it("keeps the words of a message that comes back while the person is talking", async () => {
    expect(cameBack("Message one\n\nsecond", "second")).toBe("Message one\n\n");
    expect(cameBack("Message one", "")).toBe("Message one\n\n");
    expect(cameBack("draft", "draft")).toBe("");
    expect(cameBack("something else", "draft")).toBeNull();
    await openSheet();
    await open("Overdue invoices");
    const answer = hold();
    await say("Message one");
    await click(mic());
    await hear(["second", false]);
    await answer(
      json(200, { value: { status: "rate_limited", notice: "", messages: [], plan_ids: [] } }),
    );
    expect(box().value).toBe("Message one\n\nsecond");
    await hear(["second thought", true]);
    expect(box().value).toBe("Message one\n\nsecond thought");
  });

  it("stops when the recogniser ends", async () => {
    await openSheet();
    await click(mic());
    await act(async () => recognition().onend?.());
    expect(mic().getAttribute("aria-pressed")).toBe("false");
    expect(listening()).toBe("");
  });

  it("stops when the sheet is closed", async () => {
    await openSheet();
    await click(mic());
    await click(button("Close"));
    expect(recognition().state).toBe("aborted");
  });

  it.each([
    ["not-allowed", "The browser did not allow the microphone."],
    ["service-not-allowed", "The browser did not allow the microphone."],
    ["audio-capture", "No microphone was found."],
    ["network", "The browser's speech service could not be reached."],
    ["language-not-supported", "Voice input could not be used."],
  ])("says what went wrong: %s", async (error, words) => {
    await openSheet();
    await click(mic());
    await act(async () => {
      recognition().onerror?.({ error });
      recognition().onend?.();
    });
    expect(q(".ai-mic-error")?.textContent).toContain(words);
    expect(mic().getAttribute("aria-pressed")).toBe("false");
  });

  it("says nothing when nobody spoke", async () => {
    await openSheet();
    await click(mic());
    await act(async () => {
      recognition().onerror?.({ error: "no-speech" });
      recognition().onend?.();
    });
    expect(q(".ai-mic-error")).toBeNull();
  });
});
