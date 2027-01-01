// The AI assistant (D110, docs/spec/hosted-ai.md section 5): the history of chats, the conversation,
// the composer, the autonomy chip and the allowance meter. One component for the right-hand sheet and
// for the full page `#/ai`. The assistant acts through the same commands as the person (spec
// section 4): what it changes at the levels that propose waits in the approvals inbox, and a card
// here only links there.
//
// What must outlive the sheet (the draft, the chat that is open, which chats have a turn running and
// why a turn did not end in an answer) is in aiState.ts, so closing the sheet, opening another chat
// or leaving the page never leaves the composer stuck on "working" (audit UI2, ABU8, UI16).
//
// The header picks the model of the chat where the instance has several (ModelPicker), the composer
// takes voice input where the browser offers it (dictation.ts), and a message that asks the person to
// choose shows the options to click (Questions).
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { Button, Composer, Icon, IconButton, Notice, Spinner, t, useI18n } from "@obop/ui";
import { useDataIfAny } from "../data.tsx";
import { CharCounter } from "../fields.tsx";
import { codePoints, counterState } from "../limits.ts";
import { href } from "../route.ts";
import { mayCall } from "../approvals/planApi.ts";
import {
  MESSAGE_MAX,
  messageList,
  sessionArchive,
  sessionCreate,
  sessionDelete,
  sessionList,
  sessionRename,
  sessionSearch,
  type AiFail,
  type AiMessage,
  type AiSession,
  type AiStatus,
  type Autonomy,
} from "./aiApi.ts";
import {
  answerArrived,
  draftOf,
  dropUnlisted,
  forgetChat,
  learnModels,
  markRead,
  movePick,
  nameChat,
  noteRunning,
  sendTurn,
  setActive,
  setDraft,
  setNote,
  setPick,
  stopTurn,
  unseenChats,
  useAiState,
  watchChat,
  type Note,
  type TurnEnd,
} from "./aiState.ts";
import { useAttachments } from "./attachments.ts";
import { AutonomyChip } from "./AutonomyChip.tsx";
import { LiveNotes, liveError } from "./LiveNotes.tsx";
import { recognizer, speechLang, useDictation, type DictationError } from "./dictation.ts";
import { chosenModel, lastPick, rememberPick } from "./model.ts";
import { ModelPicker } from "./ModelPicker.tsx";
import {
  AllowanceMeter,
  allowanceSpent,
  byTurn,
  ChatState,
  Message,
  planIdsOf,
  SessionList,
  toolOutputs,
  Working,
} from "./parts.tsx";
import { usePlanStates } from "./planState.ts";
import { kindOf, ProblemNotice } from "./problems.tsx";
import { askingOf } from "./questions.ts";
import { touchedBy } from "./records.ts";
import { useStarters } from "./starters.ts";
import { welcome } from "./words.ts";
import "./ai.css";

export const AI_PAGE = "ai";
export const aiHref = (): string => href({ app: AI_PAGE });
const SEARCH_DELAY_MS = 250;
/** How often a chat is looked at while its turn runs: the server stores each step as it is done. */
const LOOK_MS = 1500;
/** How often the status is asked while a chat runs a turn that this tab did not start. */
const RUNNING_MS = 5000;
/** The id of the bubble that shows the person's words before the server has stored them. */
const LOCAL = "local-";
const NONE: readonly string[] = [];
/** What a person is told when listening failed. */
const speechError = (why: DictationError): string =>
  why === "not-allowed"
    ? t("The browser did not allow the microphone. Allow it for this site and try again.")
    : why === "audio-capture"
      ? t("No microphone was found.")
      : why === "network"
        ? t("The browser's speech service could not be reached.")
        : t("Voice input could not be used. Try again.");

/** On a touch screen the keyboard covers half of the chat, so it comes up only when it is asked for. */
const touch = () => typeof matchMedia === "function" && matchMedia("(pointer: coarse)").matches;

/**
 * What a read brought, joined to what is on screen: the rows of the read in the order of the chat,
 * the ones already shown that it did not cover, and the person's words at the end until the server
 * has them.
 */
function joined(shown: readonly AiMessage[], read: readonly AiMessage[]): AiMessage[] {
  const known = new Set(shown.map((m) => m.id));
  const now = new Map(read.map((m) => [m.id, m]));
  const local = shown.find((m) => m.id.startsWith(LOCAL));
  const kept =
    local && read.some((m) => m.role === "user" && m.content === local.content && !known.has(m.id));
  const rows = shown
    .filter((m) => !m.id.startsWith(LOCAL))
    .map((m) => now.get(m.id) ?? m)
    .concat(read.filter((m) => !known.has(m.id)));
  if (rows.every((m) => typeof m.seq === "number")) rows.sort((x, y) => x.seq! - y.seq!);
  return local && !kept ? [...rows, local] : rows;
}

export function AiPanel({
  token,
  status,
  layout,
  onClose,
  onStatus,
  onStale,
}: {
  token: string;
  status: AiStatus;
  layout: "sheet" | "page";
  onClose?: () => void;
  /** The status changed here (the autonomy): the button and others read it again. */
  onStatus: (s: AiStatus) => void;
  /** The status may have moved (a turn spends allowance): whoever holds it asks the server again. */
  onStale?: () => void;
}) {
  const { lang } = useI18n();
  const data = useDataIfAny();
  const {
    drafts,
    active,
    turns,
    notes,
    ends,
    ended,
    remote,
    unseen,
    picks,
    models: chatModels,
    titles,
  } = useAiState();
  const draft = drafts[active ?? ""] ?? "";
  const turn = active ? turns[active] : undefined;
  const sending = turn !== undefined;
  /** The open chat runs a turn that another tab started, or one from before a reload. */
  const elsewhere = active !== null && active in remote;
  const dictation = useDictation();
  const attached = useAttachments(token, data);
  const [sessions, setSessions] = useState<AiSession[]>([]);
  // Where the next page of chats starts (its offset), or null when the list is all shown.
  const [moreChats, setMoreChats] = useState<number | null>(null);
  const [loadingChats, setLoadingChats] = useState(false);
  const [listing, setListing] = useState(true);
  const [archived, setArchived] = useState(false);
  const [query, setQuery] = useState("");
  const [searching, setSearching] = useState(false);
  const [messages, setMessages] = useState<AiMessage[]>([]);
  // The `seq` the messages not yet shown lie below, or null when the chat is shown from its start.
  const [older, setOlder] = useState<number | null>(null);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [loadingChat, setLoadingChat] = useState(false);
  // A read that failed is said, with a way to try again: an empty list would look like no chats.
  const [chatFailed, setChatFailed] = useState(false);
  const [listFailed, setListFailed] = useState(false);
  const [starting, setStarting] = useState(false);
  const [view, setView] = useState<"chat" | "history">("chat");
  const [level, setLevel] = useState<Autonomy>(status.autonomy);
  /** Counts the reads of a chat: the answer of one that was overtaken is let go. */
  const reads = useRef(0);
  const composer = useRef<HTMLTextAreaElement>(null);
  const thread = useRef<HTMLDivElement>(null);
  const act = useRef<HTMLButtonElement>(null);
  /** The view follows the turn until the person scrolls away from it. */
  const follow = useRef(true);
  /** The thread's height and place before older messages were added in front, to keep the view. */
  const keep = useRef<{ height: number; top: number } | null>(null);
  const listRead = useRef(0);
  const queryRef = useRef(query);
  queryRef.current = query;
  const archivedRef = useRef(archived);
  archivedRef.current = archived;

  const reload = useCallback(
    async (q = queryRef.current) => {
      const read = ++listRead.current;
      const shownArchived = archivedRef.current;
      if (q.trim()) {
        const r = await sessionSearch(token, q.trim());
        if (listRead.current !== read || queryRef.current !== q) return; // a newer search is on its way
        setListing(false);
        setSearching(false);
        setListFailed(!r.ok);
        if (r.ok) {
          setSessions(r.value);
          setMoreChats(null);
          learnModels(r.value);
        }
        return;
      }
      const marked = unseenChats();
      const r = await sessionList(token, { archived: shownArchived });
      if (
        listRead.current !== read ||
        queryRef.current !== q ||
        archivedRef.current !== shownArchived
      )
        return;
      setListing(false);
      setSearching(false);
      setListFailed(!r.ok);
      if (r.ok) {
        setSessions(r.value.rows);
        setMoreChats(r.value.next);
        learnModels(r.value.rows);
        if (!shownArchived) dropUnlisted(marked, r.value.rows);
      }
    },
    [token],
  );

  useEffect(() => {
    // The first read is at once; a search waits for the typing to pause.
    setSearching(!!query.trim());
    const id = setTimeout(() => void reload(query), query.trim() ? SEARCH_DELAY_MS : 0);
    return () => clearTimeout(id);
  }, [query, archived, reload]);
  useEffect(() => setLevel(status.autonomy), [status.autonomy]);
  // The chat this panel shows is read: an answer in it is not "new". Declared before the status is
  // taken in, so that a turn that is found to be over in the chat on screen does not mark it.
  useEffect(() => watchChat(view === "chat" ? active : null), [view, active]);
  useEffect(() => noteRunning(status.running ?? []), [status]);
  // A turn that runs elsewhere tells this tab nothing when it ends: the status is asked meanwhile.
  const waiting = Object.keys(remote).length > 0;
  const stale = useRef(onStale);
  stale.current = onStale;
  useEffect(() => {
    if (!waiting) return;
    const id = setInterval(() => stale.current?.(), RUNNING_MS);
    return () => clearInterval(id);
  }, [waiting]);
  // Listening is for the box it was started in: it ends with the chat, and when the box goes away.
  const { abort: endListening, clearError } = dictation;
  useEffect(() => {
    return () => {
      endListening();
      clearError();
    };
  }, [active, endListening, clearError]);
  useEffect(() => {
    if (view !== "chat") endListening();
  }, [view, endListening]);

  // The newest question goes to the top of the view, so that an answer longer than the panel is read
  // from its start; the browser stops at the end, so a short one is simply all there.
  const place = () => {
    const el = thread.current;
    const asked = el?.querySelectorAll<HTMLElement>(".ai-msg.mine");
    const last = asked?.[asked.length - 1];
    if (!el || !last) return 0;
    // Counted from the top of the thread, which is what its messages are placed in (ai.css).
    return Math.min(last.offsetTop - 12, el.scrollHeight - el.clientHeight);
  };
  const lastId = messages[messages.length - 1]?.id;
  useLayoutEffect(() => {
    if (follow.current && thread.current) thread.current.scrollTop = place();
  }, [lastId, sending, loadingChat]);
  // Older messages arrive in front of the ones on screen: the view stays where it was.
  useLayoutEffect(() => {
    const el = thread.current;
    const was = keep.current;
    if (!el || !was) return;
    keep.current = null;
    el.scrollTop = el.scrollHeight - was.height + was.top;
  }, [messages]);

  /**
   * Where the keyboard goes on after a chat was opened or a new one began: the message field. On a
   * touch screen the field would bring up the keyboard over the chat, so there it is the chat.
   */
  const land = () =>
    setTimeout(() => {
      const field = composer.current;
      if (field && !field.disabled && !touch()) field.focus();
      else thread.current?.focus({ preventScroll: true });
    }, 0);

  /** The chat is not there any more: said once, and what was typed in it goes into a new one. */
  function lost(id: string) {
    const typed = drafts[id] ?? "";
    forgetChat(id);
    if (typed.trim()) setDraft(null, typed);
    setNote("", { status: "gone", notice: "" });
    void reload();
  }
  const isLost = (r: AiFail) => r.code === "record_not_found" || r.status === 404;

  async function open(id: string) {
    const mine = ++reads.current;
    setActive(id);
    setMessages([]);
    setOlder(null);
    setView("chat");
    setLoadingChat(true);
    setChatFailed(false);
    follow.current = true;
    const r = await messageList(token, id);
    if (reads.current !== mine) return;
    setLoadingChat(false);
    if (!r.ok && isLost(r)) return lost(id);
    setChatFailed(!r.ok);
    setMessages(r.ok ? r.value.rows : []);
    setOlder(r.ok ? r.value.next : null);
    if (r.ok) noteAnswer(id, r.value.rows);
  }
  /** The chat as read ends in something else than the person's message: its answer is there. */
  function noteAnswer(chat: string, rows: readonly AiMessage[]) {
    const last = rows[rows.length - 1];
    if (last && last.role !== "user") answerArrived(chat);
  }
  /** Begin a new chat. */
  function fresh() {
    setQuery("");
    setArchived(false);
    setActive(null);
    setView("chat");
    land();
  }
  // No chat is open: the person began a new one, or the one that was open is gone (deleted here or
  // elsewhere). Nothing of it stays on screen, and a read of it that is still on its way is let go.
  useEffect(() => {
    if (active !== null) return;
    reads.current++;
    setMessages([]);
    setOlder(null);
    setLoadingChat(false);
    setChatFailed(false);
  }, [active]);

  // A panel that opens on a chat (the sheet again after it was closed, the page after the sheet)
  // shows that chat as the server has it now, also while its turn is still running. What is left of
  // the allowance may have moved since the status was read.
  useEffect(() => {
    if (active) void open(active);
    onStale?.();
    // Only the chat that was open when the panel appeared; later changes call `open` themselves.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // While the turn runs, what it has done so far is shown: the server stores every step when it is
  // done, and the rows after the last one on screen are asked for.
  const upTo = useRef(0);
  upTo.current = Math.max(0, ...messages.map((m) => m.seq ?? 0));
  useEffect(() => {
    if (!active || !(sending || elsewhere)) return;
    let timer: ReturnType<typeof setTimeout>;
    let live = true;
    const next = () => {
      timer = setTimeout(async () => {
        const mine = reads.current;
        const r = await messageList(token, active, { after: upTo.current });
        if (!live) return;
        if (r.ok && reads.current === mine) setMessages((m) => joined(m, r.value.rows));
        next();
      }, LOOK_MS);
    };
    next();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [active, sending, elsewhere, token]);

  // A turn ended somewhere: the list may have a new title or order, and the allowance has moved.
  const counted = useRef(ended);
  useEffect(() => {
    if (ended === counted.current) return;
    counted.current = ended;
    void reload();
    onStale?.();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ended]);
  // The chat on screen is read again after its turn, so the thread is what the server stored,
  // whatever the answer was.
  const end = active ? ends[active] : undefined;
  const seen = useRef(end?.n ?? 0);
  useEffect(() => {
    if (!active || !end || end.n <= seen.current) return;
    seen.current = end.n;
    void refresh(active, end);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [active, end]);
  async function refresh(chat: string, done: TurnEnd) {
    const mine = ++reads.current;
    // The button that stopped the turn is "Send" again: whoever pressed it goes on in the field.
    if (document.activeElement === act.current || document.activeElement === document.body) land();
    const again = await messageList(token, chat);
    if (reads.current !== mine) return;
    // This read took the place of the one `open` began for the same chat, which let go of its answer
    // without ending its spinner: the spinner ends here, whatever this read brought.
    setLoadingChat(false);
    setChatFailed(false);
    const mineOff = (m: AiMessage[]) => m.filter((x) => !x.id.startsWith(LOCAL));
    if (again.ok) {
      const { rows: page, next } = again.value;
      // Pages of older messages that were opened stay open, and so does a chat shown from its start.
      const had = messages.some((m) => typeof m.seq === "number");
      setMessages((m) => joined(mineOff(m), page));
      setOlder((o) => (next === null || (o === null && had) ? null : Math.min(o ?? next, next)));
      noteAnswer(chat, page);
    } else {
      // The read failed: what the turn's own reply carried stands in for it. It holds the person's
      // message too, so the bubble made at once gives way to it and the question shows once.
      setMessages((m) => joined(mineOff(m), done.rows));
    }
  }

  async function loadOlder() {
    if (!active || older === null || loadingOlder) return;
    const [chat, before, mine] = [active, older, reads.current];
    setLoadingOlder(true);
    const r = await messageList(token, chat, { before });
    setLoadingOlder(false);
    if (reads.current !== mine || !r.ok) return;
    const el = thread.current;
    if (el) keep.current = { height: el.scrollHeight, top: el.scrollTop };
    setMessages((m) => {
      const have = new Set(m.map((x) => x.id));
      return [...r.value.rows.filter((x) => !have.has(x.id)), ...m];
    });
    setOlder(r.value.next);
  }

  async function loadMoreChats() {
    if (moreChats === null || loadingChats) return;
    const [offset, shown] = [moreChats, archivedRef.current];
    setLoadingChats(true);
    const r = await sessionList(token, { archived: shown, offset });
    setLoadingChats(false);
    if (!r.ok || archivedRef.current !== shown || queryRef.current.trim()) return;
    learnModels(r.value.rows);
    setSessions((rows) => {
      const have = new Set(rows.map((x) => x.id));
      return [...rows, ...r.value.rows.filter((x) => !have.has(x.id))];
    });
    setMoreChats(r.value.next);
  }

  const rows = byTurn(messages);
  const last = rows[rows.length - 1];
  const note = notes[active ?? ""] ?? null;
  // A turn that stopped left its reason in the chat, in the thread: it is not said a second time.
  const told = !!note?.stored && last?.m.note === note.status && kindOf(note) === "other";
  const shown: Note | null =
    (told ? null : note) ??
    (!status.configured
      ? { status: "not_configured", notice: "" }
      : allowanceSpent(status.allowance)
        ? { status: "allowance_used", notice: "" }
        : null);
  const kind = shown ? kindOf(shown) : null;
  const blocked = kind === "allowance" || kind === "not_configured";
  useEffect(() => {
    if (blocked) endListening();
  }, [blocked, endListening]);
  // What the assistant asked can be answered while the chat can go on and no turn runs in it.
  const closed = ["read_only", "disabled"].includes(note?.status ?? "");
  const asking =
    sending || elsewhere || starting || blocked || closed || loadingChat
      ? null
      : askingOf(messages);
  // The model the next message asks: the person's choice, else the instance's setting.
  const offered = status.models ?? [];
  const chosen = chosenModel(
    offered,
    picks[active ?? ""],
    active ? chatModels[active] : undefined,
    lastPick(),
  );
  const model = chosen ?? status.model ?? offered[0];
  const speech = status.transcription?.assistant ?? "browser";
  const cloud = speech !== "browser" && speech !== "off";
  const canSpeak = cloud || (speech === "browser" && recognizer() !== undefined);
  const [takingNotes, setTakingNotes] = useState(false);
  useEffect(() => endListening(), [speech, token, endListening]);
  // Who may set the assistant up is shown where; the others are told to ask.
  const [maySetUp, setMaySetUp] = useState<boolean>();
  useEffect(() => {
    if (status.configured) return;
    let live = true;
    void mayCall(token, "ai.autonomy_set").then((yes) => live && setMaySetUp(yes));
    return () => {
      live = false;
    };
  }, [token, status.configured]);
  const outputs = toolOutputs(messages);
  const plans = usePlanStates(token, planIdsOf(messages));
  const starters = useStarters(
    token,
    data?.apps.map((a) => a.id) ?? NONE,
    status.disabled_modules ?? NONE,
  );
  const used = counterState({ max_length: MESSAGE_MAX }, draft);
  const tooMuch = codePoints(draft.trim()) > MESSAGE_MAX;

  /** Read the chat again after an answer that did not arrive: it may be there by now. */
  async function check() {
    onStale?.();
    if (!active || !note) return;
    const [chat, was, mine] = [active, note, reads.current];
    setNote(chat, null);
    const r = await messageList(token, chat);
    if (reads.current !== mine) return;
    if (!r.ok) return setNote(chat, was);
    setMessages((m) => joined(m, r.value.rows));
    const answered = r.value.rows[r.value.rows.length - 1]?.role !== "user";
    if (!answered && kindOf(was) === "other") setNote(chat, was);
  }

  /** Go on in a new chat, with what is typed here. */
  function moveOn() {
    if (active) {
      setDraft(null, draft);
      setDraft(active, "");
    }
    fresh();
  }

  async function submit(text = draft, typed = text === draft) {
    if (cloud && (dictation.listening || dictation.finishing)) return;
    // A starter or an answer to a question leaves the attached files where they are.
    const files = typed ? attached.said() : "";
    const body = [text.trim(), files].filter(Boolean).join("\n\n");
    if (!body || sending || starting || blocked || codePoints(body) > MESSAGE_MAX) return;
    if (typed && attached.busy) return;
    // What is still being said belongs to this message no more.
    dictation.abort();
    dictation.clearError();
    if (files) attached.clear();
    let chat = active;
    // Still looking at the chat the words were typed for? A person who opened another chat while the
    // new one was being made is not pulled back into it: its turn runs where they are not looking.
    const looking = reads.current;
    let known = new Set(messages.map((m) => m.id));
    follow.current = true;
    if (!chat) {
      setStarting(true);
      const made = await sessionCreate(token);
      setStarting(false);
      if (!made.ok) {
        // No chat, nothing stored: the words stay in the composer.
        if (!typed) setDraft(null, text);
        setNote("", {
          status: made.status === 0 ? "network" : "error",
          notice: made.error,
          code: made.code,
        });
        return;
      }
      chat = made.value.id;
      known = new Set();
      movePick(chat);
      // The list reads it before the server has stored the message and named it.
      nameChat(chat, body);
      if (typed) setDraft(null, "");
      if (reads.current === looking) {
        setActive(chat);
        setMessages([]);
        setOlder(null);
      }
      // The new chat is in the history from now on, also while its first turn runs.
      void reload();
    } else if (typed) setDraft(chat, "");
    // The person's words show at once; what the server stored replaces them when it has them.
    if (reads.current === looking) {
      const local: AiMessage = {
        id: `${LOCAL}${Date.now()}`,
        role: "user",
        content: body,
        created_at: new Date().toISOString(),
      };
      setMessages((m) => [...m, local]);
    }
    await sendTurn(token, chat, body, known, chosen);
  }
  const answer = (text: string) => {
    void submit(text, false);
    land();
  };

  function talk() {
    if (dictation.listening) return dictation.stop();
    const chat = active;
    void dictation.start({
      live: cloud ? { usage: "assistant", token, model: speech } : undefined,
      lang: speechLang(lang),
      base: draft,
      current: () => draftOf(chat),
      max: MESSAGE_MAX,
      apply: (text) => setDraft(chat, text),
    });
  }
  // Escape stops the listening first. The sheet's dialog listens for it on the window too, and stays
  // open whichever listener runs first: one that runs before this sees the composer's mark
  // (data-owns-escape), and the event goes no further from here, so one that would run after does not
  // get it. (A browser lets React redraw between two listeners, which takes the mark away.)
  const listening = dictation.listening;
  const stopListening = dictation.stop;
  useEffect(() => {
    if (!listening) return;
    const escape = (e: globalThis.KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopImmediatePropagation();
      stopListening();
    };
    addEventListener("keydown", escape, true);
    return () => removeEventListener("keydown", escape, true);
  }, [listening, stopListening]);
  // The words arrive at the end of the box: it stays scrolled to them.
  useLayoutEffect(() => {
    const field = composer.current;
    if (listening && field) field.scrollTop = field.scrollHeight;
  }, [listening, draft]);
  const key = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void submit();
    }
  };

  const named = sessions.map((s) =>
    s.title || !titles[s.id] ? s : { ...s, title: titles[s.id]! },
  );
  const working = { ...remote, ...turns };
  const historyId = useId();
  const toggle = useRef<HTMLButtonElement>(null);
  const side = useRef<HTMLElement>(null);
  const expanded = view === "history";
  useEffect(() => {
    if (!expanded) return;
    const panel = side.current!;
    const trigger = toggle.current!;
    // Keep the keyboard off a touch screen until the person asks to search.
    if (!touch()) panel.querySelector<HTMLInputElement>("input[type=search]")?.focus();
    else panel.focus();
    const outside = (e: Event) => {
      const target = e.target;
      if (!(target instanceof Element) || trigger.contains(target) || panel.contains(target))
        return;
      // The confirmation is portalled above the sheet. Cancelling it returns to this list.
      if (target.closest(".overlay") !== panel.closest(".overlay")) return;
      setView("chat");
    };
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("focusin", outside);
    return () => {
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("focusin", outside);
    };
  }, [expanded]);
  const selectChat = (id: string) => {
    void open(id);
    land();
  };
  const history = (
    <SessionList
      rows={named}
      activeId={active ?? undefined}
      working={working}
      unread={unseen}
      query={query}
      loading={listing}
      failed={listFailed}
      onRetry={() => {
        setListing(true);
        void reload();
      }}
      searching={searching}
      archived={archived}
      onArchived={(a) => {
        setListing(true);
        setSessions([]);
        setMoreChats(null);
        setArchived(a);
      }}
      onMore={moreChats !== null ? () => void loadMoreChats() : undefined}
      moreBusy={loadingChats}
      onQuery={setQuery}
      onOpen={selectChat}
      onRename={(id, title) => void change(sessionRename(token, id, title))}
      onArchive={(id, a) =>
        void change(sessionArchive(token, id, a)).then((ok) => {
          if (ok && a) markRead(id);
        })
      }
      onDelete={(id) =>
        void change(sessionDelete(token, id)).then((ok) => {
          if (!ok) return;
          // The list stays in view: the person is putting their chats in order.
          forgetChat(id);
        })
      }
    />
  );
  async function change(call: Promise<{ ok: boolean }>): Promise<boolean> {
    const { ok } = await call;
    if (!ok) data?.notify(t("The chat could not be changed. Try again."), "error");
    await reload();
    return ok;
  }

  return (
    <div
      className={`ai-panel ai-${layout}`}
      data-view={view}
      onKeyDown={(e) => {
        if (expanded && e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          setView("chat");
          toggle.current?.focus();
        }
      }}
    >
      <header className="ai-head">
        <h2>{t("Chats")}</h2>
        <button
          ref={toggle}
          type="button"
          className="btn ai-history-btn"
          aria-label={t("Chats")}
          aria-controls={historyId}
          aria-expanded={expanded}
          data-owns-escape={expanded || undefined}
          onClick={() => {
            if (!expanded) void reload();
            setView(expanded ? "chat" : "history");
          }}
        >
          {t("Chats")}
          <ChatState
            working={Object.keys(working).length > 0}
            unread={Object.keys(unseen).length > 0}
          />
          <Icon name={expanded ? "chevron-up" : "chevron-down"} size={16} />
        </button>
        {model && (
          <ModelPicker
            models={offered}
            value={model}
            disabled={sending || elsewhere || starting}
            onPick={(m) => {
              setPick(active, m);
              rememberPick(m);
            }}
          />
        )}
        <span className="ai-head-gap" />
        <button type="button" className="btn ai-new" aria-label={t("New chat")} onClick={fresh}>
          <Icon name="plus" size={16} />
          <span className="ai-new-label">{t("New chat")}</span>
        </button>
        {layout === "sheet" && (
          <IconButton
            className="ai-full"
            icon="external"
            label={t("Open as a full page")}
            onClick={() => {
              location.hash = aiHref();
              onClose?.();
            }}
          />
        )}
        {onClose && <IconButton icon="close" label={t("Close")} onClick={onClose} />}
      </header>
      <div className="ai-body">
        <aside
          ref={side}
          id={historyId}
          className="ai-side"
          aria-label={t("Chat history")}
          tabIndex={-1}
        >
          {history}
        </aside>
        <section className="ai-chat" aria-label={t("Conversation")}>
          <div
            ref={thread}
            className="ai-thread"
            role="log"
            aria-live="polite"
            aria-relevant="additions text"
            aria-busy={sending || elsewhere || undefined}
            tabIndex={0}
            onScroll={(e) => {
              follow.current = Math.abs(e.currentTarget.scrollTop - place()) < 48;
            }}
          >
            {loadingChat ? (
              <Spinner label={t("Loading the chat")} />
            ) : chatFailed ? (
              <Notice
                tone="danger"
                title={t("The chat could not be loaded.")}
                action={
                  <Button onClick={() => active && void open(active)}>{t("Try again")}</Button>
                }
              />
            ) : messages.length === 0 && !sending && !elsewhere ? (
              <div className="ai-welcome">
                <Icon name="sparkle" size={28} />
                <h3>{t("How can I help?")}</h3>
                <p className="hint">{welcome(level)}</p>
                {!blocked && starters.length > 0 && (
                  <ul className="ai-starters" aria-label={t("Ideas to start with")}>
                    {starters.map((text) => (
                      <li key={text}>
                        <button
                          type="button"
                          disabled={starting}
                          onClick={() => {
                            void submit(text);
                            land();
                          }}
                        >
                          <span>{text}</span>
                          <Icon name="arrow-up" size={14} />
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            ) : (
              <>
                {older !== null && (
                  <div className="ai-older">
                    <button
                      type="button"
                      className="btn"
                      disabled={loadingOlder}
                      onClick={() => void loadOlder()}
                    >
                      {t("Load older messages")}
                    </button>
                  </div>
                )}
                {rows.map(({ m, asked, ends: isLast, calls }) => {
                  const live = sending && isLast && m === last?.m;
                  return (
                    <Message
                      key={m.id}
                      m={m}
                      outputs={outputs}
                      plans={plans}
                      last={isLast}
                      live={live}
                      records={
                        isLast && !live && data ? touchedBy(calls, outputs, data.linkTo) : undefined
                      }
                      onRetry={
                        m === last?.m && asked && !sending && !blocked
                          ? () => void submit(asked)
                          : undefined
                      }
                      onAnswer={m.id === asking ? answer : undefined}
                    />
                  );
                })}
              </>
            )}
            {(turn || elsewhere) && <Working turn={turn} />}
          </div>
          {shown && (
            <div className="ai-problem">
              <ProblemNotice
                note={shown}
                maySetUp={maySetUp}
                onCheck={() => void check()}
                onNewChat={active ? moveOn : undefined}
              />
            </div>
          )}
          <AllowanceMeter allowance={status.allowance} />
          <LiveNotes
            key={active}
            token={token}
            status={status}
            disabled={blocked || listening || dictation.finishing || view !== "chat"}
            onActive={setTakingNotes}
          />
          <Composer
            className="ai-composer"
            data-owns-escape={listening || undefined}
            onSubmit={(e) => {
              e.preventDefault();
              void submit();
            }}
            files={attached.files}
            attach={
              attached.available
                ? {
                    label: t("Attach files"),
                    removeLabel: (name) => t("Remove {name}", { name }),
                    disabled: blocked,
                    onAdd: attached.add,
                    onRemove: attached.remove,
                  }
                : undefined
            }
            actions={
              <>
                <AutonomyChip
                  token={token}
                  level={level}
                  onChanged={(n) => onStatus({ ...status, autonomy: n })}
                />
                {canSpeak && (
                  <IconButton
                    className="ai-mic composer-round"
                    icon="mic"
                    label={t("Voice input")}
                    aria-pressed={listening}
                    disabled={blocked || takingNotes || (cloud && dictation.finishing)}
                    onClick={talk}
                  />
                )}
                <button
                  ref={act}
                  type={turn ? "button" : "submit"}
                  className={`btn ai-send composer-round${turn ? "" : " composer-send"}`}
                  disabled={
                    turn
                      ? turn.stopping
                      : (cloud && (listening || dictation.finishing)) ||
                        starting ||
                        blocked ||
                        tooMuch ||
                        attached.busy ||
                        (!draft.trim() && !attached.said())
                  }
                  aria-label={turn ? undefined : t("Send")}
                  onClick={turn && active ? () => void stopTurn(token, active) : undefined}
                >
                  <Icon name={turn ? "stop" : "arrow-up"} size={16} />
                  {turn && <span>{turn.stopping ? t("Stopping…") : t("Stop")}</span>}
                </button>
              </>
            }
          >
            <textarea
              ref={composer}
              value={draft}
              rows={1}
              disabled={blocked}
              aria-invalid={tooMuch || undefined}
              aria-describedby={used ? "ai-used" : undefined}
              placeholder={t("Message the assistant")}
              aria-label={t("Message the assistant")}
              onChange={(e) => {
                // Typing takes over from talking.
                dictation.abort();
                setDraft(active, e.target.value);
              }}
              onKeyDown={key}
              data-autofocus={touch() ? undefined : true}
            />
            <CharCounter id="ai-used" state={used} max={MESSAGE_MAX} />
            <div role="status" className="ai-listening hint">
              {cloud
                ? dictation.connecting
                  ? t("Connecting…")
                  : dictation.finishing
                    ? t("Finishing…")
                    : listening
                      ? t("Listening…")
                      : t("Voice input streams audio to the transcription service.")
                : listening &&
                  (dictation.local
                    ? t("Listening. Speech is turned into text on your device.")
                    : t(
                        "Listening. Your browser turns speech into text and may send the audio to its maker; this server never receives it.",
                      ))}
            </div>
            {dictation.error && (
              <div role="alert" className="ai-mic-error">
                {cloud && dictation.error !== "network" && dictation.error !== "other"
                  ? liveError(dictation.error)
                  : speechError(dictation.error)}
              </div>
            )}
          </Composer>
        </section>
      </div>
    </div>
  );
}
