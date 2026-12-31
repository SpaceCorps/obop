// What the assistant's panel keeps above the sheet (audit UI2, UI16, ABU8, UI3, ABU7).
//
// The sheet is drawn only while it is open, and the page `#/ai` is a second copy of the same panel,
// so anything a panel kept for itself was lost when it closed: the half-written message, the chat
// that was open, and above all the knowledge that a turn was still running, which left a panel that
// said "working" for good (or none at all, so a second turn could start in the same chat). Here
// they live once per tab and per sign-in, outside React, and every panel reads them:
//
//  - the chat that is open, and for each chat what is typed in it (Z51: one text for all of them put
//    the words meant for one chat into another);
//  - which chats have a turn running, since when, and whether it was told to stop. A turn belongs to
//    its chat: another chat stays free to ask, and the answer that comes late is noted for its own
//    chat only;
//  - for each chat, why its last turn did not end in an answer (the server's status and sentence);
//  - for each chat, the end of its latest turn, so a panel that shows that chat reads it again;
//  - the chats whose turn runs somewhere else (another tab, or from before a reload) and the chats
//    with an answer that came while no panel showed them;
//  - for each chat, the model the person picked for it and the one the server has for it;
//  - the name of a new chat, made from its first message, until a list read brings the server's.
//
// It is memory only, nothing is written to a storage, and it is forgotten when the person signs out
// (the top-bar entry, which lives as long as the sign-in, lets go of it).
import { useSyncExternalStore } from "react";
import { messageList, send, stop, type AiMessage } from "./aiApi.ts";

/** Why the last turn of a chat did not end in an answer. */
export type Note = {
  /** The status of the reply; `network` when nothing answered, `error` when the call was refused. */
  status: string;
  /** The server's sentence, "" when it sent none. */
  notice: string;
  /** The stable code of a refused call (`ai_allowance_used`, `record_not_found`, ...). */
  code?: string;
  /** The chat holds the person's message: it is in the thread, and asking again would repeat it. */
  stored?: boolean;
};

/** A turn that is running. */
export type Turn = {
  /** When it was sent (`Date.now()`). */
  since: number;
  /** The person asked for it to stop; it ends by itself a moment later. */
  stopping: boolean;
  /** The last try to stop it did not reach the server. */
  stopFailed: boolean;
};

/** The end of a turn: which one it was, and the rows the reply carried. */
export type TurnEnd = { n: number; rows: AiMessage[]; stored: boolean };

export type AiSnapshot = {
  token: string;
  /** What is typed in each chat. The key "" is the chat that does not exist yet. */
  drafts: Readonly<Record<string, string>>;
  /** The chat that is open; null for a new one. */
  active: string | null;
  /** The turns that are running, by chat. */
  turns: Readonly<Record<string, Turn>>;
  /** Per chat, the note of its last turn. The key "" is a chat that could not be made. */
  notes: Readonly<Record<string, Note>>;
  /** Per chat, the end of its latest turn. */
  ends: Readonly<Record<string, TurnEnd>>;
  /** How many turns have ended, in any chat. */
  ended: number;
  /** The chats the server says have a turn running that this tab did not start. */
  remote: Readonly<Record<string, true>>;
  /** The chats with an answer that came while no panel showed them. */
  unseen: Readonly<Record<string, true>>;
  /** The model picked in this tab for a chat. The key "" is the chat that does not exist yet. */
  picks: Readonly<Record<string, string>>;
  /** The model the server has for a chat, as far as a read said it. */
  models: Readonly<Record<string, string>>;
  /** The name a new chat gets from its first message, shown while the list has none for it. */
  titles: Readonly<Record<string, string>>;
};

const empty = (token: string): AiSnapshot => ({
  token,
  drafts: {},
  active: null,
  turns: {},
  notes: {},
  ends: {},
  ended: 0,
  remote: {},
  unseen: {},
  picks: {},
  models: {},
  titles: {},
});

let snap = empty("");
/** Changes with every sign-in: an answer that comes back after the sign-out is let go. */
let generation = 0;
let holders = 0;
const subscribers = new Set<() => void>();
/** The chats on screen: what each panel shows now (the sheet and the page can both be drawn). */
const watched = new Map<symbol, string>();
/**
 * The chats whose turn ended in this tab (the server answered, or the chat was let go) while a status
 * read may still name them as running (one that was on its way, or one from before): they are not
 * taken for a turn somewhere else until a read leaves them out. A call with no answer is none of
 * these: the server may be answering it still.
 */
const justEnded = new Set<string>();

function patch(change: Partial<AiSnapshot>) {
  snap = { ...snap, ...change };
  for (const f of subscribers) f();
}
function reset(token: string) {
  generation++;
  snap = empty(token);
  justEnded.clear();
  for (const f of subscribers) f();
}

const subscribe = (f: () => void) => {
  subscribers.add(f);
  return () => void subscribers.delete(f);
};
const snapshot = () => snap;

/** The state, as a hook: every panel that is drawn reads the same one. */
export function useAiState(): AiSnapshot {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}

/**
 * Take the state for a sign-in. A different token starts it empty; the returned function lets go,
 * and the state is forgotten when the last holder has (the top-bar entry holds it for the whole
 * sign-in, so closing the sheet forgets nothing).
 */
export function holdAiState(token: string): () => void {
  if (snap.token !== token) {
    reset(token);
    holders = 0;
  }
  holders++;
  let held = true;
  return () => {
    if (!held) return;
    held = false;
    holders--;
    if (holders <= 0 && snap.token === token) reset("");
  };
}

/** `of` without the entry of `chat`. */
function without<T>(of: Readonly<Record<string, T>>, chat: string): Record<string, T> {
  const rest = { ...of };
  delete rest[chat];
  return rest;
}

/** What is typed in a chat (null: the one that does not exist yet). */
export const setDraft = (chat: string | null, text: string) =>
  patch({ drafts: { ...snap.drafts, [chat ?? ""]: text } });
export const draftOf = (chat: string | null): string => snap.drafts[chat ?? ""] ?? "";

/** The name the server gives a chat from its first message (`title_of` in obop-agent). */
export function titleOf(text: string): string {
  const all = [...text.trim().split(/\s+/).join(" ")];
  return all.length > 60 ? `${all.slice(0, 60).join("")}...` : all.join("");
}
/** A new chat was made for this first message: it is named after it until the server names it. */
export const nameChat = (chat: string, text: string) =>
  patch({ titles: { ...snap.titles, [chat]: titleOf(text) } });

/** Open a chat, or none. What was said of a chat that could not be made is over with it. */
export const setActive = (active: string | null) =>
  patch({ active, notes: without(snap.notes, "") });

/** Say why a chat's last turn did not end in an answer, or clear what was said (null). */
export function setNote(chat: string, note: Note | null) {
  const rest = without(snap.notes, chat);
  patch({ notes: note ? { ...rest, [chat]: note } : rest });
}

/** A chat that no longer exists: nothing of it is kept, and it is no longer working. */
export function forgetChat(chat: string) {
  // A status read on its way may still name it: it is no turn that runs somewhere else.
  justEnded.add(chat);
  patch({
    drafts: without(snap.drafts, chat),
    turns: without(snap.turns, chat),
    notes: without(snap.notes, chat),
    ends: without(snap.ends, chat),
    remote: without(snap.remote, chat),
    unseen: without(snap.unseen, chat),
    picks: without(snap.picks, chat),
    models: without(snap.models, chat),
    titles: without(snap.titles, chat),
    ...(snap.active === chat ? { active: null } : {}),
  });
}

/** The chats that have news now. */
export const unseenChats = (): string[] => Object.keys(snap.unseen);

/** Nothing of this chat is news any more: it was put away. */
export function markRead(chat: string) {
  if (chat in snap.unseen) patch({ unseen: without(snap.unseen, chat) });
}

/**
 * A read of the list of the live chats, newest first, came back: a chat that had news before it was
 * asked for and is not in it was deleted or archived elsewhere, and nothing can open it from the
 * list, so it is news no more. A chat that was just answered is at the top of the first page.
 */
export function dropUnlisted(marked: readonly string[], listed: readonly { id: string }[]) {
  const there = new Set(listed.map((c) => c.id));
  let unseen = snap.unseen;
  for (const chat of marked) if (!there.has(chat) && chat in unseen) unseen = without(unseen, chat);
  if (unseen !== snap.unseen) patch({ unseen });
}

const onScreen = (chat: string) => [...watched.values()].includes(chat);

/** A panel shows this chat (null: none) until the returned function is called; what it shows is read. */
export function watchChat(chat: string | null): () => void {
  if (chat === null) return () => {};
  const me = Symbol();
  watched.set(me, chat);
  if (chat in snap.unseen) patch({ unseen: without(snap.unseen, chat) });
  return () => void watched.delete(me);
}

/**
 * What a status read says is running (`ai.status`, `running`). A chat in it that this tab has no turn
 * for runs somewhere else. One that was in the list before and is not now has its answer: it counts
 * as a turn that ended, so a panel reads it again, and it is unread unless a panel shows it.
 */
export function noteRunning(running: readonly string[]) {
  const now = new Set(running);
  for (const chat of justEnded) if (!now.has(chat)) justEnded.delete(chat);
  const remote: Record<string, true> = {};
  for (const chat of now) if (!(chat in snap.turns) && !justEnded.has(chat)) remote[chat] = true;
  const over = Object.keys(snap.remote).filter((c) => !now.has(c) && !(c in snap.turns));
  const same =
    Object.keys(remote).length === Object.keys(snap.remote).length &&
    Object.keys(remote).every((c) => c in snap.remote);
  if (!over.length && same) return;
  let { ended, ends, unseen } = snap;
  for (const chat of over) {
    ended++;
    ends = { ...ends, [chat]: { n: ended, rows: [], stored: true } };
    if (!onScreen(chat)) unseen = { ...unseen, [chat]: true };
  }
  patch({ remote, ended, ends, unseen });
}

/**
 * A read of a chat showed something after the person's message: "the answer did not arrive" (a call
 * with no reply, the message kept) is over with that.
 */
export function answerArrived(chat: string) {
  const note = snap.notes[chat];
  if (note?.stored && (note.status === "network" || note.status === "error"))
    patch({ notes: without(snap.notes, chat) });
}

/** The person picked a model for a chat (null: the one that does not exist yet). */
export const setPick = (chat: string | null, model: string) =>
  patch({ picks: { ...snap.picks, [chat ?? ""]: model } });

/** A new chat begins with what was picked for it before it existed. */
export function movePick(chat: string) {
  const picked = snap.picks[""];
  if (picked === undefined) return;
  patch({ picks: { ...without(snap.picks, ""), [chat]: picked } });
}

/** What reads of the chats say of their models. */
export function learnModels(chats: readonly { id: string; model?: string | null }[]) {
  let models = snap.models;
  for (const { id, model } of chats) {
    if (model && models[id] !== model) models = { ...models, [id]: model };
    else if (!model && id in models) models = without(models, id);
  }
  if (models !== snap.models) patch({ models });
}

/** The statuses whose turn the server refuses before it stores anything. */
const NEVER_STORED = new Set([
  "not_configured",
  "disabled",
  "busy",
  "rate_limited",
  "read_only",
  "model_not_allowed",
]);

/** The failed text goes back in front of what has been typed since, so nothing is lost. */
function giveBack(text: string, typed = ""): string {
  if (!typed.trim() || typed === text) return text;
  return `${text}\n\n${typed}`;
}

/** Whether the server says that the chat does not exist (any more). */
const isGone = (note: Note) =>
  note.status === "gone" || note.code === "record_not_found" || note.code === "not_found";

/**
 * Whether the chat holds the person's message: its newest page has a message of theirs with this
 * text that the panel did not already know. Asked when a call failed without a reply that says what
 * the server kept. A read that fails says no, and the text goes back (nothing is lost).
 */
async function keptByServer(
  token: string,
  chat: string,
  text: string,
  known: ReadonlySet<string>,
): Promise<boolean> {
  const r = await messageList(token, chat);
  return (
    r.ok && r.value.rows.some((m) => m.role === "user" && m.content === text && !known.has(m.id))
  );
}

/**
 * What became of a turn: its note (null after an answer), whether the words are kept, whether the
 * server answered the call with a reply (none: it may be at work on it still), its rows.
 */
type Outcome = { note: Note | null; stored: boolean; answered: boolean; rows: AiMessage[] };

async function runTurn(
  token: string,
  chat: string,
  text: string,
  known: ReadonlySet<string>,
  model?: string,
): Promise<Outcome> {
  const r = await send(token, chat, text, model);
  if (r.ok) {
    const { status, notice, messages: rows } = r.value;
    if (status === "ok") return { note: null, stored: true, answered: true, rows };
    const stored =
      !NEVER_STORED.has(status) &&
      (rows.some((m) => m.role === "user") || (await keptByServer(token, chat, text, known)));
    return { note: { status, notice, stored }, stored, answered: true, rows };
  }
  const note = { status: r.status === 0 ? "network" : "error", notice: r.error, code: r.code };
  const failed = { answered: false, rows: [] };
  if (isGone(note)) return { note: { ...note, status: "gone" }, stored: false, ...failed };
  const stored = await keptByServer(token, chat, text, known);
  return { note: { ...note, stored }, stored, ...failed };
}

/**
 * One turn of a chat. The chat is marked as working until the server has answered, whatever panel
 * is open then (or none), and what the answer means is kept for that chat:
 *
 *  - an answer that carries the person's stored message (every status the server says after it began
 *    the turn, `capped`, `rejected`, `allowance_used`, `stopped` and the like) leaves the composer
 *    empty: the chat has the words, and the panel shows the chat as the server holds it;
 *  - an answer that stored nothing (`busy`, `rate_limited`, `read_only`, `not_configured`,
 *    `disabled`), and a call that did not reach the server, give the words back to the composer;
 *  - a call that failed with no reply to read is checked against the chat before anything is
 *    given back: the server may have stored the question and be answering it still, which the
 *    next status read shows (`noteRunning`);
 *  - a chat that was deleted elsewhere is let go, and the words go back into a new chat.
 *
 * A chat that is not on screen has news when the server answered and the chat holds the turn.
 *
 * Whatever goes wrong, also in this code, the chat does not stay "working". `known` are the ids of
 * the messages the panel already shows, so that a message that was there before this turn is not
 * taken for its own. `model` is the one the person chose for the chat, if they chose one.
 */
export async function sendTurn(
  token: string,
  chat: string,
  text: string,
  known: ReadonlySet<string>,
  model?: string,
): Promise<void> {
  if (snap.token !== token || chat in snap.turns) return;
  const mine = generation;
  const turn: Turn = { since: Date.now(), stopping: false, stopFailed: false };
  justEnded.delete(chat);
  patch({
    turns: { ...snap.turns, [chat]: turn },
    notes: without(snap.notes, chat),
    remote: without(snap.remote, chat),
  });
  let out: Outcome = {
    note: { status: "error", notice: "" },
    stored: false,
    answered: false,
    rows: [],
  };
  try {
    out = await runTurn(token, chat, text, known, model);
    // The model that was named is the chat's from now on.
    if (model && out.stored && mine === generation && chat in snap.turns)
      patch({ models: { ...snap.models, [chat]: model } });
  } finally {
    // Signed out (or in again) while it ran: what came back belongs to a session that ended. A chat
    // that this person deleted meanwhile is forgotten already, and nothing is said about it.
    if (mine === generation && chat in snap.turns) finish(chat, text, out);
  }
}

function finish(chat: string, text: string, { note, stored, answered, rows }: Outcome) {
  const ended = snap.ended + 1;
  if (note && isGone(note)) {
    const typed = snap.drafts[chat];
    forgetChat(chat);
    patch({
      ended,
      notes: { ...snap.notes, "": { ...note, stored } },
      drafts: {
        ...snap.drafts,
        "": giveBack(stored ? (typed ?? "") : giveBack(text, typed), snap.drafts[""]),
      },
    });
    return;
  }
  // A reply means that no turn of the chat runs any more, unless it says "busy": one runs somewhere
  // else then. A call with no reply says nothing of the server, which may be answering still.
  const over = answered && note?.status !== "busy";
  if (over) justEnded.add(chat);
  patch({
    ended,
    turns: without(snap.turns, chat),
    notes: note ? { ...snap.notes, [chat]: note } : snap.notes,
    drafts: stored ? snap.drafts : { ...snap.drafts, [chat]: giveBack(text, snap.drafts[chat]) },
    ends: { ...snap.ends, [chat]: { n: ended, rows, stored } },
    // Nothing is stored for it: no name is coming from the server.
    titles: stored ? snap.titles : without(snap.titles, chat),
    unseen: over && stored && !onScreen(chat) ? { ...snap.unseen, [chat]: true } : snap.unseen,
  });
}

const STOP_AGAIN_MS = 1000;
const STOP_TRIES = 5;

/**
 * Stop the turn of a chat (`ai.stop`). The turn ends by itself a moment later and its own reply says
 * so; until then the chat says that it is stopping. The server may answer that no turn is running
 * when the message has not reached it yet, so it is asked again while the turn has not ended.
 */
export async function stopTurn(token: string, chat: string): Promise<void> {
  const turn = snap.turns[chat];
  if (snap.token !== token || !turn || turn.stopping) return;
  const running = () => snap.turns[chat]?.since === turn.since;
  const say = (change: Partial<Turn>) =>
    running() && patch({ turns: { ...snap.turns, [chat]: { ...snap.turns[chat]!, ...change } } });
  say({ stopping: true, stopFailed: false });
  for (let i = 0; i < STOP_TRIES && running(); i++) {
    const r = await stop(token, chat);
    if (!r.ok) return void say({ stopping: false, stopFailed: true });
    if (r.value) return;
    await new Promise((done) => setTimeout(done, STOP_AGAIN_MS));
  }
}
