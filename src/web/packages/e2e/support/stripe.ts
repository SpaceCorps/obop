// A stand-in for Stripe, for the payment specs of the control plane (tests/pay.spec.ts, D114, and
// tests/trial-plan.spec.ts, D115): the calls the control plane makes (Checkout Sessions,
// subscriptions, invoices, prices, the customer portal), the two pages a person pays on, and the
// signed events that follow.
//
// It is not Stripe and proves nothing about Stripe: it does what Stripe's public documentation says
// of these calls (read, never tried against Stripe from here), and no more of it than the specs
// need. No card is asked for and no money moves: the pages have buttons.
//
//   GET  /c/<session>        the payment page: "Pay by card", "Pay from the bank account", "Back"
//   GET  /i/<invoice>        the page of an invoice: "Confirm and pay"
//   GET  /control/sessions   what became of the pages of an instance (?instance=<id>)
//   POST /control/session    ?id=<session>&status=expired: the page ran out
//   POST /control/events     ?on=0|1: whether events are sent (one that never comes)
//   POST /control/report     ?instance=<id>: the event of its finished page, late
//   POST /control/arrive     ?instance=<id>: the money of the bank payment has come
//
// With `WRONG_BUSINESS_PRICE` the price of the Business plan is wrong on purpose, from the start: a
// plan like that must not be offered. Nothing here reaches a network beyond loopback. Test code only.
import { createHmac } from "node:crypto";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { stripe } from "./env.ts";

type Status = "open" | "complete" | "expired";
type Session = {
  id: string;
  status: Status;
  instance: string;
  price: string;
  subscription: string | null;
  customer: string | null;
  success: string;
  cancel: string;
  /** Seconds the page takes a payment for, from the moment it was made; 0 when none was asked for. */
  openFor: number;
};
type Invoice = {
  id: string;
  subscription: string;
  status: "open" | "paid" | "void";
  price: string;
  cents: number;
  paidAt: number | null;
};
type Subscription = {
  id: string;
  customer: string;
  instance: string;
  status: "active" | "canceled";
  price: string;
  invoice: string;
  method: "card" | "sepa_debit";
  pending: string | null;
};

const now = () => Math.floor(Date.now() / 1000);
const MONTH = 30 * 86_400;

/** What each price costs at Stripe, in cents, when the operator made no slip. */
const RIGHT_PRICES: Record<string, number> = {
  [stripe.prices.solo]: 1900,
  [stripe.prices.team]: 4900,
  [stripe.prices.business]: 12900,
};
/** The same with a slip: Business is 12.90 and not 129.00. */
export const WRONG_BUSINESS_PRICE = { ...RIGHT_PRICES, [stripe.prices.business]: 1290 };

function json(res: ServerResponse, status: number, v: unknown) {
  res.statusCode = status;
  res.setHeader("content-type", "application/json");
  res.setHeader("cache-control", "no-store");
  res.end(JSON.stringify(v));
}

function page(res: ServerResponse, body: string) {
  res.statusCode = 200;
  res.setHeader("content-type", "text/html; charset=utf-8");
  res.setHeader("cache-control", "no-store");
  res.end(
    `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>Stand-in for Stripe</title><body style="font:16px system-ui;max-width:32rem;margin:10vh auto"><h1>Stand-in for Stripe</h1>${body}</body></html>`,
  );
}

function go(res: ServerResponse, to: string) {
  res.statusCode = 303;
  res.setHeader("location", to);
  res.end();
}

async function form(req: IncomingMessage): Promise<URLSearchParams> {
  const chunks: Buffer[] = [];
  for await (const c of req) chunks.push(c as Buffer);
  return new URLSearchParams(Buffer.concat(chunks).toString("utf8"));
}

const button = (action: string, label: string) =>
  `<form method="post" action="${action}"><button style="font:inherit;margin:.5rem 0">${label}</button></form>`;

/** `webhook` is the address the control plane takes Stripe's events at; `CENTS` what prices cost. */
export function startStripe(port: number, webhook: string, CENTS = RIGHT_PRICES) {
  const origin = `http://127.0.0.1:${port}`;
  const sessions = new Map<string, Session>();
  const byKey = new Map<string, string>();
  const subscriptions = new Map<string, Subscription>();
  const invoices = new Map<string, Invoice>();
  let events = true;
  let count = 0;
  const next = (kind: string) => `${kind}_e2e_${++count}`;

  // ---- the objects as Stripe writes them ----
  const price = (id: string) => ({
    id,
    object: "price",
    active: true,
    currency: "eur",
    unit_amount: CENTS[id],
    billing_scheme: "per_unit",
    transform_quantity: null,
    recurring: { interval: "month", interval_count: 1, usage_type: "licensed" },
  });
  const session = (s: Session) => ({
    id: s.id,
    object: "checkout.session",
    mode: "subscription",
    status: s.status,
    url: s.status === "open" ? `${origin}/c/${s.id}` : null,
    client_reference_id: s.instance,
    customer: s.customer,
    subscription: s.subscription,
  });
  const invoice = (i: Invoice) => ({
    id: i.id,
    object: "invoice",
    status: i.status,
    amount_paid: i.status === "paid" ? i.cents : 0,
    hosted_invoice_url: `${origin}/i/${i.id}`,
    status_transitions: { paid_at: i.paidAt },
    parent: { subscription_details: { subscription: i.subscription } },
    lines: {
      data: [{ amount: i.cents, pricing: { price_details: { price: i.price } } }],
    },
  });
  const subscription = (s: Subscription) => ({
    id: s.id,
    object: "subscription",
    customer: s.customer,
    status: s.status,
    ended_at: s.status === "canceled" ? now() : null,
    default_payment_method: { id: "pm_e2e", type: s.method },
    items: {
      data: [{ id: `si_${s.id}`, price: price(s.price), current_period_end: now() + MONTH }],
    },
    latest_invoice: invoice(invoices.get(s.invoice)!),
    pending_update: s.pending
      ? { expires_at: now() + 23 * 3600, subscription_items: [{ price: price(s.pending) }] }
      : null,
  });

  // ---- events ----
  async function send(type: string, object: unknown) {
    if (!events) return;
    const at = now();
    const body = JSON.stringify({
      id: next("evt"),
      object: "event",
      type,
      created: at,
      livemode: false,
      data: { object },
    });
    const v1 = createHmac("sha256", stripe.webhookSecret).update(`${at}.${body}`).digest("hex");
    const r = await fetch(webhook, {
      method: "POST",
      headers: { "content-type": "application/json", "stripe-signature": `t=${at},v1=${v1}` },
      body,
    });
    if (!r.ok) throw new Error(`the control plane answered ${r.status} to ${type}`);
  }

  const bill = (sub: string, of: string, cents: number, paid: boolean): Invoice => {
    const i: Invoice = {
      id: next("in"),
      subscription: sub,
      status: paid ? "paid" : "open",
      price: of,
      cents,
      paidAt: paid ? now() : null,
    };
    invoices.set(i.id, i);
    return i;
  };

  /** The event that says that the page `s` was finished, and whether its money is there. */
  const completed = (s: Session, paid: boolean) =>
    send("checkout.session.completed", {
      ...session(s),
      payment_status: paid ? "paid" : "unpaid",
    });

  /** The person finished the page: by card the money is there, by bank it takes days. */
  async function finish(s: Session, method: Subscription["method"]) {
    const id = next("sub");
    const sub: Subscription = {
      id,
      customer: next("cus"),
      instance: s.instance,
      status: "active",
      price: s.price,
      invoice: bill(id, s.price, CENTS[s.price]!, method === "card").id,
      method,
      pending: null,
    };
    subscriptions.set(id, sub);
    Object.assign(s, { status: "complete", subscription: id, customer: sub.customer });
    await completed(s, method === "card");
    if (method === "card") await send("invoice.paid", invoice(invoices.get(sub.invoice)!));
  }

  /** The money of an open invoice came; a change of price that waited for it is made. */
  async function settle(i: Invoice) {
    Object.assign(i, { status: "paid", paidAt: now() });
    const sub = subscriptions.get(i.subscription)!;
    if (sub.pending === i.price) Object.assign(sub, { price: i.price, pending: null });
    await send("customer.subscription.updated", subscription(sub));
    await send("invoice.paid", invoice(i));
  }

  // ---- the calls of the control plane ----
  async function api(req: IncomingMessage, res: ServerResponse, path: string, q: URLSearchParams) {
    const refuse = (status: number, message: string) => json(res, status, { error: { message } });
    if (req.headers.authorization !== `Bearer ${stripe.secretKey}`)
      return refuse(401, "Invalid API Key provided");
    const [kind, id, what] = path.replace(/^\/v1\/(checkout\/|billing_portal\/)?/, "").split("/");
    const post = req.method === "POST" ? await form(req) : new URLSearchParams();

    if (path.startsWith("/v1/checkout/sessions")) {
      if (req.method === "POST" && !id) {
        const key = String(req.headers["idempotency-key"] ?? "");
        const again = sessions.get(byKey.get(key) ?? "");
        if (again) return json(res, 200, session(again));
        const until = Number(post.get("expires_at") ?? 0);
        const s: Session = {
          id: next("cs"),
          status: "open",
          instance: post.get("client_reference_id") ?? "",
          price: post.get("line_items[0][price]") ?? "",
          subscription: null,
          customer: null,
          success: post.get("success_url") ?? "",
          cancel: post.get("cancel_url") ?? "",
          openFor: until ? until - now() : 0,
        };
        sessions.set(s.id, s);
        if (key) byKey.set(key, s.id);
        return json(res, 200, session(s));
      }
      const s = sessions.get(id ?? "");
      if (!s) return refuse(404, "No such checkout.session");
      if (req.method === "POST" && what === "expire") {
        if (s.status !== "open")
          return refuse(400, "Only Checkout Sessions with a status of open can be expired.");
        s.status = "expired";
      }
      return json(res, 200, session(s));
    }
    if (kind === "subscriptions") {
      const s = subscriptions.get(id ?? "");
      if (!s) return refuse(404, "No such subscription");
      if (req.method === "DELETE") s.status = "canceled";
      const to = post.get("items[0][price]");
      if (to && to !== s.price) {
        // Neither is paid at once. This card always wants the person, and the change waits for
        // them; a bank debit is made at once and its money takes days.
        s.invoice = bill(s.id, to, Math.max(0, CENTS[to]! - CENTS[s.price]!), false).id;
        if (post.get("payment_behavior") === "pending_if_incomplete") s.pending = to;
        else s.price = to;
      }
      return json(res, 200, subscription(s));
    }
    if (kind === "invoices") {
      const of = [...invoices.values()].filter(
        (i) => i.subscription === q.get("subscription") && i.status === q.get("status"),
      );
      return json(res, 200, { data: of.reverse().slice(0, 1).map(invoice) });
    }
    if (kind === "prices")
      return id && CENTS[id] ? json(res, 200, price(id)) : refuse(404, "No such price");
    refuse(404, "Unrecognized request URL");
  }

  const server = createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", origin);
    const { pathname: path, searchParams: q } = url;
    try {
      if (path === "/health") return json(res, 200, { ok: true });
      // Browsers ask for an icon; an empty answer keeps the console guard of the specs quiet.
      if (path === "/favicon.ico") {
        res.statusCode = 204;
        return void res.end();
      }
      if (path.startsWith("/v1/")) return await api(req, res, path, q);

      // ---- for the specs ----
      if (path === "/control/sessions")
        return json(
          res,
          200,
          [...sessions.values()].filter((s) => s.instance === q.get("instance")),
        );
      if (path === "/control/session") {
        sessions.get(q.get("id")!)!.status = q.get("status") as Status;
        return json(res, 200, {});
      }
      if (path === "/control/events") {
        events = q.get("on") !== "0";
        return json(res, 200, { events });
      }
      if (path === "/control/report") {
        const s = [...sessions.values()]
          .reverse()
          .find((s) => s.instance === q.get("instance") && s.status === "complete")!;
        const sub = subscriptions.get(s.subscription!)!;
        await completed(s, invoices.get(sub.invoice)!.status === "paid");
        return json(res, 200, {});
      }
      if (path === "/control/arrive") {
        const sub = [...subscriptions.values()].find((s) => s.instance === q.get("instance"))!;
        await settle(invoices.get(sub.invoice)!);
        return json(res, 200, {});
      }

      // ---- the pages a person sees ----
      const [, at, id, how] = path.split("/");
      const s = at === "c" ? sessions.get(id ?? "") : undefined;
      if (s) {
        if (s.status !== "open") return page(res, "<p>This page is over. Nothing can be paid.</p>");
        if (req.method === "POST") {
          await finish(s, how === "bank" ? "sepa_debit" : "card");
          return go(res, s.success);
        }
        return page(
          res,
          `<p>EUR ${(CENTS[s.price]! / 100).toFixed(2)} a month</p>` +
            button(`/c/${s.id}/card`, "Pay by card") +
            button(`/c/${s.id}/bank`, "Pay from the bank account") +
            `<p><a href="${s.cancel}">Back</a></p>`,
        );
      }
      const i = at === "i" ? invoices.get(id ?? "") : undefined;
      if (i) {
        if (req.method === "POST" && i.status === "open") await settle(i);
        return page(
          res,
          i.status === "open"
            ? `<p>Your bank wants you to confirm this payment.</p>${button(`/i/${i.id}/confirm`, "Confirm and pay")}`
            : "<p>Invoice paid.</p>",
        );
      }
      json(res, 404, { error: "not found" });
    } catch (e) {
      json(res, 500, { error: { message: String(e) } });
    }
  });
  server.listen(port, "127.0.0.1");
  return server;
}
