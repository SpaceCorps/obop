// A free trial that becomes a plan (D115), on a control plane that offers both (`support/serve.ts
// plans`: a fake provisioner and a stand-in for Stripe of its own, `support/stripe.ts`). What the
// plan changes on the record and at the service, and every late, lost or refused step, is held by the
// unit tests of `obop-platform` (`subscribe_tests.rs`); this is the page, the way to Stripe and back,
// and the signed event, against the real binary.
import type { APIRequestContext, Page } from "@playwright/test";
import { plansStripeUrl, plansUrl, stripe } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

const PASSWORD = "e2e plans password 1";

/** An account with a running trial, and its page. */
async function withTrial(page: Page, uid: (p: string) => string) {
  await page.goto(`${plansUrl()}/app/`);
  await page.getByLabel("Email").fill(`${uid("owner").replace(/ /g, "-")}@example.test`);
  await page.getByLabel(/^Password/).fill(PASSWORD);
  await page.getByLabel("Confirm password").fill(PASSWORD);
  await page.getByRole("button", { name: "Create account" }).click();
  const name = uid("Try").replace(/ /g, "").slice(0, 24);
  await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
  await page.getByRole("button", { name: "Start free trial" }).click();
  const item = page.locator("ul.instances li", { hasText: name });
  await expect(item).toContainText("The trial ends on");
  await expect(item.getByRole("link", { name: "Open back office" })).toBeVisible();
  return { name, item };
}

/** The person is on the payment page: the instance it is for, as the way back names it. */
async function atStripe(page: Page): Promise<string> {
  await expect(page.getByRole("heading", { name: "Stand-in for Stripe" })).toBeVisible();
  const back = await page.getByRole("link", { name: "Back" }).getAttribute("href");
  return new URL(back!).searchParams.get("instance")!;
}

async function control(request: APIRequestContext, path: string) {
  const r = await request.post(`${plansStripeUrl()}/control/${path}`);
  expect(r.status(), await r.text()).toBe(200);
}

/** The payment pages of the instance, as "Stripe" has them. */
async function pages(request: APIRequestContext, instance: string) {
  const r = await request.get(`${plansStripeUrl()}/control/sessions?instance=${instance}`);
  return (await r.json()) as { status: string; price: string; openFor: number }[];
}

test("a person goes to pay, comes back without paying, and has the trial they had", async ({
  page,
  request,
  uid,
}) => {
  const { name, item } = await withTrial(page, uid);
  const before = await item.innerText();
  await item.getByRole("button", { name: `Choose a plan for ${name}` }).click();
  const dialog = page.getByRole("dialog", { name: `Choose a plan for ${name}` });
  await expect(dialog.getByRole("radio")).toHaveCount(3);
  await expect(dialog.getByRole("radio", { name: "Solo" })).toBeChecked();
  await dialog.getByRole("button", { name: "Continue to payment" }).click();
  const instance = await atStripe(page);
  await page.getByRole("link", { name: "Back" }).click();
  await expect(page.getByText("Payment was cancelled. Nothing was charged.")).toBeVisible();
  expect(await item.innerText()).toBe(before);
  // The page was for this instance and this plan, and it closes after an hour.
  const [first] = await pages(request, instance);
  expect(first!.price).toBe(stripe.prices.solo);
  expect(first!.openFor).toBeGreaterThan(3500);
  expect(first!.openFor).toBeLessThanOrEqual(3600);
  await expect(page).toHaveURL(`${plansUrl()}/app/`);
});

test("a person pays, and the same instance is on the plan with no end", async ({
  page,
  request,
  uid,
}) => {
  const { name, item } = await withTrial(page, uid);
  const address = await item.getByRole("link", { name: /\.fake\.test$/ }).innerText();
  await item.getByRole("button", { name: `Choose a plan for ${name}` }).click();
  const dialog = page.getByRole("dialog", { name: `Choose a plan for ${name}` });
  await dialog.getByRole("radio", { name: "Team" }).check({ force: true });
  await dialog.getByRole("button", { name: "Continue to payment" }).click();
  const instance = await atStripe(page);
  // Back before the event: the page promises nothing it does not know.
  await control(request, "events?on=0");
  try {
    await page.getByRole("button", { name: "Pay by card" }).click();
    await expect(page.getByText("Waiting for the payment to be confirmed.")).toBeVisible();
    await expect(item).toContainText("The trial ends on");
  } finally {
    await control(request, "events?on=1");
  }

  await control(request, `report?instance=${instance}`);
  await expect(page.getByText("Payment received. The instance is on its plan now")).toBeVisible();
  await expect(item).toContainText("Team");
  await expect(item).not.toContainText("Free trial");
  await expect(item).not.toContainText("The trial ends on");
  await expect(item.getByRole("link", { name: /\.fake\.test$/ })).toHaveText(address);
  await expect(item.getByRole("button", { name: "Billing" })).toBeVisible();
  await expect(item.getByRole("button", { name: /Choose a plan/ })).toHaveCount(0);
});

test("a person who takes another plan finds the first page closed", async ({
  page,
  request,
  uid,
}) => {
  const { name, item } = await withTrial(page, uid);
  await item.getByRole("button", { name: `Choose a plan for ${name}` }).click();
  await page.getByRole("button", { name: "Continue to payment" }).click();
  const instance = await atStripe(page);
  const first = page.url();
  await page.getByRole("link", { name: "Back" }).click();
  await item.getByRole("button", { name: `Choose a plan for ${name}` }).click();
  const dialog = page.getByRole("dialog", { name: `Choose a plan for ${name}` });
  await dialog.getByRole("radio", { name: "Team" }).check({ force: true });
  await dialog.getByRole("button", { name: "Continue to payment" }).click();
  await atStripe(page);
  expect((await pages(request, instance)).map((p) => [p.price, p.status])).toEqual([
    [stripe.prices.solo, "expired"],
    [stripe.prices.team, "open"],
  ]);
  await page.goto(first);
  await expect(page.getByText("This page is over. Nothing can be paid.")).toBeVisible();
});

test("a bank debit is said to be on its way, and the plan comes with the money", async ({
  page,
  request,
  uid,
}) => {
  const { name, item } = await withTrial(page, uid);
  await item.getByRole("button", { name: `Choose a plan for ${name}` }).click();
  await page.getByRole("button", { name: "Continue to payment" }).click();
  const instance = await atStripe(page);
  await page.getByRole("button", { name: "Pay from the bank account" }).click();
  await expect(item).toContainText("A payment for this instance is on its way.");
  await expect(item).not.toContainText("The trial ends on");
  await expect(item).toContainText("Free trial");
  // Said once, in the words of a trial.
  await expect(item).not.toContainText("takes effect when its payment arrives");
  await control(request, `arrive?instance=${instance}`);
  await page.reload();
  await expect(item).toContainText("Solo");
  await expect(item).not.toContainText("on its way");
});
