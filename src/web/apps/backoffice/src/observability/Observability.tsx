import { useEffect, useState } from "react";
import { Button, Dialog, Input, Notice, Select, Skeleton, Switch, t } from "@obop/ui";
import { useData, useRows } from "../data.tsx";
import { call, type Row } from "../api.ts";
import { serverMessage } from "../serverMessage.ts";
import { Editor } from "./Editor.tsx";
import { Connect } from "./Connect.tsx";
import { Visual } from "./Visual.tsx";
import {
  move,
  points,
  number,
  template,
  tile,
  widgets,
  type Widget,
  type Source,
  type Board,
  type Report,
  type Log,
} from "./model.ts";
import "./observability.css";

const overview = template(false);
const web = template(true);
function useReport<T>(op: string, request: object, live: boolean, version: number) {
  const { token, mutations } = useData();
  const key = JSON.stringify(request);
  const [data, set] = useState<{ key: string; result?: T; failure?: string }>();
  useEffect(() => {
    let active = true;
    let timer: number | undefined;
    async function load() {
      try {
        const r = await call(token, "observation." + op, { request: JSON.parse(key) as unknown });
        if (!active) return;
        if (r.kind === "ok") set({ key, result: (r.value as { result: T }).result });
        else
          set({ key, failure: r.kind === "error" ? serverMessage(r.message) : t("Access denied") });
      } catch (e) {
        if (active) set({ key, failure: String(e) });
      }
      if (active && live) timer = window.setTimeout(() => void load(), 5000);
    }
    void load();
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [key, token, op, live, version, mutations]);
  return data?.key === key ? data : undefined;
}

function Logs({
  source,
  hours,
  version,
  live,
  sources,
}: {
  source: string;
  hours: number;
  version: number;
  live: boolean;
  sources: Source[];
}) {
  const [search, find] = useState("");
  const [term, filter] = useState("");
  const [level, choose] = useState("");
  useEffect(() => {
    const timer = window.setTimeout(() => filter(search), 300);
    return () => window.clearTimeout(timer);
  }, [search]);
  const response = useReport<{ logs: Log[] }>(
    "logs",
    { source, hours, search: term, level },
    live,
    version,
  );
  return (
    <article className="wcard">
      <div className="obs-row obs-search">
        <Input label={t("Search logs")} value={search} onChange={(e) => find(e.target.value)} />
        <Select label={t("Severity")} value={level} onChange={(e) => choose(e.target.value)}>
          <option value="">{t("All levels")}</option>
          {["trace", "debug", "info", "warn", "error", "fatal"].map((x) => (
            <option key={x}>{x}</option>
          ))}
        </Select>
      </div>
      <p className="hint">{t("Latest 200 matches · newest first")}</p>
      {response?.failure ? (
        <Notice tone="danger">{response.failure}</Notice>
      ) : !response?.result ? (
        <Skeleton rows={3} cols={3} />
      ) : !response.result.logs.length ? (
        <p>{t("No matching logs")}</p>
      ) : (
        response.result.logs.map(({ source: id, point: p }, i) => (
          <div className="obs-log" key={p.at + "-" + i}>
            <time>{new Date(p.at).toLocaleString()}</time>
            <strong data-level={p.level}>{p.level}</strong>
            <span>
              {sources.find((s) => s.id === id)?.title} / {p.name}
            </span>
            <div>
              {p.message}
              <div className="hint">
                {Object.entries(p.tags)
                  .map(([k, v]) => k + "=" + v)
                  .join(" · ")}
              </div>
            </div>
          </div>
        ))
      )}
    </article>
  );
}

export function Observability() {
  const d = useData();
  const sourceRows = useRows("observation_source");
  const boardRows = useRows("observation_board");
  const sources = sourceRows.rows as Source[];
  const boards = boardRows.rows as Board[];
  const manager = d.models.get("observation_source")?.model.can_create;
  const [tab, go] = useState("overview");
  const [id, select] = useState("portfolio");
  const [source, scope] = useState("");
  const [hours, range] = useState(24);
  const [live, watch] = useState(false);
  const [version, refresh] = useState(0);
  const [modal, open] = useState("");
  const [title, name] = useState("");
  const [members, share] = useState("");
  const [editing, edit] = useState(-1);
  const [busy, working] = useState(false);
  const [drag, grab] = useState(-1);
  const [layout, arrange] = useState(false);
  const board = boards.find((b) => b.id === id);
  const saved = board ? widgets(board.widgets) : id === "website" ? web : overview;
  const list = saved ?? [];
  const visible = list.map((w) => {
    const g = w.query.group;
    const group =
      (g === "minute" || g === "hour") && hours > 480
        ? "day"
        : g === "minute" && hours > 8
          ? "hour"
          : g;
    return g === group ? w : { ...w, query: { ...w.query, group } };
  });
  const tracking = tab === "logs";
  const result = useReport<Report>(
    "query",
    { hours, source, queries: tracking ? [] : visible.map((w) => w.query) },
    false,
    version,
  );
  const report = result?.result;
  const reload = () => refresh((n) => n + 1);
  useEffect(() => {
    if (!live || tracking) return;
    const timer = window.setInterval(reload, 10000);
    return () => window.clearInterval(timer);
  }, [live, tracking]);
  const close = () => open("");
  async function persist(
    items: Widget[],
    details?: { title: string; members: string },
    create = false,
  ) {
    if (busy) return false;
    working(true);
    try {
      const patch = { widgets: items, ...details };
      const r =
        board && !create
          ? await d.run("observation_board.update", { id: board.id, ...patch })
          : await d.run("observation_board.create", {
              title: id === "website" ? t("Website") : t("Portfolio"),
              ...patch,
            });
      if (r.kind !== "ok") {
        d.notify(r.kind === "error" ? serverMessage(r.message) : t("Sent for approval."), "error");
        return false;
      }
      if (!board || create) select((r.value as Row).id);
      d.notify(t("Dashboard saved"));
      return true;
    } catch (e) {
      d.notify(String(e), "error");
      return false;
    } finally {
      working(false);
    }
  }
  const modify = (index: number) => {
    edit(index);
    open("tile");
  };
  const copy = (fresh: boolean) => {
    name(fresh ? "" : (board?.title ?? ""));
    share(fresh ? "" : (board?.members ?? ""));
    open(fresh ? "copy" : "details");
  };
  const remove = async (i: number) => {
    if (await d.confirm(t("Remove this tile?"), t("Remove")))
      await persist(list.filter((_, idx) => idx !== i));
  };
  const fail = sourceRows.error || boardRows.error || (!tracking && result?.failure);
  return (
    <section className="main panel obs" aria-label={t("Observability")}>
      <div className="controlpanel">
        <div className="cp-top">
          <div className="crumbs">
            <strong>{t("Observability")}</strong>
          </div>
          <Button variant={tracking ? undefined : "primary"} onClick={() => go("overview")}>
            {t("Dashboards")}
          </Button>
          <Button variant={tracking ? "primary" : undefined} onClick={() => go("logs")}>
            {t("Logs")}
          </Button>
          {manager && <Button onClick={() => open("connect")}>{t("Connect a source")}</Button>}
        </div>
      </div>
      <div className="content pad">
        <div className="obs-page">
          {fail && <Notice tone="danger">{String(fail)}</Notice>}
          {!sourceRows.loaded || !boardRows.loaded ? (
            <Skeleton rows={4} cols={3} />
          ) : !sources.length ? (
            <article className="wcard obs-welcome">
              <h1>{t("See how your projects are used")}</h1>
              <p>
                {t("Connect a website or server to discover incoming metrics, events and logs.")}
              </p>
              {manager ? (
                <Button variant="primary" onClick={() => open("connect")}>
                  {t("Add your first source")}
                </Button>
              ) : (
                <p>{t("Ask a manager to connect a source.")}</p>
              )}
            </article>
          ) : (
            <>
              <div className="obs-row obs-controls">
                {!tracking && (
                  <Select
                    label={t("Dashboard")}
                    value={id}
                    onChange={(e) => select(e.target.value)}
                  >
                    <option value="portfolio">{t("Portfolio · template")}</option>
                    <option value="website">{t("Website · template")}</option>
                    {boards.map((b) => (
                      <option key={b.id} value={b.id}>
                        {b.title}
                      </option>
                    ))}
                  </Select>
                )}
                <Select label={t("Project")} value={source} onChange={(e) => scope(e.target.value)}>
                  <option value="">{t("All sources")}</option>
                  {sources.map((s) => (
                    <option key={s.id} value={s.id}>
                      {s.title}
                    </option>
                  ))}
                </Select>
                <Select
                  label={t("Period")}
                  value={hours}
                  onChange={(e) => range(Number(e.target.value))}
                >
                  {[1, 24, 168, 720, 2160].map((n) => (
                    <option key={n} value={n}>
                      {n <= 24 ? n + " h" : n / 24 + " d"}
                    </option>
                  ))}
                </Select>
                <Switch
                  label={t("Live")}
                  checked={live}
                  onChange={(e) => watch(e.target.checked)}
                />
                <Button onClick={reload}>{t("Refresh")}</Button>
              </div>
              {tracking ? (
                <Logs {...{ source, hours, version, live, sources }} />
              ) : (
                <>
                  <div className="obs-row">
                    <h2>{board?.title ?? (id === "website" ? t("Website") : t("Portfolio"))}</h2>
                    <Button onClick={() => copy(true)}>{t("New dashboard")}</Button>
                    <Button onClick={() => arrange(!layout)}>
                      {layout ? t("Done") : t("Edit dashboard")}
                    </Button>
                    {layout && board && (
                      <Button onClick={() => copy(false)}>{t("Name and sharing")}</Button>
                    )}
                    <Button
                      variant="primary"
                      disabled={!saved || list.length >= 32}
                      onClick={() => modify(list.length)}
                    >
                      {t("Add a tile")}
                    </Button>
                  </div>
                  {!saved && (
                    <Notice tone="danger">{t("This board has invalid tile settings.")}</Notice>
                  )}
                  {!board && (
                    <span className="hint">
                      {t("Editing this template saves a personal copy.")}
                    </span>
                  )}
                  {!result ? (
                    <Skeleton rows={4} cols={3} />
                  ) : (
                    report && (
                      <>
                        <div className="obs-grid">
                          {visible.map((w, i) => {
                            const r = report.results[i];
                            const project = sources.find((s) => s.id === w.query.source);
                            return (
                              <article
                                key={i}
                                aria-label={w.title}
                                className={"wcard obs-tile" + (w.wide ? " obs-wide" : "")}
                                draggable={layout}
                                onDragStart={() => grab(i)}
                                onDragEnd={() => grab(-1)}
                                onDragOver={(e) => e.preventDefault()}
                                onDrop={(e) => {
                                  e.preventDefault();
                                  if (drag !== -1 && drag !== i) void persist(move(list, drag, i));
                                  grab(-1);
                                }}
                              >
                                <header>
                                  <strong>{w.title}</strong>
                                  {layout && <Button onClick={() => modify(i)}>{t("Edit")}</Button>}
                                </header>
                                <span className="hint">
                                  {[
                                    project?.title,
                                    w.query.aggregate,
                                    w.query.name || w.query.kind,
                                    w.query.channel,
                                    w.query.group,
                                  ]
                                    .filter(Boolean)
                                    .join(" · ")}
                                </span>
                                {r && (
                                  <Visual
                                    widget={w}
                                    result={{
                                      ...r,
                                      groups: points(w, r, report.from_ms, report.to_ms),
                                    }}
                                    sources={sources}
                                  />
                                )}
                                <div className="obs-row obs-actions" hidden={!layout}>
                                  <Button
                                    aria-label={t("Move earlier")}
                                    disabled={!i || busy}
                                    onClick={() => void persist(move(list, i, i - 1))}
                                  >
                                    ←
                                  </Button>
                                  <Button
                                    aria-label={t("Move later")}
                                    disabled={i === list.length - 1 || busy}
                                    onClick={() => void persist(move(list, i, i + 1))}
                                  >
                                    →
                                  </Button>
                                  <Button onClick={() => void remove(i)}>{t("Remove")}</Button>
                                </div>
                              </article>
                            );
                          })}
                        </div>
                        <article className="wcard">
                          <h3>{t("Source activity")}</h3>
                          {report.sources.map((s) => {
                            const project = sources.find((p) => p.id === s.source);
                            return (
                              <div className="obs-line" key={s.source}>
                                <Button onClick={() => scope(s.source)}>{project?.title}</Button>
                                <span>
                                  {number(s.count)} {t("samples")}
                                </span>
                                <span>
                                  {number(s.errors)} {t("errors")}
                                </span>
                                <span className="hint">
                                  {project?.paused
                                    ? t("Paused")
                                    : s.last
                                      ? new Date(s.last).toLocaleString()
                                      : t("No data in period")}
                                </span>
                              </div>
                            );
                          })}
                        </article>
                      </>
                    )
                  )}
                </>
              )}
            </>
          )}
        </div>
      </div>
      {modal === "connect" && <Connect {...{ sources, close, refresh: reload }} />}
      {modal === "tile" && (
        <Editor
          initial={list[editing] ?? tile()}
          signals={report?.signals ?? []}
          sources={sources}
          close={close}
          save={(w) => {
            const next = list.slice();
            next[editing] = w;
            return persist(next);
          }}
        />
      )}
      {(modal === "copy" || modal === "details") && (
        <Dialog
          title={modal === "copy" ? t("New dashboard") : t("Name and sharing")}
          onClose={close}
          footer={
            <Button
              variant="primary"
              loading={busy}
              disabled={!title.trim()}
              onClick={async () => {
                if (await persist(list, { title: title.trim(), members }, modal === "copy"))
                  close();
              }}
            >
              {t("Save")}
            </Button>
          }
        >
          <div className="obs-stack">
            {modal === "copy" && <p>{t("Start with a copy of the current tiles.")}</p>}
            <Input label={t("Title")} value={title} onChange={(e) => name(e.target.value)} />
            <Input
              label={t("Share with (comma-separated logins)")}
              value={members}
              onChange={(e) => share(e.target.value)}
            />
          </div>
        </Dialog>
      )}
    </section>
  );
}
