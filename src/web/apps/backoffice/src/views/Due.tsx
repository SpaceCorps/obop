import type { ReactNode } from "react";
import { t } from "@obop/ui";

/** A date past or close draws in the warning colour, and says so to a screen reader. */
export function Due({ level, children }: { level: "past" | "soon" | null; children: ReactNode }) {
  if (!level) return <>{children}</>;
  return (
    <span className={`due ${level}`}>
      {children}
      <span className="sr-only"> ({level === "past" ? t("overdue") : t("due soon")})</span>
    </span>
  );
}
