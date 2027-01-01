import { useEffect, useRef, useState } from "react";
import { useI18n } from "@obop/ui";
import { call, search, type Row, type ServerFilter, type ServerOrder } from "./api.ts";
import { useData } from "./data.tsx";
import { remember, remembered, type Last } from "./lastRecord.ts";

export type ServerRows = {
  rows: Row[];
  /** Matches before paging. */
  total: number;
  denied: string[];
  /** The first answer has arrived (later pages keep showing the previous rows meanwhile). */
  loaded: boolean;
  loading: boolean;
  /** `rows` and `total` answer an earlier filter: the answer to the one that is set is not there yet. */
  stale: boolean;
  error?: string;
  status?: number;
};

/** What is kept of an answer: `of` is the filter it was given to. */
type Answer = Omit<ServerRows, "stale"> & { of?: string };
const idle: Answer = { rows: [], total: 0, denied: [], loaded: false, loading: false };

/**
 * One page of a model from `<model>.search`. It asks again when the query changes, after any
 * successful write and, for a sorted query, when the locale changes (the server sorts text in the
 * collation of the locale it is told, and `search` tells it only when there is a sort). It ignores
 * answers that arrive late, and keeps the previous page on screen while the next one loads so the
 * table does not flash.
 */
export function useServerRows(opts: {
  enabled: boolean;
  model: string;
  filter: ServerFilter[];
  order: ServerOrder[];
  offset: number;
  limit: number;
  /**
   * Whether the order compares text, which the server collates in the locale it is told. Default:
   * any order. A list in its default order (a date, a number, the id) passes false.
   */
  collated?: boolean;
}): ServerRows {
  const d = useData();
  const { locale } = useI18n();
  const [st, setSt] = useState<Answer>(idle);
  const seq = useRef(0);
  const { enabled, model, filter, order, offset, limit } = opts;
  // Every command carries `?lang=` and `Accept-Language` (api.ts `send`). In the body, `search()`
  // adds the `lang` that picks the collation only with an `order`, so the locale is part of this
  // query for a sort and for nothing else: an unsorted list does not ask again for a new locale.
  // (`aggregate()` always adds it; that is not asked again either, see the docs on the language.)
  const collated = opts.collated ?? order.length > 0;
  const key = JSON.stringify([model, filter, order, offset, limit, collated ? locale : null]);
  const asked = JSON.stringify([model, filter]);

  useEffect(() => {
    if (!enabled) return;
    const mine = ++seq.current;
    setSt((s) => ({ ...s, loading: true, error: undefined }));
    const q: Record<string, unknown> = { limit, offset };
    if (filter.length) q.filter = filter;
    if (order.length) q.order = order;
    void search(d.token, model, q).then((r) => {
      if (mine !== seq.current) return;
      if ("error" in r)
        setSt((s) => ({ ...s, loading: false, loaded: true, error: r.error, status: r.status }));
      else
        setSt({
          rows: r.rows,
          total: r.total,
          denied: r.denied,
          loaded: true,
          loading: false,
          of: asked,
        });
    });
    // The key stands for model, filter, order, offset, limit and, for a sort, the locale.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enabled, d.token, key, d.mutations]);

  // A model change starts from scratch.
  useEffect(() => {
    setSt(idle);
  }, [model]);

  return { ...st, stale: st.of !== asked };
}

/** After a record panel closes, the list it was opened from asks again (others may have written). */
export function useAskAgainAfterClose(model: string, id: string): void {
  const d = useData();
  const last = useRef(id);
  useEffect(() => {
    const was = last.current;
    last.current = id;
    if (was && was !== "new" && !id) d.askAgain(model);
    // Only a change of the record asks again.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [id]);
}

/**
 * One record by id, fetched with `get`: the row already on screen stands in until the answer
 * arrives, since it may be older than the record (someone else's write). A list row that is read
 * again after that is at least as new, and is shown instead. While the rows are being asked for
 * again (a new sort, the language) and the record is no longer among
 * them, the last row seen stays until the `get` answers: the page unmounts an open record panel
 * the moment this returns nothing, and a draft in it would be lost. What is kept, and when it is
 * forgotten, is in `lastRecord.ts`: when the route holds no record (the panel is closed, so a
 * record deleted from it is not shown again by Back) and when the `get` says it is gone (or fails
 * before any row was seen). `fetched` is dropped when the route holds no record, and not otherwise: a
 * record fetched by its address, left for one that is on the page and opened again while it is not,
 * shows the row fetched before until its `get` answers.
 */
export function useRecord(model: string, id: string, onScreen: Row[]): Row | null | undefined {
  const d = useData();
  const need = !!id && id !== "new";
  const have = need ? onScreen.find((r) => r.id === id) : undefined;
  // `seen` is the row that was on screen when the `get` was asked.
  const [fetched, setFetched] = useState<{ id: string; row: Row | null; seen?: Row } | null>(null);
  const last = useRef<Last | null>(null);
  useEffect(() => {
    if (!need) return;
    let live = true;
    void call(d.token, `${model}.get`, { id }).then((r) => {
      if (!live) return;
      if (r.kind === "ok") return setFetched({ id, row: r.value as Row, seen: have });
      // 400 (no such record) and 404 (hidden) say the record is gone. An ended session and a
      // busy or unreachable server say nothing about it: a row already seen stays, and with it
      // the open panel and what was typed in it.
      const gone = r.kind === "error" && (r.status === 400 || r.status === 404);
      if (gone || (!have && !remembered(last.current, model, id)))
        setFetched({ id, row: null, seen: have });
    });
    return () => {
      live = false;
    };
  }, [need, d.token, model, id, d.mutations]);
  const current = fetched?.id === id && (!have || have === fetched.seen) ? fetched : undefined;
  const row = !need ? undefined : current ? current.row : have;
  useEffect(() => {
    last.current = remember(last.current, { model, id, row });
    if (!id || id === "new") setFetched(null);
  }, [row, model, id]);
  if (!id || id === "new") return undefined;
  if (row !== undefined) return row;
  return remembered(last.current, model, id);
}
