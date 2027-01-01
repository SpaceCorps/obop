// The Point of Sale register (UI plan 3.3): open or resume a session, ring up products from a grid
// or a scanned code, take cash or card (or both), print a receipt, start the next sale, and close
// the session with a cash count; cash put into or taken out of the drawer outside sales is
// recorded with its reason. Touch first. Everything goes through the package's own commands
// (pos_session.create, update and close; pos_order.create, pay and cancel; pos_order_line.create;
// pos_payment.create; pos_cash_movement.create), so the CLI, REST and MCP can do every step too
// (OR-4).
//
// This is not a certified fiscal till: there is no technical security device (TSE), which live use
// in Germany needs (owner decision O4). The register says so and claims nothing else.
import { useEffect, useMemo, useRef, useState } from "react";
import {
  Badge,
  Button,
  Dialog,
  EmptyState,
  Icon,
  IconButton,
  Input,
  Notice,
  getCurrency,
  Segmented,
  Skeleton,
  Textarea,
  compareText,
  t,
} from "@obop/ui";
import { call, getInstanceCurrency, type Reply, type Row } from "../../api.ts";
import { BlobThumb } from "../../BlobFields.tsx";
import type { App } from "../../Chrome.tsx";
import { useData, useRows } from "../../data.tsx";
import {
  formatDate,
  instantShort,
  majorString,
  money,
  parseMoney,
  personName,
} from "../../format.ts";
import { useMedia } from "../../media.ts";
import type { Go } from "../../route.ts";
import { serverMessage } from "../../serverMessage.ts";
import { PrintSheet } from "../sales/PrintSheet.tsx";
import {
  addProduct,
  byCode,
  cartTotal,
  cashTender,
  itemCount,
  lineTotal,
  matches,
  paidSoFar,
  percentToBp,
  quickCash,
  remaining,
  setDiscount,
  setQty,
  vatByRate,
  type CartLine,
  type Method,
  type Tender,
  type VatLine,
} from "./cart.ts";
import "./pos.css";

const SESSION = "pos_session";
const CONFIG = "pos_config";
const PRODUCT = "product";
/** Which open session this browser tab works in (a per-viewer convenience). */
const PICKED = "pos-register-session";
const CART = "pos-register-cart:";
/** A sale of the session that may be paid: neither its payment nor its cancelling got an answer. */
const HELD = "pos-register-held:";

const NARROW = "(max-width: 64rem)";

function readStore(key: string): string | null {
  try {
    return sessionStorage.getItem(key);
  } catch {
    return null;
  }
}
function writeStore(key: string, value: string | null) {
  try {
    if (value === null) sessionStorage.removeItem(key);
    else sessionStorage.setItem(key, value);
  } catch {
    /* private window: the cart simply is not kept */
  }
}

const str = (v: unknown) => (typeof v === "string" ? v : "");
const num = (v: unknown) => (typeof v === "number" && Number.isFinite(v) ? v : 0);

/**
 * The currency product prices are in: the one the server works in (`currency` of `/api/meta`, D95),
 * which a new till takes. The screens may show another one, the choice under Customize; that one is
 * used only while the server has not said.
 */
const priceCurrency = () => getInstanceCurrency() || getCurrency();

/**
 * The currency of a till that cannot sell: nothing converts product prices into it. A new till
 * always has the price currency; an older one may have another.
 */
function foreignCurrency(config: Row | undefined): string | null {
  const c = str(config?.currency);
  return c && c !== priceCurrency() ? c : null;
}

function ForeignTill(p: { till: string }) {
  return (
    <Notice tone="warning">
      {t(
        "This till is set to {till}, but product prices are in {prices}, so it cannot sell. A manager can set up a new till.",
        { till: p.till, prices: priceCurrency() },
      )}
    </Notice>
  );
}

/** The text of a reply that is not a success, for a toast. */
function failure(r: Reply): string {
  if (r.kind === "error") return serverMessage(r.message);
  return t("Sent for approval");
}

/** The value of a successful reply as a record. */
function rowOf(r: Reply): Row | null {
  return r.kind === "ok" && r.value && typeof r.value === "object" ? (r.value as Row) : null;
}

export function PosRegister({ app, go }: { app: App; go: Go }) {
  const sessions = useRows(SESSION);
  const configs = useRows(CONFIG);
  const [picked, setPicked] = useState<string | null>(() => readStore(PICKED));
  const open = sessions.rows.filter((s) => s.state === "open");
  const session = open.find((s) => s.id === picked) ?? (open.length === 1 ? open[0] : undefined);
  const config = session ? configs.rows.find((c) => c.id === session.config_id) : undefined;

  const choose = (id: string | null) => {
    writeStore(PICKED, id);
    setPicked(id);
  };

  if (!sessions.loaded || !configs.loaded)
    return (
      <section className="main panel pos pos-loading" aria-label={t("Register")}>
        <Skeleton rows={6} cols={3} />
      </section>
    );
  if (sessions.error || configs.error)
    return (
      <section className="main panel pos pos-center" aria-label={t("Register")}>
        <Notice tone="danger">{serverMessage(sessions.error ?? configs.error)}</Notice>
      </section>
    );
  if (!session || (open.length > 1 && !open.some((s) => s.id === picked)))
    return (
      <OpenRegister
        app={app}
        go={go}
        configs={configs.rows}
        open={open}
        onOpened={(id) => choose(id)}
      />
    );
  return (
    <Terminal
      key={session.id}
      session={session}
      config={config}
      onLeave={() => choose(null)}
      go={go}
      app={app}
      canSwitch={open.length > 1}
    />
  );
}

/** No session to work in yet: resume an open one, or open a till with its opening cash. */
function OpenRegister(p: {
  app: App;
  go: Go;
  configs: Row[];
  open: Row[];
  onOpened: (id: string) => void;
}) {
  const d = useData();
  const tills = useMemo(
    () =>
      p.configs
        .filter((c) => c.active !== false)
        .sort((a, b) => compareText(str(a.name), str(b.name))),
    [p.configs, d.lang, d.locale],
  );
  const busyTills = new Set(p.open.map((s) => str(s.config_id)));
  const free = tills.filter((c) => !busyTills.has(c.id));
  const [till, setTill] = useState<string>(free[0]?.id ?? "");
  const chosen = tills.find((c) => c.id === till);
  const cur = str(chosen?.currency) || undefined;
  const foreign = foreignCurrency(chosen);
  const [busy, setBusy] = useState(false);
  // What the person typed, also when it was emptied again; null until then. No answer replaces it.
  const [typed, setTyped] = useState<string | null>(null);
  // The server proposes what the drawer holds: what was counted when the till last closed, the
  // till's usual amount only when that is not known (pos_opening.propose, the default of create
  // too). Until it answered, and when it can't, the box is empty: the usual amount would pass for
  // the last count.
  const [read, setRead] = useState<{ of: string; reply: Reply } | null>(null);
  // Counts the till changes and the presses of "Try again", so that an earlier answer does not count
  // again when the person comes back to its till. Nor does it once the records are read again
  // (d.mutations): the till may have been closed with another count since.
  const [reload, setReload] = useState(0);
  const wanted = `${till} ${reload} ${d.mutations}`;
  const reply = read?.of === wanted ? read.reply : null;
  const config = chosen?.id;
  useEffect(() => {
    if (!config) return;
    let live = true;
    void call(d.token, "pos_opening.propose", { config }).then((r) => {
      if (live) setRead({ of: wanted, reply: r });
    });
    return () => {
      live = false;
    };
  }, [config, d.token, wanted]);
  const proposed = reply && rowOf(reply);
  const cash = typed ?? (proposed ? majorString(num(proposed.opening_cash), cur) : "");
  const loading = !!chosen && !reply;
  const tryAgain = (e: React.MouseEvent) => {
    // The button that was pressed goes away.
    e.currentTarget.closest<HTMLElement>(".pos-open")?.focus({ preventScroll: true });
    setReload((n) => n + 1);
  };
  const minor = parseMoney(cash, cur);

  const openIt = async () => {
    if (!chosen || minor === null) return;
    setBusy(true);
    const r = await d.run(`${SESSION}.create`, { config_id: chosen.id, opening_cash: minor });
    setBusy(false);
    const row = rowOf(r);
    if (!row) return d.notify(failure(r), "error");
    p.onOpened(row.id);
  };

  if (!tills.length)
    return (
      <section className="main panel pos pos-center" aria-label={t("Register")}>
        <EmptyState
          icon="pos"
          title={t("Set up a till first")}
          hint={t("A till holds the currency, the opening cash and the receipt text.")}
          action={{
            label: t("Add a till"),
            onClick: () => p.go({ app: p.app.id, model: CONFIG, id: "new" }),
          }}
        />
      </section>
    );

  return (
    <section className="main panel pos pos-center" aria-label={t("Register")}>
      <section className="pos-open" aria-labelledby="pos-open-title" tabIndex={-1}>
        <div className="pos-open-art" aria-hidden="true">
          <Icon name="pos" size={28} />
        </div>
        <h1 id="pos-open-title">{t("Open the register")}</h1>
        {p.open.length > 0 && (
          <div className="pos-resume">
            <h2>{t("Continue a session")}</h2>
            {p.open.map((s) => (
              <button
                key={s.id}
                type="button"
                className="pos-choice"
                onClick={() => p.onOpened(s.id)}
              >
                <span className="pos-choice-main">
                  <strong>{d.refText(CONFIG, str(s.config_id))}</strong>
                  <span>
                    {t("Opened {date} by {cashier}", {
                      date: formatDate(s.opened_on),
                      cashier: str(s.cashier),
                    })}
                  </span>
                </span>
                <Icon name="chevron-right" size={18} />
              </button>
            ))}
          </div>
        )}
        {free.length > 0 && (
          <div className="pos-new">
            {p.open.length > 0 && <h2>{t("Or open another till")}</h2>}
            {free.length > 1 && (
              <div className="pos-tills" role="radiogroup" aria-label={t("Till")}>
                {free.map((c) => (
                  <button
                    key={c.id}
                    type="button"
                    role="radio"
                    aria-checked={c.id === till}
                    className="pos-choice"
                    onClick={() => {
                      if (c.id === till) return;
                      setTill(c.id);
                      setTyped(null);
                      setReload((n) => n + 1);
                    }}
                  >
                    <span className="pos-choice-main">
                      <strong>{str(c.name)}</strong>
                    </span>
                    {c.id === till && <Icon name="check" size={18} />}
                  </button>
                ))}
              </div>
            )}
            {free.length === 1 && chosen && <p className="pos-till-one">{str(chosen.name)}</p>}
            <Input
              label={t("Cash in the drawer")}
              inputMode="decimal"
              value={cash}
              placeholder={loading && typed === null ? t("Loading…") : undefined}
              onChange={(e) => setTyped(e.target.value)}
              error={cash && minor === null ? t("Enter an amount") : undefined}
              hint={t("Count the drawer before the first sale.")}
            />
            <span className="sr-only" role="status">
              {loading && t("Loading")}
            </span>
            {reply && !proposed && (
              <Notice
                tone="danger"
                title={t("Could not load records")}
                action={<Button onClick={tryAgain}>{t("Try again")}</Button>}
              >
                {failure(reply)}
              </Notice>
            )}
            {foreign && <ForeignTill till={foreign} />}
            <Button
              variant="primary"
              size="lg"
              className="pos-wide"
              loading={busy}
              disabled={!chosen || minor === null || foreign !== null}
              onClick={() => void openIt()}
            >
              {t("Open register")}
            </Button>
          </div>
        )}
        <FiscalNote />
      </section>
    </section>
  );
}

function FiscalNote() {
  return (
    <p className="pos-fiscal">
      <Badge tone="warning">{t("Experimental")}</Badge>
      <span>
        {t(
          "This register records sales and payments. It is not a certified fiscal till: it has no technical security device (TSE).",
        )}
      </span>
    </p>
  );
}

type Done = {
  order: Row;
  lines: CartLine[];
  tenders: Tender[];
  change: number;
  /** The included VAT by rate, once the saved lines are read; absent when they have none. */
  vat?: VatLine[];
};

function heldSale(session: string): Done | null {
  try {
    return JSON.parse(readStore(HELD + session) ?? "null") as Done | null;
  } catch {
    return null;
  }
}

function Terminal(p: {
  session: Row;
  config: Row | undefined;
  onLeave: () => void;
  go: Go;
  app: App;
  canSwitch: boolean;
}) {
  const d = useData();
  const products = useRows(PRODUCT);
  const narrow = useMedia(NARROW);
  const cur = str(p.config?.currency) || undefined;
  const foreign = foreignCurrency(p.config);
  const cartKey = CART + p.session.id;
  const [cart, setCartState] = useState<CartLine[]>(() => {
    try {
      const v = JSON.parse(readStore(cartKey) ?? "[]") as CartLine[];
      return Array.isArray(v) ? v : [];
    } catch {
      return [];
    }
  });
  const setCart = (next: CartLine[]) => {
    setCartState(next);
    writeStore(cartKey, next.length ? JSON.stringify(next) : null);
  };
  const [q, setQ] = useState("");
  const [cartOpen, setCartOpen] = useState(false);
  const [paying, setPaying] = useState(false);
  const [closing, setClosing] = useState(false);
  const [cashing, setCashing] = useState(false);
  const [done, setDone] = useState<Done | null>(null);
  const [added, setAdded] = useState<string | null>(null);
  const search = useRef<HTMLInputElement>(null);

  const list = useMemo(
    () =>
      products.rows
        .map((r) => ({
          id: r.id,
          name: str(r.name),
          sku: str(r.sku) || undefined,
          price: num(r.list_price_minor),
          image: str(r.image),
        }))
        .sort((a, b) => compareText(a.name, b.name)),
    [products.rows, d.lang, d.locale],
  );
  const shown = useMemo(() => list.filter((x) => matches(x, q)), [list, q]);
  const total = cartTotal(cart);
  const count = itemCount(cart);

  const add = (x: { id: string; name: string; price: number }) => {
    setCart(addProduct(cart, x));
    setAdded(x.id);
    window.setTimeout(() => setAdded((v) => (v === x.id ? null : v)), 600);
  };

  const onSearchKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    const hit = byCode(list, q) ?? (shown.length === 1 ? shown[0] : undefined);
    if (hit) {
      add(hit);
      setQ("");
    }
  };

  const title = p.config ? str(p.config.name) : d.refText(SESSION, p.session.id);

  const cartPanel = (
    <CartPanel
      lines={cart}
      currency={cur}
      onChange={setCart}
      onPay={() => {
        setCartOpen(false);
        setPaying(true);
      }}
    />
  );

  return (
    <section className="main panel pos" aria-label={t("Register")}>
      <header className="pos-bar">
        <div className="pos-bar-title">
          <h1>{title}</h1>
          <p>
            <span>
              {t("Opened {date} by {cashier}", {
                date: formatDate(p.session.opened_on),
                cashier: str(p.session.cashier),
              })}
            </span>
            {/* Always on the till: this register is not a certified fiscal till (no TSE). */}
            <span
              className="pos-bar-fiscal"
              title={t(
                "This register records sales and payments. It is not a certified fiscal till: it has no technical security device (TSE).",
              )}
            >
              <Badge tone="warning">{t("Not for fiscal use")}</Badge>
            </span>
          </p>
        </div>
        <div className="pos-bar-actions">
          {p.canSwitch && (
            <Button size="sm" variant="ghost" onClick={p.onLeave}>
              {t("Switch till")}
            </Button>
          )}
          <Button
            size="sm"
            variant="ghost"
            icon="list"
            onClick={() => p.go({ app: p.app.id, model: "pos_order" })}
          >
            {t("Sales")}
          </Button>
          <Button size="sm" variant="ghost" icon="sort" onClick={() => setCashing(true)}>
            {t("Cash in / out")}
          </Button>
          <Button size="sm" icon="lock" onClick={() => setClosing(true)}>
            {t("Close register")}
          </Button>
        </div>
      </header>
      {foreign ? (
        <ForeignTill till={foreign} />
      ) : (
        <div className="pos-main">
          <section className="pos-catalog" aria-label={t("Products")}>
            <div className="pos-search">
              <Icon name="search" size={18} />
              <input
                ref={search}
                type="search"
                value={q}
                onChange={(e) => setQ(e.target.value)}
                onKeyDown={onSearchKey}
                placeholder={t("Search products or scan a code")}
                aria-label={t("Search products or scan a code")}
                enterKeyHint="go"
                autoComplete="off"
              />
            </div>
            {!products.loaded ? (
              <Skeleton rows={4} cols={3} />
            ) : products.error ? (
              <Notice tone="danger">{serverMessage(products.error)}</Notice>
            ) : shown.length === 0 ? (
              <EmptyState
                icon="search"
                title={q ? t("No product matches") : t("No products yet")}
                hint={q ? t("Try another word or code.") : undefined}
              />
            ) : (
              <ul className="pos-grid">
                {shown.map((x) => {
                  const inCart = cart
                    .filter((l) => l.product === x.id)
                    .reduce((s, l) => s + l.qty, 0);
                  return (
                    <li key={x.id}>
                      <button
                        type="button"
                        className="pos-tile"
                        data-added={added === x.id || undefined}
                        onClick={() => add(x)}
                        aria-label={t("Add {product}, {price}", {
                          product: x.name,
                          price: money(x.price, cur),
                        })}
                      >
                        <span className="pos-tile-img" aria-hidden="true">
                          {x.image ? (
                            <BlobThumb id={x.image} alt="" size={88} />
                          ) : (
                            <span className="pos-tile-ph">{x.name.slice(0, 2)}</span>
                          )}
                        </span>
                        <span className="pos-tile-name">{x.name}</span>
                        <span className="pos-tile-price">{money(x.price, cur)}</span>
                        {inCart > 0 && (
                          <span className="pos-tile-count" aria-hidden="true">
                            {inCart}
                          </span>
                        )}
                      </button>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>
          {!narrow && <aside className="pos-cart">{cartPanel}</aside>}
        </div>
      )}
      {narrow && !foreign && (
        <div className="pos-dock">
          <button
            type="button"
            className="pos-dock-btn"
            disabled={!cart.length}
            onClick={() => setCartOpen(true)}
          >
            <span className="pos-dock-count">
              {count === 1 ? t("1 item") : t("{n} items", { n: count })}
            </span>
            <span className="pos-dock-total">{money(total, cur)}</span>
            <span className="pos-dock-go">
              {t("Review")} <Icon name="chevron-up" size={16} />
            </span>
          </button>
        </div>
      )}
      {narrow && cartOpen && (
        <Dialog
          open
          onClose={() => setCartOpen(false)}
          title={t("Current sale")}
          variant="sheet"
          className="pos-sheet"
        >
          {cartPanel}
        </Dialog>
      )}
      {paying && (
        <PaySheet
          total={total}
          currency={cur}
          session={p.session}
          lines={cart}
          onClose={() => setPaying(false)}
          onDone={(x) => {
            setPaying(false);
            setCart([]);
            setDone(x);
          }}
        />
      )}
      {done && (
        <Receipt
          done={done}
          config={p.config}
          currency={cur}
          cashier={str(p.session.cashier)}
          onNext={() => {
            setDone(null);
            if (!narrow) search.current?.focus();
          }}
        />
      )}
      {cashing && (
        <CashDialog session={p.session} currency={cur} onClose={() => setCashing(false)} />
      )}
      {closing && (
        <CloseDialog
          session={p.session}
          currency={cur}
          onClose={() => setClosing(false)}
          onClosed={() => {
            setClosing(false);
            writeStore(cartKey, null);
            p.onLeave();
          }}
        />
      )}
    </section>
  );
}

/** The lines of the sale with quantity steppers, a discount per line, the total and Pay. */
function CartPanel(p: {
  lines: CartLine[];
  currency?: string;
  onChange: (l: CartLine[]) => void;
  onPay: () => void;
}) {
  const [editing, setEditing] = useState<number | null>(null);
  const [pct, setPct] = useState("");
  const total = cartTotal(p.lines);
  const bp = percentToBp(pct);
  if (!p.lines.length)
    return (
      <div className="pos-cart-empty">
        <Icon name="pos" size={28} />
        <p>{t("Tap a product to start a sale.")}</p>
      </div>
    );
  return (
    <div className="pos-cart-body">
      <ol className="pos-lines">
        {p.lines.map((l, i) => (
          <li key={`${l.product}-${i}`} className="pos-line">
            <div className="pos-line-top">
              <button
                type="button"
                className="pos-line-name"
                aria-expanded={editing === i}
                onClick={() => {
                  setEditing(editing === i ? null : i);
                  setPct(l.discountBp ? String(l.discountBp / 100) : "");
                }}
              >
                <span>{l.name}</span>
                <span className="pos-line-unit">
                  {money(l.price, p.currency)}
                  {l.discountBp > 0 &&
                    ` · ${t("{pct} % off", { pct: (l.discountBp / 100).toLocaleString() })}`}
                </span>
              </button>
              <span className="pos-line-total">{money(lineTotal(l), p.currency)}</span>
            </div>
            <div className="pos-line-qty">
              <IconButton
                icon={l.qty === 1 ? "trash" : "minus"}
                label={l.qty === 1 ? t("Remove {product}", { product: l.name }) : t("One less")}
                tooltip={false}
                onClick={() => p.onChange(setQty(p.lines, i, l.qty - 1))}
              />
              <span className="pos-qty" aria-live="polite">
                {l.qty}
              </span>
              <IconButton
                icon="plus"
                label={t("One more")}
                tooltip={false}
                onClick={() => p.onChange(setQty(p.lines, i, l.qty + 1))}
              />
              <button
                type="button"
                className="pos-line-disc"
                aria-expanded={editing === i}
                aria-label={t("Discount on {product}", { product: l.name })}
                onClick={() => {
                  setEditing(editing === i ? null : i);
                  setPct(l.discountBp ? String(l.discountBp / 100) : "");
                }}
              >
                %
              </button>
            </div>
            {editing === i && (
              <form
                className="pos-line-edit"
                onSubmit={(e) => {
                  e.preventDefault();
                  if (bp === null) return;
                  p.onChange(setDiscount(p.lines, i, bp));
                  setEditing(null);
                }}
              >
                <Input
                  label={t("Discount (%)")}
                  inputMode="decimal"
                  value={pct}
                  autoFocus
                  onChange={(e) => setPct(e.target.value)}
                  error={bp === null ? t("Enter a percentage from 0 to 100") : undefined}
                />
                <Button type="submit" disabled={bp === null}>
                  {t("Apply")}
                </Button>
              </form>
            )}
          </li>
        ))}
      </ol>
      <div className="pos-cart-foot">
        <div className="pos-total">
          <span>{t("Total")}</span>
          <strong>{money(total, p.currency)}</strong>
        </div>
        <Button variant="primary" size="lg" className="pos-wide pos-pay" onClick={p.onPay}>
          {t("Pay {amount}", { amount: money(total, p.currency) })}
        </Button>
        <Button variant="ghost" className="pos-wide" onClick={() => p.onChange([])}>
          {t("Clear sale")}
        </Button>
      </div>
    </div>
  );
}

const METHODS: { value: Method; label: () => string }[] = [
  { value: "cash", label: () => t("Cash") },
  { value: "card", label: () => t("Card") },
  { value: "voucher", label: () => t("Voucher") },
];

/**
 * Take the money: one or more payments until the total is covered, then the sale is written as an
 * order with its lines and payments and `pay` is run (which the server refuses until the payments
 * cover the total).
 */
function PaySheet(p: {
  total: number;
  currency?: string;
  session: Row;
  lines: CartLine[];
  onClose: () => void;
  onDone: (d: Done) => void;
}) {
  const d = useData();
  const [tenders, setTenders] = useState<Tender[]>([]);
  const [method, setMethod] = useState<Method>("cash");
  const owed = remaining(p.total, tenders);
  const [given, setGiven] = useState(() => majorString(owed, p.currency));
  const [ref, setRef] = useState("");
  const [busy, setBusy] = useState(false);
  useEffect(() => setGiven(majorString(owed, p.currency)), [owed, p.currency]);
  const amount = parseMoney(given, p.currency);
  const valid = amount !== null && amount > 0 && (method === "cash" || amount <= owed);
  const cash = method === "cash" && amount !== null ? cashTender(amount, owed) : null;
  const covers = amount !== null && amount >= owed;

  const tenderNow = (): { all: Tender[]; change: number } | null => {
    if (amount === null || amount <= 0) return null;
    if (method === "cash") {
      const c = cashTender(amount, owed);
      return { all: [...tenders, { method, amount: c.amount }], change: c.change };
    }
    const x: Tender = { method, amount: Math.min(amount, owed) };
    if (ref.trim()) x.reference = ref.trim();
    return { all: [...tenders, x], change: 0 };
  };

  /** The sale with the VAT of its saved lines; without it when they cannot be read. */
  const withVat = async (sale: Done): Promise<Done> => {
    const r = await call(d.token, "pos_order_line.search", {
      filter: [{ field: "order_id", op: "eq", value: sale.order.id }],
      limit: 500,
    }).catch(() => null);
    const rows = r?.kind === "ok" ? (r.value as { rows?: Row[] }).rows : undefined;
    return rows ? { ...sale, vat: vatByRate(rows) } : sale;
  };

  const finish = async (all: Tender[], change: number) => {
    setBusy(true);
    const stateOf = async (id: string) => rowOf(await call(d.token, "pos_order.get", { id }));
    const unsure = () =>
      d.notify(
        t(
          "The server does not answer, so it is not known whether the sale was paid. Try again: it is looked up first.",
        ),
        "error",
      );
    try {
      const held = heldSale(p.session.id);
      if (held) {
        await d.run("pos_order.cancel", { id: held.order.id });
        const now = await stateOf(held.order.id);
        if (!now || str(now.state) === "draft") return unsure();
        writeStore(HELD + p.session.id, null);
        if (str(now.state) === "paid") return p.onDone(await withVat({ ...held, order: now }));
      }
      const made = await d.run("pos_order.create", { session_id: p.session.id });
      const order = rowOf(made);
      if (!order) return d.notify(failure(made), "error");
      const undo = async (why: string, sale?: Done) => {
        // The receipt number is gapless, so a sale that could not be completed is cancelled, not
        // deleted: the number stays accounted for. A sale that was paid (only the answer was lost)
        // cannot be cancelled: then it is done.
        const c = await d.run("pos_order.cancel", { id: order.id });
        if (sale && c.kind !== "ok") {
          const now = await stateOf(order.id);
          if (str(now?.state) === "paid") return p.onDone(await withVat({ ...sale, order: now! }));
          if (!now || str(now.state) === "draft") {
            writeStore(HELD + p.session.id, JSON.stringify(sale));
            return unsure();
          }
        }
        d.notify(why, "error");
      };
      for (const l of p.lines) {
        const r = await d.run("pos_order_line.create", {
          order_id: order.id,
          product_id: l.product,
          quantity: l.qty,
          // The price the cashier and the customer saw, also when the list price changed since.
          unit_price: l.price,
          discount_bp: l.discountBp,
        });
        if (r.kind !== "ok") return undo(failure(r));
      }
      // The server's total is the authority; the last payment takes up any difference.
      const fresh = rowOf(await call(d.token, "pos_order.get", { id: order.id }));
      const serverTotal = num(fresh?.total);
      const paid = all.slice(0, -1);
      const last = all[all.length - 1]!;
      const rest = Math.max(0, serverTotal - paidSoFar(paid));
      const final = [...paid, { ...last, amount: rest }].filter((x) => x.amount > 0);
      for (const x of final) {
        const body: Record<string, unknown> = {
          order_id: order.id,
          method: x.method,
          amount: x.amount,
        };
        if (x.reference) body.provider_reference = x.reference;
        const r = await d.run("pos_payment.create", body);
        if (r.kind !== "ok") return undo(failure(r));
      }
      const paidReply = await d.run("pos_order.pay", { id: order.id });
      if (paidReply.kind !== "ok")
        return undo(failure(paidReply), { order, lines: p.lines, tenders: final, change });
      const after = rowOf(await call(d.token, "pos_order.get", { id: order.id })) ?? order;
      p.onDone(await withVat({ order: after, lines: p.lines, tenders: final, change }));
    } finally {
      setBusy(false);
    }
  };

  const primary = () => {
    const n = tenderNow();
    if (!n) return;
    if (paidSoFar(n.all) >= p.total) void finish(n.all, n.change);
    else {
      setTenders(n.all);
      setRef("");
    }
  };

  return (
    <Dialog
      open
      onClose={() => !busy && p.onClose()}
      title={t("Payment")}
      className="pos-paysheet"
      footer={
        <Button
          variant="primary"
          size="lg"
          className="pos-wide"
          loading={busy}
          disabled={!valid}
          onClick={primary}
        >
          {covers
            ? t("Complete sale")
            : t("Add {amount} by {method}", {
                amount: money(amount ?? 0, p.currency),
                method: METHODS.find((m) => m.value === method)!
                  .label()
                  .toLowerCase(),
              })}
        </Button>
      }
    >
      <div className="pos-due">
        <span>{tenders.length ? t("Still to pay") : t("To pay")}</span>
        <strong>{money(owed, p.currency)}</strong>
        {tenders.length > 0 && (
          <span className="pos-due-of">
            {t("of {total}", { total: money(p.total, p.currency) })}
          </span>
        )}
      </div>
      {tenders.length > 0 && (
        <ul className="pos-tenders">
          {tenders.map((x, i) => (
            <li key={i}>
              <span>{METHODS.find((m) => m.value === x.method)?.label() ?? x.method}</span>
              <span className="tabular">{money(x.amount, p.currency)}</span>
              <IconButton
                icon="close"
                size="sm"
                label={t("Remove this payment")}
                tooltip={false}
                onClick={() => setTenders(tenders.filter((_, j) => j !== i))}
              />
            </li>
          ))}
        </ul>
      )}
      <Segmented
        label={t("Payment method")}
        options={METHODS.map((m) => ({ value: m.value, label: m.label() }))}
        value={method}
        onChange={(m) => {
          setMethod(m);
          // A card or a voucher pays what is owed; cash starts from it too.
          setGiven(majorString(owed, p.currency));
        }}
      />
      <Input
        label={method === "cash" ? t("Cash received") : t("Amount")}
        inputMode="decimal"
        value={given}
        onChange={(e) => setGiven(e.target.value)}
        error={
          given && amount === null
            ? t("Enter an amount")
            : method !== "cash" && amount !== null && amount > owed
              ? t("A card or voucher cannot pay more than is owed")
              : undefined
        }
      />
      {method === "cash" && (
        <div className="pos-quick" role="group" aria-label={t("Amount received")}>
          {quickCash(owed).map((v) => (
            <Button key={v} onClick={() => setGiven(majorString(v, p.currency))}>
              {money(v, p.currency)}
            </Button>
          ))}
        </div>
      )}
      {method !== "cash" && (
        <Input
          label={t("Terminal reference (optional)")}
          hint={t("Never a card number.")}
          value={ref}
          onChange={(e) => setRef(e.target.value)}
          autoComplete="off"
        />
      )}
      {cash && cash.change > 0 && (
        <div className="pos-change" aria-live="polite">
          <span>{t("Change")}</span>
          <strong>{money(cash.change, p.currency)}</strong>
        </div>
      )}
    </Dialog>
  );
}

/** The paid sale: what to hand over, Print, and the next sale as the one primary action. */
function Receipt(p: {
  done: Done;
  config: Row | undefined;
  currency?: string;
  cashier?: string;
  onNext: () => void;
}) {
  const { change } = p.done;
  return (
    <Dialog
      open
      onClose={p.onNext}
      title={t("Sale complete")}
      className="pos-receipt-dialog"
      footer={
        <>
          <Button icon="printer" onClick={() => window.print()}>
            {t("Print receipt")}
          </Button>
          <Button variant="primary" size="lg" autoFocus onClick={p.onNext}>
            {t("New sale")}
          </Button>
        </>
      }
    >
      {change > 0 && (
        <div className="pos-change pos-change-big" role="status">
          <span>{t("Give change")}</span>
          <strong>{money(change, p.currency)}</strong>
        </div>
      )}
      <article className="pos-receipt" aria-label={t("Receipt")}>
        <ReceiptBody {...p} />
      </article>
      {/* The copy on paper: once, 80 mm wide, outside the dialog (PrintSheet). */}
      <PrintSheet>
        <article className="pos-receipt pos-receipt-paper">
          <ReceiptBody {...p} />
        </article>
      </PrintSheet>
    </Dialog>
  );
}

/**
 * What a receipt says: the header, the number, when it was paid (the day for a sale paid before that
 * was recorded), who had the drawer, the lines, the total, the VAT in it and the payments.
 */
export function ReceiptBody(p: {
  done: Done;
  config: Row | undefined;
  currency?: string;
  /** The session's cashier, who opened the drawer the sale went into. */
  cashier?: string;
}) {
  const { order, lines, tenders, change, vat = [] } = p.done;
  const header = str(p.config?.receipt_header);
  // The change is given back from the last cash payment; the others were kept whole.
  const changeAt = tenders.map((x) => x.method).lastIndexOf("cash");
  return (
    <>
      {header && <pre className="pos-receipt-head">{header}</pre>}
      <p className="pos-receipt-meta">
        <span>{str(order.receipt_number)}</span>
        <span>{instantShort(order.paid_at)?.text ?? formatDate(order.ordered_on)}</span>
        {p.cashier && (
          <span className="pos-receipt-cashier">
            {/* The person, as other screens name them: the login may be an e-mail address. */}
            {t("Cashier: {name}", { name: personName(p.cashier) })}
          </span>
        )}
      </p>
      <table>
        <tbody>
          {lines.map((l, i) => (
            <tr key={i}>
              <td>
                {l.qty} × {l.name}
                {l.discountBp > 0 && (
                  <span className="pos-receipt-sub">
                    {t("{pct} % off", { pct: (l.discountBp / 100).toLocaleString() })}
                  </span>
                )}
              </td>
              <td className="tabular">{money(lineTotal(l), p.currency)}</td>
            </tr>
          ))}
        </tbody>
        <tfoot>
          <tr className="pos-receipt-total">
            <th scope="row">{t("Total")}</th>
            <td className="tabular">{money(num(order.total), p.currency)}</td>
          </tr>
          {vat.map((v) => (
            <tr key={`v${v.rateBp}`}>
              <th scope="row">
                {t("VAT {rate} % included", { rate: (v.rateBp / 100).toLocaleString() })}
              </th>
              <td className="tabular">{money(v.tax, p.currency)}</td>
            </tr>
          ))}
          {tenders.map((x, i) => (
            <tr key={`t${i}`}>
              <th scope="row">{METHODS.find((m) => m.value === x.method)?.label() ?? x.method}</th>
              <td className="tabular">
                {money(x.amount + (i === changeAt ? change : 0), p.currency)}
              </td>
            </tr>
          ))}
          {change > 0 && (
            <tr>
              <th scope="row">{t("Change")}</th>
              <td className="tabular">{money(change, p.currency)}</td>
            </tr>
          )}
        </tfoot>
      </table>
    </>
  );
}

/**
 * Cash put into or taken out of the drawer outside sales (change added, money taken to the bank,
 * an expense paid out): a `pos_cash_movement` with its reason, which the session's expected cash
 * counts and nobody changes afterwards.
 */
function CashDialog(p: { session: Row; currency?: string; onClose: () => void }) {
  const d = useData();
  const [kind, setKind] = useState<"in" | "out">("out");
  const [amount, setAmount] = useState("");
  const [reason, setReason] = useState("");
  const [busy, setBusy] = useState(false);
  const minor = parseMoney(amount, p.currency);
  const amountOk = minor !== null && minor > 0;

  const save = async () => {
    if (!amountOk || !reason.trim()) return;
    setBusy(true);
    try {
      const r = await d.run("pos_cash_movement.create", {
        session_id: p.session.id,
        kind,
        amount: minor,
        reason: reason.trim(),
      });
      if (r.kind !== "ok") return d.notify(failure(r), "error");
      d.notify(
        kind === "in" ? t("Cash added to the drawer") : t("Cash taken from the drawer"),
        "ok",
      );
      p.onClose();
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      onClose={() => !busy && p.onClose()}
      title={t("Cash in / out")}
      footer={
        <>
          <Button onClick={p.onClose} disabled={busy}>
            {t("Cancel")}
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!amountOk || !reason.trim()}
            onClick={() => void save()}
          >
            {kind === "in" ? t("Add to the drawer") : t("Take from the drawer")}
          </Button>
        </>
      }
    >
      <div className="pos-cash">
        <Segmented
          label={t("Direction")}
          options={[
            { value: "in", label: t("Money in") },
            { value: "out", label: t("Money out") },
          ]}
          value={kind}
          onChange={setKind}
        />
        <Input
          label={t("Amount")}
          inputMode="decimal"
          value={amount}
          onChange={(e) => setAmount(e.target.value)}
          error={amount && !amountOk ? t("Enter an amount") : undefined}
        />
        <Input
          label={t("Reason")}
          hint={t("Such as extra change, money taken to the bank or an expense paid out.")}
          value={reason}
          onChange={(e) => setReason(e.target.value)}
        />
      </div>
    </Dialog>
  );
}

/**
 * What the close dialog read at the ask `of` (its `reload`). Null could not be read, so it isn't
 * known, and `error` says why.
 */
type Drawer = {
  of: number;
  session: Row | null;
  count: number | null;
  unfinished: Row[] | null;
  error: string;
};

/** Count the drawer and close the session, once none of its sales is unfinished. */
function CloseDialog(p: {
  session: Row;
  currency?: string;
  onClose: () => void;
  onClosed: () => void;
}) {
  const d = useData();
  // The server computes what the drawer should hold (pos_session.expected_cash: the opening cash,
  // the cash put in and taken out, and the cash payments of the paid sales); the dialog shows it
  // and sends only the count.
  const [read, setRead] = useState<Drawer | null>(null);
  const [counted, setCounted] = useState("");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [reload, setReload] = useState(0);
  const reading = read?.of !== reload;
  useEffect(() => {
    let live = true;
    const sales = (state: string, limit: number) =>
      call(d.token, "pos_order.search", {
        filter: [
          { field: "session_id", op: "eq", value: p.session.id },
          { field: "state", op: "eq", value: state },
        ],
        limit,
      });
    void (async () => {
      const [s, paid, drafts] = await Promise.all([
        call(d.token, `${SESSION}.get`, { id: p.session.id }),
        sales("paid", 1),
        sales("draft", 100),
      ]);
      if (!live) return;
      const failed = [s, drafts, paid].find((r) => r.kind !== "ok");
      setRead({
        of: reload,
        session: rowOf(s),
        count: paid.kind === "ok" ? num((paid.value as { total?: number }).total) : null,
        unfinished: drafts.kind === "ok" ? ((drafts.value as { rows?: Row[] }).rows ?? []) : null,
        error: failed ? failure(failed) : "",
      });
    })();
    return () => {
      live = false;
    };
  }, [d.token, p.session.id, reload]);

  // Sales that were never finished: the session closes only without them.
  const unfinished = read?.unfinished;
  const cancelUnfinished = async () => {
    setBusy(true);
    try {
      for (const o of unfinished ?? []) {
        const r = await d.run("pos_order.cancel", { id: o.id });
        if (r.kind !== "ok") {
          d.notify(failure(r), "error");
          break;
        }
      }
    } finally {
      setBusy(false);
      setReload((n) => n + 1);
    }
  };
  const opening = num(read?.session?.opening_cash);
  const moved = num(read?.session?.cash_moved);
  const expected = read?.session ? num(read.session.expected_cash) : null;
  const tryAgain = (e: React.MouseEvent) => {
    // The button that was pressed goes away.
    e.currentTarget.closest<HTMLElement>("[role=dialog]")?.focus();
    setReload((n) => n + 1);
  };
  const closing = parseMoney(counted, p.currency);
  const diff = closing === null || expected === null ? null : closing - expected;
  // A difference closes only with a note that explains it (the close action asserts the same).
  const [tried, setTried] = useState(false);
  const noteMissing = !!diff && !note.trim();

  const closeIt = async () => {
    if (closing === null) return;
    if (noteMissing) return setTried(true);
    setBusy(true);
    try {
      // One write: the count is kept only when the session closes, and moving the state runs
      // the close action with its group and its approval.
      const body: Record<string, unknown> = {
        id: p.session.id,
        closing_cash: closing,
        state: "closed",
      };
      if (note.trim()) body.note = note.trim();
      const r = await d.run(`${SESSION}.update`, body);
      if (r.kind === "approval") {
        d.notify(t("A manager approves the closing."), "info");
        return p.onClose();
      }
      if (r.kind !== "ok") return d.notify(failure(r), "error");
      d.notify(t("Register closed"), "ok");
      p.onClosed();
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      onClose={() => !busy && p.onClose()}
      title={t("Close the register")}
      className="pos-close"
      footer={
        <>
          <Button onClick={p.onClose} disabled={busy}>
            {t("Keep selling")}
          </Button>
          <Button
            variant="primary"
            loading={busy}
            // The number of sales is only information: closing does not wait for it.
            disabled={closing === null || expected === null || unfinished?.length !== 0}
            onClick={() => void closeIt()}
          >
            {t("Close register")}
          </Button>
        </>
      }
    >
      {expected === null ? (
        reading && <Skeleton rows={3} cols={2} />
      ) : (
        <dl className="pos-sum">
          <div>
            <dt>{t("Sales in this session")}</dt>
            <dd className="tabular">{read?.count ?? "—"}</dd>
          </div>
          <div>
            <dt>{t("Opening cash")}</dt>
            <dd className="tabular">{money(opening, p.currency)}</dd>
          </div>
          <div>
            <dt>{t("Cash taken")}</dt>
            <dd className="tabular">{money(expected - opening - moved, p.currency)}</dd>
          </div>
          {moved !== 0 && (
            <div>
              <dt>{t("Cash in and out")}</dt>
              <dd className="tabular">{money(moved, p.currency)}</dd>
            </div>
          )}
          <div className="pos-sum-total">
            <dt>{t("Expected in the drawer")}</dt>
            <dd className="tabular">{money(expected, p.currency)}</dd>
          </div>
        </dl>
      )}
      {read?.error && !reading && (
        <Notice
          tone="danger"
          title={t("Could not load records")}
          action={<Button onClick={tryAgain}>{t("Try again")}</Button>}
        >
          {read.error}
        </Notice>
      )}
      {/* Once something was answered the fields stay, with what was typed in them. */}
      {read && (
        <>
          {!!unfinished?.length && (
            <Notice
              tone="warning"
              title={t("Finish or cancel these sales before closing")}
              action={
                <Button size="sm" loading={busy || reading} onClick={() => void cancelUnfinished()}>
                  {t("Cancel unfinished sales")}
                </Button>
              }
            >
              {unfinished
                .map((o) => `${str(o.receipt_number)} (${money(num(o.total), p.currency)})`)
                .join(", ")}
            </Notice>
          )}
          <Input
            label={t("Cash counted")}
            hint={t("Count the drawer and type the amount.")}
            inputMode="decimal"
            value={counted}
            onChange={(e) => setCounted(e.target.value)}
            error={counted && closing === null ? t("Enter an amount") : undefined}
          />
          {diff !== null && diff !== 0 && (
            <Notice tone={diff < 0 ? "danger" : "warning"}>
              {diff < 0
                ? t("{amount} is missing from the drawer.", {
                    amount: money(-diff, p.currency),
                  })
                : t("{amount} more than expected is in the drawer.", {
                    amount: money(diff, p.currency),
                  })}
            </Notice>
          )}
          <Textarea
            label={t("Note")}
            hint={diff && !(tried && noteMissing) ? t("Explain the difference.") : undefined}
            error={tried && noteMissing ? t("Explain the difference before closing.") : undefined}
            rows={2}
            value={note}
            onChange={(e) => setNote(e.target.value)}
          />
          <p className="hint">{t("A closed session cannot be changed.")}</p>
        </>
      )}
    </Dialog>
  );
}
