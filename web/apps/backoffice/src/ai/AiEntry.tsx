// The ways into the AI assistant from the shell: the top-bar button (sparkle, "AI assistant") that
// opens the right-hand sheet, Ctrl or Cmd+J to toggle it, and the account menu's item. Nothing is
// drawn while `ai.status` says the assistant is off or cannot be asked (an agent's token, an older
// server): the button is hidden, not disabled.
import { useCallback, useEffect, useState } from "react";
import { Dialog, IconButton, t } from "@obop/ui";
import type { Settings } from "../api.ts";
import { mayCall } from "../approvals/planApi.ts";
import { aiStatus, type AiStatus } from "./aiApi.ts";
import { AiPanel, aiHref, AI_PAGE } from "./AiPanel.tsx";
import "./ai.css";

const bus = typeof EventTarget === "function" ? new EventTarget() : null;
const CHANGED = "ai-status-changed";

/** Say that the status changed (the switch in Customize): every reader asks again. */
export function aiStatusChanged(): void {
  bus?.dispatchEvent(new Event(CHANGED));
}

/** `ai.status` for this person, or null while unknown, off or refused. */
export function useAiStatus(token: string): [AiStatus | null, (s: AiStatus) => void, boolean] {
  const [status, setStatus] = useState<AiStatus | null>(null);
  const [loaded, setLoaded] = useState(false);
  const read = useCallback(async () => {
    if (!token) return;
    // An agent token has no AI commands: not asked, so no refused call shows in the console.
    if (!(await mayCall(token, "ai.status"))) {
      setStatus(null);
      setLoaded(true);
      return;
    }
    const r = await aiStatus(token);
    setStatus(r.ok && r.value && r.value.enabled ? r.value : null);
    setLoaded(true);
  }, [token]);
  useEffect(() => {
    void read();
    const on = () => void read();
    bus?.addEventListener(CHANGED, on);
    return () => bus?.removeEventListener(CHANGED, on);
  }, [read]);
  return [status, setStatus, loaded];
}

const onAiPage = () => /^#\/ai(\/|\?|$)/.test(location.hash);

/** The shortcut: Ctrl+J on Windows and Linux, Cmd+J on a Mac. */
const isToggle = (e: KeyboardEvent): boolean =>
  (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "j";

/** The button, the sheet and the shortcut. Rendered by the top bar; draws nothing while AI is off. */
export function AiEntry({
  token,
  onSettings,
}: {
  token: string;
  /** The panel changed the instance settings (the autonomy): the page's copy follows. */
  onSettings?: (s: Settings) => void;
}) {
  const [status, setStatus] = useAiStatus(token);
  const [open, setOpen] = useState(false);
  const live = !!status;
  useEffect(() => {
    if (!live) return;
    const on = (e: KeyboardEvent) => {
      if (!isToggle(e)) return;
      e.preventDefault();
      if (onAiPage()) document.querySelector<HTMLTextAreaElement>(".ai-composer textarea")?.focus();
      else setOpen((o) => !o);
    };
    addEventListener("keydown", on);
    return () => removeEventListener("keydown", on);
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
      <IconButton
        icon="sparkle"
        label={t("AI assistant")}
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
            onSettings={onSettings}
          />
        </Dialog>
      )}
    </>
  );
}

/** The page `#/ai`: the same panel, filling the page. */
export function AiPage({
  token,
  onSettings,
}: {
  token: string;
  onSettings?: (s: Settings) => void;
}) {
  const [status, setStatus, loaded] = useAiStatus(token);
  return (
    <section className="main panel ai-page" aria-label={t("AI assistant")}>
      {status ? (
        <AiPanel
          token={token}
          status={status}
          layout="page"
          onStatus={setStatus}
          onSettings={onSettings}
        />
      ) : loaded ? (
        <p className="hint pad">{t("AI is not available for this workspace.")}</p>
      ) : null}
    </section>
  );
}

export { AI_PAGE, aiHref };
