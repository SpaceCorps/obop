// The bank reconciliation screen (`#/accounting/accounting_bank_statement_line?view=reconcile`):
// the bank transactions still to match on the left, what they can be matched to on the right, and
// one click to match. Everything it does is a command an agent can call as well (OR-4):
// - candidates: `accounting_move_line.search` (open items of the same amount on receivable,
//   payable and reconciled accounts, and the entry lines on the journal's bank account, which are no
//   open items but are what a transaction is matched to) and `bank_matching.suggest`
//   (posted invoices of the same amount). A bank account in another currency than the books
//   offers none: amounts are not converted;
// - Match: `accounting_bank_statement_line.update` (the journal item) then `.match`, two calls so
//   that the state moves by itself (D48). An undone match leaves the item named on the transaction,
//   so an entry is used while a transaction that names it is matched or reconciled, as the server
//   counts it, or is booked as it and still to match;
// - Book: `bank_matching.book` writes a draft entry, bank account against the account chosen,
//   then the transaction is matched to the entry's bank line as above;
// - Pay an open item: the transaction first records the item it settles (`settles_line_id`,
//   unique, so the server refuses a second payment of the same item), then it is booked as above.
//   An item that a transaction settles is not offered again.
// When it could not be read which entries are used, nothing is proposed: the screen says so and
// offers to try again. Booking to an account by hand goes on.
// Keyboard: j and k (or the arrow keys) move between transactions, Enter runs the first proposal
// when it was pressed on this screen and not on a link or a button.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, Icon, Notice, Select, fmt, getCurrency, t } from "@obop/ui";
import { notifySent } from "../../approvals/sent.ts";
import { aggregate, call, search, type Row, type ServerFilter } from "../../api.ts";
import { useData } from "../../data.tsx";
import type { ModelPageProps } from "../../extensions.ts";
import { formatDate } from "../../format.ts";
import { useMedia } from "../../media.ts";
import { href } from "../../route.ts";
import { serverMessage } from "../../serverMessage.ts";
import { bookAccounts } from "./book.ts";
import { BANK_LINE, RECONCILE } from "./links.ts";
import "./accounting.css";

const MOVE = "accounting_move";
const ITEM = "accounting_move_line";
const JOURNAL = "accounting_journal";
const ACCOUNT = "accounting_account";

/** A proposal for one bank transaction. */
type Proposal =
  | { kind: "item"; item: Row; move?: Row; onBank: boolean }
  | {
      kind: "invoice";
      invoiceId: string;
      number: string;
      reference: boolean;
      /** The invoice has a ledger move, so its receivable item is there to be paid. */
      inLedger: boolean;
      /** The account of that item, which the payment is booked to. */
      accountId: string;
    };

type Loaded<T> =
  | { state: "loading" }
  | { state: "error"; message: string }
  | { state: "ok"; value: T };

const money = (minor: unknown, currency: string) =>
  fmt.money(Number(minor) || 0, currency).replace(/^-/, "−");

const typing = (el: EventTarget | null) =>
  el instanceof HTMLElement && !!el.closest("input, select, textarea, [contenteditable]");

/** What Enter works by itself: a link is followed, a button is pressed. */
const PRESSED = "a[href], button, summary, [role=button], [role=link]";

/**
 * Whether Enter was pressed for the screen itself: on nothing in particular (the page, or a wrapper
 * around the screen) or on a part of the screen that does nothing of its own. Anywhere else it
 * belongs to what it was pressed on, such as a link of the sidebar or an entry of a menu.
 */
const forScreen = (el: EventTarget | null, screen: Element | null) =>
  el instanceof Element &&
  !!screen &&
  (el.contains(screen) || (screen.contains(el) && !el.closest(PRESSED)));

/** The account types whose entry lines are open items to pay or to be paid. */
const OPEN = ["asset_receivable", "liability_payable"];

/** How many open items a transaction is offered. */
const ITEMS = 20;

/** How many other transactions are asked what they are booked as, for each one that is opened. */
const ASKED = 20;

/** The entry a transaction is booked as: "" for none, null when it is one too many to ask about. */
type BookedAs = (bankLine: string) => Promise<string | null | { error: string }>;

/** Asks `bank_matching.get`, once for each transaction: `own`, and at most `ASKED` others. */
function bookings(token: string, own: string): BookedAs {
  const asked = new Map<string, ReturnType<BookedAs>>();
  return (id) => {
    const known = asked.get(id);
    if (known) return known;
    if (id !== own && asked.size - Number(asked.has(own)) >= ASKED) return Promise.resolve(null);
    const answer = call(token, "bank_matching.get", { bank_line: id }).then((r) =>
      r.kind === "ok"
        ? String((r.value as { move_id?: string }).move_id ?? "")
        : { error: r.kind === "error" ? r.message : "" },
    );
    asked.set(id, answer);
    return answer;
  };
}

/**
 * The transactions that use one of these items: those matched or reconciled to it, and of the
 * others that only name it those that are booked as its entry, or may be. An error when one of
 * these answers fails.
 */
async function usersOf(
  token: string,
  items: Row[],
  own: string,
  bookedAs: BookedAs,
): Promise<{ rows: Row[] } | { error: string }> {
  const named: Row[] = [];
  for (let total = 1; named.length < total;) {
    const page = await search(token, BANK_LINE, {
      filter: [{ field: "move_line_id", op: "in", value: items.map((i) => i.id) }],
      limit: 500,
      offset: named.length,
    });
    if ("error" in page) return page;
    named.push(...page.rows);
    total = page.rows.length ? page.total : 0;
  }
  const users = named.filter((r) => r.state !== "unmatched");
  const used = new Set(users.map((r) => r.move_line_id));
  const mine = named.find((r) => r.id === own)?.move_line_id;
  const others = named
    .filter((r) => r.state === "unmatched" && r.id !== own && !used.has(r.move_line_id))
    // The item this transaction names itself is the likeliest, so it is asked about first.
    .sort((a, b) => Number(b.move_line_id === mine) - Number(a.move_line_id === mine));
  const entries = await Promise.all(others.map((r) => bookedAs(r.id)));
  const moveOf = new Map<unknown, unknown>(items.map((i) => [i.id, i.move_id]));
  for (const [i, r] of others.entries()) {
    const entry = entries[i] ?? null;
    if (entry !== null && typeof entry === "object") return entry;
    if (entry === null || (entry && entry === moveOf.get(r.move_line_id))) users.push(r);
  }
  return { rows: users };
}

/**
 * The open items of this amount on these accounts: read page by page past those another
 * transaction is matched to or pays already, so that they never hide an open one. An error when it
 * cannot be read which those are.
 */
async function openItems(
  token: string,
  side: "debit" | "credit",
  amount: number,
  accounts: string[],
  only: ServerFilter,
  users: (items: Row[]) => Promise<{ rows: Row[] } | { error: string }>,
): Promise<Row[] | { error: string }> {
  const open: Row[] = [];
  for (let offset = 0; accounts.length && open.length < ITEMS; offset += 50) {
    const page = await search(token, ITEM, {
      filter: [
        only,
        { field: side, op: "eq", value: amount },
        { field: "account_id", op: "in", value: accounts },
      ],
      limit: 50,
      offset,
    });
    if ("error" in page) return page;
    if (!page.rows.length) break;
    const ids = page.rows.map((i) => i.id);
    const [taken, paid] = await Promise.all([
      users(page.rows),
      search(token, BANK_LINE, {
        filter: [{ field: "settles_line_id", op: "in", value: ids }],
        limit: 50,
      }),
    ]);
    if ("error" in taken) return taken;
    if ("error" in paid) return paid;
    const used = new Set([
      ...taken.rows.map((r) => String(r.move_line_id)),
      ...paid.rows.map((r) => String(r.settles_line_id)),
    ]);
    open.push(...page.rows.filter((i) => !used.has(i.id)));
    if (offset + page.rows.length >= page.total) break;
  }
  return open.slice(0, ITEMS);
}

export function ReconcileView(p: ModelPageProps) {
  const d = useData();
  const phone = useMedia("(max-width: 56rem)");
  // Every journal: the currency of an item is that of its entry's journal.
  const [allJournals, setJournals] = useState<Row[] | null>(null);
  const journals = useMemo(
    () =>
      allJournals?.filter((r) => (r.kind === "bank" || r.kind === "cash") && r.active !== false) ??
      null,
    [allJournals],
  );
  const [accounts, setAccounts] = useState<Row[]>([]);
  const [lines, setLines] = useState<Loaded<Row[]>>({ state: "loading" });
  /** All that is left to match, of which `lines` holds the first 500. */
  const [all, setAll] = useState<{ count: number; sum: number | null }>({ count: 0, sum: null });
  const [selected, setSelected] = useState("");
  /** On a phone the list and the detail are two screens: whether the detail is open. */
  const [detail, setDetail] = useState(false);
  const [busy, setBusy] = useState(false);
  const [reload, setReload] = useState(0);
  const journalId = p.route.section || "";

  // The bank and cash journals, and the accounts a transaction can be booked to.
  useEffect(() => {
    let live = true;
    void (async () => {
      const [j, a] = await Promise.all([
        search(d.token, JOURNAL, { limit: 500 }),
        search(d.token, ACCOUNT, {
          order: [{ field: "code", dir: "asc" }],
          limit: 2000,
        }),
      ]);
      if (!live) return;
      setJournals("error" in j ? [] : j.rows);
      setAccounts("error" in a ? [] : a.rows);
    })();
    return () => {
      live = false;
    };
  }, [d.token]);

  // The transactions still to match, oldest first (the order the bank booked them).
  useEffect(() => {
    let live = true;
    setLines({ state: "loading" });
    void (async () => {
      const filter: ServerFilter[] = [
        { field: "state", op: "eq", value: "unmatched" },
        ...(journalId ? [{ field: "journal_id", op: "eq" as const, value: journalId }] : []),
      ];
      const [r, sum] = await Promise.all([
        search(d.token, BANK_LINE, {
          filter,
          order: [{ field: "date", dir: "asc" }],
          limit: 500,
        }),
        aggregate(d.token, BANK_LINE, { filter, measures: [{ op: "sum", field: "amount" }] }),
      ]);
      if (!live) return;
      if (!("error" in r))
        setAll({
          count: r.total,
          sum: "error" in sum ? null : Number(sum.groups[0]?.measures["sum:amount"] ?? 0),
        });
      setLines(
        "error" in r ? { state: "error", message: r.error } : { state: "ok", value: r.rows },
      );
    })();
    return () => {
      live = false;
    };
  }, [d.token, journalId, reload]);

  const rows = useMemo(() => (lines.state === "ok" ? lines.value : []), [lines]);
  // Keep a selection on a wide screen: the first transaction, or the next one after a match.
  useEffect(() => {
    if (lines.state !== "ok") return;
    if (!rows.some((r) => r.id === selected)) setSelected(phone ? "" : (rows[0]?.id ?? ""));
  }, [rows, lines.state, selected, phone]);

  const journalOf = useCallback((id: unknown) => journals?.find((j) => j.id === id), [journals]);
  const currencyOf = (line: Row | undefined) => {
    const c = journalOf(line?.journal_id)?.currency;
    return typeof c === "string" && /^[A-Z]{3}$/.test(c) ? c : getCurrency();
  };
  const line = rows.find((r) => r.id === selected);
  const index = rows.findIndex((r) => r.id === selected);
  // One currency to add up: the journal's, or one that every bank journal shares.
  const oneCurrency =
    !!journalOf(journalId) ||
    new Set((all.count > rows.length ? (journals ?? []) : rows).map((r) => currencyOf(r))).size ===
      1;
  const journal = journalOf(journalId);

  const showList = !phone || !detail;
  const showDetail = !phone || detail;
  const runRef = useRef<() => void>(() => {});
  const screen = useRef<HTMLElement>(null);
  // j / k / arrows move, Enter runs the first proposal of the transaction on screen, which a closed
  // detail leaves behind in `runRef`. None of them while typing in a field, when something else has
  // taken the key, or under a dialog, menu or popover. Enter writes to the books, so it must also
  // have been pressed for the screen, and holding it down does not go on to the next transaction.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || typing(e.target) || e.ctrlKey || e.metaKey || e.altKey || busy)
        return;
      // What lies over the screen keeps the keys, also when the focus has left it for the page.
      if (document.querySelector(".overlay, .dd-panel")) return;
      const step =
        e.key === "j" || e.key === "ArrowDown" ? 1 : e.key === "k" || e.key === "ArrowUp" ? -1 : 0;
      if (step && rows.length) {
        e.preventDefault();
        const next = rows[Math.min(rows.length - 1, Math.max(0, index + step))];
        if (next) setSelected(next.id);
      } else if (
        e.key === "Enter" &&
        !e.repeat &&
        line &&
        showDetail &&
        forScreen(e.target, screen.current)
      ) {
        e.preventDefault();
        runRef.current();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [rows, index, line, busy, showDetail]);

  const done = (message: string) => {
    d.notify(message);
    setDetail(false);
    void d.changed(BANK_LINE);
    setReload((n) => n + 1);
  };

  /** Point the transaction at `item`, then move it to matched: two calls, the state on its own. */
  async function matchTo(bankLine: Row, itemId: string): Promise<boolean> {
    const u = await call(d.token, `${BANK_LINE}.update`, { id: bankLine.id, move_line_id: itemId });
    if (u.kind !== "ok") return fail(u);
    const m = await call(d.token, `${BANK_LINE}.match`, { id: bankLine.id });
    if (m.kind !== "ok") return fail(m);
    return true;
  }
  function fail(r: Awaited<ReturnType<typeof call>>): false {
    if (r.kind === "approval") notifySent(d.notify, r.planId);
    else if (r.kind === "error") d.notify(serverMessage(r.message), "error");
    return false;
  }

  async function match(bankLine: Row, item: Row) {
    setBusy(true);
    const ok = await matchTo(bankLine, item.id);
    setBusy(false);
    if (ok) done(t("Matched “{label}”", { label: String(bankLine.label ?? "") }));
  }

  /**
   * Book the transaction as a draft entry against `account`, then match it to the bank side. With
   * `settles`, the open item it pays is recorded first: a second payment of it is refused there.
   */
  async function book(bankLine: Row, account: string, invoice = "", settles = "") {
    setBusy(true);
    if (settles) {
      const s = await call(d.token, `${BANK_LINE}.update`, {
        id: bankLine.id,
        settles_line_id: settles,
      });
      if (s.kind !== "ok") {
        setBusy(false);
        fail(s);
        setReload((n) => n + 1);
        return;
      }
    }
    const r = await call(d.token, "bank_matching.book", {
      bank_line: bankLine.id,
      counter_account: account,
      ...(invoice ? { invoice } : {}),
    });
    if (r.kind !== "ok") {
      if (settles)
        await call(d.token, `${BANK_LINE}.update`, { id: bankLine.id, settles_line_id: null });
      setBusy(false);
      fail(r);
      return;
    }
    const moveId = String((r.value as { move_id?: string }).move_id ?? "");
    const bankAccount = journalOf(bankLine.journal_id)?.default_account_id;
    const items = await search(d.token, ITEM, {
      filter: [{ field: "move_id", op: "eq", value: moveId }],
    });
    const bankSide =
      "error" in items
        ? undefined
        : (items.rows.find((i) => i.account_id === bankAccount) ?? items.rows[0]);
    const ok = bankSide ? await matchTo(bankLine, bankSide.id) : false;
    setBusy(false);
    void d.changed(MOVE);
    if (!ok) {
      setReload((n) => n + 1);
      return;
    }
    const to = href({ app: p.app.id, model: MOVE, id: moveId });
    d.notify(t("Booked as a draft entry and matched. Post the entry when it is checked."), "ok", {
      action: { label: t("Open entry"), href: to },
    });
    setDetail(false);
    void d.changed(BANK_LINE);
    setReload((n) => n + 1);
  }

  const back = () => p.go({ ...p.route, view: "", section: "" });
  const pickJournal = (id: string) => p.go({ ...p.route, view: RECONCILE, section: id });

  return (
    <section ref={screen} className="main panel acc-rec" aria-label={t("Match bank transactions")}>
      <div className="content">
        <header className="acc-rec-head">
          <div className="crumbs">
            <a href={href({ app: p.app.id, model: BANK_LINE })}>{t("Bank transactions")}</a>
            <Icon name="chevron-right" size={12} />
            <strong>{t("Match transactions")}</strong>
          </div>
          <div className="acc-rec-tools">
            {journals && journals.length > 1 && (
              <Select
                aria-label={t("Bank journal")}
                value={journalId}
                onChange={(e) => pickJournal(e.target.value)}
              >
                <option value="">{t("All bank journals")}</option>
                {journals.map((j) => (
                  <option key={j.id} value={j.id}>
                    {String(j.name ?? j.code)}
                  </option>
                ))}
              </Select>
            )}
            <Button icon="list" onClick={back}>
              {t("All transactions")}
            </Button>
          </div>
        </header>

        {lines.state === "loading" || journals === null ? (
          <div className="acc-rec-body" aria-busy="true" aria-label={t("Loading")}>
            <div className="acc-rec-list">
              {[0, 1, 2, 3].map((i) => (
                <div key={i} className="acc-rec-wait">
                  <span className="skel" />
                  <span className="skel short" />
                </div>
              ))}
            </div>
          </div>
        ) : lines.state === "error" ? (
          <p className="hint">{lines.message}</p>
        ) : rows.length === 0 ? (
          <div className="acc-rec-empty">
            <Icon name="check-circle" size={32} />
            <h2>{t("All bank transactions are matched")}</h2>
            <p className="hint">
              {journal
                ? t("Nothing is left to match in {journal}.", { journal: String(journal.name) })
                : t("Nothing is left to match. New statement lines show up here.")}
            </p>
            <Button onClick={back}>{t("Show all transactions")}</Button>
          </div>
        ) : (
          <div className={`acc-rec-body${phone ? " phone" : ""}`}>
            {showList && (
              <div className="acc-rec-side">
                <p className="acc-rec-sum hint">
                  {t("{count} to match", { count: fmt.integer(all.count) })}
                  {oneCurrency && all.sum !== null && (
                    <span className="tabular"> · {money(all.sum, currencyOf(rows[0]))}</span>
                  )}
                </p>
                {all.count > rows.length && (
                  <p className="hint">
                    {t("The first {count} are shown.", { count: fmt.integer(rows.length) })}
                  </p>
                )}
                <ul className="acc-rec-list" aria-label={t("Transactions to match")}>
                  {rows.map((r) => (
                    <li key={r.id}>
                      <button
                        type="button"
                        className="acc-rec-line"
                        aria-current={r.id === selected && !phone ? "true" : undefined}
                        onClick={() => {
                          setSelected(r.id);
                          setDetail(true);
                        }}
                      >
                        <span className="acc-rec-line-top">
                          <span className="acc-rec-date">{formatDate(r.date)}</span>
                          <strong
                            className={`tabular ${Number(r.amount) < 0 ? "acc-out" : "acc-in"}`}
                          >
                            {money(r.amount, currencyOf(r))}
                          </strong>
                        </span>
                        <span className="acc-rec-label">{String(r.label ?? "")}</span>
                        {!!r.counterparty_name && (
                          <span className="hint acc-rec-party">{String(r.counterparty_name)}</span>
                        )}
                      </button>
                    </li>
                  ))}
                </ul>
                {!phone && (
                  <p className="hint acc-rec-keys">
                    {t("Keys: j and k move, Enter takes the first proposal.")}
                  </p>
                )}
              </div>
            )}
            {showDetail && line && (
              <LineDetail
                key={line.id}
                line={line}
                currency={currencyOf(line)}
                journal={journalOf(line.journal_id)}
                accounts={accounts}
                journals={allJournals ?? []}
                busy={busy}
                phone={phone}
                onBack={() => setDetail(false)}
                onMatch={(item) => void match(line, item)}
                onBook={(account, invoice, settles) => void book(line, account, invoice, settles)}
                runRef={runRef}
                position={t("{n} of {count}", {
                  n: fmt.integer(index + 1),
                  count: fmt.integer(all.count),
                })}
              />
            )}
          </div>
        )}
      </div>
    </section>
  );
}

function LineDetail(p: {
  line: Row;
  currency: string;
  journal: Row | undefined;
  accounts: Row[];
  journals: Row[];
  busy: boolean;
  phone: boolean;
  position: string;
  onBack: () => void;
  onMatch: (item: Row) => void;
  onBook: (account: string, invoice?: string, settles?: string) => void;
  runRef: React.MutableRefObject<() => void>;
}) {
  const d = useData();
  const { line } = p;
  const amount = Number(line.amount) || 0;
  const [proposals, setProposals] = useState<Loaded<Proposal[]>>({ state: "loading" });
  const [tries, setTries] = useState(0);
  const heading = useRef<HTMLHeadingElement>(null);
  const accountById = useMemo(() => new Map(p.accounts.map((a) => [a.id, a])), [p.accounts]);
  // A closed account is not booked to any more; an open item on it can still be paid.
  const bookable = useMemo(() => p.accounts.filter((a) => a.deprecated !== true), [p.accounts]);
  const receivable = bookable.find((a) => a.account_type === "asset_receivable");
  const otherCurrency = p.currency !== getCurrency();
  const [account, setAccount] = useState("");
  // An invoice that is not in the ledger is paid to an account the person chooses below (the
  // server refuses a receivable that was never booked).
  const [forInvoice, setForInvoice] = useState<{ id: string; number: string } | null>(null);
  useEffect(() => setForInvoice(null), [line.id]);

  useEffect(() => {
    let live = true;
    // Nothing is converted, so nothing is offered to a bank account in another currency.
    if (otherCurrency) return setProposals({ state: "ok", value: [] });
    void (async () => {
      const side = amount > 0 ? "debit" : "credit";
      const bankAccount = p.journal?.default_account_id;
      const offered = p.accounts
        .filter((a) => OPEN.includes(String(a.account_type)) || a.reconcile === true)
        .map((a) => a.id)
        .filter((id) => id !== bankAccount);
      const onBank = bankAccount ? [String(bankAccount)] : [];
      const bookedAs = bookings(d.token, line.id);
      const users = (items: Row[]) => usersOf(d.token, items, line.id, bookedAs);
      const items = (accounts: string[], only: ServerFilter, by = users) =>
        openItems(d.token, side, Math.abs(amount), accounts, only, by);
      const [own, onItems, onBankAccount, sug] = await Promise.all([
        // Its own booking is looked up by itself: it may be far down the list. No other
        // transaction is booked as the same entry, so none is asked.
        bookedAs(line.id).then((entry) => {
          if (!entry) return [];
          if (typeof entry === "object") return entry;
          return items(onBank, { field: "move_id", op: "eq", value: entry }, (rows) =>
            usersOf(d.token, rows, line.id, async () => ""),
          );
        }),
        items(offered, { field: "settled", op: "eq", value: false }),
        items(onBank, { field: "entry_state", op: "in", value: ["draft", "posted"] }),
        amount > 0
          ? call(d.token, "bank_matching.suggest", { bank_line: line.id })
          : Promise.resolve(null),
      ]);
      if (!live) return;
      if ("error" in onItems) return setProposals({ state: "error", message: onItems.error });
      if ("error" in onBankAccount)
        return setProposals({ state: "error", message: onBankAccount.error });
      // The server matches a booked transaction to its own entry only, so that one comes first, and
      // without it nothing else is offered either.
      if ("error" in own) return setProposals({ state: "error", message: own.error });
      const rest = onBankAccount.filter((i) => !own.some((b) => b.id === i.id));
      const open = [...own, ...rest, ...onItems];
      const moves = open.length
        ? await search(d.token, MOVE, {
            filter: [{ field: "id", op: "in", value: open.map((i) => i.move_id) }],
          })
        : { rows: [] as Row[] };
      if (!live) return;
      const moveOf = (id: unknown) =>
        "error" in moves ? undefined : moves.rows.find((m) => m.id === id);
      const inBooksCurrency = (move: Row | undefined) => {
        const c = p.journals.find((j) => j.id === move?.journal_id)?.currency;
        return !c || c === getCurrency();
      };
      const out: Proposal[] = open
        .map((item): Proposal => ({
          kind: "item",
          item,
          move: moveOf(item.move_id),
          onBank: !!bankAccount && item.account_id === bankAccount,
        }))
        .filter(
          (x) =>
            x.kind !== "item" ||
            (x.move?.state !== "cancelled" &&
              x.move?.state !== "reversed" &&
              inBooksCurrency(x.move)),
        )
        // A payment already booked on the bank account first, then open invoices and bills.
        .sort(
          (a, b) => Number(b.kind === "item" && b.onBank) - Number(a.kind === "item" && a.onBank),
        );
      if (sug && sug.kind === "ok") {
        const s = (sug.value as { suggestions?: { candidates?: Record<string, unknown>[] }[] })
          .suggestions?.[0];
        for (const c of s?.candidates ?? [])
          out.push({
            kind: "invoice",
            invoiceId: String(c.invoice_id),
            number: String(c.number ?? ""),
            reference: c.reference_match === true,
            inLedger: c.basis === "move",
            accountId: String(c.account_id ?? ""),
          });
      }
      setProposals({ state: "ok", value: out });
    })();
    return () => {
      live = false;
    };
  }, [d.token, line.id, amount, p.journal, p.accounts, p.journals, otherCurrency, tries]);

  const tryAgain = () => {
    // The button that was pressed goes away.
    heading.current?.focus();
    setProposals({ state: "loading" });
    setTries((n) => n + 1);
  };

  const list = proposals.state === "ok" ? proposals.value : [];
  const first = list[0];
  const accountName = (id: unknown) => {
    const a = accountById.get(String(id));
    return a ? `${String(a.code ?? "")} ${String(a.name ?? "")}`.trim() : "";
  };
  const run = (x: Proposal) => {
    if (x.kind === "item") {
      if (x.onBank) p.onMatch(x.item);
      else p.onBook(String(x.item.account_id), "", x.item.id);
    } else if (!x.inLedger) {
      setForInvoice({ id: x.invoiceId, number: x.number });
      // A receivable is not offered for this payment (see bookAccounts); drop one chosen before.
      if (accountById.get(account)?.account_type === "asset_receivable") setAccount("");
      document.getElementById(`acc-book-${line.id}`)?.focus();
    } else {
      const to = x.accountId || receivable?.id;
      if (to) p.onBook(to, x.invoiceId);
    }
  };
  p.runRef.current = () => {
    if (first && !p.busy) run(first);
  };

  return (
    <article className="acc-rec-detail" aria-label={String(line.label ?? "")}>
      {p.phone && (
        <Button variant="ghost" icon="chevron-left" onClick={p.onBack} className="acc-rec-back">
          {t("Back to the list")}
        </Button>
      )}
      <header className="acc-rec-card">
        <span className="hint">
          {formatDate(line.date)} · {String(p.journal?.name ?? "")} · {p.position}
        </span>
        <strong className={`acc-rec-amount tabular ${amount < 0 ? "acc-out" : "acc-in"}`}>
          {money(amount, p.currency)}
        </strong>
        <span className="acc-rec-title">{String(line.label ?? "")}</span>
        {(!!line.counterparty_name || !!line.counterparty_iban) && (
          <span className="hint">
            {[line.counterparty_name, line.counterparty_iban]
              .filter(Boolean)
              .map(String)
              .join(" · ")}
          </span>
        )}
      </header>

      <section className="acc-rec-props" aria-labelledby="acc-rec-props-h">
        <h3 id="acc-rec-props-h" className="overline" ref={heading} tabIndex={-1}>
          {t("Proposals")}
        </h3>
        {otherCurrency ? (
          <p className="hint">
            {t(
              "This bank account is in {currency} and the books are kept in {home}. Amounts are not converted: book this transaction by hand in {home}.",
              { currency: p.currency, home: getCurrency() },
            )}
          </p>
        ) : proposals.state === "loading" ? (
          <div className="acc-rec-wait">
            <span className="skel" />
            <span className="skel short" />
          </div>
        ) : proposals.state === "error" ? (
          <Notice
            tone="danger"
            title={t("Could not load records")}
            action={<Button onClick={tryAgain}>{t("Try again")}</Button>}
          >
            {serverMessage(proposals.message)}
          </Notice>
        ) : list.length === 0 ? (
          <p className="hint">{t("No open item has this amount. Book it to an account below.")}</p>
        ) : (
          <ul className="acc-props">
            {list.map((x, i) => (
              <li key={x.kind === "item" ? x.item.id : x.invoiceId} className="acc-prop">
                <div className="acc-prop-text">
                  {x.kind === "item" ? (
                    <>
                      <strong>
                        {String(x.move?.number || x.move?.reference || t("Draft entry"))}
                        {x.item.label ? ` · ${String(x.item.label)}` : ""}
                      </strong>
                      <span className="hint">
                        {[
                          accountName(x.item.account_id),
                          x.move?.date ? formatDate(x.move.date) : "",
                          x.item.due_on ? t("due {date}", { date: formatDate(x.item.due_on) }) : "",
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                      </span>
                      <span className="hint">
                        {x.onBank
                          ? t("Already booked on the bank account: match it.")
                          : t("Open item: book the payment against it.")}
                      </span>
                      {typeof x.move?.date === "string" &&
                        typeof line.date === "string" &&
                        x.move.date > line.date && (
                          <span className="acc-prop-warn">
                            <Icon name="warning" size={12} />
                            {t("Dated after this transaction: check that it is the right one.")}
                          </span>
                        )}
                    </>
                  ) : (
                    <>
                      <strong>{t("Invoice {number}", { number: x.number })}</strong>
                      <span className="hint">
                        {x.reference
                          ? t("The amount and the invoice number match.")
                          : t("The amount matches.")}
                      </span>
                      {!x.inLedger && (
                        <span className="acc-prop-warn">
                          <Icon name="warning" size={12} />
                          {t(
                            "This invoice is not in the ledger yet, so there is no receivable to pay. Choose the account the payment goes to, such as revenue.",
                          )}
                        </span>
                      )}
                    </>
                  )}
                </div>
                <span className="acc-prop-amount tabular">{money(amount, p.currency)}</span>
                <Button
                  variant={i === 0 ? "primary" : "secondary"}
                  disabled={
                    p.busy || (x.kind === "invoice" && x.inLedger && !x.accountId && !receivable)
                  }
                  loading={p.busy && i === 0}
                  onClick={() => run(x)}
                >
                  {x.kind === "item" && x.onBank
                    ? t("Match")
                    : x.kind === "invoice" && !x.inLedger
                      ? t("Choose account")
                      : t("Book and match")}
                </Button>
              </li>
            ))}
          </ul>
        )}
      </section>

      {!otherCurrency && (
        <section className="acc-rec-book" aria-labelledby="acc-rec-book-h">
          <h3 id="acc-rec-book-h" className="overline">
            {t("Book to an account")}
          </h3>
          <form
            className="acc-book-form"
            onSubmit={(e) => {
              e.preventDefault();
              if (account) p.onBook(account, forInvoice?.id);
            }}
          >
            {forInvoice && (
              <p className="acc-book-for">
                <span>{t("Paying invoice {number}", { number: forInvoice.number })}</span>
                <Button variant="ghost" size="sm" onClick={() => setForInvoice(null)}>
                  {t("Not this invoice")}
                </Button>
              </p>
            )}
            <Select
              id={`acc-book-${line.id}`}
              label={t("Account")}
              value={account}
              onChange={(e) => setAccount(e.target.value)}
              required
            >
              <option value="">{t("Choose an account")}</option>
              {bookAccounts(bookable, p.journal?.default_account_id, !!forInvoice).map((a) => (
                <option key={a.id} value={a.id}>
                  {accountName(a.id)}
                </option>
              ))}
            </Select>
            <Button type="submit" disabled={!account || p.busy}>
              {t("Book and match")}
            </Button>
          </form>
          <p className="hint">
            {t(
              "Writes a draft journal entry: the bank account against this account. Posting it stays with an approver.",
            )}
          </p>
        </section>
      )}
    </article>
  );
}
