// A link that brings a search with it (a quick filter, a record's "Time entries", an overview card)
// names the list when the page would otherwise open on the week grid or the calendar: those show
// one week or month, so most of what the search finds would not be there (U223). The person's
// stored view stays as it was.
import type { ModelMeta } from "./api.ts";
import { defaultView } from "./presentation.ts";

export function filteredView(model: ModelMeta | undefined): "list" | undefined {
  if (!model) return undefined;
  let view = "";
  try {
    view = localStorage.getItem(`obop-view-${model.name}`) ?? "";
  } catch {
    /* no storage: the default view */
  }
  view ||= defaultView(model);
  return view === "grid" || view === "calendar" ? "list" : undefined;
}
