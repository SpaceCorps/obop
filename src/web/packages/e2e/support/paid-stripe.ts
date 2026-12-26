// A stand-in for Stripe, for the spec of the paid way (tests/paid.spec.ts, D110): the API calls the
// control plane makes, the payment page and the customer portal a person is sent to, and the signed
// webhook events that follow.
//
// It is not Stripe and proves nothing about Stripe's side. It speaks the protocol the way Stripe's
// public documentation describes it, read in December 2026 and never tried against Stripe from here:
// docs.stripe.com/api/checkout/sessions/create, /api/subscriptions/update and /cancel,
// /api/customer_portal/sessions/create, /api/idempotent_requests, /api/errors and docs.stripe.com/webhooks.
// Where the documentation is strict, so is this: a request with a wrong key, a parameter that is not
// documented, a missing or unusable value, or an idempotency key spent on another request is refused in
// Stripe's error shape, so a change of the control plane that Stripe would refuse fails a spec.
//
// A dearer plan is invoiced at once. A card that is declined (`GET /control?card=declined`) leaves the
// change waiting (`pending_update`) and its invoice open, to be paid on the invoice's own page.
//
// Money is a number here: no card is asked for and nothing is charged. The page addresses it hands out
// are https://checkout.stripe.test and https://billing.stripe.test, because the control plane takes only
// https addresses from Stripe; the spec leads the browser from those names to this server.
//
// Events go to the webhook at once, as Stripe sends them, and again when the answer is not a 2xx. A spec
// that wants them late, twice, out of order or badly signed holds them (`GET /control?deliver=hold`) and
// sends them itself (`GET /control/send?event=<id>&signature=...`). `GET /control/state` says what was
// made and what was asked for, with no secret in it. Nothing here reaches a network beyond loopback.
// Test code only.
import { createHash, createHmac, randomBytes, timingSafeEqual } from "node:crypto";
import { createServer, type IncomingMessage, type ServerResponse } from "node:http";
import { paidStripe } from "./env.ts";

type Form = { [name: string]: string | Form };
type Json = Record<string, unknown>;

/** A refusal in Stripe's error shape. */
type StripeError = { type: string; message: string; code?: string; param?: string };
class Refused extends Error {
  status: number;
  error: StripeError;
  constructor(status: number, error: StripeError) {
    super(error.message);
    this.status = status;
    this.error = error;
  }
}

function invalid(message: string, param?: string, code?: string, status = 400): Refused {
  return new Refused(status, { type: "invalid_request_error", message, param, code });
}

const id = (prefix: string, bytes = 12) => `${prefix}_${randomBytes(bytes).toString("hex")}`;
const nowSeconds = () => Math.floor(Date.now() / 1000);
const escapeHtml = (s: string) =>
  s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);

/** `line_items[0][price]=x` as Stripe reads it: nested by the brackets. */
function parseForm(body: string): Form {
  const out: Form = {};
  for (const [name, value] of new URLSearchParams(body)) {
    const path = name.replace(/\]/g, "").split("[");
    let at = out;
    path.forEach((part, i) => {
      if (i === path.length - 1) at[part] = value;
      else at = (typeof at[part] === "object" ? at[part] : (at[part] = {})) as Form;
    });
  }
  return out;
}

const words = (s: string) => s.trim().split(/\s+/);

// The documented parameters of each call, at the levels the control plane writes to. A name that is
// not here is refused, as Stripe refuses it.
const CHECKOUT = words(`
  adaptive_pricing after_expiration allow_promotion_codes allowed_payment_method_types automatic_tax
  billing_address_collection branding_settings cancel_url client_reference_id consent_collection currency
  custom_fields custom_text customer customer_account customer_creation customer_email customer_update
  discounts excluded_payment_method_types expand expires_at integration_identifier invoice_creation
  line_items locale managed_payments marketing_attributions metadata mode name_collection optional_items
  origin_context payment_intent_data payment_method_collection payment_method_configuration
  payment_method_data payment_method_options permissions phone_number_collection redirect_on_completion
  return_url saved_payment_method_options setup_intent_data shipping_address_collection shipping_options
  submit_type subscription_data success_url tax_id_collection ui_mode wallet_options`);
const LINE_ITEM = words(
  "adjustable_quantity dynamic_tax_rates metadata price price_data quantity tax_rates",
);
const SUBSCRIPTION_DATA = words(`
  application_fee_percent billing_cycle_anchor billing_mode default_tax_rates description
  invoice_settings metadata on_behalf_of pending_invoice_item_interval proration_behavior transfer_data
  trial_end trial_period_days trial_settings`);
const PORTAL = words(`
  after_expiration configuration customer customer_account expand flow_data locale on_behalf_of
  return_url`);
const UPDATE = words(`
  add_invoice_items application_fee_percent automatic_tax billing_cycle_anchor billing_schedules
  billing_thresholds cancel_at cancel_at_period_end cancellation_details collection_method days_until_due
  default_payment_method default_source default_tax_rates description discounts expand invoice_settings
  items metadata off_session on_behalf_of pause_collection payment_behavior payment_settings
  pending_invoice_item_interval proration_behavior proration_date transfer_data trial_end trial_from_plan
  trial_settings`);
const UPDATE_ITEM = words(`
  billing_thresholds clear_usage current_trial deleted discounts id metadata plan price price_data quantity
  tax_rates`);
const CANCEL = words("cancellation_details expand invoice_now prorate");

function known(form: Form, names: string[], prefix = "") {
  for (const name of Object.keys(form))
    if (!names.includes(name)) {
      const param = prefix ? `${prefix}[${name}]` : name;
      throw invalid(`Received unknown parameter: ${param}`, param, "parameter_unknown");
    }
}

function text(form: Form, name: string, param = name): string | undefined {
  const v = form[name];
  if (v === undefined) return undefined;
  if (typeof v !== "string") throw invalid(`Invalid string: ${param}`, param);
  return v;
}

function required(form: Form, name: string, param = name): string {
  const v = text(form, name, param);
  if (!v) throw invalid(`Missing required param: ${param}.`, param, "parameter_missing");
  return v;
}

function oneOf(form: Form, name: string, values: string[]): string | undefined {
  const v = text(form, name);
  if (v !== undefined && !values.includes(v))
    throw invalid(`Invalid ${name}: must be one of ${values.join(", ")}`, name);
  return v;
}

function address(form: Form, name: string): string | undefined {
  const v = text(form, name);
  if (v !== undefined && !/^https?:$/.test(URL.canParse(v) ? new URL(v).protocol : ""))
    throw invalid("Not a valid URL", name, "url_invalid");
  return v;
}

/** At most 50 keys of 40 characters and values of 500 (docs.stripe.com/api/metadata). */
function metadata(form: Form, param = "metadata"): Record<string, string> {
  const m = form.metadata;
  if (m === undefined || m === "") return {};
  if (typeof m === "string") throw invalid("Invalid object", param);
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(m)) {
    if (typeof v !== "string" || k.length > 40 || v.length > 500)
      throw invalid(`Metadata keys have at most 40 characters and values 500`, `${param}[${k}]`);
    out[k] = v;
  }
  if (Object.keys(out).length > 50) throw invalid("Metadata has at most 50 keys", param);
  return out;
}

/** The entries of `name[0]`, `name[1]`, ... */
function entries(form: Form, name: string): Form[] {
  const list = form[name];
  if (list === undefined) return [];
  if (typeof list === "string") throw invalid("Invalid array", name);
  return Object.values(list).map((v) => {
    if (typeof v === "string") throw invalid("Invalid object", name);
    return v;
  });
}

type Session = {
  id: string;
  price: string;
  successUrl: string;
  cancelUrl: string;
  reference: string | null;
  metadata: Record<string, string>;
  subscriptionMetadata: Record<string, string>;
  created: number;
  status: "open" | "complete" | "expired";
  customer: string | null;
  subscription: string | null;
};
type Subscription = {
  id: string;
  customer: string;
  item: string;
  price: string;
  metadata: Record<string, string>;
  created: number;
  periodStart: number;
  periodEnd: number;
  status: "active" | "past_due" | "canceled";
  cancelAtPeriodEnd: boolean;
  canceledAt: number | null;
  endedAt: number | null;
  /** A change of price that waits for its payment (`pending_if_incomplete`). */
  pending: { price: string; expiresAt: number } | null;
  /** The id of its newest invoice. */
  invoice: string;
};
type Invoice = {
  id: string;
  subscription: string;
  price: string;
  cents: number;
  reason: string;
  status: "paid" | "open" | "void";
  created: number;
  paidAt: number | null;
  periodStart: number;
  periodEnd: number;
};
type Portal = { id: string; customer: string; returnUrl: string };
type Delivery = { signature: Signature; status: number };
type Event = { id: string; type: string; created: number; body: string; deliveries: Delivery[] };
/** How a delivery is signed: as documented, with another secret, half an hour ago, or not at all. */
type Signature = "good" | "wrong" | "old" | "none";

/** What the webhook endpoint is subscribed to (docs/DEPLOY.md, "Operator steps"). */
const ENABLED_EVENTS = [
  "checkout.session.completed",
  "checkout.session.async_payment_succeeded",
  "checkout.session.async_payment_failed",
  "invoice.paid",
  "invoice.payment_failed",
  "invoice.payment_action_required",
  "invoice.voided",
  "invoice.marked_uncollectible",
  "customer.subscription.updated",
  "customer.subscription.deleted",
  "customer.subscription.paused",
  "customer.subscription.resumed",
  "customer.subscription.pending_update_applied",
  "customer.subscription.pending_update_expired",
];
const MONTH = 30 * 24 * 3600;

export function startPaidStripe(port: number, webhookUrl: string) {
  const origin = `http://127.0.0.1:${port}`;
  const sessions = new Map<string, Session>();
  const subscriptions = new Map<string, Subscription>();
  const portals = new Map<string, Portal>();
  const invoices = new Map<string, Invoice>();
  const events: Event[] = [];
  const requests: { method: string; path: string; params: Form; idempotencyKey: string | null }[] =
    [];
  const spent = new Map<string, { request: string; status: number; answer: Json }>();
  let deliver: "now" | "hold" = "now";
  // Whether the next payment that Stripe takes without the person (the difference of a dearer plan)
  // goes through.
  let cardDeclined = false;

  const priceOf = (price: string, param: string) => {
    const p = Object.values(paidStripe.prices).find((x) => x.id === price);
    if (!p) throw invalid(`No such price: '${price}'`, param, "resource_missing");
    return p;
  };
  const priceObject = (price: string): Json => {
    const p = priceOf(price, "price");
    return {
      id: p.id,
      object: "price",
      active: true,
      billing_scheme: "per_unit",
      currency: paidStripe.currency,
      livemode: false,
      metadata: {},
      nickname: p.name,
      product: `prod_${p.id.slice("price_".length)}`,
      recurring: { interval: "month", interval_count: 1, usage_type: "licensed" },
      tax_behavior: "unspecified",
      type: "recurring",
      unit_amount: p.amount,
      unit_amount_decimal: String(p.amount),
    };
  };
  const sessionObject = (s: Session): Json => ({
    id: s.id,
    object: "checkout.session",
    amount_subtotal: priceOf(s.price, "price").amount,
    amount_total: priceOf(s.price, "price").amount,
    cancel_url: s.cancelUrl,
    client_reference_id: s.reference,
    created: s.created,
    currency: paidStripe.currency,
    customer: s.customer,
    expires_at: s.created + 24 * 3600,
    livemode: false,
    metadata: s.metadata,
    mode: "subscription",
    payment_status: s.status === "complete" ? "paid" : "unpaid",
    status: s.status,
    subscription: s.subscription,
    success_url: s.successUrl,
    ui_mode: "hosted_page",
    url: s.status === "open" ? `https://checkout.stripe.test/c/pay/${s.id}` : null,
  });
  // Like Stripe, it names the newest invoice and the payment method by their ids unless `expand`
  // asks for the objects.
  const subscriptionObject = (s: Subscription, expand: string[] = []): Json => ({
    id: s.id,
    object: "subscription",
    cancel_at: s.cancelAtPeriodEnd ? s.periodEnd : null,
    cancel_at_period_end: s.cancelAtPeriodEnd,
    canceled_at: s.canceledAt,
    collection_method: "charge_automatically",
    created: s.created,
    currency: paidStripe.currency,
    customer: s.customer,
    ended_at: s.endedAt,
    // The current API keeps the period on the item, not on the subscription.
    items: {
      object: "list",
      data: [
        {
          id: s.item,
          object: "subscription_item",
          created: s.created,
          current_period_start: s.periodStart,
          current_period_end: s.periodEnd,
          metadata: {},
          price: priceObject(s.price),
          quantity: 1,
          subscription: s.id,
        },
      ],
      has_more: false,
      url: `/v1/subscription_items?subscription=${s.id}`,
    },
    default_payment_method: expand.includes("default_payment_method")
      ? { id: "pm_e2e", object: "payment_method", type: "card" }
      : "pm_e2e",
    latest_invoice: expand.includes("latest_invoice")
      ? invoiceObject(invoices.get(s.invoice)!)
      : s.invoice,
    livemode: false,
    metadata: s.metadata,
    pending_update: s.pending
      ? {
          expires_at: s.pending.expiresAt,
          subscription_items: [{ id: s.item, price: priceObject(s.pending.price) }],
        }
      : null,
    status: s.status,
  });
  const invoiceObject = (i: Invoice): Json => {
    const s = subscriptions.get(i.subscription)!;
    return {
      id: i.id,
      object: "invoice",
      amount_due: i.cents,
      amount_paid: i.status === "paid" ? i.cents : 0,
      billing_reason: i.reason,
      created: i.created,
      currency: paidStripe.currency,
      customer: s.customer,
      // Stripe's own page of the invoice, on which an open one is paid.
      hosted_invoice_url: `https://billing.stripe.test/i/${i.id}`,
      lines: {
        object: "list",
        data: [
          {
            id: `il_${i.id}`,
            object: "line_item",
            amount: i.cents,
            currency: paidStripe.currency,
            period: { start: i.periodStart, end: i.periodEnd },
            pricing: { type: "price_details", price_details: { price: i.price } },
          },
        ],
        has_more: false,
      },
      livemode: false,
      // The current API names the subscription under `parent`.
      parent: {
        type: "subscription_details",
        quote_details: null,
        subscription_details: { metadata: s.metadata, subscription: s.id },
      },
      status: i.status,
      status_transitions: { paid_at: i.paidAt },
    };
  };
  /** A new invoice of `s`, which is its newest one from now on. */
  const bill = (s: Subscription, reason: string, price: string, cents: number, paid: boolean) => {
    const i: Invoice = {
      id: id("in"),
      subscription: s.id,
      price,
      cents,
      reason,
      status: paid ? "paid" : "open",
      created: nowSeconds(),
      paidAt: paid ? nowSeconds() : null,
      periodStart: s.periodStart,
      periodEnd: s.periodEnd,
    };
    invoices.set(i.id, i);
    s.invoice = i.id;
    return i;
  };

  /**
   * The `Stripe-Signature` header as documented: `t`, an HMAC-SHA256 of "<t>.<the body>" with the whole
   * endpoint secret under `v1`, the scheme `v0` that sandbox events carry and nobody may believe, and
   * the unsigned entries for debugging.
   */
  const signatureOf = (body: string, how: Signature): string | null => {
    if (how === "none") return null;
    const t = nowSeconds() - (how === "old" ? 1800 : 0);
    const secret = how === "wrong" ? "whsec_of_somebody_else" : paidStripe.webhookSecret;
    const v1 = createHmac("sha256", secret).update(`${t}.${body}`).digest("hex");
    const digest = createHash("sha256").update(body).digest("hex");
    return `t=${t},v1=${v1},v0=${digest},secret=whsec_********,destination=we_e2e,payload=${digest.slice(-8)}`;
  };
  const send = async (e: Event, how: Signature = "good"): Promise<number> => {
    const headers: Record<string, string> = {
      "content-type": "application/json; charset=utf-8",
      "user-agent": "Stripe/1.0 (stand-in)",
    };
    const signature = signatureOf(e.body, how);
    if (signature) headers["stripe-signature"] = signature;
    const status = await fetch(webhookUrl, { method: "POST", headers, body: e.body }).then(
      (r) => r.status,
      () => 0,
    );
    e.deliveries.push({ signature: how, status });
    return status;
  };
  // Automatic deliveries go out one at a time, in the order the events were made, and are tried again
  // (signed anew) while the answer is not a 2xx, with a short wait where Stripe takes hours.
  let line: Promise<void> = Promise.resolve();
  const record = (type: string, object: Json, previous?: Json) => {
    if (!ENABLED_EVENTS.includes(type)) return;
    const created = nowSeconds();
    const event: Event = {
      id: id("evt"),
      type,
      created,
      body: "",
      deliveries: [],
    };
    event.body = JSON.stringify({
      id: event.id,
      object: "event",
      api_version: "2026-12-16.endive",
      created,
      data: previous ? { object, previous_attributes: previous } : { object },
      livemode: false,
      pending_webhooks: 1,
      request: { id: null, idempotency_key: null },
      type,
    });
    events.push(event);
    if (deliver === "hold") return;
    line = line.then(async () => {
      for (const wait of [0, 500, 1000, 2000]) {
        await new Promise((r) => setTimeout(r, wait));
        const status = await send(event);
        if (status >= 200 && status < 300) return;
      }
    });
  };

  const end = (s: Subscription) => {
    s.status = "canceled";
    s.canceledAt ??= nowSeconds();
    s.endedAt = nowSeconds();
    s.pending = null;
    record("customer.subscription.deleted", subscriptionObject(s));
  };
  const live = (sub: string): Subscription => {
    const s = subscriptions.get(sub);
    if (!s || s.status === "canceled")
      throw invalid(`No such subscription: '${sub}'`, "id", "resource_missing", 404);
    return s;
  };

  /** The change of price that waits is given up: Stripe voids its invoice. */
  const giveUp = (s: Subscription) => {
    if (!s.pending) return;
    s.pending = null;
    const i = invoices.get(s.invoice)!;
    if (i.status !== "open") return;
    i.status = "void";
    record("invoice.voided", invoiceObject(i));
    record("customer.subscription.pending_update_expired", subscriptionObject(s));
  };
  /** An open invoice was paid on its page; the change of price that waited for it is made. */
  const payInvoice = (i: Invoice) => {
    const s = subscriptions.get(i.subscription)!;
    i.status = "paid";
    i.paidAt = nowSeconds();
    const waited = s.pending?.price === i.price;
    if (waited) Object.assign(s, { price: i.price, pending: null });
    record("invoice.paid", invoiceObject(i));
    record("customer.subscription.updated", subscriptionObject(s));
    if (waited) record("customer.subscription.pending_update_applied", subscriptionObject(s));
  };

  /** The person paid on the payment page: a customer, a subscription and what Stripe says of them. */
  const pay = (s: Session) => {
    const created = nowSeconds();
    const sub: Subscription = {
      id: id("sub"),
      customer: id("cus", 7),
      item: id("si", 7),
      price: s.price,
      metadata: s.subscriptionMetadata,
      created,
      periodStart: created,
      periodEnd: created + MONTH,
      status: "active",
      cancelAtPeriodEnd: false,
      canceledAt: null,
      endedAt: null,
      pending: null,
      invoice: "",
    };
    subscriptions.set(sub.id, sub);
    const first = bill(
      sub,
      "subscription_create",
      sub.price,
      priceOf(sub.price, "price").amount,
      true,
    );
    Object.assign(s, { status: "complete", customer: sub.customer, subscription: sub.id });
    record("checkout.session.completed", sessionObject(s));
    record("invoice.paid", invoiceObject(first));
  };

  /** One call of the API. Throws `Refused`. */
  const api = (method: string, path: string, form: Form, query: URLSearchParams): Json => {
    if (method === "GET" && path === "/v1/invoices") {
      const [of, status] = [query.get("subscription"), query.get("status")];
      const data = [...invoices.values()]
        .filter((i) => (!of || i.subscription === of) && (!status || i.status === status))
        .reverse()
        .slice(0, Number(query.get("limit") ?? 10))
        .map(invoiceObject);
      return { object: "list", data, has_more: false, url: "/v1/invoices" };
    }
    if (method === "POST" && path === "/v1/checkout/sessions") {
      known(form, CHECKOUT);
      required(form, "mode");
      if (oneOf(form, "mode", ["payment", "setup", "subscription"]) !== "subscription")
        throw invalid("The stand-in makes subscriptions only", "mode");
      const items = entries(form, "line_items");
      if (items.length !== 1)
        throw invalid("Missing required param: line_items.", "line_items", "parameter_missing");
      known(items[0]!, LINE_ITEM, "line_items[0]");
      const price = priceOf(
        required(items[0]!, "price", "line_items[0][price]"),
        "line_items[0][price]",
      );
      if (!/^[1-9]\d*$/.test(required(items[0]!, "quantity", "line_items[0][quantity]")))
        throw invalid("Invalid integer", "line_items[0][quantity]", "parameter_invalid_integer");
      required(form, "success_url");
      const reference = text(form, "client_reference_id");
      if (reference && reference.length > 200)
        throw invalid("client_reference_id has at most 200 characters", "client_reference_id");
      const data = form.subscription_data ?? {};
      if (typeof data === "string") throw invalid("Invalid object", "subscription_data");
      known(data, SUBSCRIPTION_DATA, "subscription_data");
      const s: Session = {
        id: id("cs_test", 24),
        price: price.id,
        successUrl: address(form, "success_url")!,
        cancelUrl: address(form, "cancel_url") ?? "",
        reference: reference ?? null,
        metadata: metadata(form),
        subscriptionMetadata: metadata(data, "subscription_data[metadata]"),
        created: nowSeconds(),
        status: "open",
        customer: null,
        subscription: null,
      };
      sessions.set(s.id, s);
      return sessionObject(s);
    }
    const session = /^\/v1\/checkout\/sessions\/(\w+)(\/expire)?$/.exec(path);
    if (session) {
      const s = sessions.get(session[1]!);
      if (!s)
        throw invalid(`No such checkout.session: ${session[1]}`, "id", "resource_missing", 404);
      if (method === "GET" && !session[2]) return sessionObject(s);
      if (method === "POST" && session[2]) {
        if (s.status !== "open")
          throw invalid("Only Checkout Sessions with a status in [open] can be expired");
        s.status = "expired";
        return sessionObject(s);
      }
    }
    const price = /^\/v1\/prices\/(\w+)$/.exec(path);
    if (method === "GET" && price) return priceObject(price[1]!);
    if (method === "POST" && path === "/v1/billing_portal/sessions") {
      known(form, PORTAL);
      const customer = required(form, "customer");
      if (![...subscriptions.values()].some((s) => s.customer === customer))
        throw invalid(`No such customer: '${customer}'`, "customer", "resource_missing");
      const p: Portal = {
        id: id("bps"),
        customer,
        returnUrl: address(form, "return_url") ?? "",
      };
      portals.set(p.id, p);
      return {
        id: p.id,
        object: "billing_portal.session",
        configuration: "bpc_e2e",
        created: nowSeconds(),
        customer,
        flow: null,
        livemode: false,
        locale: null,
        on_behalf_of: null,
        return_url: p.returnUrl,
        url: `https://billing.stripe.test/p/session/${p.id}`,
      };
    }
    const sub = /^\/v1\/subscriptions\/(\w+)$/.exec(path);
    if (sub && method === "GET") {
      const s = subscriptions.get(sub[1]!);
      if (!s) throw invalid(`No such subscription: '${sub[1]}'`, "id", "resource_missing", 404);
      return subscriptionObject(s, query.getAll("expand[]"));
    }
    if (sub && method === "DELETE") {
      known(form, CANCEL);
      const s = live(sub[1]!);
      end(s);
      return subscriptionObject(s);
    }
    if (sub && method === "POST") {
      known(form, UPDATE);
      const s = live(sub[1]!);
      const proration = oneOf(form, "proration_behavior", [
        "always_invoice",
        "create_prorations",
        "none",
      ]);
      const behaviour = oneOf(form, "payment_behavior", [
        "allow_incomplete",
        "default_incomplete",
        "error_if_incomplete",
        "pending_if_incomplete",
      ]);
      const [item] = entries(form, "items");
      let next = s.price;
      if (item) {
        known(item, UPDATE_ITEM, "items[0]");
        // Without the id of the item Stripe adds a second one and bills both.
        if (required(item, "id", "items[0][id]") !== s.item)
          throw invalid(`No such subscription item`, "items[0][id]", "resource_missing");
        next = priceOf(required(item, "price", "items[0][price]"), "items[0][price]").id;
      }
      const charged = next !== s.price && proration === "always_invoice";
      const expand = typeof form.expand === "object" ? Object.values(form.expand) : [];
      const declined = charged && cardDeclined;
      if (declined) {
        cardDeclined = false;
        if (behaviour === "error_if_incomplete")
          throw new Refused(402, {
            type: "card_error",
            code: "card_declined",
            message: "Your card was declined.",
          });
        if (behaviour !== "pending_if_incomplete")
          throw invalid(
            "The stand-in declines a card only for pending_if_incomplete and error_if_incomplete",
          );
      }
      const before = subscriptionObject(s);
      // A new list of items takes the place of a change that waits for its payment.
      if (item) giveUp(s);
      Object.assign(s.metadata, metadata(form));
      const owed = Math.max(0, priceOf(next, "price").amount - priceOf(s.price, "price").amount);
      if (declined) {
        // It waits for its payment: the price stays, and the invoice of the difference is open.
        s.pending = { price: next, expiresAt: nowSeconds() + 23 * 3600 };
        const open = bill(s, "subscription_update", next, owed, false);
        record("invoice.payment_failed", invoiceObject(open));
      } else {
        s.price = next;
        if (charged)
          record("invoice.paid", invoiceObject(bill(s, "subscription_update", next, owed, true)));
      }
      record("customer.subscription.updated", subscriptionObject(s), { items: before.items });
      return subscriptionObject(
        s,
        expand.filter((v): v is string => typeof v === "string"),
      );
    }
    throw invalid(`Unrecognized request URL (${method}: ${path}).`, undefined, undefined, 404);
  };

  const call = async (req: IncomingMessage, res: ServerResponse, url: URL) => {
    const path = url.pathname;
    const method = req.method ?? "GET";
    const body = await readBody(req);
    let status = 200;
    let answer: Json;
    try {
      const given = Buffer.from(req.headers.authorization ?? "");
      const want = Buffer.from(`Bearer ${paidStripe.secretKey}`);
      if (given.length !== want.length || !timingSafeEqual(given, want))
        throw invalid("Invalid API Key provided", undefined, undefined, 401);
      if (
        method === "POST" &&
        req.headers["content-type"]?.split(";")[0] !== "application/x-www-form-urlencoded"
      )
        throw invalid(
          "Invalid request (check that your POST content type is application/x-www-form-urlencoded).",
        );
      const params = parseForm(body);
      const key = method === "POST" ? ((req.headers["idempotency-key"] as string) ?? null) : null;
      requests.push({ method, path, params, idempotencyKey: key });
      if (key && key.length > 255) throw invalid("Idempotency keys have at most 255 characters");
      const before = key ? spent.get(key) : undefined;
      if (before) {
        if (before.request !== `${path}\n${body}`)
          throw new Refused(400, {
            type: "idempotency_error",
            message:
              "Keys for idempotent requests can only be used with the same parameters they were first used with.",
          });
        res.setHeader("idempotent-replayed", "true");
        return json(res, before.status, before.answer);
      }
      answer = api(method, path, params, url.searchParams);
      if (key) spent.set(key, { request: `${path}\n${body}`, status, answer });
    } catch (e) {
      if (!(e instanceof Refused)) throw e;
      status = e.status;
      answer = { error: e.error };
    }
    json(res, status, answer);
  };

  const control = async (res: ServerResponse, path: string, q: URLSearchParams) => {
    if (path === "/control") {
      if (q.has("deliver")) deliver = q.get("deliver") === "hold" ? "hold" : "now";
      if (q.has("card")) cardDeclined = q.get("card") === "declined";
      return json(res, 200, { deliver, cardDeclined });
    }
    if (path === "/control/send") {
      const e = events.find((x) => x.id === q.get("event"));
      if (!e) return json(res, 404, { error: "no such event" });
      return json(res, 200, {
        status: await send(e, (q.get("signature") ?? "good") as Signature),
      });
    }
    // The end of the period that is paid for, which the documentation puts a month ahead.
    if (path === "/control/period-end") {
      const s = [...subscriptions.values()].find((x) => x.metadata.instance === q.get("instance"));
      if (!s || s.status === "canceled") return json(res, 404, { error: "no such subscription" });
      if (s.cancelAtPeriodEnd) end(s);
      else {
        s.periodStart = s.periodEnd;
        s.periodEnd += MONTH;
        const paid = q.get("paid") !== "0";
        if (!paid) s.status = "past_due";
        const amount = priceOf(s.price, "price").amount;
        record(
          paid ? "invoice.paid" : "invoice.payment_failed",
          invoiceObject(bill(s, "subscription_cycle", s.price, amount, paid)),
        );
      }
      return json(res, 200, { status: s.status });
    }
    if (path === "/control/state") {
      const instance = q.get("instance");
      const mine = <T extends { metadata: Record<string, string> }>(all: Iterable<T>) =>
        [...all].filter((x) => !instance || x.metadata.instance === instance);
      return json(res, 200, {
        sessions: mine(sessions.values()).map(sessionObject),
        subscriptions: mine(subscriptions.values()).map((s) => subscriptionObject(s)),
        events: events
          .filter((e) => !instance || e.body.includes(`"instance":"${instance}"`))
          .map(({ id, type, created, deliveries }) => ({ id, type, created, deliveries })),
        requests: requests.filter((r) => !instance || JSON.stringify(r).includes(instance)),
      });
    }
    json(res, 404, { error: "not found" });
  };

  const money = (cents: number) =>
    new Intl.NumberFormat("en", { style: "currency", currency: paidStripe.currency }).format(
      cents / 100,
    );
  const perMonth = (price: string) => `${money(priceOf(price, "price").amount)} per month`;

  const server = createServer(async (req, res) => {
    const url = new URL(req.url ?? "/", origin);
    const path = url.pathname;
    try {
      if (path === "/health") return json(res, 200, { ok: true });
      if (path.startsWith("/control")) return await control(res, path, url.searchParams);
      if (path.startsWith("/v1/")) return await call(req, res, url);
      if (path === "/favicon.ico") {
        res.statusCode = 204;
        return void res.end();
      }

      // The payment page (checkout.stripe.test).
      const s = sessions.get(/^\/c\/pay\/(\w+)$/.exec(path)?.[1] ?? "");
      if (s) {
        if (s.status !== "open")
          return page(res, "Payment", "<p>This page is not open any more.</p>");
        if (req.method === "POST") {
          pay(s);
          return moveOn(res, s.successUrl);
        }
        return page(
          res,
          "Payment",
          `<h1>Subscribe to ${escapeHtml(priceOf(s.price, "price").name)}</h1>
           <p>${perMonth(s.price)}</p>
           <form method="post"><button>Subscribe</button></form>
           <p><a href="${escapeHtml(s.cancelUrl)}">Back</a></p>`,
        );
      }

      // Stripe's page of one invoice (billing.stripe.test), where an open one is paid.
      const i = invoices.get(/^\/i\/(\w+)$/.exec(path)?.[1] ?? "");
      if (i) {
        if (req.method === "POST" && i.status === "open") {
          payInvoice(i);
          await line; // the control plane hears of it before the person reads that it is paid
        }
        return page(
          res,
          "Invoice",
          `<h1>Invoice</h1><p>${money(i.cents)}</p>` +
            (i.status === "open"
              ? '<form method="post"><button>Confirm and pay</button></form>'
              : i.status === "paid"
                ? "<p>Invoice paid.</p>"
                : "<p>This invoice is void.</p>"),
        );
      }

      // The customer portal (billing.stripe.test): what the person has, and the cancel that takes
      // effect at the end of the period that is paid for.
      const p = portals.get(/^\/p\/session\/(\w+)$/.exec(path)?.[1] ?? "");
      if (p) {
        const subs = [...subscriptions.values()].filter((x) => x.customer === p.customer);
        if (req.method === "POST") {
          for (const x of subs.filter((x) => x.status === "active" && !x.cancelAtPeriodEnd)) {
            x.cancelAtPeriodEnd = true;
            x.canceledAt = nowSeconds();
            record("customer.subscription.updated", subscriptionObject(x), {
              cancel_at: null,
              cancel_at_period_end: false,
              canceled_at: null,
            });
          }
        }
        const rows = subs.map(
          (x) =>
            `<p>${escapeHtml(priceOf(x.price, "price").name)}, ${perMonth(x.price)}</p>` +
            (x.status === "canceled"
              ? "<p>Canceled</p>"
              : x.cancelAtPeriodEnd
                ? `<p>Cancels on ${new Date(x.periodEnd * 1000).toISOString().slice(0, 10)}</p>`
                : '<form method="post"><button>Cancel subscription</button></form>'),
        );
        return page(
          res,
          "Billing",
          `<h1>Your subscription</h1>${rows.join("")}<p><a href="${escapeHtml(p.returnUrl)}">Return to obop</a></p>`,
        );
      }
      page(res, "Not found", "<p>There is nothing at this address.</p>", 404);
    } catch (e) {
      json(res, 500, { error: { type: "api_error", message: String(e) } });
    }
  });
  server.listen(port, "127.0.0.1");
  return server;
}

async function readBody(req: IncomingMessage): Promise<string> {
  const chunks: Buffer[] = [];
  for await (const c of req) chunks.push(c as Buffer);
  return Buffer.concat(chunks).toString("utf8");
}

function json(res: ServerResponse, status: number, v: unknown) {
  res.statusCode = status;
  res.setHeader("content-type", "application/json");
  res.setHeader("cache-control", "no-store");
  res.end(JSON.stringify(v));
}

function page(res: ServerResponse, title: string, body: string, status = 200) {
  res.statusCode = status;
  res.setHeader("content-type", "text/html; charset=utf-8");
  res.setHeader("cache-control", "no-store");
  res.end(
    `<!doctype html><html lang="en"><meta charset="utf-8"><title>Stand-in for Stripe: ${title}</title><body style="font:16px system-ui;max-width:32rem;margin:10vh auto">${body}`,
  );
}

/** Checkout leaves its page by script, a navigation of its own that a spec can route; a redirect is not. */
function moveOn(res: ServerResponse, where: string) {
  page(res, "Paid", `<script>location.replace(${JSON.stringify(where)})</script>`);
}
