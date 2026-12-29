import { useState } from "react";
import { Button, Dialog, Input, Select, Switch, t } from "@obop/ui";
import { displays, type Query, type Widget, type Signal, type Source } from "./model.ts";

export function Editor({
  initial,
  signals,
  sources,
  close,
  save,
}: {
  initial: Widget;
  signals: Signal[];
  sources: Source[];
  close: () => void;
  save: (w: Widget) => Promise<boolean>;
}) {
  const [w, set] = useState(initial);
  const [busy, working] = useState(false);
  const q = w.query;
  const change = (patch: Partial<Query>) => set({ ...w, query: { ...q, ...patch } });
  const [tag, value] = Object.entries(q.filter)[0] ?? ["", ""];
  const [key, setKey] = useState(tag);
  const [filter, setFilter] = useState(value);
  const selected = signals.find((s) => s.kind === q.kind && s.name === q.name);
  const tags = selected?.tags ?? Array.from(new Set(signals.flatMap((s) => s.tags)));
  const grouped = !["Number", "Gauge"].includes(w.display);
  const commit = async () => {
    working(true);
    const ok = await save({
      ...w,
      title: w.title.trim() || q.name || "All signals",
      query: { ...q, group: grouped ? q.group : "", filter: key ? { [key]: filter } : {} },
    });
    working(false);
    if (ok) close();
  };
  return (
    <Dialog
      title={initial.title ? t("Edit tile") : t("Add a tile")}
      size="lg"
      onClose={close}
      footer={
        <>
          <Button onClick={close}>{t("Cancel")}</Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={
              (grouped && !q.group) ||
              (q.aggregate === "distinct" && !q.distinct) ||
              (w.display === "Gauge" && !(w.goal > 0))
            }
            onClick={() => void commit()}
          >
            {t("Save tile")}
          </Button>
        </>
      }
    >
      <div className="obs-form">
        <Input
          label={t("Title")}
          value={w.title}
          placeholder={q.name || t("All signals")}
          onChange={(e) => set({ ...w, title: e.target.value })}
        />
        <Select
          label={t("Source")}
          value={q.source}
          onChange={(e) => change({ source: e.target.value })}
        >
          <option value="">{t("All sources")}</option>
          {sources.map((s) => (
            <option key={s.id} value={s.id}>
              {s.title}
            </option>
          ))}
        </Select>
        <Select
          label={t("Signal")}
          value={q.kind + ":" + q.name}
          onChange={(e) => {
            const [kind = "", name = ""] = e.target.value.split(":");
            setKey("");
            setFilter("");
            change({
              kind,
              name,
              aggregate:
                kind === "counter"
                  ? "sum"
                  : kind === "gauge"
                    ? "last"
                    : kind === "histogram"
                      ? "p95"
                      : "count",
              distinct: "",
            });
          }}
        >
          <option value=":">{t("All signals")}</option>
          {["event", "counter", "gauge", "histogram", "log"].map((kind) => (
            <option key={kind} value={kind + ":"}>
              {kind} · {t("All")}
            </option>
          ))}
          {q.name && !selected && <option value={q.kind + ":" + q.name}>{q.name}</option>}
          {signals.map((s) => (
            <option key={s.kind + ":" + s.name} value={s.kind + ":" + s.name}>
              {s.name} · {s.kind}
            </option>
          ))}
        </Select>
        <Select
          label={t("Aggregation")}
          value={q.aggregate}
          onChange={(e) => change({ aggregate: e.target.value })}
        >
          {["count", "sum", "avg", "last", "min", "max", "p95", "distinct"].map((a) => (
            <option key={a}>{a}</option>
          ))}
        </Select>
        {q.aggregate === "distinct" && (
          <Input
            label={t("Count unique values of tag")}
            value={q.distinct}
            onChange={(e) => change({ distinct: e.target.value })}
          />
        )}
        <Select
          label={t("Visualization")}
          value={w.display}
          onChange={(e) =>
            set({
              ...w,
              display: e.target.value,
              query: { ...q, group: q.group || (e.target.value === "Line" ? "day" : "source") },
            })
          }
        >
          {displays.map((x) => (
            <option key={x}>{x}</option>
          ))}
        </Select>
        {grouped && (
          <Select
            label={t("Group by")}
            value={q.group}
            onChange={(e) => change({ group: e.target.value })}
          >
            <option value="">{t("Choose a field")}</option>
            {Array.from(
              new Set([
                "minute",
                "hour",
                "day",
                "source",
                "name",
                "channel",
                "level",
                ...tags.map((k) => "tag:" + k),
                ...(q.group ? [q.group] : []),
              ]),
            ).map((k) => (
              <option key={k}>{k}</option>
            ))}
          </Select>
        )}
        {w.display === "Gauge" && (
          <Input
            type="number"
            label={t("Target")}
            value={w.goal}
            onChange={(e) => set({ ...w, goal: Number(e.target.value) })}
          />
        )}
        <Select
          label={t("Channel")}
          value={q.channel}
          onChange={(e) => change({ channel: e.target.value })}
        >
          <option value="">{t("All")}</option>
          <option>web</option>
          <option>server</option>
          <option>command</option>
        </Select>
        <Select label={t("Filter by tag")} value={key} onChange={(e) => setKey(e.target.value)}>
          <option value="">{t("No filter")}</option>
          {Array.from(new Set([...tags, ...(key ? [key] : [])])).map((k) => (
            <option key={k}>{k}</option>
          ))}
        </Select>
        {key && (
          <Input label={t("Equals")} value={filter} onChange={(e) => setFilter(e.target.value)} />
        )}
        <Switch
          label={t("Full width")}
          checked={w.wide}
          onChange={(e) => set({ ...w, wide: e.target.checked })}
        />
      </div>
    </Dialog>
  );
}
