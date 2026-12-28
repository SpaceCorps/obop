/* What the browser tab says (U052): where the person is, then the workspace. Only names of pages,
   apps and the workspace: never the text of a record, which would stay in the browser's history,
   and never anything from the address. */
import { t } from "@obop/ui";
import { MODEL_TABS, TABS } from "./customizeTabs.ts";

/** "Leads · CRM · Tidewerk": each part once, empty ones left out. */
export function pageTitle(where: readonly string[], workspace: string): string {
  return [...new Set([...where, workspace].filter(Boolean))].join(" · ");
}

/** The page of Customize an address opens: its section, else its tab, else the first tab. */
export function customizePage(model: string): string {
  const managed = MODEL_TABS[model];
  if (managed?.heading) return t(managed.heading);
  const tab = TABS.find((x) => x.id === (managed?.tab ?? model)) ?? TABS[0];
  return t(tab.label);
}
