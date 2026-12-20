// The pieces of the AI assistant's panel, each drawn from plain props so a story or a test can show
// it alone: a proposal card, the collapsible steps of a turn, a message, the session list and the
// allowance meter. The panel (AiPanel.tsx) holds the state and the calls.
import { useState, type ReactNode } from "react";
import { ConfirmDialog, Icon, Input, Menu, t } from "@obop/ui";
import { approvalsHref } from "../approvals/route.ts";
import type { AiMessage, AiSession, Allowance, ToolCall } from "./aiApi.ts";
import { groupByDay, stepName } from "./words.ts";

/** One proposed change that waits in the approvals inbox. Opens the plan; decides nothing (rule 10). */
export function ProposalCard({ planId }: { planId: string }) {
  return (
    <a className="ai-proposal" href={approvalsHref({ id: planId })}>
      <Icon name="check-circle" size={18} />
      <span className="ai-proposal-text">
        <strong>{t("Waiting for your approval")}</strong>
        <small>{t("The assistant proposed a change. Review it in your approvals inbox.")}</small>
      </span>
      <span className="ai-proposal-go">
        {t("Review")}
        <Icon name="chevron-right" size={14} />
      </span>
    </a>
  );
}

const plain = (v: unknown): string => {
  if (v === undefined || v === null) return "";
  if (typeof v === "string") return v;
  try {
    return JSON.stringify(v, null, 2);
  } catch {
    return String(v);
  }
};

/** The tool calls of an assistant message, folded: "Used 3 tools", each step opening to its data. */
export function Steps({ calls }: { calls: ToolCall[] }) {
  if (!calls.length) return null;
  return (
    <details className="ai-steps">
      <summary>
        {t("{n, plural, one {Used # tool} other {Used # tools}}", { n: calls.length })}
      </summary>
      <ol>
        {calls.map((c, i) => (
          <li key={i}>
            <details>
              <summary>
                <span>{stepName(c.name)}</span>
                {c.error && <span className="ai-step-bad">{t("Refused")}</span>}
              </summary>
              {c.input !== undefined && <pre>{plain(c.input)}</pre>}
              {c.error ? (
                <pre>{c.error}</pre>
              ) : (
                c.output !== undefined && <pre>{plain(c.output)}</pre>
              )}
            </details>
          </li>
        ))}
      </ol>
    </details>
  );
}

/** One message: the person's on the end side, the assistant's with its steps and proposal cards. */
export function Message({ m }: { m: AiMessage }) {
  if (m.role === "tool") return null;
  const mine = m.role === "user";
  const plans = [...new Set(m.plan_ids ?? [])];
  return (
    <div className={`ai-msg ${mine ? "mine" : "theirs"}`}>
      {!mine && <Steps calls={m.tool_calls ?? []} />}
      {m.content && (
        <div className="ai-bubble">
          <span className="sr-only">{mine ? t("You said:") : t("Assistant said:")}</span>
          {m.content}
        </div>
      )}
      {plans.map((id) => (
        <ProposalCard key={id} planId={id} />
      ))}
    </div>
  );
}

/** "12,400 of 50,000 tokens used", as a meter, with when it starts again. */
export function AllowanceMeter({ allowance }: { allowance: Allowance }) {
  const { used_tokens: used, cap_tokens: cap } = allowance;
  const share = cap > 0 ? Math.min(1, used / cap) : 1;
  const reset = allowance.resets_at ? new Date(allowance.resets_at) : null;
  const when =
    reset && !Number.isNaN(reset.getTime())
      ? t("Starts again on {date}.", {
          date: reset.toLocaleDateString(undefined, { day: "numeric", month: "long" }),
        })
      : "";
  return (
    <div className="ai-allowance">
      <div
        role="meter"
        aria-label={t("This month's AI allowance")}
        aria-valuemin={0}
        aria-valuemax={cap}
        aria-valuenow={Math.min(used, cap)}
        aria-valuetext={t("{pct} of this month's AI allowance used", {
          pct: `${Math.round(share * 100)}%`,
        })}
        className={`ai-meter${share >= 1 ? " full" : share >= 0.8 ? " high" : ""}`}
      >
        <span style={{ inlineSize: `${share * 100}%` }} />
      </div>
      <small>
        {t("{pct} of this month's AI allowance used.", { pct: `${Math.round(share * 100)}%` })}{" "}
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
}: {
  rows: AiSession[];
  activeId?: string;
  query: string;
  loading?: boolean;
  searching?: boolean;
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
      <div className="ai-session-scroll" aria-busy={loading || undefined}>
        {!rows.length && !loading && (
          <p className="ai-empty hint">
            {query.trim() && !searching ? t("No chat matches.") : t("No chats yet.")}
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
