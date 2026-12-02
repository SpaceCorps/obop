import { DETAIL_MAX } from "../../core/details.ts";
import { MAX_KM, type ManualField, type ManualProblem } from "../../core/manual.ts";
import { LANGUAGE, t } from "../../i18n/index.ts";

/** The words of a problem of Manual add under its field (`checkManual`). */
export function problemText(problem: ManualProblem, field: ManualField): string {
  switch (problem) {
    case "km_too_far":
      return t("manual.problem.km_too_far", {
        max: new Intl.NumberFormat(LANGUAGE).format(MAX_KM),
      });
    case "too_long":
      // Only the texts can be too long: the name, From, To and the note.
      return t("manual.problem.too_long", {
        max: field in DETAIL_MAX ? DETAIL_MAX[field as keyof typeof DETAIL_MAX] : 0,
      });
    default:
      return t(`manual.problem.${problem}`);
  }
}

/** `08:30` as hours and minutes; `null` when it is not one. */
export function clockOf(text: string): { hour: number; minute: number } | null {
  const match = /^(\d{1,2}):(\d{2})$/.exec(text);
  return match ? { hour: Number(match[1]), minute: Number(match[2]) } : null;
}
