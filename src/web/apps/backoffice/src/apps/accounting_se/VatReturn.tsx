// A Swedish VAT report shown as the return it prepares (momsdeklaration): box 49 at the top, then
// the boxes in the sections of the form with the labels of your box configuration, the amounts in
// the company's currency, and "Compute from ledger" while the report is a draft. It reads with
// `accounting_se_vat_box.search`, `accounting_se_vat_report_line.search` and
// `accounting_se_company.search`, and computes with `vat_computation.compute` (an agent may only
// dry-run it). UNVERIFIED, as the package is: the page says so. The return is filed in whole
// kronor, the öre dropped (SFF 2011:1261 22 kap. 1 §): each box is shown so, box 49 is worked out
// from those whole boxes, and the exact ledger amount stands beside them in small print.
import { useEffect, useState } from "react";
import { Button, Icon, Notice, fmt, t } from "@obop/ui";
import { notifySent } from "../../approvals/sent.ts";
import { call, search, type Row } from "../../api.ts";
import { useData } from "../../data.tsx";
import type { RecordExtProps } from "../../extensions.ts";
import { href } from "../../route.ts";
import { serverMessage } from "../../serverMessage.ts";
import { returnSections, type SectionKey } from "./boxes.ts";
import "./accounting_se.css";

const BOX = "accounting_se_vat_box";
const LINE = "accounting_se_vat_report_line";
const REPORT = "accounting_se_vat_report";
const CODE = "accounting_se_vat_code";

type Data = {
  boxes: Row[];
  lines: Row[];
  currency: string;
  gaps: Gaps;
};

/** A VAT code as a notice names it, and opens it. */
export type CodeName = { id: string; code: string; label: string };

/** What the VAT codes lack before the report can be computed (vat.rs). */
type Gaps = { tax: CodeName[]; vat: CodeName[]; base: CodeName[] };

function named(codes: readonly Row[]): CodeName[] {
  return codes
    .map((c) => ({ id: c.id, code: String(c.code ?? ""), label: String(c.label ?? "") }))
    .filter((c) => c.code)
    .sort((a, b) => (a.code < b.code ? -1 : a.code > b.code ? 1 : 0));
}

/** The VAT codes that feed a box but name no tax: no ledger line can carry them (the compute refuses).
 *  A code switched off that names no tax is left out by the compute, so it is not one of them. */
export function untaxedCodes(codes: readonly Row[]): CodeName[] {
  return named(
    codes.filter((c) => c.active !== false && (!!c.base_box_id || !!c.vat_box_id) && !c.tax_id),
  );
}

/** Codes with a tax that lack the VAT account or side for their VAT box, or the side for their
 *  base box: the compute refuses these too, switched off or not. */
export function unfinishedCodes(codes: readonly Row[]): { vat: CodeName[]; base: CodeName[] } {
  const taxed = codes.filter((c) => !!c.tax_id);
  return {
    vat: named(taxed.filter((c) => !!c.vat_box_id && (!c.vat_account_id || !c.vat_side))),
    base: named(taxed.filter((c) => !!c.base_box_id && !c.base_side)),
  };
}

/** A box of the return: whole kronor in minor units, the öre dropped toward zero. */
export function wholeKronor(minor: number): number {
  return Math.trunc(minor / 100) * 100 || 0;
}

/** Box 49 from the whole boxes: the output boxes less the input boxes. */
export function box49(lines: readonly Row[]): number {
  const boxes = new Map<string, { kind: string; sum: number }>();
  for (const l of lines) {
    const id = String(l.box_id ?? "");
    const had = boxes.get(id) ?? { kind: String(l.kind ?? ""), sum: 0 };
    had.sum += typeof l.amount === "number" ? l.amount : 0;
    boxes.set(id, had);
  }
  let total = 0;
  for (const { kind, sum } of boxes.values()) {
    if (kind === "output") total += wholeKronor(sum);
    else if (kind === "input") total -= wholeKronor(sum);
  }
  return total;
}

function sectionTitle(k: SectionKey): string {
  switch (k) {
    case "A":
      return t("A. Sales and withdrawals subject to VAT, without VAT");
    case "B":
      return t("B. Output VAT on sales and withdrawals");
    case "C":
      return t("C. Purchases subject to VAT where the buyer pays the VAT");
    case "D":
      return t("D. Output VAT on those purchases");
    case "H":
      return t("H. Imports");
    case "I":
      return t("I. Output VAT on imports");
    case "E":
      return t("E. Sales exempt from VAT, and sales abroad");
    case "F":
      return t("F. Input VAT");
    case "G":
      return t("G. VAT to pay or to get back");
    default:
      return t("Other boxes");
  }
}

/** One reason of a refused compute in the person's words. The reasons about vouchers, currencies
 *  and tax codes (vat_text.rs) come from the server in the person's language already. */
export function problemText(x: string, boxes: readonly Row[] = []): string {
  let m: RegExpExecArray | null;
  if ((m = /^code (.+): maps to a box but has no tax_id/.exec(x)))
    return t("VAT code {code} feeds a box but has no tax.", { code: m[1]! });
  if ((m = /^code (.+): (?:base_box_id|vat_box_id) names a box that does not exist$/.exec(x)))
    return t("VAT code {code} names a box that does not exist.", { code: m[1]! });
  if ((m = /^code (.+): base_box_id is set without base_side$/.exec(x)))
    return t("VAT code {code} has a box for its base but no side for it.", { code: m[1]! });
  if ((m = /^code (.+): vat_box_id is set without vat_account_id and vat_side$/.exec(x)))
    return t("VAT code {code} has a box for its VAT but no VAT account or no side for it.", {
      code: m[1]!,
    });
  if ((m = /^codes (.+) and (.+) use the same tax_id, so a line cannot tell them apart$/.exec(x)))
    return t("VAT codes {first} and {second} use the same tax, so a line cannot tell them apart.", {
      first: m[1]!,
      second: m[2]!,
    });
  if (
    (m =
      /^voucher (.+): a line on a VAT account has no tax_id and the move does not point to exactly one code$/.exec(
        x,
      ))
  )
    return t(
      "Voucher {voucher}: a line on a VAT account names no tax, and the voucher does not point to one VAT code.",
      { voucher: m[1]! },
    );
  if ((m = /^the sum of box (.+) overflows$/.exec(x))) {
    // The server names the box by its record id.
    const box = boxes.find((b) => b.id === m![1]);
    return t("The sum of box {box} is too large.", { box: String(box?.box ?? m[1]) });
  }
  if ((m = /^box (.+) is marked not used but receives an amount$/.exec(x)))
    return t("Box {box} is marked not used, but an amount lands in it.", { box: m[1]! });
  if (x.startsWith("no VAT code maps to a box:"))
    return t("No VAT code names a box yet. Add VAT boxes and VAT codes first.");
  return x;
}

export function VatReturnPanel({ row }: RecordExtProps) {
  const d = useData();
  const [data, setData] = useState<Data | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [reload, setReload] = useState(0);
  /** The server's reasons why the last compute was refused, one per line. */
  const [problems, setProblems] = useState<string[]>([]);
  /** The server's remarks on the last computation. */
  const [notes, setNotes] = useState<string[]>([]);

  useEffect(() => {
    let live = true;
    void (async () => {
      const [boxes, lines, company, codes] = await Promise.all([
        search(d.token, BOX, { limit: 500 }),
        search(d.token, LINE, {
          filter: [{ field: "report_id", op: "eq", value: row.id }],
          limit: 1000,
        }),
        typeof row.company_id === "string" && row.company_id
          ? search(d.token, "accounting_se_company", {
              filter: [{ field: "id", op: "eq", value: row.company_id }],
            })
          : Promise.resolve(null),
        search(d.token, CODE, { limit: 500 }),
      ]);
      if (!live) return;
      if ("error" in boxes) return setError(boxes.error);
      if ("error" in lines) return setError(lines.error);
      const cur = company && !("error" in company) ? company.rows[0]?.currency : undefined;
      setError("");
      setData({
        boxes: boxes.rows,
        lines: lines.rows,
        currency: typeof cur === "string" && /^[A-Z]{3}$/.test(cur) ? cur : "SEK",
        gaps:
          "error" in codes
            ? { tax: [], vat: [], base: [] }
            : { tax: untaxedCodes(codes.rows), ...unfinishedCodes(codes.rows) },
      });
    })();
    return () => {
      live = false;
    };
  }, [d.token, row.id, row.company_id, reload, d.mutations]);

  const draft = row.state === "draft";
  const exact = typeof row.vat_to_pay === "number" ? row.vat_to_pay : 0;
  const toPay = data ? box49(data.lines) : wholeKronor(exact);
  // One sign convention on the whole screen, the form's: box 49 below zero is VAT to get back.
  const money = (minor: number) => fmt.money(minor, data?.currency ?? "SEK");
  const kronor = (minor: number) =>
    fmt
      .number(wholeKronor(minor) / 100, {
        style: "currency",
        currency: data?.currency ?? "SEK",
        minimumFractionDigits: 0,
        maximumFractionDigits: 0,
      })
      .replace("-", "−");
  const codesHref = href({ app: "accounting_se", model: CODE });

  async function compute() {
    setBusy(true);
    const r = await call(d.token, "vat_computation.compute", { report: row.id });
    setBusy(false);
    setProblems([]);
    setNotes([]);
    if (
      r.kind === "error" &&
      (r.message.startsWith("not computed: ") || r.message.startsWith("no VAT code maps to a box:"))
    ) {
      // The configuration is not complete: say what, beside the button, not in a passing toast.
      setProblems(
        r.message
          .replace(/^not computed: /, "")
          .split("; ")
          .filter(Boolean),
      );
      return;
    }
    if (r.kind === "ok") {
      const v = r.value as { moves?: number; lines?: unknown[]; notes?: unknown[] };
      setNotes((v.notes ?? []).map(String));
      d.notify(
        t("Computed from {moves} posted entries: {boxes} boxes filled.", {
          moves: fmt.integer(v.moves ?? 0),
          boxes: fmt.integer(v.lines?.length ?? 0),
        }),
      );
      await Promise.all([d.changed(REPORT), d.changed(LINE)]);
      setReload((n) => n + 1);
    } else if (r.kind === "approval") notifySent(d.notify, r.planId);
    else d.notify(serverMessage(r.message), "error");
  }

  const codeHref = (id: string, field: string) =>
    href({ app: "accounting_se", model: CODE, id, field });
  // The codes the compute would refuse: named above the button, which waits for them.
  const gaps: [string, string, CodeName[]][] = data
    ? [
        [
          "tax_id",
          t("Choose a tax for these VAT codes, then the report can be computed."),
          data.gaps.tax,
        ],
        [
          "vat_account_id",
          t(
            "Give these VAT codes a VAT account and a side for the VAT, then the report can be computed.",
          ),
          data.gaps.vat,
        ],
        [
          "base_side",
          t("Give these VAT codes a side for the base, then the report can be computed."),
          data.gaps.base,
        ],
      ]
    : [];
  const open = gaps.filter(([, , codes]) => codes.length > 0);
  const gapped = open.length > 0;
  const hintId = `vat-hint-${row.id}`;

  const sections = data ? returnSections(data.boxes, data.lines, toPay) : [];
  const unverified = data ? data.boxes.filter((b) => b.review !== "verified").length : 0;

  return (
    <section className="vat-return" aria-labelledby={`vat-ret-${row.id}`}>
      <Notice tone="warning" title={t("Experimental: not verified against SKV 4700")}>
        {t(
          "Compare every box with the current form before you file. Nothing is sent to Skatteverket from here.",
        )}
      </Notice>

      <div className={`vat-49${toPay < 0 ? " refund" : ""}`}>
        <div className="vat-49-text">
          <span className="vat-box-no" aria-hidden="true">
            49
          </span>
          <div>
            <h2 id={`vat-ret-${row.id}`}>
              {toPay > 0 ? t("VAT to pay") : toPay < 0 ? t("VAT to get back") : t("No VAT to pay")}
            </h2>
            <p className="hint">
              {t("Box 49 of the return: output VAT minus input VAT; below zero you get it back.")}
            </p>
          </div>
        </div>
        <div>
          <strong className="vat-49-amount tabular">{kronor(toPay)}</strong>
          {exact !== toPay && (
            <small className="hint block tabular">
              {t("Exact amount in the ledger: {amount}", { amount: money(exact) })}
            </small>
          )}
        </div>
      </div>

      {draft && gapped && (
        <Notice tone="warning" title={t("Some VAT codes cannot be computed yet")}>
          {open.map(([field, words, codes]) => (
            <div key={field}>
              <p id={`vat-gap-${field}-${row.id}`}>{words}</p>
              <ul className="vat-untaxed" aria-labelledby={`vat-gap-${field}-${row.id}`}>
                {codes.map((c) => (
                  <li key={c.id}>
                    <a className="btn small vat-code" href={codeHref(c.id, field)}>
                      {`${c.code} ${c.label}`.trim()}
                    </a>
                  </li>
                ))}
              </ul>
            </div>
          ))}
          <a className="btn vat-fix" href={codesHref}>
            {t("Open VAT codes")}
          </a>
        </Notice>
      )}
      {draft && !gapped && problems.length > 0 && (
        <Notice tone="danger" title={t("Not computed: the VAT configuration is not complete")}>
          <ul className="vat-problems">
            {problems.map((x) => (
              <li key={x}>{problemText(x, data?.boxes)}</li>
            ))}
          </ul>
          <a className="btn vat-fix" href={codesHref}>
            {t("Open VAT codes")}
          </a>
        </Notice>
      )}
      {draft && notes.length > 0 && (
        <Notice tone="info" title={t("Notes on this computation")}>
          <ul className="vat-problems">
            {notes.map((x) => (
              <li key={x}>{x}</li>
            ))}
          </ul>
        </Notice>
      )}
      {draft && (
        <div className="vat-compute">
          <Button
            icon="replay"
            loading={busy}
            // A code with a gap is refused by the server: say so above instead of asking it.
            disabled={!data || gapped}
            aria-describedby={gapped ? hintId : undefined}
            onClick={() => void compute()}
          >
            {t("Compute from ledger")}
          </Button>
          <p className="hint" id={hintId}>
            {gapped
              ? t("First complete the VAT codes named above.")
              : t(
                  "Sums the posted entries of the period by your VAT codes and replaces the boxes of this draft.",
                )}
          </p>
        </div>
      )}

      {error ? (
        <p className="hint">{error}</p>
      ) : !data ? (
        <div className="vat-wait" aria-busy="true" aria-label={t("Loading")}>
          <span className="skel" />
          <span className="skel short" />
        </div>
      ) : sections.length === 0 ? (
        <p className="hint">
          {t("No VAT box is set up yet. Add the boxes under Configuration, VAT boxes.")}
        </p>
      ) : (
        <div className="vat-sections">
          {sections.map((s) => (
            <section key={s.key} className="vat-section" aria-label={sectionTitle(s.key)}>
              <h3 className="overline">{sectionTitle(s.key)}</h3>
              <ul>
                {s.rows.map((b) => (
                  <li key={b.id} className={b.box === "49" ? "vat-row total" : "vat-row"}>
                    <span className="vat-box-no">{b.box}</span>
                    <span className="vat-label">
                      {b.label}
                      {!b.verified && (
                        <span className="vat-unverified" title={t("This box is not verified yet")}>
                          <Icon name="warning" size={12} />
                          {t("Unverified")}
                        </span>
                      )}
                    </span>
                    <span
                      className={`vat-amount tabular${b.filled ? "" : " vat-none"}`}
                      title={b.vouchers || undefined}
                    >
                      {b.filled ? kronor(b.box === "49" ? toPay : b.amount) : "—"}
                      {b.filled && b.box !== "49" && b.amount !== wholeKronor(b.amount) && (
                        <small className="hint block">{money(b.amount)}</small>
                      )}
                    </span>
                  </li>
                ))}
              </ul>
            </section>
          ))}
          {unverified > 0 && (
            <p className="hint vat-foot">
              {t("{count} boxes of your configuration are not verified yet.", {
                count: fmt.integer(unverified),
              })}
            </p>
          )}
        </div>
      )}
    </section>
  );
}
