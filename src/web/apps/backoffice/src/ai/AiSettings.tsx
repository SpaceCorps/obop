// Customize, AI: switch the assistant on or off for everyone, choose the model when the instance
// offers several, and set how much it does (D110, spec section 4: setting `ai.enabled`, `ai.model`,
// `ai.autonomy_get|autonomy_set`). Reached from the set-up card's step "Choose how much the agent
// does".
//
// What the server says is shown as it is: an assistant that the instance's environment turns off
// (`OBOP_AI=off`) is not switched on by this screen, so the switch says so and cannot be used; an
// instance with no model connected says that too, because the model, its endpoint and its key come
// from the environment and not from here. A read of the settings that fails is an error with a retry,
// never a switch drawn "on" from defaults (audit SET leftovers).
import { useEffect, useState } from "react";
import { Button, Notice, Select, Spinner, Switch, t } from "@obop/ui";
import { readSettings, updateSettings, type Settings } from "../api.ts";
import { aiStatus, autonomyGet, clampLevel, type AiStatus, type Autonomy } from "./aiApi.ts";
import { aiStatusChanged } from "./AiEntry.tsx";
import { AutonomyStep } from "./AutonomyStep.tsx";
import { noticeText } from "./problems.tsx";

/** The `ai` key of the instance settings: the switch, the model, the level and the modules kept from it. */
type WithAi = Settings & { ai?: { enabled?: boolean; model?: string } };

type Loaded = {
  /** The call of `ai.status` and `ai.autonomy_get` both failed: this server has no AI. */
  available: boolean;
  status: AiStatus | null;
  /** The switch as the instance settings hold it. */
  switchOn: boolean;
  level: Autonomy;
};

export function AiSettings({
  token,
  notify,
  onSettings,
}: {
  token: string;
  notify: (text: string, tone?: "ok" | "error" | "info") => void;
  /** The settings as the server holds them after a change, for the page's copy. */
  onSettings: (s: Settings) => void;
}) {
  const [loaded, setLoaded] = useState<Loaded | "loading" | "failed">("loading");
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    setLoaded("loading");
    void Promise.all([aiStatus(token), autonomyGet(token), readSettings(token)]).then(
      ([status, auto, settings]) => {
        if (!live) return;
        // The settings are where the switch lives: a read that failed is not "on".
        if (settings.kind !== "ok") return setLoaded("failed");
        setLoaded({
          available: status.ok || auto.ok,
          status: status.ok ? status.value : null,
          switchOn: (settings.settings as WithAi).ai?.enabled !== false,
          level: clampLevel(auto.ok ? auto.value?.level : undefined),
        });
      },
    );
    return () => {
      live = false;
    };
  }, [token, attempt]);

  if (loaded === "loading") return <Spinner label={t("Loading")} />;
  if (loaded === "failed")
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
  if (!loaded.available)
    return <Notice tone="info" title={t("AI is not available on this server.")} />;
  const { status, switchOn, level } = loaded;
  /** Only this server's environment can have turned it off: the switch of the settings is on. */
  const envOff = status !== null && status.enabled === false && switchOn;
  const notSet = status !== null && status.enabled !== false && status.configured === false;
  const models = status?.models ?? [];

  const change = (patch: Partial<Loaded>) => setLoaded({ ...loaded, ...patch });

  async function toggle(on: boolean) {
    setBusy(true);
    // Only `ai.enabled` is written, into the `ai` key the server holds now: the level, the modules
    // kept from the model and every other setting stay as they are. A read that fails saves nothing.
    const r = await updateSettings(token, (fresh) => ({
      ai: { ...(fresh as WithAi).ai, enabled: on },
    }));
    if (r.kind === "ok") {
      onSettings(r.settings);
      aiStatusChanged();
      // What the server calls "enabled" is the switch and the environment together. The copy of the
      // status that this screen holds was read before the switch moved, so it is read again: a stale
      // "off" must not be taken for the environment's once the switch is on (and the switch, drawn
      // from the old reading, must not jump back).
      const fresh = await aiStatus(token);
      setLoaded((now) =>
        typeof now === "object"
          ? { ...now, switchOn: on, status: fresh.ok ? fresh.value : null }
          : now,
      );
    } else notify(t("The setting could not be saved. Try again."), "error");
    setBusy(false);
  }

  async function chooseModel(model: string) {
    setBusy(true);
    const r = await updateSettings(token, (fresh) => ({
      ai: { ...(fresh as WithAi).ai, model },
    }));
    setBusy(false);
    if (r.kind === "ok") {
      change({ status: status ? { ...status, model } : status });
      onSettings(r.settings);
      aiStatusChanged();
      notify(t("Saved."), "ok");
    } else notify(t("The setting could not be saved. Try again."), "error");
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
        onChange={(e) => void toggle(e.target.checked)}
      />
      {models.length > 1 && (
        <Select
          label={t("AI model")}
          value={status?.model ?? ""}
          disabled={busy || envOff}
          onChange={(e) => void chooseModel(e.target.value)}
        >
          {status?.model && !models.includes(status.model) && (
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
        key={String(level)}
        token={token}
        initial={level}
        onSettings={onSettings}
        onSaved={(n) => {
          change({ level: n });
          aiStatusChanged();
          notify(t("Saved."), "ok");
        }}
      />
    </div>
  );
}
