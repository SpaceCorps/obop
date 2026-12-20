// The pieces of the AI assistant's panel, each drawn from plain props so a story or a test can show
// it alone: a proposal card, the collapsible steps of a turn, a message, the session list and the
// allowance meter. The panel (AiPanel.tsx) holds the state and the calls.
import { useState, type ReactNode } from "react";
import { ConfirmDialog, fmt, Icon, Input, Menu, t } from "@obop/ui";
import { approvalsHref } from "../approvals/route.ts";
import type { AiMessage, AiSession, Allowance, ToolCall } from "./aiApi.ts";
import type { PlanState } from "./planState.ts";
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

/**
 * The tool calls of an assistant message, folded: "Used 3 tools", each step opening to what it was
 * asked and what it answered. The answers are the `tool` rows of the chat, found by the call's id
 * (`outputs`); a step names the command it ran, also behind `call_tool`.
 */
export function Steps({ calls, outputs }: { calls: ToolCall[]; outputs?: Record<string, string> }) {
  if (!calls.length) return null;
  return (
    <details className="ai-steps">
      <summary>
        {t("{n, plural, one {Used # tool} other {Used # tools}}", { n: calls.length })}
      </summary>
      <ol>
        {calls.map((c, i) => {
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

/**
 * One message: the person's on the end side, the assistant's with its steps and proposal cards. An
 * answer with no words, no steps and no proposal says so, so a refused or empty answer is not a gap.
 */
export function Message({
  m,
  outputs,
  plans,
}: {
  m: AiMessage;
  outputs?: Record<string, string>;
  plans?: Record<string, PlanState>;
}) {
  if (m.role === "tool") return null;
  const mine = m.role === "user";
  const ids = [...new Set([...(m.plan_ids ?? []), ...(mine ? [] : planCalls(m))])];
  const calls = m.tool_calls ?? [];
  const silent = !mine && !m.content.trim() && calls.length === 0 && ids.length === 0;
  return (
    <div className={`ai-msg ${mine ? "mine" : "theirs"}`}>
      {!mine && <Steps calls={calls} outputs={outputs} />}
      {m.content && (
        <div className="ai-bubble">
          <span className="sr-only">{mine ? t("You said:") : t("Assistant said:")}</span>
          {m.content}
        </div>
      )}
      {silent && <div className="ai-silent hint">{t("The assistant gave no answer.")}</div>}
      {ids.map((id) => (
        <ProposalCard key={id} planId={id} state={plans?.[id]} />
      ))}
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
export function SessionList({
  rows,
  activeId,
  query,
  loading,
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
}: {
  rows: AiSession[];
  activeId?: string;
  query: string;
  loading?: boolean;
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
  const finish = (s: AiSession) => {
    const title = draft.trim();
    setRenaming(null);
    if (title && title !== s.title) onRename(s.id, title);
  };
  const groups = groupByDay(rows);
  return (
    <div className="ai-sessions">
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
        {!rows.length && !loading && (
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
                        if (e.key === "Enter") finish(s);
                        if (e.key === "Escape") {
                          e.stopPropagation();
                          setRenaming(null);
                        }
                      }}
                    />
                  ) : (
                    <>
                      <button
                        type="button"
                        className="ai-session"
                        aria-current={s.id === activeId || undefined}
                        onClick={() => onOpen(s.id)}
                      >
                        <span className="ai-session-title">{s.title || t("New chat")}</span>
                        {s.archived && <small>{t("Archived")}</small>}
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
                            onSelect: () => onArchive(s.id, !s.archived),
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
