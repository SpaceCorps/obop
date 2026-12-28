// The CSV file of a list's records (the list's Export and the phone's). An amount is written as a
// number with the decimals of its currency, so the file names that currency beside it: a column
// "Currency" after the last amount.
import { getCurrency, t } from "@obop/ui";
import type { FieldMeta, ModelMeta, Row } from "./api.ts";
import { csvCell, guardCell, hasWords, plainText } from "./format.ts";
import { clockText } from "./inputs/display.ts";
import { fieldTitle } from "./labels.ts";
import {
  currencyOf,
  currencyUntold,
  displayOf,
  listColumns,
  type PresentCtx,
} from "./presentation.ts";

/**
 * The columns of the file: those the person chose under Columns, else every column of the list,
 * never only those the window has room for.
 */
export function exportColumns(
  model: ModelMeta,
  fields: FieldMeta[],
  chosen: readonly string[] | null,
): FieldMeta[] {
  const own = (chosen ?? []).flatMap((n) => fields.find((f) => f.name === n) ?? []);
  return own.length ? own : listColumns(model, 100_000, { fields });
}

/** Where an amount takes its currency from: a `ui.currency_from` path, "" for the record's own. */
const sourceOf = (model: ModelMeta, f: FieldMeta): string =>
  f.ui?.currency_from ??
  model.fields.find((x) => x.kind === "money" && x.ui?.currency_from)?.ui?.currency_from ??
  "";

/**
 * Loads the records the currencies of these amounts come from (the journals of bank lines), so
 * that none is guessed: a yen line read as euro is written 100 times too small.
 */
export async function loadCurrencySources(
  model: ModelMeta,
  cols: readonly FieldMeta[],
  modelOf: (name: string) => ModelMeta | undefined,
  store: { load: (name: string) => Promise<void> },
): Promise<void> {
  const paths = new Set(cols.filter((f) => f.kind === "money").map((f) => sourceOf(model, f)));
  for (const path of paths) {
    let at = model;
    for (const head of path.split(".").slice(0, -1)) {
      const f = at.fields.find((x) => x.name === head);
      if (f?.kind !== "ref" || !f.to) break;
      await store.load(f.to);
      const next = modelOf(f.to);
      if (!next) break;
      at = next;
    }
  }
}

/**
 * The records as CSV with a byte order mark, so that a spreadsheet reads it as UTF-8 (the import
 * here drops it). One currency column per place the amounts take their currency from; none when
 * the record's own currency field is a column already and is where every amount takes it from.
 */
export function recordsCsv(
  model: ModelMeta,
  cols: readonly FieldMeta[],
  rows: readonly Row[],
  ctx: PresentCtx,
): string {
  const refText = ctx.refText ?? ((_: string, id: string) => id);
  const currencyFor = (r: Row, f: FieldMeta) => currencyOf(r, model, ctx, f) ?? getCurrency();
  const money = cols.filter((f) => f.kind === "money");
  const sources = [...new Set(money.map((f) => sourceOf(model, f)))];
  const named = sources.length === 1 && !sources[0] && cols.some((f) => f.name === "currency");
  const added = named ? [] : sources.map((s) => money.find((f) => sourceOf(model, f) === s)!);
  type Column = { head: string; cell: (r: Row) => string };
  const columns = cols.flatMap((f): Column[] => {
    const own: Column = {
      head: fieldTitle(f),
      cell: (r) => {
        const v = r[f.name];
        // Minutes after midnight are written as the clock shows them; anything else as stored.
        if (displayOf(f) === "time_of_day" && typeof v === "number" && v >= 0 && v < 1440)
          return clockText(v);
        const text = plainText(f, v, refText, f.kind === "money" ? currencyFor(r, f) : undefined);
        return hasWords(f) ? guardCell(text) : text;
      },
    };
    if (f !== money.at(-1)) return [own];
    const currencies = added.map((m): Column => ({
      head: added.length > 1 ? `${t("Currency")} (${fieldTitle(m)})` : t("Currency"),
      // A currency that cannot be read here (a journal the person may not see) is left empty.
      cell: (r) => (currencyUntold(r, model, ctx, m) ? "" : currencyFor(r, m)),
    }));
    return [own, ...currencies];
  });
  const head = columns.map((c) => csvCell(guardCell(c.head))).join(",");
  const body = rows.map((r) => columns.map((c) => csvCell(c.cell(r))).join(","));
  return `\uFEFF${[head, ...body].join("\r\n")}\r\n`;
}
