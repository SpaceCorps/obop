// Paying for a hosted instance (D114, PROPOSED): what a person sees and can do on a control plane
// that sells plans, against the real binary and a stand-in for Stripe (`support/stripe.ts`,
// `support/serve.ts stripe` and `pay`). The orders of events, the limits and the money that comes
// for nothing are held by the unit tests of `obop-platform`; this is the button, the way to the
// payment page and back, the words, and that the page of a deleted instance is closed.
//
// The stand-in is not Stripe and proves nothing about Stripe. The hosted service is planned, not
// offered or charged.
import type { APIRequestContext, Page } from "@playwright/test";
import { payUrl, stripeUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

const PASSWORD = "e2e pay password 1";
const ON_ITS_WAY =
  "Your payment is on its way. A bank payment can take a few days; your instance is set up when it arrives.";

const emailFor = (uid: (p: string) => string) => `${uid("payer").replace(/ /g, "-")}@example.test`;
// 3 to 30 characters; the slug comes from the name.
const nameFor = (uid: (p: string) => string) => uid("Pay").replace(/ /g, "").slice(0, 24);

/** A new account, signed in, with the form for its first instance in front of it. */
async function signUp(page: Page, uid: (p: string) => string) {
  await page.goto(`${payUrl()}/app/`);
  await page.getByLabel("Email").fill(emailFor(uid));
  // Two boxes hold "password" in their label; the first starts with it ("Password *").
  await page.getByLabel(/^Password/).fill(PASSWORD);
  await page.getByLabel("Confirm password").fill(PASSWORD);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
}

const item = (page: Page, name: string) => page.locator("ul.instances li", { hasText: name });
const atStripe = (page: Page) => page.getByRole("heading", { name: "Stand-in for Stripe" });

/**
 * Order an instance and leave the payment page again without paying: the address of that page, and
 * the id of the instance (the way back names it; the app takes it out of its own address).
 */
async function orderAndLeave(page: Page, name: string): Promise<{ first: string; id: string }> {
  await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
  await page.getByRole("button", { name: "Pay and create" }).click();
  await expect(atStripe(page)).toBeVisible();
  const first = page.url();
  const back = page.getByRole("link", { name: "Back" });
  const id = new URL((await back.getAttribute("href"))!).searchParams.get("instance")!;
  await back.click();
  await expect(item(page, name)).toContainText(
    "The instance is created when the payment goes through.",
  );
  return { first, id };
}

async function control(request: APIRequestContext, path: string) {
  const r = await request.post(`${stripeUrl()}/control/${path}`);
  expect(r.status(), await r.text()).toBe(200);
}

/** Ask for another plan. The sign-up app has no screen for it: the call is made for the person. */
async function askFor(page: Page, request: APIRequestContext, id: string, plan: string) {
  const token = await page.evaluate(() => {
    const kept = [sessionStorage, localStorage].flatMap((s) => Object.entries(s));
    return kept.find(([k]) => /token/.test(k))?.[1] as string;
  });
  const r = await request.post(`${payUrl()}/api/platform/instances/${id}/plan`, {
    headers: { authorization: `Bearer ${token}` },
    data: { plan },
  });
  expect(r.status(), await r.text()).toBe(200);
  return (await r.json()) as Record<string, unknown>;
}

/** What became of the payment pages of the instance the person has, as "Stripe" has them. */
async function pages(request: APIRequestContext, id: string): Promise<string[]> {
  const r = await request.get(`${stripeUrl()}/control/sessions?instance=${id}`);
  return ((await r.json()) as { status: string }[]).map((s) => s.status);
}

test.describe("a plan whose price at Stripe is another one", () => {
  test("is not shown and cannot be ordered; the others are sold", async ({
    page,
    uid,
    request,
  }) => {
    const plans = (await (await request.get(`${payUrl()}/api/platform/plans`)).json()).plans as {
      id: string;
      offered: boolean;
    }[];
    expect(plans.map((p) => [p.id, p.offered])).toEqual([
      ["solo", true],
      ["team", true],
      ["business", false],
    ]);
    await signUp(page, uid);
    await expect(page.getByRole("radio", { name: /Solo/ })).toBeChecked();
    await expect(page.getByRole("radio", { name: /Team/ })).toBeVisible();
    await expect(page.getByRole("radio", { name: /Business/ })).toHaveCount(0);
  });
});

test.describe("an instance that was not paid for", () => {
  test("is paid with Pay now, on the page that is still open", async ({ page, uid, request }) => {
    await signUp(page, uid);
    const name = nameFor(uid);
    const { first, id } = await orderAndLeave(page, name);
    await page.getByRole("button", { name: `Pay now: ${name}` }).click();
    await expect(atStripe(page)).toBeVisible();
    expect(page.url()).toBe(first);
    await page.getByRole("button", { name: "Pay by card" }).click();
    await expect(item(page, name).getByRole("link", { name: /\.fake\.test$/ })).toBeVisible();
    await expect(page.getByRole("button", { name: /^Pay now/ })).toHaveCount(0);
    expect(await pages(request, id)).toEqual(["complete"]);
  });

  test("gets a new page when the old one ran out", async ({ page, uid, request }) => {
    await signUp(page, uid);
    const name = nameFor(uid);
    const { first, id } = await orderAndLeave(page, name);
    await control(request, `session?id=${first.split("/").pop()}&status=expired`);
    await page.getByRole("button", { name: `Pay now: ${name}` }).click();
    await expect(page.getByRole("button", { name: "Pay by card" })).toBeVisible();
    expect(page.url()).not.toBe(first);
    expect(await pages(request, id)).toEqual(["expired", "open"]);
    await page.getByRole("button", { name: "Pay by card" }).click();
    await expect(item(page, name).getByRole("link", { name: /\.fake\.test$/ })).toBeVisible();
  });

  test("whose payment was never reported is found by the click", async ({ page, uid, request }) => {
    await signUp(page, uid);
    const name = nameFor(uid);
    await orderAndLeave(page, name);
    await control(request, "events?on=0");
    try {
      await page.getByRole("button", { name: `Pay now: ${name}` }).click();
      await page.getByRole("button", { name: "Pay by card" }).click();
      // Stripe has the money and the control plane has not heard of it.
      await expect(item(page, name)).toContainText("Waiting for payment");
      await page.getByRole("button", { name: `Pay now: ${name}` }).click();
      await expect(item(page, name).getByRole("link", { name: /\.fake\.test$/ })).toBeVisible();
      expect(page.url()).toContain(payUrl());
    } finally {
      await control(request, "events?on=1");
    }
  });

  test("takes its page with it when it is deleted", async ({ page, uid, request }) => {
    await signUp(page, uid);
    const name = nameFor(uid);
    const { first, id } = await orderAndLeave(page, name);
    await item(page, name)
      .getByRole("button", { name: /Delete/ })
      .click();
    await page
      .getByRole("alertdialog", { name: "Delete instance?" })
      .getByRole("button", { name: "Delete instance" })
      .click();
    await expect(item(page, name)).toHaveCount(0);
    await expect.poll(() => pages(request, id)).toEqual(["expired"]);
    await page.goto(first);
    await expect(page.getByText("This page is over. Nothing can be paid.")).toBeVisible();
  });
});

test.describe("a payment from the bank account", () => {
  test("is said to be on its way, and counts when it arrives, for a dearer plan too", async ({
    page,
    uid,
    request,
  }) => {
    await signUp(page, uid);
    const name = nameFor(uid);
    const { id } = await orderAndLeave(page, name);
    await page.getByRole("button", { name: `Pay now: ${name}` }).click();
    await page.getByRole("button", { name: "Pay from the bank account" }).click();
    await expect(item(page, name)).toContainText(ON_ITS_WAY);
    await expect(page.getByRole("button", { name: /^Pay now/ })).toHaveCount(0);
    await expect(page.getByText("Payment received")).toHaveCount(0);
    await control(request, `arrive?instance=${id}`);
    await page.reload();
    await expect(item(page, name).getByRole("link", { name: /\.fake\.test$/ })).toBeVisible();

    expect(await askFor(page, request, id, "team")).toMatchObject({
      plan: "solo",
      pending_plan: "team",
      payment: "on_its_way",
      pay_url: null,
    });
    await page.reload();
    await expect(item(page, name)).toContainText(
      "The change to the Team plan takes effect when its payment arrives.",
    );
    await expect(item(page, name).getByText("Solo", { exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: /^Pay now/ })).toHaveCount(0);
    await control(request, `arrive?instance=${id}`);
    await page.reload();
    await expect(item(page, name).getByText("Team", { exact: true })).toBeVisible();
    await expect(item(page, name)).not.toContainText("takes effect when its payment arrives");
  });
});

test.describe("a dearer plan with a card that wants to be confirmed", () => {
  test("waits, says so, and counts when it is paid on Stripe's page", async ({
    page,
    uid,
    request,
  }) => {
    await signUp(page, uid);
    const name = nameFor(uid);
    const { id } = await orderAndLeave(page, name);
    await page.getByRole("button", { name: `Pay now: ${name}` }).click();
    await page.getByRole("button", { name: "Pay by card" }).click();
    await expect(item(page, name).getByRole("link", { name: /\.fake\.test$/ })).toBeVisible();

    expect(await askFor(page, request, id, "team")).toMatchObject({
      plan: "solo",
      pending_plan: "team",
      payment: "due",
      pay_url: expect.stringContaining(`${stripeUrl()}/i/`),
    });

    await page.reload();
    await expect(item(page, name)).toContainText(
      "The change to the Team plan waits for its payment.",
    );
    await expect(item(page, name).getByText("Solo", { exact: true })).toBeVisible();
    await page.getByRole("button", { name: `Pay now: ${name}` }).click();
    await page.getByRole("button", { name: "Confirm and pay" }).click();
    await expect(page.getByText("Invoice paid.")).toBeVisible();

    await page.goto(`${payUrl()}/app/`);
    await expect(item(page, name).getByText("Team", { exact: true })).toBeVisible();
    await expect(item(page, name)).not.toContainText("waits for its payment");
  });
});
