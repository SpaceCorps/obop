// A stand-in for what the control plane asks of Stripe, for the spec of a free trial that becomes a
// plan (tests/trial-plan.spec.ts): a payment page is made, read and closed (`/v1/checkout/sessions`),
// a subscription is read and ended, a price is read, a billing portal is opened. The control plane
// believes what it reads here and not what an event says (D114), so the stand-in keeps a state of
// its own. It is not Stripe and proves nothing about Stripe: it speaks the protocol as Stripe's
// documentation describes it (general knowledge, never tried against Stripe from here), and it takes
// no payment.
//
// The page a person would pay on is at an https address that does not exist; the spec answers for it
// in the browser. What Stripe would tell the control plane afterwards is sent when the spec asks:
// `POST /control/event?session=<id>&type=<event type>&paid=1|0` finishes the page (its subscription
// is paid, or waits for its bank debit), signs the event with the webhook secret and delivers it.
// `GET /control/sessions` lists the pages that were asked for, with no secret in it. Nothing here
// reaches a network beyond loopback. Test code only.
import { createHmac } from "node:crypto";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { stripe } from "./env.ts";

export type StripeSession = {
  id: string;
  url: string;
  plan: string;
  instance: string;
  success_url: string;
  cancel_url: string;
  /** Seconds the page takes a payment for, from the moment it was made; 0 when none was asked for. */
  open_for: number;
  status: "open" | "complete" | "expired";
};

type Subscription = { id: string; plan: string; customer: string; paid: boolean; over: boolean };

/** What the plans cost, as the plan table of the control plane has it: it compares (D114). */
const EUR: Record<string, number> = { solo: 19, team: 49, business: 129 };

const price = (plan: string) => ({
  id: (stripe.prices as Record<string, string>)[plan],
  object: "price",
  active: true,
  currency: "eur",
  unit_amount: (EUR[plan] ?? 0) * 100,
  billing_scheme: "per_unit",
  transform_quantity: null,
  recurring: { interval: "month", interval_count: 1, usage_type: "licensed" },
});

const page = (s: StripeSession) => ({
  id: s.id,
  object: "checkout.session",
  status: s.status,
  url: s.status === "open" ? s.url : null,
  customer: s.status === "complete" ? `cus_${s.instance}` : null,
  subscription: s.status === "complete" ? `sub_${s.id}` : null,
});

const subscription = (s: Subscription) => ({
  id: s.id,
  object: "subscription",
  status: s.over ? "canceled" : "active",
  ended_at: s.over ? Math.floor(Date.now() / 1000) : null,
  customer: s.customer,
  items: {
    data: [
      {
        id: `si_${s.id}`,
        price: price(s.plan),
        current_period_end: Math.floor(Date.now() / 1000) + 30 * 86_400,
      },
    ],
  },
  latest_invoice: {
    id: `in_${s.id}`,
    status: s.paid ? "paid" : "open",
    hosted_invoice_url: null,
    lines: { data: [{ amount: (EUR[s.plan] ?? 0) * 100, price: { id: price(s.plan).id } }] },
  },
});

function json(res: ServerResponse, status: number, v: unknown) {
  res.statusCode = status;
  res.setHeader("content-type", "application/json");
  res.end(JSON.stringify(v));
}

async function readBody(req: IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const c of req) chunks.push(c as Buffer);
  return Buffer.concat(chunks).toString("utf8");
}

/** Starts the stand-in on `port`; events go to the webhook of the control plane at `plane`. */
export function startStripe(port: number, plane: string) {
  const sessions: StripeSession[] = [];
  const subscriptions = new Map<string, Subscription>();
  let events = 0;
  const server = createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", `http://127.0.0.1:${port}`);
    try {
      if (url.pathname === "/control/sessions") return json(res, 200, sessions);
      if (req.method === "POST" && url.pathname === "/control/event") {
        const s = sessions.find((s) => s.id === url.searchParams.get("session"));
        if (!s) return json(res, 404, { error: "no such session" });
        const paid = url.searchParams.get("paid") === "1";
        const sub = `sub_${s.id}`;
        s.status = "complete";
        subscriptions.set(sub, {
          id: sub,
          plan: s.plan,
          customer: `cus_${s.instance}`,
          paid,
          over: false,
        });
        const body = JSON.stringify({
          id: `evt_e2e_${++events}`,
          type: url.searchParams.get("type"),
          livemode: false,
          data: {
            object: {
              id: s.id,
              mode: "subscription",
              payment_status: paid ? "paid" : "unpaid",
              client_reference_id: s.instance,
              customer: `cus_${s.instance}`,
              subscription: sub,
              metadata: { instance: s.instance, plan: s.plan },
            },
          },
        });
        const at = Math.floor(Date.now() / 1000);
        const mac = createHmac("sha256", stripe.webhookSecret).update(`${at}.${body}`);
        const r = await fetch(`${plane}/api/platform/stripe/webhook`, {
          method: "POST",
          headers: {
            "content-type": "application/json",
            "stripe-signature": `t=${at},v1=${mac.digest("hex")}`,
          },
          body,
        });
        return json(res, 200, { delivered: r.status });
      }
      if (req.headers.authorization !== `Bearer ${stripe.secretKey}`)
        return json(res, 401, { error: { message: "Invalid API Key provided" } });
      const [, , what, id = "", session, close] = url.pathname.split("/");
      if (req.method === "GET" && what === "prices") {
        const plan = Object.entries(stripe.prices).find(([, p]) => p === id)?.[0];
        return plan ? json(res, 200, price(plan)) : json(res, 404, { error: { message: "none" } });
      }
      if (what === "subscriptions") {
        const s = subscriptions.get(id);
        if (!s) return json(res, 404, { error: { message: "No such subscription" } });
        if (req.method === "DELETE") s.over = true;
        return json(res, 200, subscription(s));
      }
      if (req.method === "GET" && what === "invoices") return json(res, 200, { data: [] });
      if (url.pathname.startsWith("/v1/checkout/sessions/")) {
        const s = sessions.find((s) => s.id === session);
        if (!s) return json(res, 404, { error: { message: "No such checkout.session" } });
        if (req.method === "POST" && close === "expire") {
          if (s.status !== "open")
            return json(res, 400, { error: { message: "Only open sessions can be expired" } });
          s.status = "expired";
        }
        return json(res, 200, page(s));
      }
      if (req.method === "POST" && url.pathname === "/v1/checkout/sessions") {
        const f = new URLSearchParams(await readBody(req));
        const sold = Object.entries(stripe.prices).find(
          ([, id]) => id === f.get("line_items[0][price]"),
        );
        if (f.get("mode") !== "subscription" || !sold)
          return json(res, 400, { error: { message: "No such price" } });
        const id = `cs_test_e2e${sessions.length + 1}`;
        const until = Number(f.get("expires_at") ?? 0);
        const s: StripeSession = {
          id,
          url: `${stripe.pages}/c/pay/${id}`,
          plan: sold[0],
          instance: f.get("client_reference_id") ?? "",
          success_url: f.get("success_url") ?? "",
          cancel_url: f.get("cancel_url") ?? "",
          open_for: until ? until - Math.floor(Date.now() / 1000) : 0,
          status: "open",
        };
        sessions.push(s);
        return json(res, 200, page(s));
      }
      if (req.method === "POST" && url.pathname === "/v1/billing_portal/sessions")
        return json(res, 200, { id: "bps_e2e", url: `${stripe.pages}/portal` });
      json(res, 404, { error: { message: "not in the stand-in" } });
    } catch (e) {
      json(res, 500, { error: { message: String(e) } });
    }
  });
  server.listen(port, "127.0.0.1");
  return server;
}
