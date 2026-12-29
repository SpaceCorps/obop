import { t } from "@obop/ui";
import { Notice } from "./ui.tsx";

/**
 * What an address that leads nowhere for this person says above the page shown instead (U032,
 * U105). One sentence for both cases, so it does not tell which pages exist.
 */
export function MissedPage() {
  // The wrapper keeps the notice off the headings under it (style.css).
  return (
    <div className="missed-page">
      <Notice tone="warning">
        {t("This page does not exist, or you may not open it. Ask an administrator for access.")}
      </Notice>
    </div>
  );
}
