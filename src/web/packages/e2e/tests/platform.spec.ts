import type { Page } from "@playwright/test";
import { platformUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

const PASSWORD = "e2e platform password";

async function signUp(page: Page, email: string) {
  await page.goto(`${platformUrl()}/app/`);
  await page.getByLabel("Email").fill(email);
  // The sign-up form asks for the password twice, so "Password" alone would name two boxes. The
  // label also holds the mark of a required field ("Password *"), which rules out `exact`.
  await page.getByLabel(/^Password/).fill(PASSWORD);
  await page.getByLabel("Confirm password").fill(PASSWORD);
  await page.getByRole("button", { name: "Create account" }).click();
  await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
}

const emailFor = (uid: (p: string) => string) => `${uid("owner").replace(/ /g, "-")}@example.test`;
// 3 to 30 characters; the slug comes from the name.
const nameFor = (uid: (p: string) => string) => uid("Acme").replace(/ /g, "").slice(0, 24);

test.describe("landing page", () => {
  // Since 2026-12-22 SpaceCorps runs a free trial at obop.dev (OR-53): the home page's first call to
  // action, "Try it free" (the header's button is the same), leads to the sign-up app, and "Run it
  // yourself" still reaches Getting started (self-hosting stays the main way to use obop).
  test("loads, shows the pitch; Try it free reaches the sign-up app and Run it yourself Getting started", async ({
    page,
  }) => {
    await page.goto(`${platformUrl()}/`);
    await expect(page).toHaveTitle(/obop/);
    await expect(page.getByRole("heading", { level: 1 })).toContainText("One business.");
    await expect(page.getByRole("link", { name: "See the apps" })).toBeVisible();
    // The header, hero and closing section each lead to the same sign-up app.
    const tryFree = page.getByRole("link", { name: "Try it free" });
    await expect(tryFree).toHaveCount(3);
    for (const section of [".site-header", ".studio", ".dusk"]) {
      await expect(
        page.locator(section).getByRole("link", { name: "Try it free" }),
      ).toHaveAttribute("href", "/app/");
    }
    await expect(page.getByRole("link", { name: "Sign in", exact: true })).toHaveAttribute(
      "href",
      "/app/#sign-in",
    );
    // Also count Sign in and both links inside the closed phone menu.
    await expect(page.locator('a[href*="/app/"], a[href$="/app"]')).toHaveCount(6);

    await page.getByRole("link", { name: "Run it yourself" }).first().click();
    await expect(page).toHaveURL(`${platformUrl()}/docs/getting-started/`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText("Getting started");

    // The button leaves the site's own router for the sign-up app (a page of another app).
    await page.goto(`${platformUrl()}/`);
    await page.locator(".dusk").getByRole("link", { name: "Try it free" }).click();
    await expect(page).toHaveURL(`${platformUrl()}/app/`);
    await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();
  });

  test("Sign in opens the sign-in form, and a phone finds both ways in inside the menu", async ({
    page,
  }) => {
    await page.goto(`${platformUrl()}/`);
    await page.getByRole("link", { name: "Sign in", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Sign in", exact: true })).toBeVisible();
    await expect(page.getByLabel("Confirm password")).toHaveCount(0);

    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`${platformUrl()}/pricing/`);
    const header = page.locator(".site-header");
    await expect(header.getByRole("link", { name: "Try it free" })).toHaveCount(0);
    await header.locator("details.menu summary").click();
    await expect(header.getByRole("link", { name: "Try it free" })).toBeVisible();
    await header.getByRole("link", { name: "Sign in", exact: true }).click();
    await expect(page.getByRole("heading", { name: "Sign in", exact: true })).toBeVisible();
  });
});

test.describe("sign-up app", () => {
  // The app is the sign-up page of whichever control plane serves it, so it names no domain and
  // offers no free beta; it still shows its Create account form.
  test("names no domain, offers no free beta and shows the Create account form", async ({
    page,
  }) => {
    await page.goto(`${platformUrl()}/app/`);
    await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();
    await expect(page.getByLabel("Email")).toBeVisible();
    await expect(page.getByLabel(/^Password/)).toBeVisible();
    await expect(page.getByLabel("Confirm password")).toBeVisible();
    await expect(page.getByRole("button", { name: "Create account" })).toBeVisible();
    const body = page.locator("body");
    await expect(body).not.toContainText(/free while in beta/i);
    await expect(body).not.toContainText("obop.dev");
    // The other mode of the form says neither.
    await page.getByRole("button", { name: "I already have an account" }).click();
    await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
    // Signing in asks for the password once.
    await expect(page.getByLabel("Confirm password")).toHaveCount(0);
    await expect(body).not.toContainText(/free while in beta/i);
    await expect(body).not.toContainText("obop.dev");
  });

  // Asked for by the owner on 2026-12-22, who saw one box on the live page: a typing slip in the
  // only box would lock a person out of an account they just made.
  test("asks for the password twice, and sends nothing until the two agree", async ({
    page,
    uid,
  }) => {
    await page.goto(`${platformUrl()}/app/`);
    await page.getByLabel("Email").fill(emailFor(uid));
    await page.getByLabel(/^Password/).fill(PASSWORD);
    await page.getByLabel("Confirm password").fill(`${PASSWORD} x`);
    await page.getByRole("button", { name: "Create account" }).click();
    // Under the box, tied to it, and said aloud (the page's own live region).
    const again = page.getByLabel("Confirm password");
    const problem = page.locator("p.error", { hasText: "The passwords do not match." });
    await expect(problem).toBeVisible();
    await expect(again).toHaveAccessibleDescription("The passwords do not match.");
    await expect(page.getByRole("status")).toHaveText(["The passwords do not match."]);
    await expect(again).toBeFocused();
    await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();

    await again.fill(PASSWORD);
    await expect(problem).toHaveCount(0);
    await page.getByRole("button", { name: "Create account" }).click();
    await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
  });
});

test.describe("control plane (fake provisioner)", () => {
  test("sign up, create an instance and see it running with its address", async ({ page, uid }) => {
    await signUp(page, emailFor(uid));
    await expect(page.getByText("You have no instances yet.")).toBeVisible();

    const name = nameFor(uid);
    await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
    await page.getByRole("button", { name: "Create" }).click();

    const item = page.locator("ul.instances li", { hasText: name });
    await expect(item.getByRole("link", { name: /^https:\/\/.*\.fake\.test$/ })).toBeVisible();
    await expect(item.getByRole("button", { name: "Delete" })).toBeEnabled();
    await expect(item.locator(".progress")).toHaveCount(0);
  });

  test("while an instance is being set up the page shows the live phase and steps, then running", async ({
    page,
    uid,
  }) => {
    await signUp(page, emailFor(uid));
    // The fake provisioner finishes instantly, so hold the list in "provisioning" to see the progress UI.
    let hold = true;
    await page.route("**/api/platform/instances", async (route) => {
      if (route.request().method() !== "GET" || !hold) return route.continue();
      const res = await route.fetch();
      const body = await res.json();
      body.instances = body.instances.map((i: any) => ({
        ...i,
        status: "provisioning",
        phase: "Building and starting the service (0m 10s)",
      }));
      await route.fulfill({ response: res, json: body });
    });

    const name = nameFor(uid);
    await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
    await page.getByRole("button", { name: "Create" }).click();
    const item = page.locator("ul.instances li", { hasText: name });
    const progress = item.locator(".progress");
    await expect(progress).toContainText(/Building and starting the service · \dm \d\ds elapsed/);
    await expect(progress.locator("li.done")).toHaveText([/Database/, /Admin account/, /Service/]);
    await expect(progress.locator("li.now")).toHaveText(/Build and start/);
    await expect(item.getByRole("button", { name: "Delete" })).toBeDisabled();

    hold = false;
    await expect(item.getByRole("link", { name: /\.fake\.test$/ })).toBeVisible({
      timeout: 15_000,
    });
    await expect(progress).toHaveCount(0);
  });

  test("deleting answers at once with 'deleting' and the instance then disappears", async ({
    page,
    uid,
  }) => {
    await signUp(page, emailFor(uid));
    const name = nameFor(uid);
    await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
    await page.getByRole("button", { name: "Create" }).click();
    const item = page.locator("ul.instances li", { hasText: name });
    await expect(item.getByRole("link", { name: /\.fake\.test$/ })).toBeVisible();

    // The confirmation is an in-app dialog, not window.confirm: it names the instance, Cancel keeps it.
    await item.getByRole("button", { name: /Delete/ }).click();
    const dialog = page.getByRole("alertdialog", { name: "Delete instance?" });
    await expect(dialog).toContainText(name);
    await expect(dialog).toContainText("This cannot be undone");
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(item.getByRole("link", { name: /\.fake\.test$/ })).toBeVisible();

    const deleted = page.waitForResponse((r) => /\/instances\/[^/]+\/delete$/.test(r.url()));
    const started = Date.now();
    await item.getByRole("button", { name: /Delete/ }).click();
    await page
      .getByRole("alertdialog", { name: "Delete instance?" })
      .getByRole("button", { name: "Delete instance" })
      .click();
    const res = await deleted;
    expect(res.status()).toBe(202);
    expect((await res.json()).status).toBe("deleting");
    expect(Date.now() - started, "the delete call does not wait for the teardown").toBeLessThan(
      2_000,
    );

    await expect(page.locator("ul.instances li", { hasText: name })).toHaveCount(0);
    await expect(page.getByText("You have no instances yet.")).toBeVisible();
  });

  test("an account can sign out and back in, and a bad password is refused", async ({
    page,
    uid,
    allowHttpErrors,
  }) => {
    allowHttpErrors(401);
    const email = emailFor(uid);
    await signUp(page, email);
    await page.getByRole("button", { name: "Sign out" }).click();
    await page.getByRole("button", { name: "I already have an account" }).click();

    await page.getByLabel("Email").fill(email);
    await page.getByLabel("Password").fill("definitely the wrong one");
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page.getByRole("alert")).toBeVisible();

    await page.getByLabel("Password").fill(PASSWORD);
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
  });
});
