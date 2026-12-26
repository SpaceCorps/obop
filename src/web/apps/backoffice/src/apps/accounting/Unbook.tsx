// "Undo booking" on a bank transaction that `bank_matching.book` booked (docs/ISSUES.md Q11): the
// server cancels the draft entry, unmatches the transaction, frees the item it paid and deletes the
// link in one call (`bank_matching.unbook`), so the invoice can be paid again. An entry reversed and
// offset stays as it is. Shown while the booking can be taken back and the transaction is not
// reconciled.
import { useEffect, useState } from "react";
import { Button, t } from "@obop/ui";
import { notifySent } from "../../approvals/sent.ts";
import { call } from "../../api.ts";
import { useData } from "../../data.tsx";
import type { RecordExtProps } from "../../extensions.ts";
import { serverMessage } from "../../serverMessage.ts";

const MOVE = "accounting_move";

export function UnbookButton({ row, busy }: RecordExtProps) {
  const d = useData();
  // The booking that can be taken back, with the state of its entry; null: nothing to undo.
  const [state, setState] = useState<string | null>(null);
  const [running, setRunning] = useState(false);
  useEffect(() => {
    let live = true;
    setState(null);
    if (row.state === "reconciled") return;
    void call(d.token, "bank_matching.get", { bank_line: row.id }).then((r) => {
      if (!live || r.kind !== "ok") return;
      const v = r.value as { undoable?: boolean; move_state?: string };
      setState(v.undoable ? (v.move_state ?? "") : null);
    });
    return () => {
      live = false;
    };
  }, [d.token, row.id, row.state, d.mutations]);
  if (state === null) return null;
  const undo = async () => {
    const ok = await d.confirm(
      state === "draft"
        ? t(
            "Undo this booking? Its draft entry is cancelled and the transaction is unmatched, so the invoice can be paid again.",
          )
        : t(
            "Undo this booking? The transaction is unmatched, so the invoice can be paid again. The entries in the ledger stay as they are.",
          ),
      t("Undo booking"),
    );
    if (!ok) return;
    setRunning(true);
    const r = await d.run("bank_matching.unbook", { bank_line: row.id });
    setRunning(false);
    if (r.kind === "approval") return notifySent(d.notify, r.planId);
    if (r.kind !== "ok") return d.notify(serverMessage(r.message), "error");
    d.notify(t("Booking undone"), "ok");
    await Promise.all([d.changed("accounting_bank_statement_line"), d.changed(MOVE)]);
  };
  return (
    <Button icon="undo" disabled={busy || running} loading={running} onClick={() => void undo()}>
      {t("Undo booking")}
    </Button>
  );
}
