// A free trial that becomes a plan (D115), on a control plane that offers both (`support/serve.ts
// plans`: a fake provisioner and a stand-in for Stripe, `support/stripe.ts`). What the plan changes
// on the record and at the service, and every late, lost or refused step, is held by the unit tests
// of `obop-platform` (`subscribe_tests.rs`); this is the page, the way to Stripe and back, and the
// signed event, against the real binary.
import type { APIRequestContext, Page } from "@playwright/test";
import { plansUrl, stripe, stripeUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";
import type { StripeSession } from "../support/stripe.ts";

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

/** The payment page, which exists only in this browser: a way to pay and a way back. */
async function payingPage(page: Page, request: APIRequestContext) {
  let last: StripeSession | undefined;
  await page.route(`${stripe.pages}/**`, async (route) => {
    const all = (await (
      await request.get(`${stripeUrl()}/control/sessions`)
    ).json()) as StripeSession[];
    last = all.find((s) => s.url === route.request().url());
    await route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><title>Pay</title><a href="${last?.success_url}">Pay</a><a href="${last?.cancel_url}">Back</a>`,
    });
  });
  return () => last!;
}

const event = async (request: APIRequestContext, s: StripeSession, type: string, paid: boolean) => {
  const r = await request.post(
    `${stripeUrl()}/control/event?session=${s.id}&type=${type}&paid=${paid ? 1 : 0}`,
  );
  expect(await r.json()).toEqual({ delivered: 200 });
};

test("a person goes to pay, comes back without paying, and has the trial they had", async ({
  page,
  request,
  uid,
}) => {
  const session = await payingPage(page, request);
  const { name, item } = await withTrial(page, uid);
  const before = await item.innerText();
  await item.getByRole("button", { name: `Choose a plan for ${name}` }).click();
  const dialog = page.getByRole("dialog", { name: `Choose a plan for ${name}` });
  await expect(dialog.getByRole("radio")).toHaveCount(3);
  await expect(dialog.getByRole("radio", { name: "Solo" })).toBeChecked();
  await dialog.getByRole("button", { name: "Continue to payment" }).click();
  await page.getByRole("link", { name: "Back" }).click();
  await expect(page.getByText("Payment was cancelled. Nothing was charged.")).toBeVisible();
  expect(await item.innerText()).toBe(before);
  // The page was for this instance and this plan, and it closes after an hour.
  expect(session().plan).toBe("solo");
  expect(session().open_for).toBeGreaterThan(3500);
  expect(session().open_for).toBeLessThanOrEqual(3600);
  await expect(page).toHaveURL(`${plansUrl()}/app/`);
});

test("a person pays, and the same instance is on the plan with no end", async ({
  page,
  request,
  uid,
}) => {
  const session = await payingPage(page, request);
  const { name, item } = await withTrial(page, uid);
  const address = await item.getByRole("link", { name: /\.fake\.test$/ }).innerText();
  await item.getByRole("button", { name: `Choose a plan for ${name}` }).click();
  const dialog = page.getByRole("dialog", { name: `Choose a plan for ${name}` });
  await dialog.getByRole("radio", { name: "Team" }).check({ force: true });
  await dialog.getByRole("button", { name: "Continue to payment" }).click();
  await page.getByRole("link", { name: "Pay" }).click();
  // Back before the event: the page promises nothing it does not know.
  await expect(page.getByText("Waiting for the payment to be confirmed.")).toBeVisible();
  await expect(item).toContainText("The trial ends on");

  await event(request, session(), "checkout.session.completed", true);
  await expect(page.getByText("Payment received. The instance is on its plan now")).toBeVisible();
  await expect(item).toContainText("Team");
  await expect(item).not.toContainText("Free trial");
  await expect(item).not.toContainText("The trial ends on");
  await expect(item.getByRole("link", { name: /\.fake\.test$/ })).toHaveText(address);
  await expect(item.getByRole("button", { name: "Billing" })).toBeVisible();
  await expect(item.getByRole("button", { name: /Choose a plan/ })).toHaveCount(0);
});

test("a bank debit is said to be on its way, and the plan comes with the money", async ({
  page,
  request,
  uid,
}) => {
  const session = await payingPage(page, request);
  const { name, item } = await withTrial(page, uid);
  await item.getByRole("button", { name: `Choose a plan for ${name}` }).click();
  await page.getByRole("button", { name: "Continue to payment" }).click();
  await page.getByRole("link", { name: "Pay" }).click();
  await event(request, session(), "checkout.session.completed", false);
  await expect(item).toContainText("A payment for this instance is on its way.");
  await expect(item).not.toContainText("The trial ends on");
  await expect(item).toContainText("Free trial");
  await event(request, session(), "checkout.session.async_payment_succeeded", true);
  await page.reload();
  await expect(item).toContainText("Solo");
  await expect(item).not.toContainText("on its way");
});
