import { t } from "@obop/ui";
import { prepareQuestion, useAiStatus } from "../ai/AiEntry.tsx";
import type { Row } from "../api.ts";
import { useData } from "../data.tsx";
import { formatDate, personName } from "../format.ts";
import { clockText, durationText } from "../inputs/display.ts";
import { Button } from "../ui.tsx";
import type { Finding, Issue } from "./timeReview.ts";

const reason = (issue: Issue) =>
  ({
    overlap: t("Overlapping hours"),
    duplicate: t("Possible duplicate"),
    untimed: t("Add a start time to check for overlaps"),
    empty: t("No duration"),
    midnight: t("Split this entry at midnight"),
    long: t("More than 24 hours in one day"),
  })[issue];

export function TimeReview({
  entries,
  findings,
  days,
  canApprove,
  team,
  filtered,
  open,
}: {
  entries: Row[];
  findings: Finding[];
  days: string[];
  canApprove: boolean;
  team: boolean;
  filtered: boolean;
  open: (id: string) => void;
}) {
  const d = useData();
  const [ai] = useAiStatus(d.token);
  const pending = canApprove ? entries.filter((r) => r.state === "submitted") : [];
  function entry(r: Row) {
    return (
      <Button size="sm" onClick={() => open(r.id)}>
        {formatDate(String(r.worked_on))} · {personName(String(r.worker))} ·{" "}
        {d.refText("projects_task", String(r.task_id))}
        {r.start_minute != null && " · " + clockText(Number(r.start_minute))} ·{" "}
        {durationText(Number(r.minutes))}
      </Button>
    );
  }
  function ask() {
    const dates = { from: days[0]!, to: days.at(-1)! };
    const prompt = team
      ? t(
          "Review visible time entries for all workers from {from} through {to}. Check each worker separately for overlaps, possible duplicates, missing times and unusual totals. Note incomplete data. Only report findings. Do not change or approve anything.",
          dates,
        )
      : t(
          "Review my time entries from {from} through {to} for overlaps, possible duplicates, missing times and unusual totals. Note incomplete data. Only report findings. Do not change or approve anything.",
          dates,
        );
    if (!prepareQuestion(prompt))
      d.notify(t("Finish your draft in the AI assistant first."), "error");
  }
  if (!entries.length) return null;
  return (
    <section className="tsgrid-review" aria-label={t("Time checks")}>
      <div className="actionrow">
        <span>{filtered ? t("Checks cover visible entries only.") : t("Time checks")}</span>
        {!findings.length && <span className="hint">{t("No issues found")}</span>}
        {ai && !filtered && (
          <Button size="sm" icon="sparkle" onClick={ask}>
            {t("Ask AI to review")}
          </Button>
        )}
      </div>
      {findings.length > 0 && (
        <details>
          <summary>
            {t("Check these entries ({count})", { count: String(findings.length) })}
          </summary>
          <ul>
            {findings.map(({ entry: r, issues }) => (
              <li key={r.id}>
                {entry(r)}
                <span>{[...issues].map(reason).join(" · ")}</span>
              </li>
            ))}
          </ul>
        </details>
      )}
      {pending.length > 0 && (
        <details>
          <summary>{t("Review for approval ({count})", { count: String(pending.length) })}</summary>
          <ul>
            {pending.map((r) => (
              <li key={r.id}>{entry(r)}</li>
            ))}
          </ul>
        </details>
      )}
    </section>
  );
}
