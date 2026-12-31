// The pieces of the AI assistant's panel, each drawn from plain props so a story or a test can show
// it alone: a proposal card, the collapsible steps of a turn, a message, the session list and the
// allowance meter. The panel (AiPanel.tsx) holds the state and the calls.
import { useEffect, useRef, useState, type ReactNode } from "react";
import {
  Button,
  ConfirmDialog,
  CopyButton,
  fmt,
  Icon,
  IconButton,
  Input,
  Menu,
  Notice,
  Spinner,
  t,
} from "@obop/ui";
import { approvalsHref } from "../approvals/route.ts";
import { MarkdownView } from "../inputs/MarkdownField.tsx";
import type { AiMessage, AiSession, Allowance, ToolCall } from "./aiApi.ts";
import type { Turn } from "./aiState.ts";
import type { PlanState } from "./planState.ts";
import { answerText, TurnNote } from "./problems.tsx";
import { Questions } from "./Questions.tsx";
import { questionsOf } from "./questions.ts";
import type { Touched } from "./records.ts";
import { groupByDay, stepName } from "./words.ts";

/**
 * One change the assistant proposed. It opens the plan in the approvals inbox and decides nothing
 * (rule 10). It says what became of the plan: only a plan that still waits says it waits (audit UI4);
 * one whose state is not known (not read yet, or the person may not read it) makes no claim.
 */
export function ProposalCard({ planId, state = "unknown" }: { planId: string; state?: PlanState }) {
  const title =
    state === "waiting"
      ? t("Waiting for your approval")
      : state === "approved"
        ? t("Approved")
        : state === "rejected"
          ? t("Rejected")
          : state === "failed"
            ? t("Failed")
            : state === "expired"
              ? t("Expired")
              : t("Proposed change");
  return (
    <a className="ai-proposal" href={approvalsHref({ id: planId })} data-state={state}>
      <Icon name="check-circle" size={18} />
      <span className="ai-proposal-text">
        <strong>{title}</strong>
        <small>
          {state === "waiting"
            ? t("The assistant proposed a change. Review it in your approvals inbox.")
            : t("See it in your approvals inbox.")}
        </small>
      </span>
      <span className="ai-proposal-go">
        {state === "waiting" ? t("Review") : t("Open")}
        <Icon name="chevron-right" size={14} />
      </span>
    </a>
  );
}

/** A value for a step's details: text as it is, JSON text indented, anything else as JSON. */
const plain = (v: unknown): string => {
  if (v === undefined || v === null) return "";
  if (typeof v === "string") {
    try {
      const parsed: unknown = JSON.parse(v);
      if (parsed !== null && typeof parsed === "object") return JSON.stringify(parsed, null, 2);
    } catch {
      /* not JSON: shown as it is */
    }
    return v;
  }
  try {
    return JSON.stringify(v, null, 2);
  } catch {
    return String(v);
  }
};

/** The words on a step that did not simply work: what the server recorded for the call. */
function stepBadge(status: string | undefined): { text: string; bad: boolean } | null {
  if (status === "refused") return { text: t("Refused"), bad: true };
  if (status === "error") return { text: t("Failed"), bad: true };
  if (status === "proposed") return { text: t("Proposed"), bad: false };
  return null;
}

/** The calls that did something: asking the person a question is not a use of a tool. */
const used = (calls: readonly ToolCall[]) => calls.filter((c) => c.name !== "ask_user");

/**
 * The tool calls of an assistant message, folded: "Used 3 tools", each step opening to what it was
 * asked and what it answered. The answers are the `tool` rows of the chat, found by the call's id
 * (`outputs`); a step names the command it ran, also behind `call_tool`.
 */
export function Steps({
  calls,
  outputs,
  live,
}: {
  calls: ToolCall[];
  outputs?: Record<string, string>;
  /** The turn is still running: what it has done so far is shown and not folded away. */
  live?: boolean;
}) {
  const steps = used(calls);
  if (!steps.length) return null;
  return (
    <details className="ai-steps" open={live || undefined}>
      <summary>
        {t("{n, plural, one {Used # tool} other {Used # tools}}", { n: steps.length })}
      </summary>
      <ol>
        {steps.map((c, i) => {
          const badge = stepBadge(c.status);
          const output = c.id ? outputs?.[c.id] : undefined;
          return (
            <li key={c.id ?? i} data-status={c.status}>
              <details>
                <summary>
                  <span>{stepName(c)}</span>
                  {badge && (
                    <span className={badge.bad ? "ai-step-bad" : "ai-step-note"}>{badge.text}</span>
                  )}
                </summary>
                {c.input !== undefined && <pre>{plain(c.input)}</pre>}
                {output !== undefined && output !== "" && <pre>{plain(output)}</pre>}
              </details>
            </li>
          );
        })}
      </ol>
    </details>
  );
}

/** The answers of the tools of a chat by the id of the call, from its `tool` rows (hidden in the thread). */
export function toolOutputs(messages: readonly AiMessage[]): Record<string, string> {
  const out: Record<string, string> = {};
  for (const m of messages)
    if (m.role === "tool") for (const c of m.tool_calls ?? []) if (c.id) out[c.id] = m.content;
  return out;
}

/** Every plan a thread mentions, once: the ids its assistant messages and their calls carry. */
export function planIdsOf(messages: readonly AiMessage[]): string[] {
  const ids = new Set<string>();
  for (const m of messages) {
    if (m.role === "user") continue;
    for (const id of m.plan_ids ?? []) ids.add(id);
    for (const c of m.tool_calls ?? []) if (c.plan_id) ids.add(c.plan_id);
  }
  return [...ids];
}

/** A message as the thread shows it: the question it belongs to and what its turn called so far. */
export type Shown = { m: AiMessage; asked?: string; ends: boolean; calls: ToolCall[] };

/** The messages of a thread, turn by turn: `ends` marks the last one of each (the `tool` rows are not drawn). */
export function byTurn(messages: readonly AiMessage[]): Shown[] {
  const rows = messages.filter((m) => m.role !== "tool");
  let asked: string | undefined;
  let calls: ToolCall[] = [];
  return rows.map((m, i) => {
    if (m.role === "user") [asked, calls] = [m.content, []];
    else calls = [...calls, ...(m.tool_calls ?? [])];
    return { m, asked, ends: !rows[i + 1] || rows[i + 1]!.role === "user", calls };
  });
}

const LONG_S = 10;

/**
 * The line under a turn that is running: that it works, or is stopping, and for how long already. The
 * time is for the eyes; read aloud every second it would only be noise. A turn may take two minutes,
 * so after a while it says that nobody has to wait at the screen.
 */
export function Working({
  turn,
}: {
  /** The turn this tab started; absent for one that runs elsewhere, of which only that is known. */
  turn?: Turn;
}) {
  const [now, setNow] = useState(() => Date.now());
  const own = turn !== undefined;
  useEffect(() => {
    if (!own) return;
    const id = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(id);
  }, [own]);
  const seconds = turn ? Math.max(0, Math.floor((now - turn.since) / 1000)) : 0;
  return (
    <div className="ai-working">
      <Spinner size={14} />
      <span role="status">
        {turn?.stopping ? t("Stopping…") : t("The assistant is working…")}
        {turn?.stopFailed && ` ${t("It could not be stopped. Try again.")}`}
      </span>
      {seconds >= 3 && (
        <span className="ai-elapsed" aria-hidden="true">
          {fmt.number(seconds, { style: "unit", unit: "second", unitDisplay: "narrow" })}
        </span>
      )}
      {seconds >= LONG_S && !turn?.stopping && (
        <small>{t("You can close this and go on working. The answer will be here.")}</small>
      )}
    </div>
  );
}

/** The records behind an answer, as links: what was changed first, then what was looked at. */
function Records({ records }: { records: readonly Touched[] }) {
  if (!records.length) return null;
  return (
    <ul className="ai-records" aria-label={t("Records behind this answer")}>
      {records.map((r) => (
        <li key={r.href}>
          <a href={r.href} data-changed={r.changed || undefined}>
            <Icon name={r.changed ? "edit" : "external"} size={14} />
            <span>{r.title}</span>
          </a>
        </li>
      ))}
    </ul>
  );
}

/**
 * One message: the person's on the end side, the assistant's with its steps and proposal cards. An
 * answer is Markdown, drawn as text (headings, lists, tables), never as markup of its own. An
 * answer with no words, no steps and no proposal says so, so a refused or empty answer is not a gap;
 * the message the server writes for a turn that ended without one is told apart from an answer.
 */
export function Message({
  m,
  outputs,
  plans,
  records = [],
  last,
  live,
  onRetry,
  onAnswer,
}: {
  m: AiMessage;
  outputs?: Record<string, string>;
  plans?: Record<string, PlanState>;
  /** What the whole turn touched: given to its last message. */
  records?: readonly Touched[];
  /** The last message of its turn: the answer, which can be copied. */
  last?: boolean;
  /** The turn is still running. */
  live?: boolean;
  /** Ask the question of this turn again. */
  onRetry?: () => void;
  /** Answer what the message asks; absent: its questions are only shown. */
  onAnswer?: (text: string) => void;
}) {
  if (m.role === "tool") return null;
  const mine = m.role === "user";
  const text = mine ? m.content : answerText(m.content);
  const ids = [...new Set([...(m.plan_ids ?? []), ...(mine ? [] : planCalls(m))])];
  const calls = m.tool_calls ?? [];
  const questions = mine ? [] : questionsOf(m);
  const silent =
    !mine && !m.content.trim() && !used(calls).length && !ids.length && !questions.length;
  /** An answer can be taken along; what the server wrote for a turn without one is no answer. */
  const copied = last && !mine && !m.note && m.content.trim() !== "";
  const said = <span className="sr-only">{mine ? t("You said:") : t("Assistant said:")}</span>;
  return (
    <div className={`ai-msg ${mine ? "mine" : "theirs"}`}>
      {!mine && <Steps calls={calls} outputs={outputs} live={live} />}
      {m.note ? (
        <TurnNote m={m} onRetry={onRetry} />
      ) : (
        m.content.trim() && (
          <div className="ai-bubble">
            {said}
            {mine ? (
              m.content
            ) : (
              // Text in a record can talk a model into a link that carries what the model read, so
              // the words of a link are not enough: where it leaves to is written out.
              <MarkdownView text={text} breaks showAddresses className="ai-md" />
            )}
          </div>
        )
      )}
      {silent && <div className="ai-silent hint">{t("The assistant gave no answer.")}</div>}
      <Questions questions={questions} onAnswer={onAnswer} />
      {ids.map((id) => (
        <ProposalCard key={id} planId={id} state={plans?.[id]} />
      ))}
      {!live && (records.length > 0 || copied) && (
        <div className="ai-msg-acts">
          <Records records={records} />
          {copied && <CopyButton text={text} />}
        </div>
      )}
    </div>
  );
}

const planCalls = (m: AiMessage): string[] =>
  (m.tool_calls ?? []).flatMap((c) => (c.plan_id ? [c.plan_id] : []));

/** What the allowance has spent of its limit, in the money the proxy counts in (USD). */
const usd = (n: number) => fmt.number(n, { style: "currency", currency: "USD" });

/** Whether the allowance is spent and has not renewed yet. Nothing known is not spent. */
export function allowanceSpent(a: Allowance | null | undefined, now = Date.now()): boolean {
  if (!a || typeof a.spent_usd !== "number" || typeof a.limit_usd !== "number") return false;
  if (a.limit_usd <= 0 || a.spent_usd < a.limit_usd) return false;
  const renewed = a.resets_at ? Date.parse(a.resets_at) : NaN;
  return !(Number.isFinite(renewed) && renewed <= now);
}

/**
 * "$1.20 of $4.00 of this month's AI allowance used", as a meter, with the day it starts again. It
 * draws only what the server knows: with no spend or no limit it says nothing at all.
 */
export function AllowanceMeter({ allowance }: { allowance: Allowance | null | undefined }) {
  const spent = allowance?.spent_usd;
  const limit = allowance?.limit_usd;
  if (typeof spent !== "number" || typeof limit !== "number" || limit <= 0) return null;
  const share = Math.max(0, Math.min(1, spent / limit));
  const reset = allowance?.resets_at ? new Date(allowance.resets_at) : null;
  const when =
    reset && !Number.isNaN(reset.getTime())
      ? t("Starts again on {date}.", { date: fmt.dateOf(reset, { day: "numeric", month: "long" }) })
      : "";
  return (
    <div className="ai-allowance">
      <div
        role="meter"
        aria-label={t("This month's AI allowance")}
        aria-valuemin={0}
        aria-valuemax={limit}
        aria-valuenow={Math.min(spent, limit)}
        aria-valuetext={t("{pct} of this month's AI allowance used", {
          pct: `${Math.round(share * 100)}%`,
        })}
        className={`ai-meter${share >= 1 ? " full" : share >= 0.8 ? " high" : ""}`}
      >
        <span style={{ inlineSize: `${share * 100}%` }} />
      </div>
      <small>
        {t("{spent} of {limit} of this month's AI allowance used.", {
          spent: usd(spent),
          limit: usd(limit),
        })}{" "}
        {when}
      </small>
    </div>
  );
}

/** The history: searchable, grouped by day, each session with its own menu (rename, archive, delete). */
/** What is going on in a chat of the list: it is being answered, or an answer is not opened yet. */
export function ChatState({ working, unread }: { working: boolean; unread: boolean }) {
  if (working)
    return (
      <span className="ai-state" title={t("The assistant is working…")}>
        <Spinner size={12} />
        <span className="sr-only">{t("The assistant is working…")}</span>
      </span>
    );
  if (!unread) return null;
  return (
    <span className="ai-state ai-unread" title={t("New answer")}>
      <span className="sr-only">{t("New answer")}</span>
    </span>
  );
}

export function SessionList({
  rows,
  activeId,
  query,
  loading,
  failed,
  onRetry,
  searching,
  onQuery,
  onOpen,
  onRename,
  onArchive,
  onDelete,
  header,
  archived,
  onArchived,
  onMore,
  moreBusy,
  working = {},
  unread = {},
}: {
  rows: AiSession[];
  activeId?: string;
  /** The chats (by id) that have a turn running now. */
  working?: Readonly<Record<string, unknown>>;
  /** The chats (by id) with an answer that has not been opened. */
  unread?: Readonly<Record<string, unknown>>;
  query: string;
  loading?: boolean;
  /** The list could not be read: it says so, with a way to try again, and not that there are no chats. */
  failed?: boolean;
  onRetry?: () => void;
  searching?: boolean;
  /** The list shows the archived chats (a search always looks at all of them). */
  archived?: boolean;
  /** Switch between the live chats and the archived ones; absent: no switch is drawn. */
  onArchived?: (archived: boolean) => void;
  /** Ask for the next page of chats; present only while the server says there is one. */
  onMore?: () => void;
  moreBusy?: boolean;
  onQuery: (q: string) => void;
  onOpen: (id: string) => void;
  onRename: (id: string, title: string) => void;
  onArchive: (id: string, archived: boolean) => void;
  onDelete: (id: string) => void;
  header?: ReactNode;
}) {
  const [renaming, setRenaming] = useState<string | null>(null);
  const [draft, setDraft] = useState("");
  const [asking, setAsking] = useState<AiSession | null>(null);
  const list = useRef<HTMLDivElement>(null);
  /** The keyboard goes back to the chat it was on, or to the search field when that one is gone. */
  const goBack = (id: string) =>
    setTimeout(() => {
      const chats = [...(list.current?.querySelectorAll<HTMLElement>("[data-chat]") ?? [])];
      (
        chats.find((x) => x.dataset.chat === id) ??
        list.current?.querySelector<HTMLElement>("input[type=search]")
      )?.focus();
    }, 0);
  const finish = (s: AiSession) => {
    const title = draft.trim();
    setRenaming(null);
    if (title && title !== s.title) onRename(s.id, title);
  };
  const groups = groupByDay(rows);
  return (
    <div className="ai-sessions" ref={list}>
      {header}
      <div className="searchfield ai-search">
        <Icon name="search" size={16} />
        <input
          type="search"
          value={query}
          placeholder={t("Search your chats")}
          aria-label={t("Search your chats")}
          onChange={(e) => onQuery(e.target.value)}
        />
      </div>
      {onArchived && !query.trim() && (
        <div className="ai-archived-switch">
          <button
            type="button"
            className="linkbtn"
            aria-pressed={!!archived}
            onClick={() => onArchived(!archived)}
          >
            {archived ? t("Hide archived chats") : t("Show archived chats")}
          </button>
        </div>
      )}
      <div className="ai-session-scroll" aria-busy={loading || undefined}>
        {failed && !loading && (
          <div className="ai-empty">
            <Notice
              tone="danger"
              title={t("Your chats could not be loaded.")}
              action={onRetry && <Button onClick={onRetry}>{t("Try again")}</Button>}
            />
          </div>
        )}
        {!rows.length && !loading && !failed && (
          <p className="ai-empty hint">
            {query.trim() && !searching
              ? t("No chat matches.")
              : archived && !query.trim()
                ? t("No archived chats.")
                : t("No chats yet.")}
          </p>
        )}
        {groups.map((g) => (
          <section key={g.heading} aria-label={g.heading}>
            <h3 className="ai-day">{g.heading}</h3>
            <ul>
              {g.rows.map((s) => (
                <li key={s.id} className={s.id === activeId ? "on" : undefined}>
                  {renaming === s.id ? (
                    <Input
                      aria-label={t("Name of the chat")}
                      autoFocus
                      value={draft}
                      maxLength={120}
                      onChange={(e) => setDraft(e.target.value)}
                      onBlur={() => finish(s)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          finish(s);
                          goBack(s.id);
                        }
                        if (e.key === "Escape") {
                          e.stopPropagation();
                          setRenaming(null);
                          goBack(s.id);
                        }
                      }}
                    />
                  ) : (
                    <>
                      <button
                        type="button"
                        className="ai-session"
                        data-chat={s.id}
                        title={s.title || t("New chat")}
                        aria-current={s.id === activeId || undefined}
                        onClick={() => onOpen(s.id)}
                      >
                        <span className="ai-session-title">{s.title || t("New chat")}</span>
                        {s.archived && <small>{t("Archived")}</small>}
                        <ChatState working={s.id in working} unread={s.id in unread} />
                      </button>
                      <Menu
                        ariaLabel={t("Chat actions: {title}", { title: s.title || t("New chat") })}
                        align="end"
                        triggerClassName="icon-btn small"
                        trigger={<Icon name="more" size={16} />}
                        items={[
                          {
                            label: t("Rename"),
                            icon: "edit",
                            onSelect: () => {
                              setDraft(s.title);
                              setRenaming(s.id);
                            },
                          },
                          {
                            label: s.archived ? t("Restore") : t("Archive"),
                            icon: "undo",
                            onSelect: () => {
                              onArchive(s.id, !s.archived);
                              goBack("");
                            },
                          },
                          "separator",
                          {
                            label: t("Delete"),
                            icon: "trash",
                            danger: true,
                            onSelect: () => setAsking(s),
                          },
                        ]}
                      />
                      <IconButton
                        className="ai-delete"
                        size="sm"
                        icon="trash"
                        label={t("Delete {name}", { name: s.title || t("New chat") })}
                        onClick={() => setAsking(s)}
                      />
                    </>
                  )}
                </li>
              ))}
            </ul>
          </section>
        ))}
        {onMore && !query.trim() && (
          <div className="ai-more">
            <button type="button" className="btn" disabled={moreBusy} onClick={onMore}>
              {t("Show earlier chats")}
            </button>
          </div>
        )}
      </div>
      {asking && (
        <ConfirmDialog
          title={t("Delete this chat?")}
          confirmLabel={t("Delete")}
          onClose={() => setAsking(null)}
          onConfirm={() => {
            onDelete(asking.id);
            setAsking(null);
            goBack("");
          }}
        >
          <p>
            {t("“{title}” and all its messages are deleted for good. This cannot be undone.", {
              title: asking.title || t("New chat"),
            })}
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}
