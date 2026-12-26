// Sign in with Google on an instance (D125), all through the page: set it up in Customize >
// Security, connect a person in People, sign in as that person with the button, take it all away
// again. Google is the stand-in of support/google.ts, which is not Google and proves nothing about
// it; this spec has an instance (`gsso`) and a stand-in of its own.
import type { Page } from "@playwright/test";
import { google, gssoIdpUrl, gssoUrl, sso } from "../support/env.ts";
import { expect, test, unnamedControls } from "../support/fixtures.ts";

const PLACE = "/customize/security?tab=security";
const ADDRESS = "bea@example.test";
// Set to a folder to keep pictures of the three screens; nothing is written otherwise.
const SHOTS = process.env.OBOP_E2E_SHOTS;

test.describe.configure({ mode: "serial" });

async function shot(page: Page, name: string) {
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/${name}.png`, fullPage: true });
}

/** The administrator, signed in with the API (not under test) and the page opened on Security. */
async function adminPage(page: Page, request: import("@playwright/test").APIRequestContext) {
  const login = await request.post(`${gssoUrl()}/api/auth/login`, {
    data: { username: sso.users.root1.name, password: sso.users.root1.password },
  });
  expect(login.status()).toBe(200);
  const token = ((await login.json()) as { token: string }).token;
  await page.addInitScript(
    ([t, u]) => {
      sessionStorage.setItem("obop-token", t!);
      sessionStorage.setItem("obop-user", u!);
    },
    [token, sso.users.root1.name],
  );
  await page.goto(`${gssoUrl()}/#${PLACE}`);
  await expect(page.getByRole("heading", { name: "Sign in with Google" })).toBeVisible();
}

const section = (page: Page) => page.getByRole("region", { name: "Sign in with Google" });
const cell = (page: Page, person: string) =>
  page.getByRole("button", { name: new RegExp(`^Google sign-in for ${person}: `) });

test.describe("Sign in with Google", () => {
  test("an administrator sets it up and connects a person, who signs in with the button", async ({
    page,
    request,
    browser,
  }) => {
    await adminPage(page, request);
    await expect(section(page).getByText("Not set up")).toBeVisible();
    await section(page).getByRole("button", { name: "Set up Google sign-in" }).click();
    const form = page.getByRole("dialog", { name: "Set up Google sign-in" });
    await expect(form.getByLabel("Redirect address", { exact: true })).toHaveValue(
      `${gssoUrl()}/api/auth/oidc/callback`,
    );
    await expect(form.getByLabel("Client secret")).toHaveAttribute("type", "password");
    await expect(form.getByLabel("Client secret")).toHaveAttribute("autocomplete", "new-password");
    expect(await unnamedControls(page), "set-up form").toEqual([]);
    await form.getByLabel("Client ID").fill(google.clientId);
    await form.getByLabel("Client secret").fill(google.clientSecret);
    await form.getByLabel("Allowed domains (optional)").fill("example.test");
    await shot(page, "security-set-up-form");
    await form.getByRole("button", { name: "Save" }).click();
    await expect(form).toHaveCount(0);
    await expect(section(page).getByText("On", { exact: true })).toBeVisible();
    await expect(section(page).getByText("Stored")).toBeVisible();
    expect(await page.content()).not.toContain(google.clientSecret);

    await expect(cell(page, "bea")).toHaveText("Not connected");
    await cell(page, "bea").click();
    const dialog = page.getByRole("dialog", { name: "Google sign-in for bea" });
    await dialog.getByRole("textbox").fill(ADDRESS);
    await shot(page, "people-connect-dialog");
    await dialog.getByRole("button", { name: "Connect" }).click();
    await expect(dialog).toHaveCount(0);
    await expect(cell(page, "bea")).toHaveText("Waiting for first sign-in");
    await section(page).scrollIntoViewIfNeeded();
    await shot(page, "security-section-and-people");

    // Who says yes at the stand-in.
    const who = `${gssoIdpUrl()}/control?email=${encodeURIComponent(ADDRESS)}&sub=2000000000000000000001&verified=1&mode=approve&fault=&hd=example.test`;
    expect((await request.get(who)).status()).toBe(200);
    const context = await browser.newContext();
    const stranger = await context.newPage();
    await stranger.goto(gssoUrl());
    const button = stranger.getByRole("button", { name: "Sign in with Google" });
    await expect(button).toBeVisible();
    await shot(stranger, "sign-in-page");
    await button.click();
    // Signed in as bea, without bea's password.
    await expect(stranger.getByLabel("Username")).toHaveCount(0);
    await expect
      .poll(() => stranger.evaluate(() => sessionStorage.getItem("obop-user")))
      .toBe("bea");
    await context.close();

    await page.reload();
    await expect(cell(page, "bea")).toHaveText(ADDRESS);
    await shot(page, "people-connected");
  });

  test("disconnecting and removing take it all away", async ({ page, request }) => {
    await adminPage(page, request);
    await cell(page, "bea").click();
    const dialog = page.getByRole("dialog", { name: "Google sign-in for bea" });
    await dialog.getByRole("button", { name: "Disconnect" }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Disconnect" }).click();
    await expect(cell(page, "bea")).toHaveText("Not connected");
    await section(page).getByRole("button", { name: "Remove", exact: true }).click();
    await page.getByRole("alertdialog").getByRole("button", { name: "Remove" }).click();
    await expect(section(page).getByText("Not set up")).toBeVisible();
    await expect(page.getByRole("columnheader", { name: "Google" })).toHaveCount(0);
  });
});
