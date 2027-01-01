// The lines of an order as its paper lists them (the quotation, the purchase order). Lines that are
// being read or could not be read are not "no lines", and lines from before the last write may not
// add up to the order's total: the paper says so in their place, as the job report does.
import { useEffect, useState } from "react";
import { t } from "@obop/ui";
import { search, type Row } from "../../api.ts";
import { useData } from "../../data.tsx";

/** The lines of order `id`, read again after every write, and what the paper says without them. */
export function useOrderLines(model: string, id: string): { lines: Row[]; missing: string } {
  const d = useData();
  const can = d.models.has(model);
  const asked = `${model} ${id} ${d.mutations}`;
  /** The last answer and what it answers; `lines` is null when the read failed. */
  const [got, setGot] = useState<{ asked: string; lines: Row[] | null }>();
  useEffect(() => {
    if (!can) return;
    let live = true;
    void search(d.token, model, {
      filter: [{ field: "order_id", op: "eq", value: id }],
      limit: 500,
    }).then((r) => {
      if (live) setGot({ asked, lines: "error" in r ? null : r.rows });
    });
    return () => {
      live = false;
    };
  }, [d.token, model, id, can, asked]);
  if (!can) return { lines: [], missing: "" };
  if (got?.asked !== asked) return { lines: [], missing: t("Loading…") };
  return { lines: got.lines ?? [], missing: got.lines ? "" : t("Could not load records") };
}
