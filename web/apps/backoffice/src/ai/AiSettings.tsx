// Customize, AI: switch the assistant on or off for everyone and set how much it does (D110, spec
// section 4: setting `ai.enabled`, `ai.autonomy_get|autonomy_set`). Reached from the set-up card's
// step "Choose how much the agent does".
import { useEffect, useState } from "react";
import { Notice, Spinner, Switch, t } from "@obop/ui";
import { loadSettings, updateSettings, type Settings } from "../api.ts";
import { aiStatus, autonomyGet, clampLevel, type Autonomy } from "./aiApi.ts";
import { aiStatusChanged } from "./AiEntry.tsx";
import { AutonomyStep } from "./AutonomyStep.tsx";

/** The `ai` key of the instance settings: the switch, the level and the modules kept from the model. */
type WithAi = Settings & { ai?: { enabled?: boolean } };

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
  const [ready, setReady] = useState(false);
  const [available, setAvailable] = useState(true);
  const [enabled, setEnabled] = useState(true);
  const [level, setLevel] = useState<Autonomy>(2);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let live = true;
    void Promise.all([aiStatus(token), autonomyGet(token), loadSettings(token)]).then(
      ([status, auto, settings]) => {
        if (!live) return;
        setAvailable(status.ok || auto.ok);
        setEnabled((settings as WithAi).ai?.enabled !== false);
        setLevel(clampLevel(auto.ok ? auto.value?.level : undefined));
        setReady(true);
      },
    );
    return () => {
      live = false;
    };
  }, [token]);

  async function toggle(on: boolean) {
    setBusy(true);
    // Only `ai.enabled` is written, into the `ai` key the server holds now: the level, the modules
    // kept from the model and every other setting stay as they are. A read that fails saves nothing.
    const r = await updateSettings(token, (fresh) => ({
      ai: { ...(fresh as WithAi).ai, enabled: on },
    }));
    setBusy(false);
    if (r.kind === "ok") {
      setEnabled(on);
      onSettings(r.settings);
      aiStatusChanged();
    } else notify(t("The setting could not be saved. Try again."), "error");
  }

  if (!ready) return <Spinner label={t("Loading")} />;
  if (!available) return <Notice tone="info" title={t("AI is not available on this server.")} />;
  return (
    <div className="ai-settings">
      <h2>{t("AI assistant")}</h2>
      <p className="hint">
        {t(
          "The assistant works through the same commands as you, with your permissions. Changes it proposes wait for your approval.",
        )}
      </p>
      <Switch
        label={t("Turn the AI assistant on")}
        checked={enabled}
        disabled={busy}
        onChange={(e) => void toggle(e.target.checked)}
      />
      <h3>{t("How much should your agents do for you?")}</h3>
      <AutonomyStep
        key={String(ready)}
        token={token}
        initial={level}
        onSettings={onSettings}
        onSaved={(n) => {
          setLevel(n);
          aiStatusChanged();
          notify(t("Saved."), "ok");
        }}
      />
    </div>
  );
}
