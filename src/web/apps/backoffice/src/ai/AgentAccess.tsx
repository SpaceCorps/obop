// The parts of Customize, AI agents about who and what (D124): who may use AI, how much each app
// lets an agent do, how much agents from outside may do, and what no agent can do. Every choice is
// saved by itself with `ai.configure`, and the server decides every call; this screen only says
// and sets. An app can only restrict: the server combines it with the level of the agent that asks.
import { useEffect, useState } from "react";
import { Checkbox, Notice, Segmented, Select, t } from "@obop/ui";
import { useAccess, useAccessData } from "../AccessPicker.tsx";
import { prefixOf, type Ladder } from "../access.ts";
import { groupWord, humanise, levelWord, otherLabel } from "../accessText.ts";
import type { ModuleMeta } from "../api.ts";
import type { App } from "../Chrome.tsx";
import { appTitle } from "../labels.ts";
import { modelName } from "./model.ts";
import { aiReach, type AiChange, type AiReach, type AiStatus, type Kinds } from "./aiApi.ts";
import { stops } from "./words.ts";

type Save = (change: AiChange) => Promise<boolean>;

/** The word of one group under its app: the rung it makes, else its role. */
function groupLabel(ladder: Ladder, group: string): string {
  if (group === ladder.base) return levelWord(ladder, "user");
  return prefixOf(group) === ladder.id ? groupWord(group) : otherLabel(group);
}

/** The permission groups as boxes, the groups of an app together. */
export function GroupBoxes({
  token,
  apps,
  held,
  busy,
  onChange,
}: {
  token: string;
  apps: App[];
  held: string[];
  busy: boolean;
  onChange: (groups: string[]) => void;
}) {
  const data = useAccessData(token);
  const access = useAccess(data, apps, held);
  const ticked = new Set(held);
  const box = (group: string, label: string) => (
    <Checkbox
      key={group}
      label={label}
      hint={<code>{group}</code>}
      checked={ticked.has(group)}
      disabled={busy}
      onChange={(e) => {
        const next = new Set(ticked);
        if (e.target.checked) next.add(group);
        else next.delete(group);
        onChange([...next].sort());
      }}
    />
  );
  return (
    <>
      {data.failed && (
        <Notice tone="danger" title={t("Could not load the apps.")}>
          {held.join(", ")}
        </Notice>
      )}
      <div className="ai-groups">
        {access.ladders.map((l) => (
          <fieldset key={l.id}>
            <legend>{l.name}</legend>
            {l.groups.map((g) => box(g, groupLabel(l, g)))}
          </fieldset>
        ))}
        {access.other.length > 0 && (
          <fieldset>
            <legend>{t("Other")}</legend>
            {access.other.map((g) =>
              box(
                g,
                access.stale.has(g)
                  ? t("No longer installed: {group}", { group: g })
                  : otherLabel(g),
              ),
            )}
          </fieldset>
        )}
      </div>
    </>
  );
}

/** "Who can use AI": everyone, or those who hold one of the ticked groups (and administrators). */
export function WhoCanUse({
  token,
  apps,
  stored,
  busy,
  save,
}: {
  token: string;
  apps: App[];
  /** `null`: everyone. A list: only those who hold one of them. */
  stored: string[] | null;
  busy: boolean;
  save: Save;
}) {
  // "Only selected groups" was chosen and no group ticked yet: nothing is saved until one is, or
  // the choice alone would shut everyone but the administrators out.
  const [choosing, setChoosing] = useState(false);
  const only = stored !== null || choosing;
  return (
    <section className="ai-section">
      <h3>{t("Who can use AI")}</h3>
      <p className="hint">
        {t(
          "This covers the assistant, and the agent tokens and connected AI apps of each person. Administrators can always use AI.",
        )}
      </p>
      <Segmented
        label={t("Who can use AI")}
        options={[
          { value: "everyone", label: t("Everyone") },
          { value: "only", label: t("Only selected groups") },
        ]}
        value={only ? "only" : "everyone"}
        onChange={(v) => {
          if (busy) return;
          setChoosing(v === "only");
          if (v === "everyone" && stored !== null) void save({ allowed_groups: null });
        }}
      />
      {only && (
        <>
          {stored === null && (
            <p className="hint" role="status">
              {t("Tick a group to save. Until then everyone can still use AI.")}
            </p>
          )}
          {stored?.length === 0 && (
            <Notice tone="warning" title={t("Only administrators can use AI now.")} />
          )}
          <GroupBoxes
            token={token}
            apps={apps}
            held={stored ?? []}
            busy={busy}
            onChange={(next) => {
              setChoosing(true);
              void save({ allowed_groups: next });
            }}
          />
        </>
      )}
    </section>
  );
}

function kindsText(k: Kinds): string {
  return [k.read && t("reads"), k.edit && t("edits records"), k.act && t("runs actions")]
    .filter(Boolean)
    .join(", ");
}

/** The option that stands for a stored level of an app. "Full" (3) limits nothing. */
const limit = (level: number | undefined) =>
  level === undefined || level === 3 ? "" : String(level);

/** "Apps": each app as the agent's own level has it, or held tighter, or closed to every agent. */
export function AgentApps({
  token,
  apps,
  modules,
  status,
  busy,
  save,
}: {
  token: string;
  apps: App[];
  modules: ModuleMeta[];
  status: AiStatus;
  busy: boolean;
  save: Save;
}) {
  const [reach, setReach] = useState<AiReach["apps"] | "loading" | "failed">("loading");
  useEffect(() => {
    let live = true;
    void aiReach(token).then((r) => {
      if (live) setReach(r.ok && Array.isArray(r.value?.apps) ? r.value.apps : "failed");
    });
    return () => {
      live = false;
    };
  }, [token]);

  const off = status.disabled_modules ?? [];
  const on = status.enabled_models ?? [];
  const byApp = status.module_models ?? {};
  /** Every model ticked is "any model", which also holds for one switched on later. */
  const setModel = (id: string, model: string, allowed: boolean) => {
    const now = byApp[id] ?? on;
    const list = allowed ? [...now, model] : now.filter((m) => m !== model);
    const next = { ...byApp };
    delete next[id];
    if (!on.every((m) => list.includes(m))) next[id] = list;
    void save({ module_models: next });
  };
  const levels = status.module_levels ?? {};
  const name = (id: string) => {
    const launcher = apps.find((a) => a.id === id);
    if (launcher) return launcher.name;
    const module = modules.find((m) => m.id === id);
    // A part of the server with no app of its own has an identifier and no title.
    return module ? appTitle(module) : humanise(id);
  };
  const set = (id: string, to: string) => {
    const nextOff = off.filter((x) => x !== id);
    if (to === "off") nextOff.push(id);
    const next = { ...levels };
    delete next[id];
    if (to !== "" && to !== "off") next[id] = Number(to);
    void save({ disabled_modules: nextOff, module_levels: next });
  };

  return (
    <section className="ai-section">
      <h3>{t("What agents can do in each app")}</h3>
      <p className="hint">
        {t(
          "An app can be held tighter than an agent's own level, never looser. This holds for the built-in assistant and for agents you connect, each on top of its level above. A level holds the commands of its app; an action of another app can still change records here.",
        )}
      </p>
      {reach === "loading" && (
        <p className="hint" role="status">
          {t("Loading…")}
        </p>
      )}
      {reach === "failed" && <Notice tone="danger" title={t("Could not load the apps.")} />}
      {Array.isArray(reach) && (
        <ul className="ai-apps">
          {[...reach]
            .sort((a, b) => name(a.id).localeCompare(name(b.id)))
            .map((row) => {
              const mine = kindsText(row.assistant);
              const theirs = kindsText(row.agents);
              return (
                <li key={row.id}>
                  <div>
                    <strong>{name(row.id)}</strong>
                    <span className="hint">
                      {t("Agents you connect: {list}", { list: theirs })}
                    </span>
                    {mine !== theirs && (
                      <span className="hint">
                        {mine
                          ? t("Built-in assistant: {list}", { list: mine })
                          : t("Never open to the built-in assistant")}
                      </span>
                    )}
                  </div>
                  {on.length > 1 && !off.includes(row.id) && (
                    <details className="ai-app-models">
                      <summary>
                        {byApp[row.id]
                          ? t("Models: {list}", {
                              list: byApp[row.id]!.map(modelName).join(", ") || t("none"),
                            })
                          : t("Models: any")}
                      </summary>
                      <div>
                        {on.map((m) => (
                          <Checkbox
                            key={m}
                            label={modelName(m)}
                            checked={(byApp[row.id] ?? on).includes(m)}
                            disabled={busy}
                            onChange={(e) => setModel(row.id, m, e.target.checked)}
                          />
                        ))}
                      </div>
                    </details>
                  )}
                  <Select
                    label={t("Access to {app}", { app: name(row.id) })}
                    prefixLabel={false}
                    value={off.includes(row.id) ? "off" : limit(levels[row.id])}
                    disabled={busy}
                    onChange={(e) => set(row.id, e.target.value)}
                  >
                    <option value="">{t("No extra limit")}</option>
                    {stops()
                      .slice(0, 3)
                      .map((s) => (
                        <option key={s.level} value={String(s.level)}>
                          {s.label}
                        </option>
                      ))}
                    <option value="off">{t("Off")}</option>
                  </Select>
                </li>
              );
            })}
        </ul>
      )}
    </section>
  );
}

/** "Agents you connect": what a token or a connected AI app may do at most. */
export function ExternalAgents({
  status,
  busy,
  save,
}: {
  status: AiStatus;
  busy: boolean;
  save: Save;
}) {
  const stored = status.external_level;
  const value = stored === "off" ? "off" : typeof stored === "number" ? String(stored) : "token";
  return (
    <section className="ai-section">
      <h3>{t("Agents you connect")}</h3>
      <p className="hint">
        {t(
          "Agent tokens and connected AI apps, such as Claude over MCP. They never get more than the person who made them.",
        )}
      </p>
      <Select
        label={t("Most they can do")}
        value={value}
        disabled={busy}
        onChange={(e) => {
          const v = e.target.value;
          void save({ external_level: v === "token" || v === "off" ? v : Number(v) });
        }}
      >
        <option value="token">{t("As each token allows")}</option>
        <option value="off">{t("Off")}</option>
        {stops().map((s) => (
          <option key={s.level} value={String(s.level)}>
            {s.label}
          </option>
        ))}
      </Select>
      <p className="hint">
        {value === "token"
          ? t(
              "A token applies its changes at once, unless a command always needs approval. It reaches what its groups name, so give it only what it needs.",
            )
          : value === "off"
            ? t("Every call of a token or a connected AI app is refused.")
            : stops()[Number(value)]?.sentence}
      </p>
    </section>
  );
}

/** What holds whatever is set above. */
export function NeverList() {
  return (
    <section className="ai-section">
      <h3>{t("What agents can never do")}</h3>
      <ul className="ai-never">
        <li>{t("Approve or reject a proposal.")}</li>
        <li>{t("Read the assistant's chats or change these settings.")}</li>
        <li>{t("Do more than the person they work for may do.")}</li>
        <li>
          {t(
            "The built-in assistant also never touches users, keys and tokens, devices, sign-in providers, the security log, connections, billing, HR, payroll or credit scoring, and never uses administrator or approval commands.",
          )}
        </li>
      </ul>
    </section>
  );
}
