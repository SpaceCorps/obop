// The AI assistant (D110, docs/spec/hosted-ai.md section 5): the history of chats, the conversation,
// the composer, the autonomy chip and the allowance meter. One component for the right-hand sheet and
// for the full page `#/ai`. The assistant acts through the same commands as the person (spec
// section 4): what it changes at the levels that propose waits in the approvals inbox, and a card
// here only links there.
//
// What must outlive the sheet (the draft, the chat that is open, which chats have a turn running and
// why a turn did not end in an answer) is in aiState.ts, so closing the sheet, opening another chat
// or leaving the page never leaves the composer stuck on "working" (audit UI2, ABU8, UI16).
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import { Icon, IconButton, Notice, Spinner, t, useI18n } from "@obop/ui";
import type { Settings } from "../api.ts";
import { href } from "../route.ts";
import {
  messageList,
  sessionArchive,
  sessionCreate,
  sessionDelete,
  sessionList,
  sessionRename,
  sessionSearch,
  type AiMessage,
  type AiSession,
  type AiStatus,
  type Autonomy,
} from "./aiApi.ts";
import {
  forgetChat,
  sendTurn,
  setActive,
  setDraft,
  setNote,
  useAiState,
  type Note,
  type TurnEnd,
} from "./aiState.ts";
import { AutonomyChip } from "./AutonomyChip.tsx";
import {
  AllowanceMeter,
  allowanceSpent,
  Message,
  planIdsOf,
  SessionList,
  toolOutputs,
} from "./parts.tsx";
import { usePlanStates } from "./planState.ts";
import { welcome } from "./words.ts";
import "./ai.css";

export const AI_PAGE = "ai";
export const aiHref = (): string => href({ app: AI_PAGE });
const SEARCH_DELAY_MS = 250;
/** The id of the bubble that shows the person's words before the server has stored them. */
const LOCAL = "local-";

type Kind = "allowance" | "not_configured" | "other";
/** What a note is about: the two that the panel words itself, and everything else. */
function kindOf(note: Note): Kind {
  if (
    note.status === "allowance_used" ||
    note.code === "ai_allowance_used" ||
    note.code === "allowance_used"
  )
    return "allowance";
  if (
    note.status === "not_configured" ||
    note.code === "ai_not_configured" ||
    note.code === "not_configured"
  )
    return "not_configured";
  return "other";
}

/**
 * What the panel says when a turn did not end in an answer. The allowance and the set-up are worded
 * here, told apart by the server's status or code, never by its English. Every other status shows the
 * server's own sentence (`notice`), so a status the panel has never heard of is not silent; with no
 * sentence at all it says that something went wrong. Nothing is dropped.
 */
export function ProblemNotice({ note }: { note: Note }) {
  const kind = kindOf(note);
  if (kind === "allowance")
    return (
      <Notice tone="warning" title={t("This month's AI allowance is used")}>
        {t("You can read your chats. The assistant answers again when the allowance starts again.")}
      </Notice>
    );
  if (kind === "not_configured")
    return (
      <Notice tone="warning" title={t("AI is not set up")}>
        {t(
          "The assistant is not set up on this instance. An administrator sets it up in the instance's environment.",
        )}
      </Notice>
    );
  const failedCall = note.status === "network" || note.status === "error";
  if (failedCall && note.stored)
    return (
      <Notice tone="warning">
        {t(
          "The answer did not arrive. Your message was saved, and the assistant may still be working. Open the chat again in a moment.",
        )}
      </Notice>
    );
  if (note.status === "network")
    return <Notice tone="danger" title={t("The server could not be reached. Try again.")} />;
  const tone =
    note.status === "busy" || note.status === "disabled"
      ? "info"
      : note.status === "capped"
        ? "warning"
        : "danger";
  return <Notice tone={tone}>{note.notice.trim() || t("Something went wrong. Try again.")}</Notice>;
}

export function AiPanel({
  token,
  status,
  layout,
  onClose,
  onStatus,
  onSettings,
}: {
  token: string;
  status: AiStatus;
  layout: "sheet" | "page";
  onClose?: () => void;
  /** The status changed here (the autonomy): the button and others read it again. */
  onStatus: (s: AiStatus) => void;
  /** The instance settings changed here (the autonomy): the page's copy follows. */
  onSettings?: (s: Settings) => void;
}) {
  useI18n();
  const { draft, active, working, notes, ended } = useAiState();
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
  const [starting, setStarting] = useState(false);
  const [view, setView] = useState<"chat" | "history">("chat");
  const [level, setLevel] = useState<Autonomy>(status.autonomy);
  /** Counts the reads of a chat: the answer of one that was overtaken is let go. */
  const reads = useRef(0);
  const composer = useRef<HTMLTextAreaElement>(null);
  const thread = useRef<HTMLDivElement>(null);
  const end = useRef<HTMLDivElement>(null);
  /** The thread's height and place before older messages were added in front, to keep the view. */
  const keep = useRef<{ height: number; top: number } | null>(null);
  const queryRef = useRef(query);
  queryRef.current = query;
  const archivedRef = useRef(archived);
  archivedRef.current = archived;

  const reload = useCallback(
    async (q = queryRef.current) => {
      const shownArchived = archivedRef.current;
      if (q.trim()) {
        const r = await sessionSearch(token, q.trim());
        if (queryRef.current !== q) return; // a newer search is on its way
        setListing(false);
        setSearching(false);
        if (r.ok) {
          setSessions(r.value);
          setMoreChats(null);
        }
        return;
      }
      const r = await sessionList(token, { archived: shownArchived });
      if (queryRef.current !== q || archivedRef.current !== shownArchived) return;
      setListing(false);
      setSearching(false);
      if (r.ok) {
        setSessions(r.value.rows);
        setMoreChats(r.value.next);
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

  const lastId = messages[messages.length - 1]?.id;
  const sending = active !== null && working.includes(active);
  useEffect(() => {
    end.current?.scrollIntoView?.({ block: "end" });
  }, [lastId, sending, loadingChat]);
  // Older messages arrive in front of the ones on screen: the view stays where it was.
  useLayoutEffect(() => {
    const el = thread.current;
    const was = keep.current;
    if (!el || !was) return;
    keep.current = null;
    el.scrollTop = el.scrollHeight - was.height + was.top;
  }, [messages]);

  async function open(id: string) {
    const mine = ++reads.current;
    setActive(id);
    setView("chat");
    setLoadingChat(true);
    const r = await messageList(token, id);
    if (reads.current !== mine) return;
    setLoadingChat(false);
    setMessages(r.ok ? r.value.rows : []);
    setOlder(r.ok ? r.value.next : null);
  }
  function fresh() {
    reads.current++;
    setActive(null);
    setMessages([]);
    setOlder(null);
    setLoadingChat(false);
    setView("chat");
    setTimeout(() => composer.current?.focus(), 0);
  }

  // A panel that opens on a chat (the sheet again after it was closed, the page after the sheet)
  // shows that chat as the server has it now, also while its turn is still running.
  useEffect(() => {
    if (active) void open(active);
    // Only the chat that was open when the panel appeared; later changes call `open` themselves.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // A turn ended: the list may have a new title or order, and the chat that shows it is read again,
  // so the thread is what the server stored, whatever the answer was.
  const seen = useRef(ended?.n ?? 0);
  useEffect(() => {
    if (!ended || ended.n === seen.current) return;
    seen.current = ended.n;
    void reload();
    if (ended.chat === active) void refresh(ended);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [ended]);
  async function refresh(done: TurnEnd) {
    const mine = ++reads.current;
    const again = await messageList(token, done.chat);
    if (reads.current !== mine) return;
    // This read took the place of the one `open` began for the same chat, which let go of its answer
    // without ending its spinner: the spinner ends here, whatever this read brought.
    setLoadingChat(false);
    if (again.ok) {
      setMessages(again.value.rows);
      setOlder(again.value.next);
    } else {
      // The read failed: what the turn's own reply carried stands in for it. It holds the person's
      // message too, so the bubble made at once gives way to it and the question shows once.
      setMessages((m) => [...m.filter((x) => !x.id.startsWith(LOCAL)), ...done.rows]);
    }
    composer.current?.focus();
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
    setSessions((rows) => {
      const have = new Set(rows.map((x) => x.id));
      return [...rows, ...r.value.rows.filter((x) => !have.has(x.id))];
    });
    setMoreChats(r.value.next);
  }

  const note = notes[active ?? ""] ?? null;
  const shown: Note | null =
    note ??
    (!status.configured
      ? { status: "not_configured", notice: "" }
      : allowanceSpent(status.allowance)
        ? { status: "allowance_used", notice: "" }
        : null);
  const kind = shown ? kindOf(shown) : null;
  const blocked = kind === "allowance" || kind === "not_configured";
  const outputs = toolOutputs(messages);
  const plans = usePlanStates(token, planIdsOf(messages));

  async function submit() {
    const body = draft.trim();
    if (!body || sending || starting || blocked) return;
    let chat = active;
    // Still looking at the chat the words were typed for? A person who opened another chat while the
    // new one was being made is not pulled back into it: its turn runs where they are not looking.
    const looking = reads.current;
    let known = new Set(messages.map((m) => m.id));
    if (!chat) {
      setStarting(true);
      const made = await sessionCreate(token);
      setStarting(false);
      if (!made.ok) {
        // No chat, nothing stored: the words stay in the composer.
        setNote("", {
          status: made.status === 0 ? "network" : "error",
          notice: made.error,
          code: made.code,
        });
        return;
      }
      chat = made.value.id;
      known = new Set();
      if (reads.current === looking) {
        setActive(chat);
        setMessages([]);
        setOlder(null);
      }
      // The new chat is in the history from now on, also while its first turn runs.
      void reload();
    }
    // The person's words show at once; what the server stored replaces them when the turn ends.
    if (reads.current === looking) {
      const local: AiMessage = {
        id: `${LOCAL}${Date.now()}`,
        role: "user",
        content: body,
        created_at: new Date().toISOString(),
      };
      setMessages((m) => [...m, local]);
    }
    setDraft("");
    await sendTurn(token, chat, body, known);
  }
  const key = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void submit();
    }
  };

  const history = (
    <SessionList
      rows={sessions}
      activeId={active ?? undefined}
      query={query}
      loading={listing}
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
      onOpen={(id) => void open(id)}
      onRename={(id, title) =>
        void sessionRename(token, id, title).then((r) => r.ok && void reload())
      }
      onArchive={(id, a) => void sessionArchive(token, id, a).then((r) => r.ok && void reload())}
      onDelete={(id) =>
        void sessionDelete(token, id).then((r) => {
          if (!r.ok) return;
          forgetChat(id);
          if (id === active) fresh();
          void reload();
        })
      }
    />
  );

  const models = status.models ?? [];
  return (
    <div className={`ai-panel ai-${layout}`} data-view={view}>
      <header className="ai-head">
        {/* On the page the history stands beside the chat when there is room; the button is for
            the narrow page (css), where one of the two shows at a time. */}
        <IconButton
          className="ai-history-btn"
          icon={view === "history" ? "chevron-left" : "clock"}
          label={view === "history" ? t("Back to the chat") : t("Chat history")}
          aria-pressed={view === "history"}
          onClick={() => setView(view === "history" ? "chat" : "history")}
        />
        <h2>
          <Icon name="sparkle" size={18} /> <span>{t("AI assistant")}</span>
        </h2>
        {models.length > 1 && status.model && (
          <small className="ai-model hint" title={t("AI model")}>
            {status.model}
          </small>
        )}
        <span className="ai-head-gap" />
        <button type="button" className="btn ai-new" aria-label={t("New chat")} onClick={fresh}>
          <Icon name="plus" size={16} />
          <span className="ai-new-label">{t("New chat")}</span>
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
          <div
            ref={thread}
            className="ai-thread"
            role="log"
            aria-live="polite"
            aria-relevant="additions text"
          >
            {loadingChat ? (
              <Spinner label={t("Loading the chat")} />
            ) : messages.length === 0 && !sending ? (
              <div className="ai-welcome">
                <Icon name="sparkle" size={28} />
                <h3>{t("How can I help?")}</h3>
                <p className="hint">{welcome(level)}</p>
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
                {messages.map((m) => (
                  <Message key={m.id} m={m} outputs={outputs} plans={plans} />
                ))}
              </>
            )}
            {sending && (
              <div className="ai-working" role="status">
                <Spinner size={14} /> {t("The assistant is working…")}
              </div>
            )}
            <div ref={end} />
          </div>
          {shown && (
            <div className="ai-problem">
              <ProblemNotice note={shown} />
            </div>
          )}
          <AllowanceMeter allowance={status.allowance} />
          <form
            className="ai-composer"
            onSubmit={(e) => {
              e.preventDefault();
              void submit();
            }}
          >
            <textarea
              ref={composer}
              value={draft}
              rows={2}
              disabled={sending || starting || blocked}
              placeholder={t("Message the assistant")}
              aria-label={t("Message the assistant")}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={key}
              data-autofocus
            />
            <div className="ai-composer-bar">
              <AutonomyChip
                token={token}
                level={level}
                onChanged={(n) => onStatus({ ...status, autonomy: n })}
                onSettings={onSettings}
              />
              <span className="ai-composer-hint hint">
                {t("Enter sends, Shift+Enter adds a line")}
              </span>
              <button
                type="submit"
                className="btn primary ai-send"
                disabled={sending || starting || blocked || !draft.trim()}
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
