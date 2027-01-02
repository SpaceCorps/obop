import { lazy, Suspense, useEffect, useState } from "react";
import { Icon, IconButton, Menu, t } from "@obop/ui";
import { getCoreVersion, type ModuleMeta } from "../api.ts";
import { href } from "../route.ts";
import { historyFor, observe, remember, type History } from "./releases.ts";
export { reportsEnabled } from "./releases.ts";

const Report = lazy(() => import("./Report.tsx"));
export function ReportButton() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <IconButton
        icon="bug"
        label={t("Report a bug")}
        iconSize={20}
        disabled={open}
        onClick={() => setOpen(true)}
      />
      {open && (
        <Suspense fallback={null}>
          <Report onClose={() => setOpen(false)} />
        </Suspense>
      )}
    </>
  );
}

export function ReleaseNotice({ owner, modules }: { owner: string; modules: ModuleMeta[] }) {
  const [history, setHistory] = useState<History | undefined>(() => historyFor(owner));
  const core = getCoreVersion();
  useEffect(() => {
    if (!owner || !core) return;
    const current = observe(historyFor(owner), core, modules);
    remember(owner, current);
    setHistory(current);
    function read() {
      const seen = { ...current, pending: {} };
      remember(owner, seen);
      setHistory(seen);
    }
    function sync() {
      setHistory(historyFor(owner));
    }
    window.addEventListener("release-notes-read", read);
    window.addEventListener("storage", sync);
    return () => {
      window.removeEventListener("release-notes-read", read);
      window.removeEventListener("storage", sync);
    };
  }, [core, owner, modules]);
  const count = Object.keys(history?.pending ?? {}).length;
  if (!count) return null;
  return (
    <Menu
      align="end"
      triggerClassName="icon-btn time-reminders"
      ariaLabel={t("Notifications")}
      trigger={
        <>
          <Icon name="bell" size={20} />
          <span className="appr-badge" aria-hidden="true">
            {count}
          </span>
        </>
      }
      items={[
        { heading: t("Notifications") },
        {
          label: t("Here’s what’s new"),
          icon: "sparkle",
          onSelect: () => {
            location.hash = href({ app: "customize", model: "about", section: "whats-new" });
          },
        },
      ]}
    />
  );
}
