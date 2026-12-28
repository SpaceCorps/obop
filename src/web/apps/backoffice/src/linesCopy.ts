// What a copy of a document takes along besides its own values: the lines a person wrote (U195).
// Their rows are read from the original once the copy is saved and made with one bulk create.
import { search, type ModelMeta, type Row } from "./api.ts";
import { balanceFields, isQuantity, lineOrder, shapeOf } from "./lines.ts";
import { childrenOf, type MetaIndex } from "./presentation.ts";
import { copyValues } from "./recordLayout.ts";
import { isGoverned } from "./workflow.ts";

/** The record a copy was made from. */
export type CopySource = { id: string; label: string; currency?: string };

/**
 * Whether `child` holds lines a person writes: they count, price or book something. A record that
 * is only listed on the parent's page (a payment, who has a device) is not one.
 */
const written = (child: ModelMeta) =>
  !!balanceFields(child) ||
  child.fields.some(
    (f) =>
      isQuantity(f) || (f.required && f.kind === "money" && /^unit_price(_minor)?$/.test(f.name)),
  );

/** The line models of `parent` whose rows a copy takes, with the field that points at the parent. */
export function copiedLines(parent: ModelMeta, index: MetaIndex) {
  return childrenOf(parent, index).flatMap((c) => {
    const child = index.get(c.model);
    if (!child?.can_create || child.via_action || shapeOf(parent, c, child) !== "lines") return [];
    return written(child) ? [{ child, via: c.via }] : [];
  });
}

/**
 * The rows of one line model for the copy `id` of the record `from`: what a person wrote in the
 * originals, without what was noted on them after the document was closed (a received quantity).
 * The server's words when the originals could not be read.
 */
export async function copiedRows(
  token: string,
  child: ModelMeta,
  via: string,
  from: string,
  id: string,
): Promise<{ rows: Record<string, unknown>[] } | { error: string }> {
  const found = await search(token, child.name, {
    filter: [{ field: via, op: "eq", value: from }],
    order: lineOrder(child),
    limit: 1000,
  });
  if ("error" in found) return { error: found.error };
  const later = new Set([via, ...(child.guard?.mutable_fields ?? [])]);
  const own = child.fields.filter((f) => !later.has(f.name));
  return {
    rows: found.rows.map((line: Row) => ({
      ...copyValues(child, own, line, (f) => isGoverned(child, f), { suffix: false }),
      [via]: id,
    })),
  };
}
