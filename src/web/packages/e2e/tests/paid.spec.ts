// The paid way (D110, PROPOSED: nothing is offered or charged): what a person sees from the sign-up to
// the end of a subscription, on a control plane that has every Stripe setting and an llmproxy
// (`support/serve.ts paid`), against the real binary, a fake provisioner and two stand-ins
// (`support/paid-stripe.ts`, `support/llmproxy.ts`). The money rules themselves are held by the unit tests of
// `obop-platform`; this is the page, the payment page, the signed events that come after it (at once,
// late, twice, in the wrong order, and not from Stripe) and what is on the page then.
//
// Nothing here has met the real Stripe or a real LiteLLM (docs/ISSUES.md, Z17).
import type { APIRequestContext, Locator, Page } from "@playwright/test";
import { llmProxyUrl, paidStripe, paidStripeUrl, paidUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

const PASSWORD = "e2e paid password 1";
/** What a person who paid reads until Stripe has said so. */
const CONFIRMING = "Your instance is set up as soon as the payment is confirmed.";
const emailFor = (uid: (p: string) => string) => `${uid("payer").replace(/ /g, "-")}@example.test`;
// 3 to 30 characters; the slug comes from the name.
const nameFor = (uid: (p: string) => string) => uid("Paid").replace(/ /g, "").slice(0, 24);

type Event = {
  id: string;
  type: string;
  deliveries: { signature: string; status: number }[];
};
type State = {
  sessions: { id: string; status: string }[];
  subscriptions: { id: string; status: string; items: { data: { price: { id: string } }[] } }[];
  events: Event[];
  requests: { method: string; path: string; params: Record<string, unknown> }[];
};
type Key = {
  alias: string;
  models: string[];
  maxBudget: number;
  blocked: boolean;
};

/** What the stand-in for Stripe holds of one instance, and what it was asked about it. */
const stripeState = async (request: APIRequestContext, instance: string): Promise<State> =>
  (await request.get(`${paidStripeUrl()}/control/state?instance=${instance}`)).json();
const stripeControl = async (request: APIRequestContext, query: string) =>
  expect((await request.get(`${paidStripeUrl()}/control?${query}`)).ok()).toBe(true);
/** Send one event to the webhook as Stripe does; what the control plane answered. */
async function deliver(request: APIRequestContext, event: Event, signature = "good") {
  const r = await request.get(
    `${paidStripeUrl()}/control/send?event=${event.id}&signature=${signature}`,
  );
  return ((await r.json()) as { status: number }).status;
}
/** The AI keys that the stand-in for the llmproxy holds for one instance. */
const proxyKeys = async (request: APIRequestContext, instance: string): Promise<Key[]> => {
  const { keys } = await (await request.get(`${llmProxyUrl()}/control/keys`)).json();
  return (keys as Key[]).filter((k) => k.alias === `obop-${instance}`);
};

// Events go out at once unless a spec holds them, and no spec leaves the switch behind.
test.beforeEach(({ request }) => stripeControl(request, "deliver=now&card=ok"));

/**
 * The control plane takes only https addresses from Stripe, so the pages of the stand-in have names of
 * their own. This leads the browser from those names to the stand-in on loopback.
 */
async function reachStripe(page: Page) {
  await page.context().route(/^https:\/\/(checkout|billing)\.stripe\.test\//, async (route) => {
    const u = new URL(route.request().url());
    const response = await route.fetch({
      url: `${paidStripeUrl()}${u.pathname}${u.search}`,
      maxRedirects: 0,
    });
    await route.fulfill({ response });
  });
}

async function signUp(page: Page, email: string) {
  await reachStripe(page);
  await page.goto(`${paidUrl()}/app/`);
  await page.getByLabel("Email").fill(email);
  // Two boxes hold "password" in their label; the first starts with it ("Password *").
  await page.getByLabel(/^Password/).fill(PASSWORD);
  await page.getByLabel("Confirm password").fill(PASSWORD);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
}

/** Choose a plan, name the instance and go to the payment page. */
async function toPayment(page: Page, plan: string, name: string) {
  await page.getByRole("radio", { name: plan, exact: true }).check();
  await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
  await page.getByRole("button", { name: "Pay and create" }).click();
  await expect(page.getByRole("heading", { name: `Subscribe to obop ${plan}` })).toBeVisible();
}

const itemOf = (page: Page, name: string): Locator =>
  page.locator("ul.instances li", { hasText: name });

/** The signed-in person's own calls, for what the page has no control for. */
async function asPerson(page: Page, request: APIRequestContext) {
  const token = await page.evaluate(() => sessionStorage.getItem("obop-platform-token"));
  const headers = { authorization: `Bearer ${token}` };
  return {
    idOf: async (name: string) => {
      const r = await request.get(`${paidUrl()}/api/platform/instances`, { headers });
      const { instances } = (await r.json()) as { instances: { id: string; name: string }[] };
      return instances.find((i) => i.name === name)!.id;
    },
    changePlan: (id: string, plan: string) =>
      request.post(`${paidUrl()}/api/platform/instances/${id}/plan`, { headers, data: { plan } }),
  };
}

test.describe("what the cards say is what the payment page takes", () => {
  for (const [id, price] of Object.entries(paidStripe.prices)) {
    const plan = price.name.replace("obop ", "");
    test(`${plan}: the name, the price and the currency`, async ({ page, request, uid }) => {
      const { plans, billing } = await (
        await request.get(`${paidUrl()}/api/platform/plans`)
      ).json();
      expect(billing).toBe(true);
      const offered = plans.find((p: { id: string }) => p.id === id);
      // What the control plane offers is what the operator made in Stripe: name, amount, currency.
      expect(offered.name).toBe(plan);
      expect(offered.price_eur * 100).toBe(price.amount);
      expect(offered.currency.toLowerCase()).toBe(paidStripe.currency);

      await signUp(page, emailFor(uid));
      const card = page.getByRole("radio", { name: plan, exact: true });
      await expect(card).toHaveAccessibleDescription(new RegExp(`^€${price.amount / 100} a month`));
      await toPayment(page, plan, nameFor(uid));
      await expect(page.getByText(`€${price.amount / 100}.00 per month`)).toBeVisible();
    });
  }
});

test.describe("from the sign-up to the end of the subscription", () => {
  test("a person pays, has a running instance, moves to another plan, cancels, and it ends", async ({
    page,
    request,
    uid,
  }) => {
    test.setTimeout(90_000);
    await signUp(page, emailFor(uid));
    const name = nameFor(uid);
    await toPayment(page, "Team", name);
    await page.getByRole("button", { name: "Subscribe" }).click();

    // Back in the app, which says that the payment came and shows the instance come up by itself.
    await expect(page).toHaveURL(`${paidUrl()}/app/`);
    await expect(page.getByText("Payment received.")).toBeVisible();
    const item = itemOf(page, name);
    await expect(item.getByText("Running", { exact: true })).toBeVisible();
    await expect(item.getByText("Team", { exact: true })).toBeVisible();
    await expect(item.getByRole("link", { name: "Open back office" })).toHaveAttribute(
      "href",
      /^https:\/\/.*\.fake\.test\/admin\/$/,
    );

    // One session, one subscription, one key: with the budget and the models of the plan, and with
    // nothing in it that says who the person is.
    const person = await asPerson(page, request);
    const id = await person.idOf(name);
    const keys = await proxyKeys(request, id);
    expect(keys).toHaveLength(1);
    expect(keys[0]).toMatchObject({ maxBudget: 12, blocked: false });
    expect(keys[0]!.models).toHaveLength(2);
    expect(JSON.stringify(keys)).not.toContain("@");
    let state = await stripeState(request, id);
    expect(state.sessions.map((s) => s.status)).toEqual(["complete"]);
    expect(state.subscriptions.map((s) => s.status)).toEqual(["active"]);

    // What the allowance is and what is used of it, in the money the proxy counts.
    await request.get(`${llmProxyUrl()}/control/spend?alias=${keys[0]!.alias}&usd=3`);
    await page.reload();
    const meter = item.getByRole("meter", { name: "AI allowance" });
    await expect(meter).toHaveAttribute("aria-valuenow", "25");
    await expect(item.getByText("$3 of $12 of this month's AI allowance used")).toBeVisible();

    // A dearer plan counts when its invoice is paid: with a card that is declined the change
    // waits, and the person pays it on Stripe's page of the invoice.
    await stripeControl(request, "card=declined");
    const declined = await person.changePlan(id, "business");
    expect(await declined.json()).toMatchObject({
      plan: "team",
      pending_plan: "business",
      payment: "due",
      pay_url: expect.stringContaining("https://billing.stripe.test/i/"),
    });
    await page.reload();
    await expect(item.getByText("Team", { exact: true })).toBeVisible();
    await expect(item).toContainText("The change to the Business plan waits for its payment.");
    expect((await proxyKeys(request, id))[0]).toMatchObject({ maxBudget: 12 });
    await page.getByRole("button", { name: `Pay now: ${name}` }).click();
    await page.getByRole("button", { name: "Confirm and pay" }).click();
    await expect(page.getByText("Invoice paid.")).toBeVisible();
    await page.goto(`${paidUrl()}/app/`);
    await expect(item.getByText("Business", { exact: true })).toBeVisible();
    await expect(item.getByText("of $35 of this month's AI allowance used")).toBeVisible();
    expect((await proxyKeys(request, id))[0]).toMatchObject({ maxBudget: 35, blocked: false });

    // The portal says what is paid now, and ends it there at the end of the paid period.
    await item.getByRole("button", { name: "Billing" }).click();
    await expect(page.getByText("obop Business, €129.00 per month")).toBeVisible();
    await page.getByRole("button", { name: "Cancel subscription" }).click();
    await expect(page.getByText(/^Cancels on \d{4}-\d\d-\d\d$/)).toBeVisible();
    await page.getByRole("link", { name: "Return to obop" }).click();
    await expect(page).toHaveURL(`${paidUrl()}/app/`);
    await expect(item.getByText("Running", { exact: true })).toBeVisible();

    await request.get(`${paidStripeUrl()}/control/period-end?instance=${id}`);
    await expect
      .poll(async () => {
        await page.reload();
        return item.getByText("Suspended", { exact: true }).count();
      })
      .toBe(1);
    await expect(item.getByText("The subscription ended.")).toBeVisible();
    await expect(item.getByRole("link", { name: "Open back office" })).toHaveCount(0);
    await expect.poll(async () => (await proxyKeys(request, id))[0]!.blocked).toBe(true);
    state = await stripeState(request, id);
    expect(state.subscriptions.map((s) => s.status)).toEqual(["canceled"]);

    // Every event was signed the documented way and taken.
    for (const e of state.events)
      expect(e.deliveries, `${e.type}: ${JSON.stringify(e.deliveries)}`).toEqual([
        { signature: "good", status: 200 },
      ]);
  });

  test("a person who deletes an instance that is paid for ends the subscription with it", async ({
    page,
    request,
    uid,
  }) => {
    await signUp(page, emailFor(uid));
    const name = nameFor(uid);
    await toPayment(page, "Solo", name);
    await page.getByRole("button", { name: "Subscribe" }).click();
    const item = itemOf(page, name);
    await expect(item.getByText("Running", { exact: true })).toBeVisible();
    const id = await (await asPerson(page, request)).idOf(name);

    await item.getByRole("button", { name: "Delete" }).click();
    await page
      .getByRole("alertdialog", { name: "Delete instance?" })
      .getByRole("button", { name: "Delete instance" })
      .click();
    await expect(item).toHaveCount(0);
    // The row goes when the instance is gone; the subscription and the key end right after it.
    await expect
      .poll(async () => (await stripeState(request, id)).subscriptions.map((s) => s.status))
      .toEqual(["canceled"]);
    await expect.poll(() => proxyKeys(request, id)).toEqual([]);
  });

  test("a person who goes back from the payment page is told that nothing was charged", async ({
    page,
    request,
    uid,
  }) => {
    await signUp(page, emailFor(uid));
    const name = nameFor(uid);
    await toPayment(page, "Solo", name);
    await page.getByRole("link", { name: "Back" }).click();
    await expect(page.getByText("Payment was cancelled. Nothing was charged.")).toBeVisible();
    const item = itemOf(page, name);
    await expect(item.getByText("Waiting for payment", { exact: true })).toBeVisible();
    await expect(item.getByRole("link", { name: "Open back office" })).toHaveCount(0);
    const { subscriptions } = await stripeState(
      request,
      await (await asPerson(page, request)).idOf(name),
    );
    expect(subscriptions).toEqual([]);
  });
});

test.describe("the events of Stripe", () => {
  /** A paid instance whose events are all still held by the stand-in. */
  async function paidAndHeld(page: Page, request: APIRequestContext, email: string, name: string) {
    await stripeControl(request, "deliver=hold");
    await signUp(page, email);
    await toPayment(page, "Team", name);
    await page.getByRole("button", { name: "Subscribe" }).click();
    // The person paid, but no message of Stripe says so yet: the page does not claim that it did.
    await expect(page.getByText(CONFIRMING)).toBeVisible();
    await expect(page.getByText("Payment received.")).toHaveCount(0);
    const id = await (await asPerson(page, request)).idOf(name);
    const event = async (type: string) =>
      (await stripeState(request, id)).events.findLast((e) => e.type === type)!;
    return { id, event, item: itemOf(page, name) };
  }

  test("that come late, twice and in the wrong order make one instance and one key", async ({
    page,
    request,
    uid,
  }) => {
    const { id, event, item } = await paidAndHeld(page, request, emailFor(uid), nameFor(uid));
    // Late: the page waits with the person, and says neither that the money came nor that it did not.
    await expect(item.getByText("Waiting for payment", { exact: true })).toBeVisible();
    await page.waitForTimeout(2500);
    await expect(item.getByText("Waiting for payment", { exact: true })).toBeVisible();
    await expect(page.getByText(CONFIRMING)).toBeVisible();

    // The wrong order and twice: the invoice before the completed payment, and each of them again.
    // The control plane may ask for a repeat of what it cannot place yet, as Stripe allows.
    const [paid, completed] = [
      await event("invoice.paid"),
      await event("checkout.session.completed"),
    ];
    const early = await deliver(request, paid);
    expect([200, 503]).toContain(early);
    for (const e of [completed, completed, paid, completed, paid])
      expect(await deliver(request, e), e.type).toBe(200);

    // The page finds out by itself, without a reload.
    await expect(item.getByText("Running", { exact: true })).toBeVisible();
    await expect(page.getByText("Payment received.")).toBeVisible();
    await expect(page.getByText(CONFIRMING)).toHaveCount(0);
    await expect(itemOf(page, "Paid")).toHaveCount(1);
    expect(await proxyKeys(request, id)).toHaveLength(1);
  });

  test("that are not signed by Stripe change nothing", async ({ page, request, uid }) => {
    const { event, item } = await paidAndHeld(page, request, emailFor(uid), nameFor(uid));
    const completed = await event("checkout.session.completed");
    // Another secret, a signature of half an hour ago, and none at all.
    for (const signature of ["wrong", "old", "none"])
      expect(await deliver(request, completed, signature), signature).toBe(400);
    await page.reload();
    await expect(item.getByText("Waiting for payment", { exact: true })).toBeVisible();
    // The same event with a good signature is taken: the refusals did not use it up.
    expect(await deliver(request, completed)).toBe(200);
    await page.reload();
    await expect(item.getByText("Running", { exact: true })).toBeVisible();
  });

  test("that arrive after the end do not bring the instance back", async ({
    page,
    request,
    uid,
  }) => {
    const { id, event, item } = await paidAndHeld(page, request, emailFor(uid), nameFor(uid));
    const [paid, completed] = [
      await event("invoice.paid"),
      await event("checkout.session.completed"),
    ];
    expect(await deliver(request, completed)).toBe(200);
    await expect(item.getByText("Running", { exact: true })).toBeVisible();
    // Cancelled in the portal, and the paid period is over.
    await item.getByRole("button", { name: "Billing" }).click();
    await page.getByRole("button", { name: "Cancel subscription" }).click();
    await page.getByRole("link", { name: "Return to obop" }).click();
    await request.get(`${paidStripeUrl()}/control/period-end?instance=${id}`);
    expect(await deliver(request, await event("customer.subscription.deleted"))).toBe(200);

    // What Stripe made before the end and delivers after it.
    for (const e of [await event("customer.subscription.updated"), paid, completed])
      expect(await deliver(request, e), e.type).toBe(200);
    await page.reload();
    await expect(item.getByText("Suspended", { exact: true })).toBeVisible();
    expect((await proxyKeys(request, id)).map((k) => k.blocked)).toEqual([true]);
  });
});
