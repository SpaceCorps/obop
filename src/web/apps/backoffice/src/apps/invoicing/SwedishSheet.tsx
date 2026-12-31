// The invoice of a Swedish company (one with an `accounting_se_company` record), laid out as a
// Swedish consultant invoice: the seller top left, FAKTURA and the number top right, the customer
// beside the dates and references, the lines, the totals, how to pay and the registration numbers
// at the foot. It is written in Swedish whatever language the person reading the screen uses.
import { fmt } from "@obop/ui";
import type { Row } from "../../api.ts";
import { invoiceTotals, vatOf } from "./totals.ts";

const text = (v: unknown) => (typeof v === "string" ? v : "");

const amount = (minor: number) =>
  new Intl.NumberFormat("sv-SE", { minimumFractionDigits: 2, maximumFractionDigits: 2 })
    .format(minor / 100)
    .replace("−", "-");

/** `2026-12-31` as `26-12-31`. */
const short = (date: unknown) => text(date).slice(2);

function terms(issued: unknown, due: unknown): string {
  const days = Math.round((Date.parse(text(due)) - Date.parse(text(issued))) / 86_400_000);
  return Number.isFinite(days) && days >= 0 ? `${days} dagar netto` : "";
}

const PAY_LABELS: Record<string, string> = {
  iban: "Iban",
  bic: "Bic",
  "bic/swift": "Bic",
  swift: "Bic",
  bankgiro: "Bankgiro",
  plusgiro: "Plusgiro",
  account: "Konto",
  konto: "Konto",
};

/** One line of the payment details: `IBAN SE12 …` as a label and its value, else the line. */
function PayLine({ line }: { line: string }) {
  const [first = "", ...rest] = line.split(/\s+/);
  const label = PAY_LABELS[first.toLowerCase()];
  return label && rest.length > 0 ? (
    <p className="se-kv">
      <span>{label}:</span>
      <span>{rest.join(" ")}</span>
    </p>
  ) : (
    <p>{line}</p>
  );
}

export function SwedishSheet(p: {
  invoice: Row;
  lines: Row[];
  seller: Row;
  customer: { name: unknown; taxId: unknown };
  credit: boolean;
  credited: string;
}) {
  const { invoice, lines, seller, customer, credit } = p;
  const totals = invoiceTotals(lines);
  const net = Number(invoice.total_minor ?? totals.total);
  const tax = vatOf(net, invoice.vat_percent);
  const currency = text(invoice.currency) || "SEK";
  const number = text(invoice.number);
  const draft = invoice.state !== "posted";
  const title = credit ? "KREDITFAKTURA" : "FAKTURA";
  const meta: [string, string][] = [
    ["Faktura nr.:", number],
    ["Fakturadatum:", short(invoice.issue_date)],
    ["Förfallodag:", short(invoice.due_date)],
    ["Betalningsvillkor:", credit ? "" : terms(invoice.issue_date, invoice.due_date)],
    ["Krediterar faktura:", p.credited],
    ["Er referens:", text(invoice.their_reference)],
    ["Vår referens:", text(invoice.our_reference)],
  ];
  const ids = [
    text(seller.org_number) && `Org.nr ${text(seller.org_number)}`,
    text(seller.vat_number) && `Momsreg.nr ${text(seller.vat_number)}`,
    seller.f_skatt === true && "Godkänd för F-skatt",
  ].filter(Boolean);
  const pay = text(invoice.payment_info)
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
  return (
    <article className="inv-sheet se" aria-label={number || title} lang="sv">
      {draft && (
        <p className="se-watermark" role="note">
          {invoice.state === "cancelled" ? "MAKULERAD" : "UTKAST"}
        </p>
      )}
      <header className="se-head">
        <div>
          <p className="se-company">{text(seller.name)}</p>
          <p className="se-muted inv-lined">{text(seller.address)}</p>
        </div>
        <div className="se-title">
          <h1>{title}</h1>
          <p className="se-muted">{number || "UTKAST"}</p>
        </div>
      </header>

      <div className="se-cols">
        <div>
          <h2 className="se-label">Kundadress</h2>
          <p className="se-customer">{text(customer.name) || "—"}</p>
          <p className="inv-lined">{text(invoice.customer_address)}</p>
        </div>
        <dl className="se-meta">
          {meta
            .filter(([, value]) => value)
            .map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd>{value}</dd>
              </div>
            ))}
        </dl>
      </div>

      <table className="se-lines">
        <thead>
          <tr>
            <th scope="col">Beskrivning</th>
            <th scope="col" className="num">
              Mängd
            </th>
            <th scope="col">Enhet</th>
            <th scope="col" className="num">
              A pris
            </th>
            <th scope="col" className="num">
              Belopp ({currency})
            </th>
          </tr>
        </thead>
        <tbody>
          {lines.map((l) => (
            <tr key={l.id}>
              <td>{text(l.description)}</td>
              <td className="num">{fmt.integer(Number(l.quantity) || 0)}</td>
              <td>{text(l.unit)}</td>
              <td className="num">{amount(Number(l.unit_price_minor) || 0)}</td>
              <td className="num">{amount(totals.amountOf(l))}</td>
            </tr>
          ))}
        </tbody>
      </table>

      <dl className="se-totals">
        <div>
          <dt>Summa:</dt>
          <dd>{amount(net)}</dd>
        </div>
        {tax && (
          <div>
            <dt>Mervärdeskatt {String(tax.bp / 100).replace(".", ",")}%</dt>
            <dd>{amount(tax.vat)}</dd>
          </div>
        )}
        <div>
          <dt>Öresutjämning:</dt>
          <dd>{amount(0)}</dd>
        </div>
        <div className="se-grand">
          <dt>Total SUMMA:</dt>
          <dd>
            {amount(net + (tax?.vat ?? 0))} {currency}
          </dd>
        </div>
      </dl>

      {pay.length > 0 && (
        <section className="se-pay">
          <h2 className="se-label">Betalningsuppgifter</h2>
          {pay.map((line) => (
            <PayLine key={line} line={line} />
          ))}
        </section>
      )}

      <footer className="se-fine">
        <p>
          Efter förfallodag debiteras dröjsmålsränta enligt räntelagen.
          <br />
          Eventuella invändningar mot denna faktura skall ske inom 10 dagar.
        </p>
        <p className="se-foot">{ids.join("  ·  ")}</p>
      </footer>
    </article>
  );
}
