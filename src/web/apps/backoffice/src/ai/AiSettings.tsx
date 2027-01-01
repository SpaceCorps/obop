// Customize, AI agents: switch the assistant on or off for everyone, choose the model when the
// instance offers several, and set how much it does (D110, spec section 4); and who may use AI,
// how much each app and agents from outside may do (D124, AgentAccess.tsx). Everything is kept in a
// row of its own (D118) and read with `ai.status`; `ai.configure` changes it, `ai.autonomy_set` the
// level. Reached from the set-up card's step "Choose how much the agent does".
//
// The model service, its models and who may use which are in ModelAccess.tsx. What the server says
// is shown as it is: an assistant that the instance's environment turns off (`OBOP_AI=off`) is not
// switched on by this screen, so the switch says so and cannot be used. A status that cannot be read is an error with a retry,
// never a switch drawn "on" from defaults (audit SET leftovers).
import { useEffect, useState } from "react";
import { Button, Notice, Select, Spinner, Switch, t } from "@obop/ui";
import type { ModuleMeta } from "../api.ts";
import type { App } from "../Chrome.tsx";
import { ModelRecommendation } from "./ModelRecommendation.tsx";
import { AgentApps, ExternalAgents, NeverList, WhoCanUse } from "./AgentAccess.tsx";
import { aiConfigure, aiReach, aiStatus, type AiChange, type AiStatus } from "./aiApi.ts";
import { aiStatusChanged } from "./AiEntry.tsx";
import { AutonomyStep } from "./AutonomyStep.tsx";
import { AiService, ModelAccess } from "./ModelAccess.tsx";
import { modelName } from "./model.ts";
import { noticeText } from "./problems.tsx";

export function AiSettings({
  token,
  apps,
  modules,
  notify,
}: {
  token: string;
  /** The launcher apps and every module, for the names and groups of apps. */
  apps: App[];
  modules: ModuleMeta[];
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
  async function save(change: AiChange): Promise<boolean> {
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

  /** One change of who and what, said when it is kept. */
  const keep = (change: AiChange) =>
    save(change).then((ok) => {
      if (ok) notify(t("Saved."), "ok");
      return ok;
    });

  /**
   * The repair of a setting that cannot be read: administrators only, no agent from outside, and
   * every app closed. What could be read of the closed apps and of the levels stays, so the button
   * opens nothing that was closed.
   */
  async function startStrict(now: AiStatus) {
    setBusy(true);
    const reach = await aiReach(token);
    setBusy(false);
    if (!reach.ok) {
      notify(t("The setting could not be saved. Try again."), "error");
      return;
    }
    const every = new Set(now.disabled_modules);
    for (const app of reach.value.apps) if (app.id) every.add(app.id);
    await keep({
      allowed_groups: [],
      enabled_models: null,
      model_groups: null,
      module_models: null,
      transcription: null,
      module_levels: now.module_levels ?? null,
      disabled_modules: [...every].sort(),
      external_level: "off",
    });
  }

  return (
    <div className="ai-settings">
      <h2>{t("AI agents")}</h2>
      <p className="hint">
        {t("Who may use AI on this instance, and what agents may do with your data.")}
      </p>
      {status.settings_error && (
        <Notice
          tone="danger"
          title={t("A stored AI setting cannot be read, so no agent can do anything.")}
          action={
            <Button variant="ghost" disabled={busy} onClick={() => void startStrict(status)}>
              {t("Start again with the strictest settings")}
            </Button>
          }
        >
          {t(
            "It lets only administrators use AI, closes every app to agents and switches off the agents you connect. You then open again what you need.",
          )}
        </Notice>
      )}
      <h3>{t("Built-in assistant")}</h3>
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
          {t("Connect a model service below and switch a model on.")}
        </Notice>
      )}
      <Switch
        label={t("Turn the AI assistant on")}
        checked={envOff ? false : switchOn}
        disabled={busy || envOff}
        onChange={(e) => void save({ enabled: e.target.checked })}
      />
      <AiService
        key={status.provider?.base_url ?? ""}
        token={token}
        provider={status.provider ?? undefined}
        onStatus={(s) => {
          setStatus(s);
          aiStatusChanged();
        }}
        notify={notify}
      />
      {models.length > 1 && (
        <Select
          label={t("AI model")}
          value={status.model ?? ""}
          disabled={busy || envOff}
          onChange={(e) => void keep({ model: e.target.value })}
        >
          {status.model && !models.includes(status.model) && (
            <option value={status.model}>{status.model}</option>
          )}
          {models.map((m) => (
            <option key={m} value={m}>
              {modelName(m)}
            </option>
          ))}
        </Select>
      )}
      {status.transcription && (
        <>
          <h3>{t("Live transcription")}</h3>
          <p className="hint">
            {status.transcription_models?.length
              ? t(
                  "Choose a model for each use. Audio streams to the transcription service only when someone starts listening.",
                )
              : t("An operator can connect a transcription service to enable live models.")}
          </p>
          {(["assistant", "meeting", "voice_chat"] as const).map((use) => (
            <Select
              key={use}
              label={
                use === "assistant"
                  ? t("Assistant dictation")
                  : use === "meeting"
                    ? t("Meetings")
                    : t("Voice chats")
              }
              value={status.transcription?.[use] ?? "off"}
              disabled={busy || envOff}
              onChange={(e) =>
                void keep({ transcription: { ...status.transcription, [use]: e.target.value } })
              }
            >
              <option value="off">{t("Off")}</option>
              {use === "assistant" && (
                <option value="browser">{t("Browser speech recognition")}</option>
              )}
              {status.transcription_models?.map((id) => (
                <option key={id} value={id}>
                  {id.replace("#", " · ")}
                </option>
              ))}
            </Select>
          ))}
          <Button
            variant="ghost"
            disabled={busy}
            onClick={() => void keep({ transcription: null })}
          >
            {t("Use server defaults")}
          </Button>
        </>
      )}
      <ModelAccess token={token} apps={apps} status={status} busy={busy} save={keep} />
      <ModelRecommendation status={status} />
      {status?.model_note && <Notice tone="info">{noticeText(status.model_note)}</Notice>}
      <h4>{t("How much should the assistant do for you?")}</h4>
      <p className="hint">
        {t(
          "This level holds the built-in assistant only. Agents you connect are set separately below.",
        )}
      </p>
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
      <WhoCanUse
        token={token}
        apps={apps}
        stored={status.allowed_groups ?? null}
        busy={busy}
        save={keep}
      />
      <ExternalAgents status={status} busy={busy} save={keep} />
      <AgentApps
        token={token}
        apps={apps}
        modules={modules}
        status={status}
        busy={busy}
        save={keep}
      />
      <NeverList />
    </div>
  );
}
