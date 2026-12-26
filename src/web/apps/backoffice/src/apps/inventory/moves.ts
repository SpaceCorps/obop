// Stock moves made from a screen of the supply apps: the commands an agent calls (OR-4).
// `inventory_move.create` with the kind of move, then `inventory_move.validate` when the person may
// validate, so the stock changes at once; otherwise the move waits as a draft for a stock manager.
import { t } from "@obop/ui";
import { search, type ModelMeta, type Reply, type Row } from "../../api.ts";
import { encodeState } from "../../query.ts";

export const MOVE = "inventory_move";
export const ITEM = "inventory_item";
export const LOCATION = "inventory_location";

export type MoveKind = "receipt" | "internal" | "scrap" | "adjustment";

type Run = (id: string, body?: object) => Promise<Reply>;

/** Whether the person may validate moves (the action is in their meta). */
export const mayValidate = (move: ModelMeta | undefined): boolean =>
  !!move?.actions.some((a) => a.id === `${MOVE}.validate`);

export type MoveOutcome =
  | { kind: "done"; id: string }
  | { kind: "draft"; id: string; why: string }
  | { kind: "error"; message: string };

/**
 * Create a move and validate it when the person may; the move's id and how far it got. A move whose
 * validation is refused is cancelled: left as a draft, the next try would book the same goods again.
 */
export async function makeMove(
  run: Run,
  move: ModelMeta | undefined,
  body: Record<string, unknown>,
): Promise<MoveOutcome> {
  const made = await run(`${MOVE}.create`, body);
  if (made.kind === "error") return { kind: "error", message: made.message };
  if (made.kind === "approval")
    return { kind: "error", message: t("The move was proposed and waits for approval.") };
  const id = String((made.value as Row).id);
  const out = await validateMove(run, move, id);
  if (out.kind === "error") await run(`${MOVE}.cancel`, { id });
  return out;
}

/** Validate a draft move; a person who may not leaves it as a draft for a stock manager. */
export async function validateMove(
  run: Run,
  move: ModelMeta | undefined,
  id: string,
): Promise<MoveOutcome> {
  if (!mayValidate(move))
    return { kind: "draft", id, why: t("A stock manager validates it before the stock changes.") };
  const v = await run(`${MOVE}.validate`, { id });
  if (v.kind === "ok") return { kind: "done", id };
  if (v.kind === "approval")
    return { kind: "draft", id, why: t("Validating it waits for approval.") };
  return { kind: "error", message: v.message };
}

/** The first active location of a kind (receiving, scrap...), by name. */
export function firstLocation(rows: readonly Row[], kind: string): string {
  const of = rows
    .filter((r) => r.kind === kind && r.active !== false)
    .sort((a, b) => String(a.name ?? "").localeCompare(String(b.name ?? "")));
  return of[0]?.id ?? "";
}

/** The moves a document makes: a purchase order's receipts, a manufacturing order's production. */
export type SourceKind = "receipt" | "production";

/**
 * Whether a move that quotes a document's number is one of the document's: of its kind, or made
 * before moves had a kind (then a receipt leaves no place). Another move that only quotes the
 * number, a write-off say, is not.
 */
export const ofDocument = (m: Row, kind: SourceKind): boolean =>
  m.kind ? m.kind === kind : kind !== "receipt" || (!m.from_location_id && !!m.to_location_id);

/** The list of the moves that quote a document's number. */
export const movesLink = (
  linkTo: (model: string, opts?: { st?: string }) => string | null,
  origin: string,
): string | null =>
  linkTo(MOVE, {
    st: encodeState({ facets: [{ op: "is", f: "origin", v: [origin] }], group: [] }),
  });

/**
 * Validate the draft moves of a document (found by its number as their source document), when the
 * person may; a move of 0 units (nothing arrived on that line) is cancelled instead. `arrived` is
 * written as the day the goods moved on the moves that have none. `unread` says the moves could
 * not be read, so nothing is known about them.
 */
export async function settleMoves(
  run: Run,
  token: string,
  move: ModelMeta | undefined,
  origin: string,
  kind: SourceKind,
  arrived?: string,
): Promise<{ done: number; waiting: number; unread: boolean }> {
  const made = await search(token, MOVE, {
    filter: [
      { field: "origin", op: "eq", value: origin },
      { field: "state", op: "eq", value: "draft" },
    ],
    limit: 500,
  });
  let done = 0;
  let waiting = 0;
  if ("error" in made) return { done, waiting, unread: true };
  for (const m of made.rows.filter((r) => ofDocument(r, kind))) {
    if (Number(m.quantity ?? 0) === 0) {
      await run(`${MOVE}.cancel`, { id: m.id });
      continue;
    }
    if (arrived && !m.done_on) await run(`${MOVE}.update`, { id: m.id, done_on: arrived });
    const out = await validateMove(run, move, m.id);
    if (out.kind === "done") done++;
    else waiting++;
  }
  return { done, waiting, unread: false };
}
