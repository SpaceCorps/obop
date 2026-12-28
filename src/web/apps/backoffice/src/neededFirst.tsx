// A record type that cannot be made yet: an order without a bill of materials, a campaign without a
// mailing list. The overview and the empty list say what comes first (U164).
import type { ReactNode } from "react";
import { inSentence, t } from "@obop/ui";
import type { ModelMeta } from "./api.ts";
import type { App } from "./Chrome.tsx";
import { modelTitle } from "./labels.ts";
import { pluralTitle } from "./nav.ts";
import { serverSet } from "./recordLayout.ts";
import { href } from "./route.ts";
import { EmptyState } from "./ui.tsx";
import { useServerRows } from "./useServer.ts";

/**
 * The app's own record type a new `model` cannot be made without: what its first required ref that
 * a person fills in points at. Not one whose records the person sees only in part: none of those in
 * sight does not mean there is none.
 */
export function neededFirst(model: ModelMeta, app: App): ModelMeta | undefined {
  for (const f of model.fields) {
    if (f.kind !== "ref" || !f.required || serverSet(f) || f.to === model.name) continue;
    const to = app.module.models.find((m) => m.name === f.to);
    if (to && !(to.access && !to.access.sees_all)) return to;
  }
  return undefined;
}

/** `children`, the empty list's usual words, unless there is none of what its records need. */
export function NeededFirst({
  needed,
  app,
  plural,
  children,
}: {
  needed: ModelMeta;
  app: App;
  /** The empty list's records, in the plural. */
  plural: string;
  children: ReactNode;
}) {
  const found = useServerRows({
    enabled: true,
    model: needed.name,
    filter: [],
    order: [],
    offset: 0,
    limit: 1,
  });
  if (!found.loaded || found.error || found.total > 0) return children;
  return (
    <EmptyState
      icon="sparkle"
      title={t("No {model} yet", { model: inSentence(plural) })}
      hint={t("Each one needs an entry in “{list}” first, and there is none yet.", {
        list: pluralTitle(needed, app.module.id),
      })}
      action={
        needed.can_create
          ? {
              label: t("Create the first {model}", {
                model: inSentence(modelTitle(needed, app.module.id)),
              }),
              onClick: () => (location.hash = href({ app: app.id, model: needed.name, id: "new" })),
            }
          : undefined
      }
    />
  );
}
