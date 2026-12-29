import { Chart } from "../charts/Chart.tsx";
import { t } from "@obop/ui";
import { delta, number, type Widget, type Result, type Source } from "./model.ts";

export function Visual({
  widget: w,
  result: r,
  sources,
}: {
  widget: Widget;
  result: Result;
  sources: Source[];
}) {
  const g = w.query.group;
  const ordered = ["minute", "hour", "day"].includes(g);
  const label = (key: string) =>
    g === "source"
      ? (sources.find((s) => s.id === key)?.title ?? key)
      : ordered
        ? new Date(Number(key))
            .toISOString()
            .slice(5, g === "day" ? 10 : 16)
            .replace("T", " ")
        : key || "—";
  if (r.value === null) return <p className="obs-empty">{t("No matching samples")}</p>;
  const change = delta(r);
  if (w.display === "Number" || w.display === "Gauge")
    return (
      <div className="obs-stat">
        <strong>{number(r.value)}</strong>
        {w.display === "Gauge" && (
          <meter min={0} value={r.value} max={w.goal} aria-label={w.title} />
        )}
        <span className="hint">
          {change ? change + " " + t("vs previous period") : t("No comparison")}
        </span>
      </div>
    );
  const data = r.groups.map(({ key, value }) => ({ key, label: label(key), value }));
  const max = Math.max(1, ...data.map((x) => Math.abs(x.value)));
  if (w.display === "Heatmap")
    return (
      <div className="obs-heat">
        {data.map((x) => (
          <div
            key={x.key}
            style={{
              background:
                "color-mix(in srgb, var(--accent-fill) " +
                (Math.abs(x.value) / max) * 30 +
                "%, var(--surface))",
            }}
          >
            {x.label}
            <strong>{number(x.value)}</strong>
          </div>
        ))}
      </div>
    );
  if (w.display === "Funnel")
    return (
      <div className="obs-stack">
        {data
          .sort((a, b) => b.value - a.value)
          .map((x) => (
            <div key={x.key} className="obs-step">
              <span
                style={{ inlineSize: Math.min(100, Math.max(0, (x.value / max) * 100)) + "%" }}
              />
              {x.label} · {number(x.value)}
            </div>
          ))}
      </div>
    );
  if (
    w.display === "Table" ||
    (data.length < 2 && w.display !== "Bar") ||
    (w.display === "Pie" && data.some((x) => x.value < 0)) ||
    (!ordered && data.length > 7 && !["sum", "count"].includes(w.query.aggregate))
  )
    return (
      <div className="obs-table">
        <table>
          <tbody>
            {data.map((x) => (
              <tr key={x.key}>
                <td>{x.label}</td>
                <td>{number(x.value)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    );
  return (
    <figure className="chart wchart">
      <Chart
        kind={w.display === "Pie" ? "pie" : w.display === "Line" ? "line" : "bar"}
        data={data}
        ordered={ordered}
        title={w.title}
        format={number}
        summary={w.query.aggregate + " · " + g}
        maxHeight={220}
      />
    </figure>
  );
}
