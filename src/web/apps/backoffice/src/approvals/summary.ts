// The record a request is about, in a few lines: who it is for, how much, which order, when it is
// due. Read from the record `plan.get` returns, which is the record as this person reads it (D97,
// the change view), so a field they may not read is not in it, or comes masked.
import type { FieldMeta, ModelMeta } from "../api.ts";
import { isEmpty } from "../format.ts";
import { listColumns, showable } from "../presentation.ts";

/** At most this many lines: the change stays the first thing to read. */
export const SUMMARY_MAX = 6;

/**
 * The fields of `record` worth a line, in order: the list's columns (`ui.list`, else the list's own
 * ranking), then the dates. Left out: what the list never shows (private classes, hidden fields,
 * identifiers, currency codes, long text, files), a field that is empty, a "no", a field that is not
 * in the record, and a field named in `skip` (the change already shows it).
 */
export function summaryFields(
  model: ModelMeta,
  record: Record<string, unknown>,
  skip: ReadonlySet<string>,
): FieldMeta[] {
  const dates = model.fields.filter((f) => f.kind === "date" || f.kind === "datetime");
  const seen = new Set<string>();
  return [...listColumns(model, Number.MAX_SAFE_INTEGER), ...dates].filter((f) => {
    if (seen.has(f.name)) return false;
    seen.add(f.name);
    if (!showable(model, f) || skip.has(f.name) || !Object.hasOwn(record, f.name)) return false;
    const v = record[f.name];
    return !isEmpty(v) && v !== false;
  });
}
