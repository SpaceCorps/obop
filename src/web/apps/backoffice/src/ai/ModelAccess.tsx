// Customize, AI agents: the service the instance asks (`ai.connect`), the models it names, which of
// them are on and who may use each. The key goes to the server once and is never shown again.
// Which models may work with an app is set with the app (AgentAccess.tsx).
import { useState, type FormEvent } from "react";
import { Button, Checkbox, Input, Notice, Select, Switch, t } from "@obop/ui";
import type { App } from "../Chrome.tsx";
import { GroupBoxes } from "./AgentAccess.tsx";
import {
  aiConnect,
  aiDisconnect,
  aiRefreshModels,
  type AiChange,
  type AiProvider,
  type AiReply,
  type AiStatus,
} from "./aiApi.ts";
import { modelMaker, modelName } from "./model.ts";

/** The most models listed before there is a box to search them. */
const FEW = 8;

type Notify = (text: string, tone?: "ok" | "error" | "info") => void;

export function AiService({
  token,
  provider: primary,
  onStatus,
  notify,
}: {
  token: string;
  provider?: AiProvider;
  onStatus: (s: AiStatus) => void;
  notify: Notify;
}) {
  const proxies = primary?.proxies ?? [];
  const [selected, select] = useState("");
  const [name, setName] = useState("");
  const adding = selected === "+";
  const provider = selected ? proxies.find((p) => p.name === selected) : primary;
  const connected = provider?.source === "screen";
  const proxy = adding ? name.trim() : selected || undefined;
  const list = provider?.available?.length ? provider.available : (provider?.catalogue ?? []);
  const [url, setUrl] = useState(connected ? (provider.base_url ?? "") : "");
  const [key, setKey] = useState("");
  const [eu, setEu] = useState(connected && provider.in_eu === true);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  function change(id: string, next = primary) {
    const p = id ? next?.proxies?.find((item) => item.name === id) : next;
    select(id);
    setProblem(null);
    setKey("");
    setName("");
    setUrl(p?.source === "screen" ? (p.base_url ?? "") : "");
    setEu(p?.source === "screen" && p.in_eu === true);
  }
  async function run(call: Promise<AiReply<AiStatus>>, said: string) {
    setBusy(true);
    setProblem(null);
    const r = await call;
    setBusy(false);
    if (!r.ok) {
      setProblem(r.error);
      return;
    }
    const next = r.value.provider ?? undefined;
    change(next?.proxies?.find((p) => p.name === proxy)?.name ?? "", next);
    onStatus(r.value);
    notify(said, "ok");
  }

  const submit = (e: FormEvent) => {
    e.preventDefault();
    void run(
      aiConnect(token, { proxy, base_url: url, api_key: key || undefined, in_eu: eu }),
      t("Connected."),
    );
  };

  return (
    <section className="ai-section">
      <h3>{t("Model service")}</h3>
      <div className="ai-proxy-bar">
        {(adding || proxies.length > 0) && (
          <Select
            label={t("Connection")}
            value={selected}
            disabled={busy}
            onChange={(e) => change(e.target.value)}
          >
            <option value="">{t("Primary service")}</option>
            {proxies.map((p) => (
              <option key={p.name} value={p.name}>
                {p.name}
              </option>
            ))}
            {adding && <option value="+">{t("New proxy")}</option>}
          </Select>
        )}
        <Button type="button" disabled={busy || adding} onClick={() => change("+")}>
          {t("Add proxy")}
        </Button>
      </div>
      {!adding && (
        <p className="hint">
          {connected
            ? provider.base_url
            : provider?.source === "environment"
              ? t("This instance asks the service set where it runs: {url}", {
                  url: provider.base_url ?? "",
                })
              : t("No service is connected yet.")}
        </p>
      )}
      {list.length > 0 && (
        <details className="ai-catalogue" key={selected}>
          <summary>{t("All models ({count})", { count: String(list.length) })}</summary>
          <ul>
            {list.map((id) => (
              <li key={id}>
                <code>{id}</code>
              </li>
            ))}
          </ul>
        </details>
      )}
      <form className="ai-connect" onSubmit={submit}>
        {adding && (
          <Input
            label={t("Proxy name")}
            required
            placeholder="studio"
            maxLength={32}
            pattern="[a-z][a-z0-9\-]{0,31}"
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
        )}
        <Input
          label={t("Address")}
          type="url"
          disabled={busy || !!(connected && selected)}
          required
          placeholder="https://llm.example.com"
          hint={t("A service that speaks the Anthropic Messages API, such as a LiteLLM proxy.")}
          value={url}
          onChange={(e) => setUrl(e.target.value)}
        />
        <Input
          label={t("API key")}
          type="password"
          autoComplete="off"
          disabled={busy}
          required={!connected}
          hint={
            connected
              ? t("Leave empty to keep the stored key. It is never shown.")
              : t("It is stored encrypted and never shown.")
          }
          value={key}
          onChange={(e) => setKey(e.target.value)}
        />
        <Checkbox
          label={t("This service keeps the data in the EU")}
          checked={eu}
          disabled={busy}
          onChange={(e) => setEu(e.target.checked)}
        />
        {problem !== null && (
          <Notice
            tone="danger"
            title={problem || t("The setting could not be saved. Try again.")}
          />
        )}
        <div className="ai-actions">
          <Button
            type="submit"
            variant="primary"
            disabled={busy || (adding && proxies.some((p) => p.name === proxy))}
          >
            {connected ? t("Save and fetch models") : t("Connect")}
          </Button>
          {provider && provider.source !== "none" && (
            <Button
              type="button"
              variant="ghost"
              disabled={busy}
              onClick={() =>
                void run(aiRefreshModels(token, proxy), t("The model list is up to date."))
              }
            >
              {t("Fetch models")}
            </Button>
          )}
          {connected && (
            <Button
              type="button"
              variant="ghost"
              disabled={busy}
              onClick={() => void run(aiDisconnect(token, proxy), t("Disconnected."))}
            >
              {t("Disconnect")}
            </Button>
          )}
        </div>
      </form>
    </section>
  );
}

export function ModelAccess({
  token,
  apps,
  status,
  busy,
  save,
}: {
  token: string;
  apps: App[];
  status: AiStatus;
  busy: boolean;
  save: (change: AiChange) => Promise<boolean>;
}) {
  const [query, setQuery] = useState("");
  const on = status.enabled_models ?? [];
  const byModel = status.model_groups ?? {};
  const named = [
    ...(status.provider?.catalogue ?? []),
    ...(status.provider?.proxies ?? []).flatMap((p) =>
      (p.catalogue ?? []).map((id) => p.name + "#" + id),
    ),
  ];
  const all = [...new Set([...on, ...named])].sort(
    (a, b) =>
      (modelMaker(a) ?? "~").localeCompare(modelMaker(b) ?? "~") ||
      modelName(a).localeCompare(modelName(b), undefined, { numeric: true }),
  );
  if (all.length === 0) return null;
  const words = query.trim().toLowerCase();
  const shown = words
    ? all.filter((m) => `${m} ${modelName(m)} ${modelMaker(m) ?? ""}`.toLowerCase().includes(words))
    : all;

  const toggle = (model: string, enabled: boolean) =>
    void save({ enabled_models: enabled ? [...on, model] : on.filter((m) => m !== model) });
  /** `null`: everyone who may use AI. */
  const who = (model: string, groups: string[] | null) => {
    const next = { ...byModel };
    delete next[model];
    if (groups) next[model] = groups;
    void save({ model_groups: next });
  };

  return (
    <section className="ai-section">
      <h3>{t("Models")}</h3>
      <p className="hint">
        {t("{on} of {all} models are on. People choose among them in the assistant.", {
          on: String(on.length),
          all: String(all.length),
        })}
      </p>
      {all.length > FEW && (
        <Input
          label={t("Search models")}
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
      )}
      <ul className="ai-models">
        {shown.map((id) => {
          const enabled = on.includes(id);
          const groups = byModel[id];
          return (
            <li key={id}>
              <div className="ai-model-row">
                <Switch
                  label={modelName(id)}
                  checked={enabled}
                  disabled={busy}
                  onChange={(e) => toggle(id, e.target.checked)}
                />
                <code className="hint">{id}</code>
              </div>
              {enabled && (
                <details>
                  <summary>
                    {!groups
                      ? t("Who can use it: everyone")
                      : groups.length === 0
                        ? t("Who can use it: administrators only")
                        : t("Who can use it: {list}", { list: groups.join(", ") })}
                  </summary>
                  <div>
                    <Checkbox
                      label={t("Everyone who may use AI")}
                      checked={!groups}
                      disabled={busy}
                      onChange={(e) => who(id, e.target.checked ? null : [])}
                    />
                    {groups && (
                      <GroupBoxes
                        token={token}
                        apps={apps}
                        held={groups}
                        busy={busy}
                        onChange={(next) => who(id, next)}
                      />
                    )}
                  </div>
                </details>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
