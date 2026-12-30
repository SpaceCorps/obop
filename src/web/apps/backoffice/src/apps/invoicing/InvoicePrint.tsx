// A customer invoice or credit note as a printable page (`#/invoicing/print?id=…`): the brand, the
// customer, the dates and references, the lines and the total on a sheet of paper, and a Print
// button that opens the browser's print dialog (where "Save as PDF" makes a PDF). It only reads:
// `invoice.search`, `invoice_line.search`, `party.search`, `sale_order.search` and, for a credit
// note made before it named its invoice, `invoice_posting.get`, the calls an agent makes for the
// same data (OR-4).
import { useEffect, useState } from "react";
import { Button, Icon, InstanceLogo, fmt, getCurrency, pageBrand, t, tx } from "@obop/ui";
import { call, search, type Row } from "../../api.ts";
import { useData } from "../../data.tsx";
import { formatDate, optionLabel } from "../../format.ts";
import { fieldTitle } from "../../labels.ts";
import { href, type Go } from "../../route.ts";
import { invoiceTotals, vatOf } from "./totals.ts";
import "./invoicing.css";

type Loaded =
  | { state: "loading" }
  | { state: "missing" }
  | { state: "error"; message: string }
  | {
      state: "ok";
      invoice: Row;
      lines: Row[];
      party?: Row;
      order?: Row;
      seller?: Row;
      credited: string;
    };

async function first(token: string, model: string, id: unknown): Promise<Row | undefined> {
  if (typeof id !== "string" || !id) return undefined;
  const r = await search(token, model, { filter: [{ field: "id", op: "eq", value: id }] });
  return "error" in r ? undefined : r.rows[0];
}

/** The company the invoice is from, where a country package keeps one; else the brand alone. */
async function company(token: string): Promise<Row | undefined> {
  const r = await search(token, "accounting_se_company", { limit: 1 });
  return "error" in r ? undefined : r.rows[0];
}

/** Every line of the invoice, a page at a time: a sheet never leaves one out without a word. */
async function allLines(token: string, id: string): Promise<Row[] | string> {
  const lines: Row[] = [];
  for (;;) {
    const r = await search(token, "invoice_line", {
      filter: [{ field: "invoice_id", op: "eq", value: id }],
      limit: 1000,
      offset: lines.length,
    });
    if ("error" in r) return r.error;
    lines.push(...r.rows);
    if (r.rows.length === 0 || lines.length >= r.total) return lines;
  }
}

const text = (v: unknown) => (typeof v === "string" ? v : "");

/** A credit note takes an invoice back: it names the one, or its total is below zero. */
const isCredit = (invoice: Row) => !!text(invoice.credit_of) || Number(invoice.total_minor) < 0;

/** The number of the invoice a credit note takes back: its own link, else the one of its entry. */
async function creditedNumber(token: string, invoice: Row): Promise<string> {
  if (!isCredit(invoice)) return "";
  let of = text(invoice.credit_of);
  if (!of) {
    const r = await call(token, "invoice_posting.get", { invoice: invoice.id });
    if (r.kind === "ok") of = text((r.value as { credit_of?: unknown }).credit_of);
  }
  return text((await first(token, "invoice", of))?.number);
}

export function InvoicePrint({ app, id, go }: { app: string; id: string; go: Go }) {
  const d = useData();
  const [data, setData] = useState<Loaded>({ state: "loading" });

  useEffect(() => {
    let live = true;
    void (async () => {
      const inv = await search(d.token, "invoice", {
        filter: [{ field: "id", op: "eq", value: id }],
      });
      if (!live) return;
      if ("error" in inv) return setData({ state: "error", message: inv.error });
      const invoice = inv.rows[0];
      if (!invoice) return setData({ state: "missing" });
      const [lines, party, order, credited, seller] = await Promise.all([
        allLines(d.token, id),
        first(d.token, "party", invoice.party_id),
        first(d.token, "sale_order", invoice.sale_order_id),
        creditedNumber(d.token, invoice),
        d.models.has("accounting_se_company") ? company(d.token) : undefined,
      ]);
      if (!live) return;
      if (typeof lines === "string") return setData({ state: "error", message: lines });
      setData({ state: "ok", invoice, lines, party, order, credited, seller });
    })();
    return () => {
      live = false;
    };
  }, [d.token, d.models, id]);

  const back = () => go({ app, model: "invoice", id, full: "1" });
  const invoiceModel = d.models.get("invoice")?.model;
  const stateField = invoiceModel?.fields.find((f) => f.name === "state");

  return (
    <section className="main panel inv-print" aria-label={t("Print invoice")}>
      <div className="content">
        <div className="inv-toolbar">
          <Button variant="ghost" icon="chevron-left" onClick={back}>
            {t("Back to the invoice")}
          </Button>
          <Button
            variant="primary"
            icon="printer"
            disabled={data.state !== "ok"}
            onClick={() => window.print()}
          >
            {t("Print or save as PDF")}
          </Button>
        </div>
        {data.state === "loading" ? (
          <div className="inv-sheet inv-wait" aria-busy="true" aria-label={t("Loading")} />
        ) : data.state === "missing" ? (
          <p className="hint">
            {t("This invoice does not exist or you may not read it.")}{" "}
            <a href={href({ app, model: "invoice" })}>{t("Back to the invoices")}</a>
          </p>
        ) : data.state === "error" ? (
          <p className="hint">{data.message}</p>
        ) : (
          <Sheet {...data} stateLabel={optionLabel(String(data.invoice.state ?? ""), stateField)} />
        )}
      </div>
    </section>
  );
}

function Sheet(p: {
  invoice: Row;
  lines: Row[];
  party?: Row;
  order?: Row;
  seller?: Row;
  credited: string;
  stateLabel: string;
}) {
  const d = useData();
  const { invoice, lines } = p;
  const fields = d.models.get("invoice")?.model.fields ?? [];
  const title = isCredit(invoice) ? tx("printed document", "Credit note") : t("Invoice");
  // A posted invoice prints its customer as it was when it was posted; one posted before that was
  // kept, and a draft, print the contact as it is.
  const kept = invoice.state === "posted" && !!text(invoice.customer_name);
  const customer = kept
    ? { name: invoice.customer_name, email: "", taxId: invoice.customer_tax_id }
    : { name: p.party?.name, email: p.party?.email, taxId: p.party?.tax_id };
  // The dates and references the invoice has, each under the name of its field.
  const fact = (name: string, shown: (v: unknown) => string) => {
    const f = fields.find((x) => x.name === name);
    const v = invoice[name];
    return f && typeof v === "string" && v ? (
      <div key={name}>
        <dt>{fieldTitle(f)}</dt>
        <dd>{shown(v)}</dd>
      </div>
    ) : null;
  };
  const currency =
    typeof invoice.currency === "string" && /^[A-Z]{3}$/.test(invoice.currency)
      ? invoice.currency
      : getCurrency();
  const money = (minor: unknown) => fmt.money(Number(minor) || 0, currency);
  const totals = invoiceTotals(lines);
  const net = Number(invoice.total_minor ?? totals.total);
  const tax = vatOf(net, invoice.vat_percent);
  const seller = p.seller;
  const number = typeof invoice.number === "string" && invoice.number ? invoice.number : "";
  const state = String(invoice.state ?? "");
  const brand = pageBrand();
  const orderName = p.order ? d.recordLabel("sale_order", p.order) : "";
  return (
    <article className="inv-sheet" aria-label={number || t("Draft invoice")}>
      {state !== "posted" && (
        <p className="inv-stamp" role="note">
          <Icon name="warning" size={16} />
          {state === "cancelled"
            ? t("Cancelled: this is not a valid invoice.")
            : t("Draft: not a valid invoice until it is posted and numbered.")}
        </p>
      )}
      <header className="inv-head">
        <div className="inv-brand">
          <InstanceLogo variant="full" size={32} />
        </div>
        <div className="inv-title">
          <h1>{title}</h1>
          <p className="inv-number">{number || t("Draft")}</p>
        </div>
      </header>

      <section className="inv-parties">
        <div>
          <h2 className="inv-label">{t("Bill to")}</h2>
          <p className="inv-party-name">{String(customer.name ?? "—")}</p>
          {!!text(invoice.customer_address) && (
            <p className="inv-lined">{text(invoice.customer_address)}</p>
          )}
          {!!customer.email && <p>{String(customer.email)}</p>}
          {!!customer.taxId && <p>{t("VAT ID {id}", { id: String(customer.taxId) })}</p>}
        </div>
        <dl className="inv-facts">
          <div>
            <dt>{t("Invoice number")}</dt>
            <dd>{number || "—"}</dd>
          </div>
          {fact("issue_date", formatDate)}
          {fact("due_date", formatDate)}
          {p.credited && (
            <div>
              <dt>{tx("printed document", "Credits invoice")}</dt>
              <dd>{p.credited}</dd>
            </div>
          )}
          {orderName && (
            <div>
              <dt>{t("Sales order")}</dt>
              <dd>{orderName}</dd>
            </div>
          )}
          {fact("our_reference", String)}
          {fact("their_reference", String)}
          <div>
            <dt>{t("Status")}</dt>
            <dd>{p.stateLabel}</dd>
          </div>
          <div>
            <dt>{t("Currency")}</dt>
            <dd>{currency}</dd>
          </div>
        </dl>
      </section>

      <table className="inv-lines">
        <thead>
          <tr>
            <th scope="col">{t("Description")}</th>
            <th scope="col" className="num">
              {t("Quantity")}
            </th>
            <th scope="col" className="num">
              {t("Unit price")}
            </th>
            <th scope="col" className="num">
              {t("Amount")}
            </th>
          </tr>
        </thead>
        <tbody>
          {lines.length === 0 ? (
            <tr>
              <td colSpan={4} className="inv-empty">
                {t("No lines yet.")}
              </td>
            </tr>
          ) : (
            lines.map((l) => (
              <tr key={l.id}>
                <td>
                  {String(
                    l.description ||
                      (l.product_id ? d.refText("product", String(l.product_id)) : "") ||
                      "—",
                  )}
                </td>
                <td className="num">{fmt.integer(Number(l.quantity) || 0)}</td>
                <td className="num">{money(l.unit_price_minor)}</td>
                <td className="num">{money(totals.amountOf(l))}</td>
              </tr>
            ))
          )}
        </tbody>
      </table>

      <dl className="inv-total">
        {tax && (
          <>
            <div className="inv-sub">
              <dt>{t("Total excluding VAT")}</dt>
              <dd>{money(net)}</dd>
            </div>
            <div className="inv-sub">
              <dt>{t("VAT {rate} %", { rate: fmt.number(tax.bp / 100) })}</dt>
              <dd>{money(tax.vat)}</dd>
            </div>
          </>
        )}
        <div className="inv-grand">
          <dt>{t("Total")}</dt>
          <dd>{money(net + (tax?.vat ?? 0))}</dd>
        </div>
      </dl>

      {!!text(invoice.payment_info) && (
        <section>
          <h2 className="inv-label">{t("Payment details")}</h2>
          <p className="inv-lined">{text(invoice.payment_info)}</p>
        </section>
      )}

      {seller && (
        <section className="inv-seller">
          <p className="inv-party-name">{text(seller.name)}</p>
          <p className="inv-lined">{text(seller.address)}</p>
          {!!text(seller.org_number) && (
            <p>{t("Organisation number {id}", { id: text(seller.org_number) })}</p>
          )}
          {!!text(seller.vat_number) && <p>{t("VAT ID {id}", { id: text(seller.vat_number) })}</p>}
          {seller.f_skatt === true && <p>{t("Approved for F-tax")}</p>}
          {!!text(seller.contact_email) && <p>{text(seller.contact_email)}</p>}
        </section>
      )}

      <footer className="inv-foot">
        {brand?.name ? (
          <span>{t("Thank you for your business. {name}", { name: brand.name })}</span>
        ) : (
          <span>{t("Thank you for your business.")}</span>
        )}
      </footer>
    </article>
  );
}
