// The AI assistant (D110, docs/spec/hosted-ai.md section 5): the history of chats, the conversation,
// the composer, the autonomy chip and the allowance meter. One component for the right-hand sheet and
// for the full page `#/ai`. The assistant acts through the same commands as the person (spec
// section 4): what it changes waits in the approvals inbox, and a card here only links there.
import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Icon, IconButton, Notice, Popover, Spinner, t, useI18n } from "@obop/ui";
import { href } from "../route.ts";
import {
  autonomySet,
  messageList,
  problemOf,
  send,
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
  type SendProblem,
} from "./aiApi.ts";
import { AutonomySlider } from "./AutonomySlider.tsx";
import { AllowanceMeter, Message, SessionList } from "./parts.tsx";
import { stops } from "./words.ts";
import "./ai.css";

export const AI_PAGE = "ai";
export const aiHref = (): string => href({ app: AI_PAGE });
const SEARCH_DELAY_MS = 250;

/** What the panel says for a refused turn. Allowance and set-up are told apart by the server's code. */
function ProblemNotice({ problem }: { problem: SendProblem }) {
  if (problem === "allowance")
    return (
      <Notice tone="warning" title={t("This month's AI allowance is used")}>
        {t("You can read your chats. The assistant answers again when the allowance renews.")}
      </Notice>
    );
  if (problem === "not_configured")
    return (
      <Notice tone="warning" title={t("AI is not set up")}>
        {t("An administrator connects a model in Customize, AI.")}
      </Notice>
    );
  if (problem === "disabled")
    return <Notice tone="info" title={t("AI is switched off for this workspace")} />;
  if (problem === "network")
    return <Notice tone="danger" title={t("The server could not be reached. Try again.")} />;
  return <Notice tone="danger" title={t("The assistant could not answer. Try again.")} />;
}

export function AiPanel({
  token,
  status,
  layout,
  onClose,
  onStatus,
}: {
  token: string;
  status: AiStatus;
  layout: "sheet" | "page";
  onClose?: () => void;
  /** The status changed here (the autonomy): the button and others read it again. */
  onStatus: (s: AiStatus) => void;
}) {
  useI18n();
  const [sessions, setSessions] = useState<AiSession[]>([]);
  const [listing, setListing] = useState(true);
  const [query, setQuery] = useState("");
  const [searching, setSearching] = useState(false);
  const [active, setActive] = useState<string | null>(null);
  const [messages, setMessages] = useState<AiMessage[]>([]);
  const [loadingChat, setLoadingChat] = useState(false);
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [problem, setProblem] = useState<SendProblem | null>(null);
  const [view, setView] = useState<"chat" | "history">("chat");
  const [level, setLevel] = useState<Autonomy>(status.autonomy);
  const [note, setNote] = useState("");
  const turn = useRef(0);
  const composer = useRef<HTMLTextAreaElement>(null);
  const end = useRef<HTMLDivElement>(null);
  const queryRef = useRef(query);
  queryRef.current = query;

  const reload = useCallback(
    async (q = queryRef.current) => {
      const r = q.trim() ? await sessionSearch(token, q.trim()) : await sessionList(token);
      if (queryRef.current !== q) return; // a newer search is on its way
      setListing(false);
      setSearching(false);
      if (r.ok) setSessions(Array.isArray(r.value) ? r.value : []);
    },
    [token],
  );

  useEffect(() => {
    // The first read is at once; a search waits for the typing to pause.
    setSearching(!!query.trim());
    const id = setTimeout(() => void reload(query), query.trim() ? SEARCH_DELAY_MS : 0);
    return () => clearTimeout(id);
  }, [query, reload]);
  useEffect(() => setLevel(status.autonomy), [status.autonomy]);
  useEffect(() => {
    end.current?.scrollIntoView?.({ block: "end" });
  }, [messages, sending]);

  const spent = !!status.allowance && status.allowance.used_tokens >= status.allowance.cap_tokens;
  const shown: SendProblem | null =
    problem ?? (!status.configured ? "not_configured" : spent ? "allowance" : null);
  const blocked = shown === "allowance" || shown === "not_configured" || shown === "disabled";

  async function open(id: string) {
    const mine = ++turn.current;
    setActive(id);
    setView("chat");
    setProblem(null);
    setLoadingChat(true);
    const r = await messageList(token, id);
    if (turn.current !== mine) return;
    setLoadingChat(false);
    setMessages(r.ok && Array.isArray(r.value) ? r.value : []);
  }
  function fresh() {
    turn.current++;
    setActive(null);
    setMessages([]);
    setProblem(null);
    setView("chat");
    setTimeout(() => composer.current?.focus(), 0);
  }

  async function submit() {
    const body = text.trim();
    if (!body || sending || blocked) return;
    setSending(true);
    setProblem(null);
    setText("");
    const mine = ++turn.current;
    let session = active;
    if (!session) {
      const made = await sessionCreate(token);
      if (!made.ok) return failed(made, body);
      session = made.value.id;
      setActive(session);
    }
    // The person's words show at once; the server's answer replaces them when it arrives.
    const local: AiMessage = {
      id: `local-${mine}`,
      role: "user",
      content: body,
      created_at: new Date().toISOString(),
    };
    setMessages((m) => [...m, local]);
    const r = await send(token, session, body);
    if (turn.current !== mine) return;
    if (!r.ok) return failed(r, body, local.id);
    const again = await messageList(token, session);
    if (turn.current !== mine) return;
    setMessages(
      again.ok && Array.isArray(again.value)
        ? again.value
        : (m) => [...m.filter((x) => x.id !== local.id), local, ...(r.value.messages ?? [])],
    );
    setSending(false);
    setNote(t("The assistant answered."));
    void reload();
    composer.current?.focus();
  }
  function failed(f: AiFail, body: string, localId?: string) {
    setSending(false);
    setProblem(problemOf(f));
    setText(body); // nothing is lost: the words go back into the composer
    if (localId) setMessages((m) => m.filter((x) => x.id !== localId));
  }
  const key = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void submit();
    }
  };

  async function chooseLevel(next: Autonomy) {
    const before = level;
    setLevel(next);
    const r = await autonomySet(token, next);
    if (r.ok) onStatus({ ...status, autonomy: next });
    else setLevel(before);
  }

  const here = stops()[level]!;
  const history = (
    <SessionList
      rows={sessions}
      activeId={active ?? undefined}
      query={query}
      loading={listing}
      searching={searching}
      onQuery={setQuery}
      onOpen={(id) => void open(id)}
      onRename={(id, title) =>
        void sessionRename(token, id, title).then((r) => r.ok && void reload())
      }
      onArchive={(id, archived) =>
        void sessionArchive(token, id, archived).then((r) => r.ok && void reload())
      }
      onDelete={(id) =>
        void sessionDelete(token, id).then((r) => {
          if (!r.ok) return;
          if (id === active) fresh();
          void reload();
        })
      }
    />
  );

  return (
    <div className={`ai-panel ai-${layout}`} data-view={view}>
      <header className="ai-head">
        {layout === "sheet" && (
          <IconButton
            className="ai-history-btn"
            icon={view === "history" ? "chevron-left" : "clock"}
            label={view === "history" ? t("Back to the chat") : t("Chat history")}
            aria-pressed={view === "history"}
            onClick={() => setView(view === "history" ? "chat" : "history")}
          />
        )}
        <h2>
          <Icon name="sparkle" size={18} /> {t("AI assistant")}
        </h2>
        <span className="ai-head-gap" />
        <button type="button" className="btn ai-new" onClick={fresh}>
          <Icon name="plus" size={16} />
          {t("New chat")}
        </button>
        {layout === "sheet" && (
          <IconButton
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
        <aside className="ai-side" aria-label={t("Chat history")}>
          {history}
        </aside>
        <section className="ai-chat" aria-label={t("Conversation")}>
          <div className="ai-thread" role="log" aria-live="polite" aria-relevant="additions text">
            {loadingChat ? (
              <Spinner label={t("Loading the chat")} />
            ) : messages.length === 0 && !sending ? (
              <div className="ai-welcome">
                <Icon name="sparkle" size={28} />
                <h3>{t("How can I help?")}</h3>
                <p className="hint">
                  {t(
                    "Ask me to find records, draft something or change a setting. I use the same commands you do, so anything I change shows up for your approval first.",
                  )}
                </p>
              </div>
            ) : (
              messages.map((m) => <Message key={m.id} m={m} />)
            )}
            {sending && (
              <div className="ai-working" role="status">
                <Spinner size={14} /> {t("The assistant is working…")}
              </div>
            )}
            <div ref={end} />
          </div>
          <span className="sr-only" role="status" aria-live="polite">
            {note}
          </span>
          {shown && (
            <div className="ai-problem">
              <ProblemNotice problem={shown} />
            </div>
          )}
          {status.allowance && <AllowanceMeter allowance={status.allowance} />}
          <form
            className="ai-composer"
            onSubmit={(e) => {
              e.preventDefault();
              void submit();
            }}
          >
            <textarea
              ref={composer}
              value={text}
              rows={2}
              disabled={sending || blocked}
              placeholder={t("Message the assistant")}
              aria-label={t("Message the assistant")}
              onChange={(e) => setText(e.target.value)}
              onKeyDown={key}
              data-autofocus
            />
            <div className="ai-composer-bar">
              <Popover
                className="ai-chip"
                align="start"
                ariaLabel={t("Autonomy: {level}. Change", { level: here.label })}
                label={
                  <>
                    <Icon name="sparkle" size={14} />
                    {here.label}
                  </>
                }
              >
                {() => (
                  <div className="ai-chip-panel">
                    <AutonomySlider value={level} onChange={(n) => void chooseLevel(n)} />
                  </div>
                )}
              </Popover>
              <span className="ai-composer-hint hint">
                {t("Enter sends, Shift+Enter adds a line")}
              </span>
              <button
                type="submit"
                className="btn primary ai-send"
                disabled={sending || blocked || !text.trim()}
                aria-label={t("Send")}
              >
                <Icon name="arrow-up" size={16} />
              </button>
            </div>
          </form>
        </section>
      </div>
    </div>
  );
}
