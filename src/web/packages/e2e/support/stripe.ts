// A stand-in for the three things the control plane asks of Stripe, for the spec of a free trial
// that becomes a plan (tests/trial-plan.spec.ts): a payment page is made (`POST
// /v1/checkout/sessions`), a subscription is ended, a billing portal is opened. It is not Stripe and
// proves nothing about Stripe: it speaks the protocol as Stripe's documentation describes it
// (general knowledge, never tried against Stripe from here), and it takes no payment.
//
// The page a person would pay on is at an https address that does not exist; the spec answers for it
// in the browser. What Stripe would tell the control plane afterwards is sent when the spec asks:
// `POST /control/event?session=<id>&type=<event type>&paid=1|0` signs the event with the webhook
// secret and delivers it. `GET /control/sessions` lists the pages that were asked for, with no
// secret in it. Nothing here reaches a network beyond loopback. Test code only.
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
};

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
  let events = 0;
  const server = createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", `http://127.0.0.1:${port}`);
    try {
      if (url.pathname === "/control/sessions") return json(res, 200, sessions);
      if (req.method === "POST" && url.pathname === "/control/event") {
        const s = sessions.find((s) => s.id === url.searchParams.get("session"));
        if (!s) return json(res, 404, { error: "no such session" });
        const body = JSON.stringify({
          id: `evt_e2e_${++events}`,
          type: url.searchParams.get("type"),
          livemode: false,
          data: {
            object: {
              id: s.id,
              mode: "subscription",
              payment_status: url.searchParams.get("paid") === "1" ? "paid" : "unpaid",
              client_reference_id: s.instance,
              customer: `cus_${s.instance}`,
              subscription: `sub_${s.id}`,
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
      if (req.method === "POST" && url.pathname === "/v1/checkout/sessions") {
        const f = new URLSearchParams(await readBody(req));
        const price = Object.entries(stripe.prices).find(
          ([, id]) => id === f.get("line_items[0][price]"),
        );
        if (f.get("mode") !== "subscription" || !price)
          return json(res, 400, { error: { message: "No such price" } });
        const id = `cs_test_e2e${sessions.length + 1}`;
        const until = Number(f.get("expires_at") ?? 0);
        const s: StripeSession = {
          id,
          url: `${stripe.pages}/c/pay/${id}`,
          plan: price[0],
          instance: f.get("client_reference_id") ?? "",
          success_url: f.get("success_url") ?? "",
          cancel_url: f.get("cancel_url") ?? "",
          open_for: until ? until - Math.floor(Date.now() / 1000) : 0,
        };
        sessions.push(s);
        return json(res, 200, { id: s.id, object: "checkout.session", url: s.url });
      }
      if (req.method === "POST" && url.pathname === "/v1/billing_portal/sessions")
        return json(res, 200, { id: "bps_e2e", url: `${stripe.pages}/portal` });
      if (req.method === "DELETE" && url.pathname.startsWith("/v1/subscriptions/"))
        return json(res, 200, { id: url.pathname.split("/").pop(), status: "canceled" });
      json(res, 404, { error: { message: "not in the stand-in" } });
    } catch (e) {
      json(res, 500, { error: { message: String(e) } });
    }
  });
  server.listen(port, "127.0.0.1");
  return server;
}
