// The journal entry of a posted invoice (owner ruling of 2026-11-17: a posted invoice books its
// entry). `invoice_posting.get` says whether the invoice has one; when it has none (booking on post
// was off or not set up when it was posted, it was posted before, or its entry no longer stands),
// "Book to ledger" runs
// `invoice_posting.create_move` with the company's booking settings and the issue date. Shown only
// where the accounting package is installed and the person may read the ledger.
import { useEffect, useState } from "react";
import { Button, Notice, t } from "@obop/ui";
import { notifySent } from "../../approvals/sent.ts";
import { call } from "../../api.ts";
import { useData } from "../../data.tsx";
import type { RecordExtProps } from "../../extensions.ts";
import { serverMessage } from "../../serverMessage.ts";
import "./invoicing.css";

const MOVE = "accounting_move";

const BANK_LINE = "accounting_bank_statement_line";

type Link = {
  booked: boolean;
  move_id?: string;
  /** The state of the entry, also of one that no longer stands (`missing` when deleted). */
  move_state?: string;
  move_number?: string;
  /** Not booked: the bank transaction that paid the invoice to another account. */
  paid_by?: string;
  /** A credit note: the invoice it credits. Its entry is made with the credit, not booked here. */
  credit_of?: string;
};

export function LedgerPanel({ row, busy }: RecordExtProps) {
  const d = useData();
  const [link, setLink] = useState<Link | null | undefined>(undefined);
  const [running, setRunning] = useState(false);
  const ledger = d.models.has(MOVE);
  const posted = row.state === "posted";
  useEffect(() => {
    let live = true;
    setLink(undefined);
    if (!ledger || !posted) return;
    void call(d.token, "invoice_posting.get", { invoice: row.id }).then((r) => {
      if (!live) return;
      // Not booked, and forbidden (no ledger group), look alike here: no entry to show.
      setLink(r.kind === "ok" ? (r.value as Link) : null);
    });
    return () => {
      live = false;
    };
  }, [d.token, row.id, ledger, posted, d.mutations]);
  // Without the ledger group the person cannot book either: nothing to offer.
  const canBook = d.models.get(MOVE)?.model.can_create ?? false;
  if (!ledger || !posted || link === undefined || (!link?.booked && !canBook)) return null;
  const href = link?.booked ? d.linkTo(MOVE, { id: link.move_id }) : null;
  if (link?.booked)
    return (
      <div className="inv-ledger">
        <Notice
          tone={link.move_state === "reversed" ? "warning" : "success"}
          action={
            href ? (
              <a className="btn small" href={href}>
                {t("Open entry")}
              </a>
            ) : undefined
          }
        >
          {link.move_state === "posted"
            ? t("Booked to the ledger as entry {number}.", { number: link.move_number ?? "" })
            : link.move_state === "reversed"
              ? t("Its journal entry was reversed. Post the opposite entry to finish the reversal.")
              : t("Booked to the ledger as a draft entry. An approver posts it.")}
        </Notice>
      </div>
    );
  const book = async () => {
    setRunning(true);
    const r = await d.run("invoice_posting.create_move", { invoice: row.id });
    setRunning(false);
    if (r.kind === "approval") return notifySent(d.notify, r.planId);
    if (r.kind !== "ok") return d.notify(serverMessage(r.message), "error");
    d.notify(t("Booked as a draft entry"), "ok");
    await d.changed(MOVE);
  };
  // Booking it now would count the sale twice: its payment was booked past the ledger.
  if (link?.paid_by) {
    const to = d.linkTo(BANK_LINE, { id: link.paid_by });
    return (
      <div className="inv-ledger">
        <Notice
          tone="warning"
          action={
            to ? (
              <a className="btn small" href={to}>
                {t("Open transaction")}
              </a>
            ) : undefined
          }
        >
          {t(
            "Its payment was booked without a journal entry for the invoice. Undo that booking before booking the invoice, or the sale counts twice.",
          )}
        </Notice>
      </div>
    );
  }
  const gone = link?.move_state;
  return (
    <div className="inv-ledger">
      <Notice
        tone={gone ? "warning" : "info"}
        action={
          link?.credit_of ? undefined : (
            <Button size="sm" loading={running} disabled={busy} onClick={() => void book()}>
              {t("Book to ledger")}
            </Button>
          )
        }
      >
        {gone === "cancelled"
          ? t("Its journal entry was cancelled.")
          : gone === "reversed"
            ? t("Its journal entry was reversed.")
            : gone === "missing"
              ? t("Its journal entry was deleted.")
              : t("Not booked to the ledger yet.")}
      </Notice>
    </div>
  );
}
