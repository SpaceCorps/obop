// Trips in the back office: the generic page, opened on the trips to review, without New and Import
// (trips come from the Mileage phone app; `mileage_trip.create` stays open to it and to agents). An
// empty review queue is the good outcome of the day, so it says so instead of "No matches".
// Kilometres count only for confirmed trips, by the month they were confirmed in
// (docs/spec/mobile.md 5.5): distances are added up, in the list total and in the pivot, only in a
// search that holds "state is confirmed" (the saved filter Confirmed).
import { useCallback, useEffect, useMemo } from "react";
import { t } from "@obop/ui";
import type { ModelPageProps } from "../../extensions.ts";
import { ModelPage } from "../../ModelPage.tsx";
import type { ModelMeta } from "../../api.ts";
import { decodeState, emptyState, encodeState, type ViewState } from "../../query.ts";
import { EmptyState } from "../../ui.tsx";

/** The first time Mileage opens in a session it lands on "To review"; later visits keep their search. */
let landed = false;

export const TO_REVIEW = encodeState({
  facets: [{ op: "is", f: "state", v: ["in_review"] }],
  group: [],
});

/** Whether a search is exactly "the trips in review" (the queue), whatever it is grouped by. */
export function isQueue(s: ViewState): boolean {
  const [only, ...rest] = s.facets;
  return (
    !rest.length &&
    only?.op === "is" &&
    only.f === "state" &&
    only.v.length === 1 &&
    only.v[0] === "in_review"
  );
}

/** Whether a search holds nothing but trips that count: one of its conditions is "confirmed". */
export const countsOnly = (s: ViewState): boolean =>
  s.facets.some((f) => f.op === "is" && f.f === "state" && f.v.join() === "confirmed");

/** The trip model for a search: what may be added up in it, and by which month. */
export function forSearch(model: ModelMeta, s: ViewState): ModelMeta {
  const shown = { ...model, can_create: false, can_bulk_create: false };
  if (countsOnly(s))
    return {
      ...shown,
      ui: { ...model.ui, report: { rows: "confirmed_at", measure: "distance_m" } },
    };
  return {
    ...shown,
    fields: model.fields.map((f) =>
      f.name === "distance_m" ? { ...f, ui: { ...f.ui, aggregate: "none" as const } } : f,
    ),
  };
}

export function TripsPage(p: ModelPageProps) {
  const { route, go, model } = p;
  useEffect(() => {
    if (landed) return;
    landed = true;
    if (!route.st && !route.id && !route.view)
      go({ app: route.app, model: model.name, st: TO_REVIEW }, { replace: true });
  }, [route, go, model.name]);
  const shown = useMemo(() => forSearch(model, decodeState(route.st ?? "")), [model, route.st]);
  const noMatch = useCallback(
    (s: ViewState) =>
      isQueue(s) ? (
        <EmptyState
          icon="check-circle"
          title={t("Nothing to review")}
          hint={t("Every trip sent to review has been confirmed or rejected.")}
          secondary={{
            label: t("Show all trips"),
            onClick: () => go({ app: route.app, model: model.name, st: encodeState(emptyState()) }),
          }}
        />
      ) : null,
    [go, route.app, model.name],
  );
  return (
    <ModelPage
      {...p}
      model={shown}
      noMatch={noMatch}
      emptyHint={t(
        "Trips are recorded by the Mileage app on a phone and show here once it has sent them.",
      )}
    />
  );
}
