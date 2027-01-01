// Every call of the AI assistant (D110, docs/spec/hosted-ai.md section 4), in one file so the real
// shapes of the server (`ai.status`, `ai_session.*`, `ai_message.list`, `ai.send`, `ai.autonomy_get`,
// `ai.autonomy_set` and `ai.configure`) are adjusted in one place. Like planApi.ts it keeps the whole refusal (the
// status and the stable code), not only the sentence, because "this month's allowance is used" and
// "AI is not set up" are told apart by their code, never by the server's English.
//
// Every field the server may add is optional here: a reply without it is read as "not known", and a
// status this file has no word for is shown through the server's own `notice`.
import { languageHeader, withLanguage } from "../api.ts";
import { NetworkError, request } from "../net.ts";

/** The four stops of the autonomy slider (spec 4: 0 read only ... 3 full). */
export type Autonomy = 0 | 1 | 2 | 3;
export const AUTONOMY_DEFAULT: Autonomy = 2;

/** What the proxy says the instance has spent of its allowance (USD). Any of them may be null. */
export type Allowance = {
  spent_usd?: number | null;
  limit_usd?: number | null;
  resets_at?: string | null;
};

/** `ai.status`: what the button and the panel need to know. */
export type AiStatus = {
  transcription_models?: string[];
  transcription?: Partial<Record<import("./live.ts").SpeechUse, string>>;
  enabled: boolean;
  /**
   * The instance's own switch, which `ai.configure` turns. `enabled` is also false when the server's
   * environment turns the assistant off, and this switch cannot turn it on then.
   */
  switched_on?: boolean;
  configured: boolean;
  /** The model in use. */
  model?: string | null;
  /**
   * The models this instance may use: a person chooses one of them for a chat, and an administrator
   * the one that answers when nobody has.
   */
  models?: string[] | null;
  recommendation?: { model: string; kind: string } | null;
  autonomy: Autonomy;
  allowance?: Allowance | null;
  /** Why the assistant is not usable, in the server's words. */
  reason?: string | null;
  /** Why the model in use is not the one that was chosen, in the server's words. */
  model_note?: string | null;
  /** The modules no agent reaches. */
  disabled_modules?: string[] | null;
  // The rest is told to an administrator only (D124).
  /** `null`: everyone may use AI; a list: only those who hold one of them, and administrators. */
  allowed_groups?: string[] | null;
  /** The apps held tighter than the level, by module id. */
  module_levels?: Record<string, number> | null;
  /** What agents from outside may do; `null`: as each token allows. */
  external_level?: "off" | number | null;
  /** Where the model is asked; the key is never told. */
  provider?: AiProvider | null;
  /** The models that are on. */
  enabled_models?: string[] | null;
  /** Who may use a model, by model; a model not named is for everyone who may use AI. */
  model_groups?: Record<string, string[]> | null;
  /** Which models may work with an app, by module id; an app not named is for every model. */
  module_models?: Record<string, string[]> | null;
  /** A stored setting cannot be read, so no agent does anything until it is set again. */
  settings_error?: string | null;
  /** The chats of this person that have a turn running now, started here or anywhere else. */
  running?: string[] | null;
};

/** The AI service in use: connected on this screen, or the one of the server's environment. */
export type AiProvider = {
  available?: string[];
  proxies?: (AiProvider & { name: string })[];
  source: "screen" | "environment" | "none";
  base_url?: string | null;
  key_set?: boolean;
  in_eu?: boolean;
  /** The chat models the service named when it was last asked. */
  catalogue?: string[] | null;
  fetched_at?: string | null;
};

/** What `ai.configure` changes; what is left out stays as it is. */
export type AiChange = {
  transcription?: AiStatus["transcription"] | null;
  enabled?: boolean;
  model?: string;
  disabled_modules?: string[];
  allowed_groups?: string[] | null;
  module_levels?: Record<string, number> | null;
  external_level?: "token" | "off" | number;
  enabled_models?: string[] | null;
  model_groups?: Record<string, string[]> | null;
  module_models?: Record<string, string[]> | null;
};

/** What could be done in an app at all: read, edit records, run actions. */
export type Kinds = { read: boolean; edit: boolean; act: boolean };
/** `ai.reach`: each app, for the built-in assistant and for agents from outside. */
export type AiReach = { apps: { id: string; assistant: Kinds; agents: Kinds }[] };

/** A row of `ai_session.list|search|get|create`. */
export type AiSession = {
  id: string;
  title: string;
  updated_at: string;
  archived?: boolean;
  /** The model this chat asks, once one has been chosen for it. */
  model?: string | null;
};

/**
 * One tool call of an assistant message, as the server stores it (`turn.rs`): the id the model gave
 * it, the name it was called by, its input and what became of it. In two-step mode (an instance with
 * many tools) the name is `call_tool` or `search_tools` and the command is in the input.
 */
export type ToolCall = {
  id?: string;
  name?: string;
  input?: unknown;
  /** `ok`, `error`, `proposed` (waiting for approval, see `plan_id`) or `refused`. */
  status?: string;
  plan_id?: string | null;
};

/** A row of `ai_message.list`. */
export type AiMessage = {
  id: string;
  role: "user" | "assistant" | "tool";
  content: string;
  tool_calls?: ToolCall[] | null;
  plan_ids?: string[] | null;
  created_at?: string;
  /** The place in the chat, from 1. */
  seq?: number;
  /** Set on a row the server wrote to say how a turn ended: the status (`capped`, `stopped`, ...). */
  note?: string | null;
  /** What the assistant asked with options to choose from (`ask_user`); read with `questionsOf`. */
  questions?: unknown;
};

/** What a refused call said: the status and the stable code (`network` when nothing answered). */
export type AiFail = { ok: false; status: number; code: string; error: string };
export type AiReply<T> = { ok: true; value: T } | AiFail;

const READS = new Set(["status", "list", "get", "search", "autonomy_get", "reach"]);

async function post<T>(token: string, command: string, body: object = {}): Promise<AiReply<T>> {
  const [model, cmd] = command.split(".") as [string, string];
  let res: Response;
  try {
    res = await request(
      withLanguage(`/api/${model}/${cmd}`),
      {
        method: "POST",
        headers: {
          authorization: `Bearer ${token}`,
          "content-type": "application/json",
          ...languageHeader(),
        },
        body: JSON.stringify(body),
      },
      { retry: READS.has(cmd) },
    );
  } catch (e) {
    if (e instanceof NetworkError) return { ok: false, status: 0, code: "network", error: "" };
    throw e;
  }
  const json = (await res.json().catch(() => ({}))) as Record<string, unknown>;
  if (res.ok) return { ok: true, value: json.value as T };
  return {
    ok: false,
    status: res.status,
    code: typeof json.code === "string" ? json.code : res.status === 404 ? "not_found" : "",
    error: typeof json.error === "string" ? json.error : "",
  };
}

type RawSession = {
  id: string;
  title: string;
  archived?: boolean;
  modified_at?: string;
  recorded_at?: string;
  model?: string | null;
};
const toSession = (r: RawSession): AiSession => ({
  id: r.id,
  title: r.title,
  archived: r.archived,
  updated_at: r.modified_at ?? r.recorded_at ?? "",
  model: r.model,
});
type RawMessage = Omit<AiMessage, "created_at"> & { recorded_at?: string };
const toMessage = (r: RawMessage): AiMessage => ({ ...r, created_at: r.recorded_at });

async function mapped<A, B>(r: Promise<AiReply<A>>, f: (a: A) => B): Promise<AiReply<B>> {
  const x = await r;
  return x.ok ? { ok: true, value: f(x.value) } : x;
}

/** Rows of a list reply: the plain array, or an object that holds them as `rows`. */
function rowsOf<T>(value: unknown): T[] {
  if (Array.isArray(value)) return value as T[];
  const rows = (value as { rows?: unknown } | null)?.rows;
  return Array.isArray(rows) ? (rows as T[]) : [];
}

/**
 * A page of a list: its rows, and where the next page starts (null: there is no more). The server's
 * `list` answers a plain array and has no cursor, so the place is worked out from how the page was
 * asked for: the offset of the next page for the chats, and the `seq` the older messages of a chat
 * lie below.
 */
export type Page<T> = { rows: T[]; next: number | null };

type RawStatus = AiStatus & { level?: number };
/** `ai.status` as the panel reads it: the level under both names it has had, the rest as sent. */
const toStatus = (s: RawStatus): AiStatus => ({
  ...s,
  autonomy: clampLevel(s.autonomy ?? s.level),
});
export const aiStatus = (token: string) => mapped(post<RawStatus>(token, "ai.status"), toStatus);
/** `ai.configure` (administrators): what is left out stays as it is. Answers the new status. */
export const aiConfigure = (token: string, change: AiChange) =>
  mapped(post<RawStatus>(token, "ai.configure", change), toStatus);
/** `ai.connect` (administrators): the service is asked for its models before anything is kept. */
export const aiConnect = (
  token: string,
  to: { proxy?: string; base_url: string; api_key?: string; in_eu: boolean },
) => mapped(post<RawStatus>(token, "ai.connect", to), toStatus);
export const aiDisconnect = (token: string, proxy?: string) =>
  mapped(post<RawStatus>(token, "ai.disconnect", proxy ? { proxy } : {}), toStatus);
/** `ai.refresh_models` (administrators): ask the service which models it has now. */
export const aiRefreshModels = (token: string, proxy?: string) =>
  mapped(post<RawStatus>(token, "ai.refresh_models", proxy ? { proxy } : {}), toStatus);
/** `ai.reach` (administrators): what agents could do in each app. */
export const aiReach = (token: string) => post<AiReach>(token, "ai.reach");

const archivedIs = (archived: boolean) => [{ field: "archived", op: "eq", value: archived }];
/** The most chats one page of the history holds; more are asked for with `offset`. */
export const SESSION_PAGE = 200;
/** The most messages one page of a chat holds: the newest first, older ones with `before`. */
export const MESSAGE_PAGE = 200;

/**
 * The chats, newest first: the live ones, or the archived ones when `archived` is true. `list`
 * pages by `limit` and `offset`, so a full page says there may be more (`next` is their offset).
 */
export const sessionList = (token: string, opts: { archived?: boolean; offset?: number } = {}) => {
  const offset = opts.offset ?? 0;
  return mapped(
    post<unknown>(token, "ai_session.list", {
      filter: archivedIs(!!opts.archived),
      order: [{ field: "modified_at", dir: "desc" }],
      limit: SESSION_PAGE,
      ...(offset > 0 ? { offset } : {}),
    }),
    (value): Page<AiSession> => {
      const rows = rowsOf<RawSession>(value).map(toSession);
      return { rows, next: rows.length >= SESSION_PAGE ? offset + rows.length : null };
    },
  );
};
export const sessionSearch = (token: string, query: string) =>
  mapped(post<unknown>(token, "ai_session.search", { q: query, limit: 100 }), (value) =>
    rowsOf<RawSession>(value).map(toSession),
  );
export const sessionCreate = (token: string, title = "") =>
  mapped(post<RawSession>(token, "ai_session.create", title ? { title } : {}), toSession);
export const sessionRename = (token: string, id: string, title: string) =>
  mapped(post<RawSession>(token, "ai_session.update", { id, title }), toSession);
export const sessionArchive = (token: string, id: string, archived: boolean) =>
  mapped(post<RawSession>(token, "ai_session.update", { id, archived }), toSession);
export const sessionDelete = (token: string, id: string) =>
  post<unknown>(token, "ai_session.delete", { id });

/** Messages in the order of the chat: by `seq` when every row has one, else as they came. */
function inOrder(rows: AiMessage[]): AiMessage[] {
  return rows.every((m) => typeof m.seq === "number")
    ? [...rows].sort((a, b) => a.seq! - b.seq!)
    : rows;
}

/**
 * One page of a chat: the newest messages (asked newest first, shown oldest first), or, with
 * `before`, the page of those below that `seq` (`ai_message.list` takes `before` beside `limit`).
 * A full page whose oldest message is not the first of the chat says there are older ones: `next`
 * is the `seq` to ask below.
 */
export const messageList = (
  token: string,
  session: string,
  opts: { before?: number; after?: number } = {},
) =>
  mapped(
    post<unknown>(token, "ai_message.list", {
      filter: [
        { field: "session", op: "eq", value: session },
        ...(opts.after !== undefined ? [{ field: "seq", op: "gt", value: opts.after }] : []),
      ],
      order: [{ field: "seq", dir: "desc" }],
      limit: MESSAGE_PAGE,
      ...(opts.before !== undefined ? { before: opts.before } : {}),
    }),
    (value): Page<AiMessage> => {
      const rows = inOrder(rowsOf<RawMessage>(value).map(toMessage));
      const oldest = rows[0]?.seq;
      return {
        rows,
        next:
          rows.length >= MESSAGE_PAGE && typeof oldest === "number" && oldest > 1 ? oldest : null,
      };
    },
  );

/** The longest message `ai.send` takes, in characters (Unicode code points, as the server counts). */
export const MESSAGE_MAX = 8000;

/**
 * What `ai.send` answered, in full. It answers 200 for every outcome of a turn and says which in
 * `status`: `ok`, `capped`, `rejected`, `unavailable`, `allowance_used`, `failed`, `busy`,
 * `rate_limited`, `read_only`, `gone`, `stopped`, `not_configured`, `disabled`, and whatever the
 * server adds later. `notice` is a sentence for the person when the status is not `ok`. `messages` are the rows
 * the turn stored (the person's own first and, when the turn ended without an answer, the
 * assistant's note that says what happened); a reply with none stored nothing.
 */
export type SendOutcome = {
  status: string;
  notice: string;
  messages: AiMessage[];
  plan_ids: string[];
  /** The model that answered, when the server says it. */
  model?: string;
};

export async function send(
  token: string,
  session: string,
  text: string,
  /** The model the person chose for this chat; without one the instance's setting applies. */
  model?: string,
): Promise<AiReply<SendOutcome>> {
  const r = await post<{
    status?: string;
    notice?: string | null;
    messages?: RawMessage[];
    plan_ids?: string[];
    model?: string | null;
  }>(token, "ai.send", { session, text, ...(model ? { model } : {}) });
  if (!r.ok) return r;
  const v = r.value ?? {};
  return {
    ok: true,
    value: {
      status: typeof v.status === "string" && v.status ? v.status : "ok",
      notice: typeof v.notice === "string" ? v.notice : "",
      messages: (Array.isArray(v.messages) ? v.messages : []).map(toMessage),
      plan_ids: Array.isArray(v.plan_ids) ? v.plan_ids : [],
      model: typeof v.model === "string" && v.model ? v.model : undefined,
    },
  };
}

/** Ask the server to stop the turn of a chat; `stopping` is false when it has none running (yet). */
export const stop = (token: string, session: string) =>
  mapped(post<{ stopping?: boolean }>(token, "ai.stop", { session }), (v) => v?.stopping === true);

/** `ai.autonomy_get`: `stored` is false until a person has chosen once (then `level` is the default). */
export type AutonomyState = { level: Autonomy; stored: boolean };

export const autonomyGet = (token: string) =>
  mapped(post<{ level: number; stored: boolean }>(token, "ai.autonomy_get"), (a) => ({
    level: clampLevel(a.level),
    stored: a.stored,
  }));
export const autonomySet = (token: string, level: Autonomy) =>
  post<unknown>(token, "ai.autonomy_set", { level });

/** A level from the server, or the default when it is none of the four. */
export const clampLevel = (n: unknown): Autonomy =>
  n === 0 || n === 1 || n === 2 || n === 3 ? n : AUTONOMY_DEFAULT;
