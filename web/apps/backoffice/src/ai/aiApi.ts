// Every call of the AI assistant (D110, docs/spec/hosted-ai.md section 4), in one file so the real
// shapes of the server (`ai.status`, `ai_session.*`, `ai_message.list`, `ai.send`, `ai.autonomy_get`
// and `ai.autonomy_set`) are adjusted in one place. Like planApi.ts it keeps the whole refusal (the
// status and the stable code), not only the sentence, because "this month's allowance is used" and
// "AI is not set up" are told apart by their code, never by the server's English.
import { languageHeader, withLanguage } from "../api.ts";
import { NetworkError, request } from "../net.ts";

/** The four stops of the autonomy slider (spec 4: 0 read only ... 3 full). */
export type Autonomy = 0 | 1 | 2 | 3;
export const AUTONOMY_DEFAULT: Autonomy = 2;

export type Allowance = { used_tokens: number; cap_tokens: number; resets_at?: string | null };

/** `ai.status`: what the button and the panel need to know. */
export type AiStatus = {
  enabled: boolean;
  configured: boolean;
  model?: string | null;
  autonomy: Autonomy;
  allowance?: Allowance | null;
};

/** A row of `ai_session.list|search|get|create`. */
export type AiSession = {
  id: string;
  title: string;
  updated_at: string;
  archived?: boolean;
};

export type ToolCall = {
  /** `model__command`, as the tool is named to the model. */
  name?: string;
  input?: unknown;
  /** The result as the person saw it (masked), when the step finished. */
  output?: unknown;
  error?: string | null;
};

/** A row of `ai_message.list`. */
export type AiMessage = {
  id: string;
  role: "user" | "assistant" | "tool";
  content: string;
  tool_calls?: ToolCall[] | null;
  plan_ids?: string[] | null;
  created_at?: string;
};

/** `ai.send`: the messages of the finished turn and the plans it proposed. */
export type SendResult = { messages: AiMessage[]; plan_ids: string[] };

/** `ai.autonomy_get`: `stored` is false until a person has chosen once (then `level` is the default). */
export type AutonomyState = { level: Autonomy; stored: boolean };

/** What a refused call said: the status and the stable code (`network` when nothing answered). */
export type AiFail = { ok: false; status: number; code: string; error: string };
export type AiReply<T> = { ok: true; value: T } | AiFail;

const READS = new Set(["status", "list", "get", "search", "autonomy_get"]);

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

/** The reasons a turn is refused that the panel words itself. */
export type SendProblem = "allowance" | "not_configured" | "disabled" | "network" | "other";
export function problemOf(f: AiFail): SendProblem {
  if (f.status === 0) return "network";
  if (f.code === "ai_allowance_used" || f.code === "allowance_used") return "allowance";
  if (f.code === "ai_not_configured" || f.code === "not_configured") return "not_configured";
  if (f.code === "ai_disabled" || f.code === "disabled") return "disabled";
  return "other";
}

export const aiStatus = (token: string) => post<AiStatus>(token, "ai.status");

export const sessionList = (token: string, archived = false) =>
  post<AiSession[]>(token, "ai_session.list", { archived, limit: 200 });
export const sessionSearch = (token: string, query: string) =>
  post<AiSession[]>(token, "ai_session.search", { query, limit: 100 });
export const sessionCreate = (token: string, title = "") =>
  post<AiSession>(token, "ai_session.create", title ? { title } : {});
export const sessionRename = (token: string, id: string, title: string) =>
  post<AiSession>(token, "ai_session.update", { id, title });
export const sessionArchive = (token: string, id: string, archived: boolean) =>
  post<AiSession>(token, "ai_session.update", { id, archived });
export const sessionDelete = (token: string, id: string) =>
  post<unknown>(token, "ai_session.delete", { id });

export const messageList = (token: string, session: string) =>
  post<AiMessage[]>(token, "ai_message.list", { session });
export const send = (token: string, session: string, text: string) =>
  post<SendResult>(token, "ai.send", { session, text });

export const autonomyGet = (token: string) => post<AutonomyState>(token, "ai.autonomy_get");
export const autonomySet = (token: string, level: Autonomy) =>
  post<unknown>(token, "ai.autonomy_set", { level });

/** A level from the server, or the default when it is none of the four. */
export const clampLevel = (n: unknown): Autonomy =>
  n === 0 || n === 1 || n === 2 || n === 3 ? n : AUTONOMY_DEFAULT;
