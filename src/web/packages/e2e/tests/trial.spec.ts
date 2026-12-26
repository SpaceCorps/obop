// The free trial (OR-53): what a stranger sees and can do on a control plane that has no Stripe, a
// trial of 14 days and room for two at once (`support/serve.ts trial`, a fake provisioner, no
// forum). The limits and the end of a trial are held by the unit tests of `obop-platform`; this is
// the page, the sign-up and the refusals, against the real binary.
import type { APIRequestContext, Page } from "@playwright/test";
import { trialUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

const PASSWORD = "e2e trial password 1";

const emailFor = (uid: (p: string) => string) => `${uid("owner").replace(/ /g, "-")}@example.test`;
// 3 to 30 characters; the slug comes from the name.
const nameFor = (uid: (p: string) => string) => uid("Try").replace(/ /g, "").slice(0, 24);

async function signUp(page: Page, email: string) {
  await page.goto(`${trialUrl()}/app/`);
  await page.getByLabel("Email").fill(email);
  // Two boxes hold "password" in their label; the first starts with it ("Password *").
  await page.getByLabel(/^Password/).fill(PASSWORD);
  await page.getByLabel("Confirm password").fill(PASSWORD);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
}

/** An account and a trial made by the API alone: what it takes to fill the places of the server. */
async function trialByApi(request: APIRequestContext, email: string, name: string) {
  const up = await request.post(`${trialUrl()}/api/platform/signup`, {
    data: { email, password: PASSWORD },
  });
  expect(up.status()).toBe(200);
  const { token } = (await up.json()) as { token: string };
  const headers = { authorization: `Bearer ${token}` };
  const made = await request.post(`${trialUrl()}/api/platform/instances`, {
    headers,
    data: { name, plan: "trial", autonomy: 2 },
  });
  expect(made.status()).toBe(202);
  const { id } = (await made.json()) as { id: string };
  return { token, id, headers };
}

async function deleteByApi(request: APIRequestContext, who: { id: string; headers: object }) {
  const r = await request.post(`${trialUrl()}/api/platform/instances/${who.id}/delete`, {
    headers: who.headers as Record<string, string>,
  });
  expect(r.status()).toBe(202);
}

test.describe("what the server offers", () => {
  test("is the trial and nothing to buy, and the forum and the status page are off", async ({
    request,
    allowHttpErrors,
  }) => {
    allowHttpErrors(404);
    const plans = await (await request.get(`${trialUrl()}/api/platform/plans`)).json();
    expect(plans.billing).toBe(false);
    expect(plans.plans_open).toBe(false);
    expect(plans.trial).toEqual({ days: 14, open: true });
    // OBOP_COMMUNITY=0: no forum to moderate and no status page that names other people's instances.
    for (const path of ["/community", "/status"])
      expect((await request.get(`${trialUrl()}${path}`)).status(), path).toBe(404);
    expect((await request.get(`${trialUrl()}/healthz`)).status()).toBe(200);
  });
});

test.describe("before there is an account", () => {
  test("the page says the trial is free and needs no card, and links the terms and the privacy notice", async ({
    page,
  }) => {
    await page.goto(`${trialUrl()}/app/`);
    await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();
    // Beside the form, and on a phone, which does not draw that column, above it.
    const free = page
      .getByText("Try it free for 14 days. No card needed.")
      .filter({ visible: true });
    await expect(free).toHaveCount(1);
    await page.setViewportSize({ width: 375, height: 812 });
    await expect(free).toHaveCount(1);
    await expect(page.locator("form.auth")).toContainText("Try it free for 14 days.");
    await expect(page.getByRole("link", { name: "terms", exact: true })).toHaveAttribute(
      "href",
      "/terms/",
    );
    await expect(page.getByRole("link", { name: "privacy notice" })).toHaveAttribute(
      "href",
      "/privacy/",
    );
  });
});

test.describe("a stranger starts a trial", () => {
  test("signs up, is offered the trial and no plan, and has an instance running with its end", async ({
    page,
    uid,
  }) => {
    await signUp(page, emailFor(uid));
    await expect(page.getByText("You have no instances yet.")).toBeVisible();

    // The form offers the trial and nothing that cannot be bought.
    await expect(page.getByText("Free for 14 days")).toBeVisible();
    await expect(page.getByText("No payment details needed")).toBeVisible();
    await expect(page.getByText("The AI agent is not part of the trial")).toBeVisible();
    await expect(page.getByText("Choose a plan")).toHaveCount(0);
    await expect(page.getByRole("radio")).toHaveCount(0);
    await expect(page.locator(".autonomy")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Create", exact: true })).toHaveCount(0);

    const name = nameFor(uid);
    await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
    await page.getByRole("button", { name: "Start free trial" }).click();

    const item = page.locator("ul.instances li", { hasText: name });
    await expect(item.getByRole("link", { name: /^https:\/\/.*\.fake\.test$/ })).toBeVisible();
    // The way in is the back office, where the same email and password sign in; the address
    // alone shows the public site, which is empty on a new instance.
    await expect(item.getByRole("link", { name: "Open back office" })).toHaveAttribute(
      "href",
      /^https:\/\/.*\.fake\.test\/admin\/$/,
    );
    await expect(item).toContainText("Free trial");
    await expect(item).toContainText("The trial ends on");
    await expect(item).toContainText("Then the instance and everything in it is deleted.");
    // Nothing was bought, so there is no billing and no AI allowance to show.
    await expect(item.getByRole("button", { name: "Billing" })).toHaveCount(0);
    await expect(item.locator(".allowance")).toHaveCount(0);

    // Deleting it gives the account its place back: a second trial can be started at once.
    await item.getByRole("button", { name: /Delete/ }).click();
    await page
      .getByRole("alertdialog", { name: "Delete instance?" })
      .getByRole("button", { name: "Delete instance" })
      .click();
    await expect(page.locator("ul.instances li", { hasText: name })).toHaveCount(0);
    await page.getByRole("textbox", { name: "Name", exact: true }).fill(`${name}b`.slice(0, 30));
    await page.getByRole("button", { name: "Start free trial" }).click();
    const again = page.locator("ul.instances li", { hasText: `${name}b`.slice(0, 30) });
    await expect(again.getByRole("link", { name: /\.fake\.test$/ })).toBeVisible();
    await again.getByRole("button", { name: /Delete/ }).click();
    await page
      .getByRole("alertdialog", { name: "Delete instance?" })
      .getByRole("button", { name: "Delete instance" })
      .click();
    await expect(page.locator("ul.instances li")).toHaveCount(0);
  });

  test("a second trial for the same account is refused in words, and the first stays", async ({
    page,
    uid,
    allowHttpErrors,
  }) => {
    allowHttpErrors(400);
    await signUp(page, emailFor(uid));
    const first = nameFor(uid);
    await page.getByRole("textbox", { name: "Name", exact: true }).fill(first);
    await page.getByRole("button", { name: "Start free trial" }).click();
    const item = page.locator("ul.instances li", { hasText: first });
    await expect(item.getByRole("link", { name: /\.fake\.test$/ })).toBeVisible();

    await page.getByRole("textbox", { name: "Name", exact: true }).fill(`${first}2`.slice(0, 30));
    await page.getByRole("button", { name: "Start free trial" }).click();
    await expect(
      page.getByText("you already have a free trial; delete it to start another"),
    ).toBeVisible();
    await expect(page.locator("ul.instances li")).toHaveCount(1);

    await item.getByRole("button", { name: /Delete/ }).click();
    await page
      .getByRole("alertdialog", { name: "Delete instance?" })
      .getByRole("button", { name: "Delete instance" })
      .click();
    await expect(page.locator("ul.instances li")).toHaveCount(0);
  });
});

test.describe("when the server is full", () => {
  test("the page says so before a name is typed, and promises nothing before sign-up", async ({
    page,
    request,
    uid,
  }) => {
    // Two trials fill the two places of this server.
    const a = await trialByApi(
      request,
      emailFor((p) => uid(`${p}a`)),
      nameFor((p) => uid(`${p}a`)),
    );
    const b = await trialByApi(
      request,
      emailFor((p) => uid(`${p}b`)),
      nameFor((p) => uid(`${p}b`)),
    );
    try {
      // The plans reply is cached by the browser for a minute; this page has not asked yet.
      await page.goto(`${trialUrl()}/app/`);
      await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();
      await expect(
        page.getByText("Free trials are full right now. Try again later."),
      ).toBeVisible();
      await expect(page.getByText("Try it free for 14 days")).toHaveCount(0);

      await page.getByLabel("Email").fill(emailFor(uid));
      await page.getByLabel(/^Password/).fill(PASSWORD);
      await page.getByLabel("Confirm password").fill(PASSWORD);
      await page.getByRole("button", { name: "Create account" }).click();
      await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
      await expect(
        page.getByText("Free trials are full right now. Try again later."),
      ).toBeVisible();
      await expect(page.getByRole("button", { name: "Start free trial" })).toBeDisabled();
    } finally {
      await deleteByApi(request, a);
      await deleteByApi(request, b);
    }
  });
});
