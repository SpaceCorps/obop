// Customize, AI: switch the assistant on or off for everyone, choose the model when the instance
// offers several, and set how much it does (D110, spec section 4). All three are kept in a row of
// their own (D118) and read with `ai.status`; `ai.configure` changes the switch and the model,
// `ai.autonomy_set` the level. Reached from the set-up card's step "Choose how much the agent does".
//
// What the server says is shown as it is: an assistant that the instance's environment turns off
// (`OBOP_AI=off`) is not switched on by this screen, so the switch says so and cannot be used; an
// instance with no model connected says that too, because the model, its endpoint and its key come
// from the environment and not from here. A status that cannot be read is an error with a retry,
// never a switch drawn "on" from defaults (audit SET leftovers).
import { useEffect, useState } from "react";
import { Button, Notice, Select, Spinner, Switch, t } from "@obop/ui";
import { aiConfigure, aiStatus, type AiStatus } from "./aiApi.ts";
import { aiStatusChanged } from "./AiEntry.tsx";
import { AutonomyStep } from "./AutonomyStep.tsx";
import { noticeText } from "./problems.tsx";

export function AiSettings({
  token,
  notify,
}: {
  token: string;
  notify: (text: string, tone?: "ok" | "error" | "info") => void;
}) {
  const [status, setStatus] = useState<AiStatus | "loading" | "failed" | "missing">("loading");
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    setStatus("loading");
    void aiStatus(token).then((r) => {
      if (!live) return;
      // A server without the assistant does not know the command.
      setStatus(r.ok ? r.value : r.status === 404 ? "missing" : "failed");
    });
    return () => {
      live = false;
    };
  }, [token, attempt]);

  if (status === "loading") return <Spinner label={t("Loading")} />;
  if (status === "failed")
    return (
      <Notice
        tone="danger"
        title={t("The AI settings could not be read.")}
        action={
          <Button variant="ghost" onClick={() => setAttempt((n) => n + 1)}>
            {t("Try again")}
          </Button>
        }
      />
    );
  if (status === "missing")
    return <Notice tone="info" title={t("AI is not available on this server.")} />;
  const switchOn = status.switched_on ?? status.enabled;
  /** Only the server's environment can have turned it off: the instance's own switch is on. */
  const envOff = !status.enabled && switchOn;
  const notSet = status.enabled && status.configured === false;
  const models = status.models ?? [];

  /** One change, saved by itself; the answer is the status as it is now. */
  async function save(change: { enabled?: boolean; model?: string }): Promise<boolean> {
    setBusy(true);
    const r = await aiConfigure(token, change);
    setBusy(false);
    if (!r.ok) {
      notify(t("The setting could not be saved. Try again."), "error");
      return false;
    }
    setStatus(r.value);
    aiStatusChanged();
    return true;
  }

  return (
    <div className="ai-settings">
      <h2>{t("AI assistant")}</h2>
      <p className="hint">
        {t(
          "The assistant works through the same commands as you, with your permissions. Changes it proposes wait for your approval.",
        )}
      </p>
      {envOff && (
        <Notice
          tone="warning"
          title={t("The assistant is switched off in this instance's environment.")}
        >
          {t("This switch cannot turn it on. An operator does that where the instance is set up.")}
        </Notice>
      )}
      {notSet && (
        <Notice tone="warning" title={t("AI is not set up")}>
          {t(
            "The assistant is not set up on this instance. An administrator sets it up in the instance's environment.",
          )}
        </Notice>
      )}
      <Switch
        label={t("Turn the AI assistant on")}
        checked={envOff ? false : switchOn}
        disabled={busy || envOff}
        onChange={(e) => void save({ enabled: e.target.checked })}
      />
      {models.length > 1 && (
        <Select
          label={t("AI model")}
          value={status.model ?? ""}
          disabled={busy || envOff}
          onChange={(e) =>
            void save({ model: e.target.value }).then((ok) => ok && notify(t("Saved."), "ok"))
          }
        >
          {status.model && !models.includes(status.model) && (
            <option value={status.model}>{status.model}</option>
          )}
          {models.map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
        </Select>
      )}
      {status?.model_note && <Notice tone="info">{noticeText(status.model_note)}</Notice>}
      <h3>{t("How much should your agents do for you?")}</h3>
      <AutonomyStep
        key={String(status.autonomy)}
        token={token}
        initial={status.autonomy}
        onSaved={(n) => {
          setStatus({ ...status, autonomy: n });
          aiStatusChanged();
          notify(t("Saved."), "ok");
        }}
      />
    </div>
  );
}
