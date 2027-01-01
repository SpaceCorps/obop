// The ways into the AI assistant from the shell: the top-bar button (sparkle, "AI assistant") that
// opens the right-hand sheet, Ctrl or Cmd+J to toggle it, and the account menu's item (Chrome.tsx),
// which opens the full page and is the way in on the narrowest phones, where the button gives its room
// to the app's name. Nothing is drawn while `ai.status` says the assistant is off or cannot be asked
// (an agent's token, an older server): the button is hidden, not disabled.
//
// The entry lives as long as the sign-in, so it is what holds the assistant's state (aiState.ts: the
// draft, the open chat, the turns that are running): closing the sheet forgets none of it, and
// signing out forgets all of it. The button says when a turn of this tab runs and when an answer
// waits that has not been opened.
import { useCallback, useEffect, useState } from "react";
import { Dialog, IconButton, Notice, t, Tooltip } from "@obop/ui";
import { mayCall } from "../approvals/planApi.ts";
import { aiStatus, type AiReply, type AiStatus } from "./aiApi.ts";
import { holdAiState, useAiState, setActive, setDraft, draftOf } from "./aiState.ts";
import { isApple, shortcut } from "../keys.ts";
import { AiPanel, aiHref, AI_PAGE } from "./AiPanel.tsx";
import { noticeText } from "./problems.tsx";
import "./ai.css";

const bus = typeof EventTarget === "function" ? new EventTarget() : null;
const CHANGED = "ai-status-changed";

/** Say that the status changed (the switch in Customize): every reader asks again. */
export function aiStatusChanged(): void {
  bus?.dispatchEvent(new Event(CHANGED));
}

/** The reads of `ai.status` that are under way, so the button and the account menu ask once. */
const reading = new Map<string, Promise<AiReply<AiStatus>>>();
function readStatus(token: string): Promise<AiReply<AiStatus>> {
  let p = reading.get(token);
  if (!p) {
    p = aiStatus(token).finally(() => reading.delete(token));
    reading.set(token, p);
  }
  return p;
}

/** The server did not say: nothing answered, or it is too busy to. That is not "the assistant is off". */
const unsaid = (r: AiReply<AiStatus>) =>
  !r.ok && (r.status === 0 || r.status === 429 || r.status >= 500);

/**
 * `ai.status` for this person, or null while unknown, off or refused; then whether it was asked, and
 * the server's reason when the assistant is off. A read that fails keeps what was known: the panel,
 * which asks again after every turn, does not vanish with the connection.
 */
export function useAiStatus(
  token: string,
): [AiStatus | null, (s: AiStatus) => void, boolean, string] {
  const [status, setStatus] = useState<AiStatus | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [reason, setReason] = useState("");
  const read = useCallback(async () => {
    if (!token) return;
    // An agent token has no AI commands: not asked, so no refused call shows in the console.
    if (!(await mayCall(token, "ai.status"))) {
      setStatus(null);
      setLoaded(true);
      return;
    }
    const r = await readStatus(token);
    if (!unsaid(r)) {
      setStatus(r.ok && r.value && r.value.enabled ? r.value : null);
      setReason((r.ok && r.value?.reason) || "");
    }
    setLoaded(true);
  }, [token]);
  useEffect(() => {
    void read();
    const on = () => void read();
    bus?.addEventListener(CHANGED, on);
    return () => bus?.removeEventListener(CHANGED, on);
  }, [read]);
  return [status, setStatus, loaded, reason];
}

const onAiPage = () => /^#\/ai(\/|\?|$)/.test(location.hash);

/** The shortcut: Ctrl+J on Windows and Linux, Cmd+J on a Mac. */
const isToggle = (e: KeyboardEvent): boolean =>
  (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "j";

/** The name of the button, with what it has to tell. */
function entryLabel(working: boolean, unread: boolean): string {
  if (working && unread) return t("AI assistant (working, new answer)");
  if (working) return t("AI assistant (working)");
  return unread ? t("AI assistant (new answer)") : t("AI assistant");
}

/** Open a fresh, editable question. Never submit automatically or replace an unsent draft. */
export function prepareQuestion(question: string) {
  if (draftOf(null)) return false;
  setActive(null);
  setDraft(null, question);
  bus?.dispatchEvent(new Event("open-question"));
  return true;
}

/** The button, the sheet and the shortcut. Rendered by the top bar; draws nothing while AI is off. */
export function AiEntry({ token }: { token: string }) {
  const [status, setStatus] = useAiStatus(token);
  const [open, setOpen] = useState(false);
  const live = !!status;
  const { turns, unseen } = useAiState();
  const working = Object.keys(turns).length > 0;
  const unread = Object.keys(unseen).length > 0;
  // The state of the assistant lives as long as this entry does: until the person signs out.
  useEffect(() => holdAiState(token), [token]);
  useEffect(() => {
    if (!live) return;
    const on = (e: KeyboardEvent) => {
      if (!isToggle(e)) return;
      e.preventDefault();
      // A held key must not open and close the sheet again and again.
      if (e.repeat) return;
      if (!onAiPage()) setOpen((o) => !o);
      // Under a dialog the message box stays out of reach.
      else if (!document.querySelector(".overlay"))
        document.querySelector<HTMLTextAreaElement>(".ai-composer textarea")?.focus();
    };
    const openQuestion = () => setOpen(true);
    bus?.addEventListener("open-question", openQuestion);
    addEventListener("keydown", on);
    return () => {
      bus?.removeEventListener("open-question", openQuestion);
      removeEventListener("keydown", on);
    };
  }, [live]);
  // The sheet lies over the page. A link inside it (a proposal card's, to the approvals inbox) moves
  // the page behind it, so the sheet gives way when the address changes; left open it would cover
  // the very page the link opened.
  useEffect(() => {
    if (!open) return;
    const on = () => setOpen(false);
    addEventListener("hashchange", on);
    return () => removeEventListener("hashchange", on);
  }, [open]);
  if (!status) return null;
  return (
    <>
      <Tooltip
        label={t("{name} ({keys})", { name: entryLabel(working, unread), keys: shortcut("J") })}
      >
        <IconButton
          icon="sparkle"
          label={entryLabel(working, unread)}
          tooltip={false}
          data-working={working || undefined}
          data-unread={unread || undefined}
          aria-keyshortcuts={isApple() ? "Meta+J" : "Control+J"}
          aria-haspopup="dialog"
          aria-expanded={open}
          iconSize={20}
          className="ai-entry"
          onClick={() => {
            if (onAiPage())
              document.querySelector<HTMLTextAreaElement>(".ai-composer textarea")?.focus();
            else setOpen(true);
          }}
        />
      </Tooltip>
      {open && (
        <Dialog
          bare
          variant="sheet"
          size="lg"
          title={t("AI assistant")}
          className="ai-sheet"
          onClose={() => setOpen(false)}
        >
          <AiPanel
            token={token}
            status={status}
            layout="sheet"
            onClose={() => setOpen(false)}
            onStatus={setStatus}
            onStale={aiStatusChanged}
          />
        </Dialog>
      )}
    </>
  );
}

/** The page `#/ai`: the same panel, filling the page. */
export function AiPage({ token }: { token: string }) {
  const [status, setStatus, loaded, reason] = useAiStatus(token);
  useEffect(() => holdAiState(token), [token]);
  return (
    <section className="main panel ai-page" aria-label={t("AI assistant")}>
      {status ? (
        <AiPanel
          token={token}
          status={status}
          layout="page"
          onStatus={setStatus}
          onStale={aiStatusChanged}
        />
      ) : loaded ? (
        <div className="pad">
          <Notice tone="info" title={t("AI is not available for this workspace.")}>
            {reason && noticeText(reason)}
          </Notice>
        </div>
      ) : null}
    </section>
  );
}

export { AI_PAGE, aiHref };
