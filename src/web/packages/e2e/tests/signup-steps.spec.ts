// The sign-up app with the keyboard only (AA22): a person who has never seen obop goes from the start
// page of the website to an instance that runs, and through the payment pages, without a pointer, on a
// phone, a tablet, a laptop and a wide screen. After each step the focus is where the person goes on,
// what changed is said once in a live region, every control has a name and shows where the focus is, and
// nothing is cut off or scrolls sideways, in any language. `apps/platform/src/steps.test.tsx` holds the
// same rules on the mounted app; this is what a real browser does with them. No screen reader ran here.
import type { Locator, Page } from "@playwright/test";
import { paidUrl, paidStripeUrl, trialUrl } from "../support/env.ts";
import { expect, test, unnamedControls } from "../support/fixtures.ts";
import { layoutProblems } from "../support/layout.ts";

const PASSWORD = "e2e keyboard password 1";
const nameFor = (uid: (p: string) => string) => uid("Steps").replace(/ /g, "").slice(0, 24);
const LIVE = 'main > [role="status"].sr-only';

/** The focused control draws a ring: itself, or the field or card that draws it for the control. */
const ring = (page: Page) =>
  page.evaluate(() => {
    let el = document.activeElement;
    const name = `${el?.tagName} ${(el?.getAttribute("aria-label") ?? el?.textContent ?? "").slice(0, 40)}`;
    for (let i = 0; el && i < 3; i++, el = el.parentElement) {
      const cs = getComputedStyle(el);
      const outline = cs.outlineStyle !== "none" && parseFloat(cs.outlineWidth) >= 2;
      if (
        outline ||
        (el.matches(":focus-within") && el.matches("input") && cs.boxShadow !== "none")
      )
        return "";
    }
    return `no focus ring on ${name}`;
  });

/** Tab until the focus is on `target`, as a person does who has no pointer; how many stops it took. */
async function tabTo(page: Page, target: Locator, { rings = true, most = 30 } = {}) {
  for (let stops = 1; stops <= most; stops++) {
    await page.keyboard.press("Tab");
    if (rings) expect(await ring(page)).toBe("");
    if (await target.evaluate((el) => el === document.activeElement)) return stops;
  }
  throw new Error(`${target} was not reached with ${most} presses of Tab`);
}

/** Write down what the app's live region says from now on. */
async function listen(page: Page) {
  await page.evaluate((live) => {
    const w = window as unknown as { heard: string[]; ear?: MutationObserver };
    w.ear?.disconnect();
    w.heard = [];
    const region = document.querySelector(live)!;
    w.ear = new MutationObserver(() => region.textContent && w.heard.push(region.textContent));
    w.ear.observe(region, { childList: true, subtree: true, characterData: true });
  }, LIVE);
}
const heard = (page: Page) =>
  page.evaluate(() => (window as unknown as { heard: string[] }).heard.slice());

/** A page at rest: every control has a name, nothing sticks out, is cut off or scrolls sideways. */
async function sound(page: Page, where: string) {
  expect(await layoutProblems(page), where).toEqual([]);
  expect(await unnamedControls(page, { strict: true }), where).toEqual([]);
}

/** The sign-up form, filled in and sent with the keyboard. The focus is in its first field already. */
async function signUp(page: Page, email: string) {
  await expect(page.getByLabel("Email")).toBeFocused();
  await page.keyboard.type(email);
  await page.keyboard.press("Tab");
  await page.keyboard.type(PASSWORD);
  await page.keyboard.press("Tab");
  await page.keyboard.type(PASSWORD);
  await page.keyboard.press("Enter");
  // The form is gone: the person starts at the title of the page that took its place.
  await expect(page.getByRole("heading", { name: "Your instances" })).toBeFocused();
}
const emailFor = (uid: (p: string) => string) => `${uid("steps").replace(/ /g, "-")}@example.test`;

for (const { width, height, scheme } of [
  { width: 375, height: 812, scheme: "light" },
  { width: 768, height: 1024, scheme: "dark" },
  { width: 1280, height: 800, scheme: "light" },
  { width: 2560, height: 1440, scheme: "dark" },
] as const)
  test(`from the start page to a running instance and to its end, at ${width} pixels, ${scheme}`, async ({
    page,
    uid,
  }) => {
    test.setTimeout(60_000);
    await page.emulateMedia({ colorScheme: scheme });
    await page.setViewportSize({ width, height });
    await page.goto(`${trialUrl()}/`);
    const tryIt = page.getByRole("link", { name: "Try it free" }).filter({ visible: true }).first();
    await tabTo(page, tryIt, { rings: false });
    await page.keyboard.press("Enter");
    await expect(page.getByRole("heading", { name: "Create your account" })).toBeVisible();
    await sound(page, "the sign-up form");

    // The two passwords differ: the page says so, at the field and out loud, and stays in the field.
    const again = page.getByLabel("Confirm password");
    await listen(page);
    await page.keyboard.type(emailFor(uid));
    await page.keyboard.press("Tab");
    await page.keyboard.type(PASSWORD);
    await page.keyboard.press("Tab");
    await page.keyboard.type(`${PASSWORD}x`);
    await page.keyboard.press("Enter");
    await expect(again).toHaveAccessibleDescription("The passwords do not match.");
    await expect(again).toHaveAttribute("aria-invalid", "true");
    await expect(again).toBeFocused();
    expect(await heard(page)).toEqual(["The passwords do not match."]);
    await page.keyboard.press("Backspace");
    await page.keyboard.press("Enter");
    const title = page.getByRole("heading", { name: "Your instances" });
    await expect(title).toBeFocused();

    // What to do next is one Tab away, and on the screen without scrolling.
    const field = page.getByRole("textbox", { name: "Name", exact: true });
    await expect(page.getByText("Name one below. It is ready in a few minutes.")).toBeVisible();
    await expect(field).toBeInViewport({ ratio: 1 });
    await sound(page, "no instance yet");
    expect(await tabTo(page, field)).toBe(1);

    // A name that is too short is refused before it is sent.
    await listen(page);
    await page.keyboard.type("ab");
    await page.keyboard.press("Enter");
    await expect(field).toHaveAccessibleDescription(/The name must be 3 to 30 letters/);
    expect(await heard(page)).toEqual(["The name must be 3 to 30 letters, digits or hyphens"]);

    // The fake provisioner is done at once, so the list is held at one phase to see the set-up: the
    // one that takes minutes, which comes with a clock of its own that moves at every look.
    let hold = true;
    let looks = 0;
    await page.route("**/api/platform/instances", async (route) => {
      if (route.request().method() !== "GET" || !hold) return route.continue();
      const response = await route.fetch();
      const body = await response.json();
      const phase = `Building and starting the service (0m 0${Math.min(++looks, 9)}s)`;
      for (const i of body.instances) Object.assign(i, { status: "provisioning", phase, url: "" });
      await route.fulfill({ response, json: body });
    });
    const name = nameFor(uid);
    await page.keyboard.press("ControlOrMeta+a");
    await page.keyboard.type(name);
    await listen(page);
    await page.keyboard.press("Enter");
    const item = page.locator("ul.instances li", { hasText: name });
    const heading = item.getByRole("heading", { name });
    // The person is taken to their instance, which is on the screen with its steps.
    await expect(heading).toBeFocused();
    await expect(heading).toBeInViewport();
    await expect(item.getByRole("list", { name: "Setting up" })).toBeInViewport();
    await expect(item.locator('[aria-current="step"]')).toHaveText("Build and start");
    await expect(item.getByText(/0m 0[3-9]s elapsed/)).toBeVisible();
    hold = false;
    await expect(item.getByText("Running", { exact: true })).toBeVisible();
    // Each change once and by name, and the clocks that ran meanwhile never.
    expect(looks).toBeGreaterThan(1);
    expect(await heard(page)).toEqual([
      `${name}: Building and starting the service`,
      `${name}: Running`,
    ]);
    await expect(heading).toBeFocused();
    await sound(page, "an instance that runs");

    // The way in, two stops on: the address, then the back office.
    const open = item.getByRole("link", { name: `Open back office: ${name}` });
    expect(await tabTo(page, open)).toBe(2);
    await expect(open).toHaveAttribute("href", /^https:\/\/.*\.fake\.test\/admin\/$/);

    // Deleting asks first; Escape goes back to the button, which says whose it is.
    const remove = item.getByRole("button", { name: `Delete ${name}`, exact: true });
    expect(await tabTo(page, remove)).toBe(1);
    await page.keyboard.press("Enter");
    const ask = page.getByRole("alertdialog", { name: "Delete instance?" });
    await expect(ask.getByRole("button", { name: "Cancel" })).toBeFocused();
    await sound(page, "the question before a deletion");
    await page.keyboard.press("Escape");
    await expect(remove).toBeFocused();
    await listen(page);
    await page.keyboard.press("Enter");
    await tabTo(page, ask.getByRole("button", { name: "Delete instance" }));
    await page.keyboard.press("Enter");
    await expect(item).toHaveCount(0);
    await expect(title).toBeFocused();
    expect(await heard(page)).toEqual([`${name}: Deleting`, `${name} is deleted.`]);
  });

test("the payment pages and back, with the keyboard", async ({ page, request, uid }) => {
  test.setTimeout(90_000);
  await request.get(`${paidStripeUrl()}/control?deliver=now&card=ok`);
  await page.context().route(/^https:\/\/checkout\.stripe\.test\//, async (route) => {
    const u = new URL(route.request().url());
    const url = `${paidStripeUrl()}${u.pathname}${u.search}`;
    await route.fulfill({ response: await route.fetch({ url, maxRedirects: 0 }) });
  });
  await page.goto(`${paidUrl()}/app/`);
  await signUp(page, emailFor(uid));

  // The plans are one stop, and the arrows choose; the price is read with the plan.
  await expect(page.getByRole("radio")).toHaveCount(3);
  const team = page.getByRole("radio", { name: "Team", exact: true });
  await tabTo(page, page.getByRole("radio", { name: "Solo", exact: true }));
  await page.keyboard.press("ArrowRight");
  await expect(team).toBeFocused();
  await expect(team).toBeChecked();
  await expect(team).toHaveAccessibleDescription(/^€49 a month excluding VAT One instance/);
  expect(await ring(page)).toBe("");
  await sound(page, "the plans");
  const field = page.getByRole("textbox", { name: "Name", exact: true });
  const pay = page.getByRole("button", { name: "Pay and create" });
  const choose = async (name: string) => {
    expect(await tabTo(page, field)).toBe(1);
    await page.keyboard.type(name);
    const slider = page.getByRole("slider", { name: "How much should your agents do for you?" });
    expect(await tabTo(page, slider)).toBe(1);
    await expect(slider).toHaveAttribute("aria-valuetext", /^Assistant\. Proposes every change\./);
    await page.keyboard.press("ArrowLeft");
    await expect(slider).not.toHaveAttribute("aria-valuetext", /^Assistant/);
    expect(await tabTo(page, pay)).toBe(1);
    await page.keyboard.press("Enter");
    await expect(page.getByRole("heading", { name: "Subscribe to obop Team" })).toBeVisible();
  };

  // Back without paying: the page says so, and what to do with the instance that waits.
  const name = nameFor(uid);
  await choose(name);
  await tabTo(page, page.getByRole("link", { name: "Back" }), { rings: false });
  await page.keyboard.press("Enter");
  const title = page.getByRole("heading", { name: "Your instances" });
  await expect(title).toBeFocused();
  await expect(page.getByRole("status").getByText("Payment was cancelled.")).toBeVisible();
  const item = page.locator("ul.instances li", { hasText: name });
  await expect(item).toContainText("Waiting for payment");
  await sound(page, "a payment that was cancelled");

  // Which works: delete it, and the same name can be paid for.
  await tabTo(page, item.getByRole("button", { name: `Delete ${name}`, exact: true }));
  await page.keyboard.press("Enter");
  await tabTo(page, page.getByRole("button", { name: "Delete instance" }));
  await page.keyboard.press("Enter");
  await expect(item).toHaveCount(0);
  await expect(title).toBeFocused();
  await tabTo(page, page.getByRole("radio", { name: "Solo", exact: true }));
  await page.keyboard.press("ArrowRight");
  await choose(name);
  await tabTo(page, page.getByRole("button", { name: "Subscribe" }), { rings: false });
  await page.keyboard.press("Enter");
  await expect(title).toBeFocused();
  await expect(item.getByText("Running", { exact: true })).toBeVisible();
  await expect(page.getByRole("status").getByText("Payment received.")).toBeVisible();
  await sound(page, "a payment that came");
});

test.describe("in every language", () => {
  test.use({ language: null });
  test("nothing is cut off or scrolls sideways, from a small phone to a wide screen", async ({
    page,
    uid,
  }) => {
    const LANGS = ["en", "de", "fr", "pl", "fi", "sv", "es"];
    const WIDTHS = [320, 375, 768, 1280, 2560];
    const look = async (where: string) => {
      for (const width of WIDTHS) {
        await page.setViewportSize({ width, height: 900 });
        expect(await layoutProblems(page), `${where} at ${width}`).toEqual([]);
      }
    };
    const open = (lang: string) => page.goto(`${paidUrl()}/app/?lang=${lang}`);
    for (const lang of LANGS) {
      await open(lang);
      await expect(page.locator("html")).toHaveAttribute("lang", lang);
      await expect(page.locator("form.auth")).toBeVisible();
      await look(`${lang}: the sign-up form`);
    }
    await open("en");
    await signUp(page, emailFor(uid));
    for (const lang of LANGS) {
      await open(lang);
      await expect(page.locator("html")).toHaveAttribute("lang", lang);
      await expect(page.getByRole("radio")).toHaveCount(3);
      await look(`${lang}: the plans`);
    }
  });
});
