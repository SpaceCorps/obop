// A person deletes their account (D115) on the sign-up app of a control plane: what they read
// before, who they have to be, what is gone afterwards. The order in which things go, a stop at any
// point and what is left in the store are held by the unit tests of `obop-platform`
// (`account_end_tests.rs`); this is the page and the round trip to Google against the real binary,
// with a fake provisioner (`support/serve.ts trial` and `google`) and the stand-in for Google.
import type { APIRequestContext, Locator, Page } from "@playwright/test";
import { googleIdpUrl, googleUrl, trialUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

const PASSWORD = "e2e account password 1";

const emailFor = (uid: (p: string) => string) => `${uid("person").replace(/ /g, "-")}@example.test`;
const nameFor = (uid: (p: string) => string) => uid("Try").replace(/ /g, "").slice(0, 24);

/** From the page to the dialog that asks. */
async function askToDelete(page: Page): Promise<Locator> {
  await page.getByRole("button", { name: "Security" }).click();
  await page
    .getByRole("dialog", { name: "Account security" })
    .getByRole("button", { name: "Delete account" })
    .click();
  const dialog = page.getByRole("dialog", { name: "Delete your account?" });
  await expect(dialog).toBeVisible();
  return dialog;
}

/** The address can be signed up with again: nothing of the old account is left. */
async function isFree(request: APIRequestContext, base: string, email: string) {
  await expect
    .poll(
      async () =>
        (
          await request.post(`${base}/api/platform/signup`, { data: { email, password: PASSWORD } })
        ).status(),
      { intervals: [250, 500, 1000] },
    )
    .toBe(200);
}

test("a person deletes the account with their password, and the instance goes with it", async ({
  page,
  request,
  uid,
  allowHttpErrors,
}) => {
  // The wrong password first.
  allowHttpErrors(401);
  const email = emailFor(uid);
  const name = nameFor(uid);
  await page.goto(`${trialUrl()}/app/`);
  await page.getByLabel("Email").fill(email);
  await page.getByLabel(/^Password/).fill(PASSWORD);
  await page.getByLabel("Confirm password").fill(PASSWORD);
  await page.getByRole("button", { name: "Create account" }).click();
  await page.getByRole("textbox", { name: "Name", exact: true }).fill(name);
  await page.getByRole("button", { name: "Start free trial" }).click();
  const item = page.locator("ul.instances li", { hasText: name });
  await expect(item.getByRole("link", { name: "Open back office" })).toBeVisible();

  let dialog = await askToDelete(page);
  await expect(dialog.getByRole("listitem")).toHaveText([
    `Your account ${email}. You are signed out everywhere.`,
    `The instance ${name} with everything in it.`,
  ]);
  // The keyboard is where the person has to type, and leaving changes nothing.
  await expect(dialog.getByLabel("Password")).toBeFocused();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(item).toBeVisible();

  dialog = await askToDelete(page);
  await dialog.getByLabel("Password").fill("not the password");
  await page.keyboard.press("Enter");
  await expect(dialog.getByText("That password is not right.")).toBeVisible();
  await dialog.getByLabel("Password").fill(PASSWORD);
  await dialog.getByRole("button", { name: "Delete account" }).click();

  await expect(page.getByText("Your account is being deleted.")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();
  await page.reload();
  await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();

  await isFree(request, trialUrl(), email);
  // The new account of the same address has nothing of the old one. (`#sign-in` is read when the
  // page loads, and going there from this page would not load it again.)
  await page.goto("about:blank");
  await page.goto(`${trialUrl()}/app/#sign-in`);
  await page.getByLabel("Email").fill(email);
  await page.getByLabel(/^Password/).fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();
  await expect(page.locator("ul.instances li", { hasText: name })).toHaveCount(0);
});

test("a person who signs in with Google confirms it there, and only the button deletes", async ({
  page,
  request,
  uid,
}) => {
  const email = emailFor(uid);
  const sub = `1${uid("g").replace(/[^a-z0-9]/gi, "")}`;
  const google = async (who: string) => {
    const q = new URLSearchParams({ email, sub: who, verified: "1", mode: "approve", fault: "" });
    expect((await request.get(`${googleIdpUrl()}/control?${q}`)).status()).toBe(200);
  };
  await google(sub);
  await page.goto(`${googleUrl()}/app/`);
  await page.getByRole("link", { name: "Continue with Google" }).click();
  await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();

  // Somebody else's Google account proves nothing here, and the person stays signed in.
  let dialog = await askToDelete(page);
  await expect(dialog.getByLabel("Password")).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Delete account" })).toHaveCount(0);
  await google(`${sub}2`);
  await dialog.getByRole("link", { name: "Confirm with Google" }).click();
  await expect(
    page.getByText("That is not the Google account you sign in with here."),
  ).toBeVisible();
  await expect(page.getByRole("heading", { name: "Your instances" })).toBeVisible();

  // The own one: back to the same question, still nothing deleted.
  await google(sub);
  dialog = await askToDelete(page);
  await dialog.getByRole("link", { name: "Confirm with Google" }).click();
  await expect(page.getByText("Google confirmed that it is you.")).toBeVisible();
  expect(new URL(page.url()).hash).toBe("");
  await expect(page.getByText(`Signed in as ${email}.`)).toBeVisible();
  await page
    .getByRole("dialog", { name: "Delete your account?" })
    .getByRole("button", { name: "Delete account" })
    .click();
  await expect(page.getByText("Your account is deleted.")).toBeVisible();
  await expect(page.getByRole("link", { name: "Continue with Google" })).toBeVisible();
  await isFree(request, googleUrl(), email);
});
