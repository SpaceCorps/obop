import { useEffect, useRef, useState } from "react";
import { Icon, Menu, fmt, t } from "@obop/ui";
import { aggregate, getTime } from "./api.ts";
import { badgeText } from "./approvals/usePlanCount.ts";
import { useDataIfAny } from "./data.tsx";
import { todayIn } from "./filters.ts";
import { href } from "./route.ts";

type Reminder = { month: string; count: number; approve: boolean };

/** Only counts leave the server. Workers see their own drafts, managers also
 * see submitted entries that they can review. Re-read when a month rolls over. */
export function TimeReminders({ worker }: { worker: string }) {
  const data = useDataIfAny();
  const model = data?.models.get("timesheets_entry")?.model;
  const token = data?.token;
  const approve = model?.actions.some((a) => a.id === "timesheets_entry.approve");
  const submit = model?.actions.some((a) => a.id === "timesheets_entry.submit");
  const refreshOnOpen = useRef<() => void>(() => {});
  const [items, setItems] = useState<Reminder[]>([]);
  useEffect(() => {
    if (!token || (!submit && !approve)) {
      setItems([]);
      return;
    }
    let generation = 0;
    async function refresh() {
      if (document.hidden) return;
      const seq = ++generation;
      const before = todayIn(getTime().zone).slice(0, 7) + "-01";
      const results = await Promise.all(
        [false, true].map(async (review): Promise<Reminder[]> => {
          if (review ? !approve : !submit || !worker) return [];
          const r = await aggregate(token!, "timesheets_entry", {
            group_by: [{ field: "worked_on", bucket: "month" }],
            filter: [
              { field: "worked_on", op: "lt", value: before },
              { field: "state", op: "eq", value: review ? "submitted" : "draft" },
              ...(!review ? [{ field: "worker", op: "eq" as const, value: worker }] : []),
            ],
          });
          if ("error" in r) return [];
          return r.groups
            .filter((g) => g.count > 0)
            .map((g) => ({
              month: String(g.key.worked_on),
              count: g.count,
              approve: review,
            }));
        }),
      );
      if (generation === seq)
        setItems(results.flat().sort((a, b) => b.month.localeCompare(a.month)));
    }
    const read = () => void refresh();
    // Approvals in other tabs and sessions do not increment this tab's mutations.
    refreshOnOpen.current = read;
    // A month of submissions writes many records in succession.
    const initial = setTimeout(read, 250);
    const timer = setInterval(read, 300_000);
    window.addEventListener("focus", read);
    document.addEventListener("visibilitychange", read);
    return () => {
      refreshOnOpen.current = () => {};
      generation++;
      clearTimeout(initial);
      clearInterval(timer);
      window.removeEventListener("focus", read);
      document.removeEventListener("visibilitychange", read);
    };
  }, [token, worker, approve, submit, data?.mutations]);
  if (!items.length || !model) return null;
  const title = t("Timesheets needing attention");
  return (
    <Menu
      ariaLabel={title}
      onOpen={() => refreshOnOpen.current()}
      align="end"
      triggerClassName="icon-btn time-reminders"
      trigger={
        <>
          <Icon name="clock" size={20} />
          <span aria-hidden="true" className="appr-badge">
            {badgeText(items.length)}
          </span>
        </>
      }
      items={[
        { heading: title },
        ...items.map((item) => {
          const month = fmt.dateOf(new Date(item.month + "-01T12:00:00Z"), {
            month: "long",
            year: "numeric",
            timeZone: "UTC",
          });
          const args = { month, count: String(item.count) };
          return {
            label: item.approve
              ? t("Review for approval · {month} ({count})", args)
              : t("Submit time · {month} ({count})", args),
            onSelect: () => {
              location.hash = href({
                app: "timesheets",
                model: model.name,
                view: "grid",
                month: item.month,
                tab: item.approve ? "team" : "",
              });
            },
          };
        }),
      ]}
    />
  );
}
