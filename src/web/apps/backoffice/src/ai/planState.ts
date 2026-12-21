// What became of the plans the assistant proposed (audit UI4). A proposal card said "Waiting for your
// approval" for every plan id for ever, also after the plan was approved, rejected or had expired, so
// old chats piled up cards that claimed pending work. The state is read with `plan.get`, the
// command of the approvals page, as this person: one call for each id, once (a decided plan does not
// change again), and again after a short while for a plan that still waits. A read that fails says
// "unknown", and the card then words itself without a claim.
import { useEffect, useState } from "react";
import { planGet, type PlanStatus } from "../approvals/planApi.ts";

export type PlanState = PlanStatus | "unknown";

/** How long what was read for a plan that waits (or could not be read) is good for. */
const FRESH_MS = 20_000;

const seen = new Map<string, { state: PlanState; at: number }>();
const keyOf = (token: string, id: string) => `${token}\u0000${id}`;

const decided = (s: PlanState) => s !== "waiting" && s !== "unknown";

function due(token: string, id: string): boolean {
  const known = seen.get(keyOf(token, id));
  return !known || (!decided(known.state) && Date.now() - known.at > FRESH_MS);
}

async function read(token: string, id: string): Promise<void> {
  const r = await planGet(token, id);
  const status = r.ok ? (r.value as { status?: unknown }).status : undefined;
  const state: PlanState =
    status === "waiting" ||
    status === "approved" ||
    status === "rejected" ||
    status === "failed" ||
    status === "expired"
      ? status
      : "unknown";
  seen.set(keyOf(token, id), { state, at: Date.now() });
}

/** The state of each plan id, as far as it is known; `unknown` until it has been read. */
export function usePlanStates(token: string, ids: readonly string[]): Record<string, PlanState> {
  const [, again] = useState(0);
  const wanted = ids.join("\u0000");
  useEffect(() => {
    let live = true;
    void (async () => {
      for (const id of wanted ? wanted.split("\u0000") : []) {
        if (!live) return;
        if (!due(token, id)) continue;
        await read(token, id);
        if (live) again((n) => n + 1);
      }
    })();
    return () => {
      live = false;
    };
  }, [token, wanted]);
  return Object.fromEntries(
    ids.map((id) => [id, seen.get(keyOf(token, id))?.state ?? ("unknown" as PlanState)]),
  );
}
