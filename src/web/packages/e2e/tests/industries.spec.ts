import { expect, test } from "../support/fixtures.ts";
import { trialUrl } from "../support/env.ts";

test("the keyboard menu, searchable directory and story lead to the selected trial", async ({
  page,
  uid,
}) => {
  await page.setViewportSize({ width: 1440, height: 850 });
  await page.goto(trialUrl() + "/");
  const menu = page.locator(".industry-menu");
  const trigger = menu.locator("summary");
  await trigger.focus();
  await page.keyboard.press("Enter");
  await expect(menu.locator(".industry-columns a")).toHaveCount(48);
  await page.keyboard.press("Escape");
  await expect(trigger).toBeFocused();
  await expect(menu.locator(".industry-panel")).toBeHidden();
  await trigger.click();
  await menu.getByRole("link", { name: /Browse all/ }).click();
  const search = page.getByRole("searchbox", { name: "Find an industry or app" });
  await search.fill("does not exist");
  await expect(page.locator("#industry-filter output")).toContainText("No results");
  await search.fill("book store");
  await expect(page.locator(".industry-directory li:visible")).toHaveCount(1);
  await page
    .locator(".industry-directory")
    .getByRole("link", { name: /Book Store/ })
    .click();
  await expect(page.locator(".industry-flow img")).toHaveCount(3);
  await expect(page.locator(".industry-apps strong")).toHaveText([
    "Inventory",
    "Purchase",
    "Point of Sale",
  ]);
  await page.getByRole("link", { name: "See included apps" }).click();
  await page.locator("#included").getByRole("link", { name: "Start free trial" }).click();
  await expect(page.getByText("Book Store trial")).toBeVisible();
  await page.getByLabel("Email").fill(uid("books").replaceAll(" ", "-") + "@example.test");
  await page.getByLabel(/^Password/).fill("e2e bookstore 2026");
  await page.getByLabel("Confirm password").fill("e2e bookstore 2026");
  await page.getByRole("button", { name: "Create account" }).click();
  await page.locator("#new-name").fill(uid("Book").replaceAll(" ", "").slice(0, 24));
  const created = page.waitForResponse(
    (r) => r.request().method() === "POST" && r.url().endsWith("/api/platform/instances"),
  );
  await page.getByRole("button", { name: "Start free trial" }).click();
  const result = await created;
  expect(result.request().postDataJSON()).toMatchObject({ plan: "trial", industry: "book-store" });
  expect(result.status()).toBe(202);
  await expect(page.getByRole("link", { name: "Open back office" })).toBeVisible();
  const token = await page.evaluate(() => sessionStorage.getItem("obop-platform-token"));
  const { id } = await result.json();
  expect(
    (
      await page.request.post(trialUrl() + "/api/platform/instances/" + id + "/delete", {
        headers: { authorization: "Bearer " + token },
      })
    ).status(),
  ).toBe(202);
});

test("mobile visitors can reach the directory without scripts", async ({ browser }) => {
  const page = await browser.newPage({
    javaScriptEnabled: false,
    viewport: { width: 320, height: 680 },
  });
  try {
    await page.goto(trialUrl() + "/");
    await page.locator("details.menu summary").click();
    await page.locator(".menu-links").getByRole("link", { name: "Industries" }).click();
    await page
      .locator(".industry-directory")
      .getByRole("link", { name: /^Restaurant/ })
      .click();
    await expect(page.locator(".industry-heading h1")).toContainText("Restaurant");
    await expect(page.locator("#included .btn")).toHaveAttribute(
      "href",
      "/app/?industry=restaurant",
    );
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(320);
  } finally {
    await page.close();
  }
});
test("the public home previews apps, approval choices and masked records", async ({ page }) => {
  await page.goto(trialUrl() + "/");
  const apps = page.locator("#apps");
  const preview = apps.locator("[data-example]:visible");
  await expect(preview).toHaveAttribute("data-example", "crm");
  await apps.locator('[data-sample="inventory"]').press("Space");
  await expect(preview).toHaveAttribute("data-example", "inventory");
  await expect(preview.getByRole("link")).toHaveAttribute("href", "/apps/inventory/");
  await preview.getByRole("button", { name: "Enlarge Inventory" }).click();
  const zoom = apps.getByRole("dialog");
  await expect(zoom.locator("img")).toHaveAttribute("src", "/pictures/apps/inventory.png");
  await page.keyboard.press("Escape");
  await expect(zoom).toBeHidden();
  await apps.locator('label[for="st-live"]').click();
  await expect(preview).toHaveAttribute("data-example", "crm");
  const state = page.locator(".demo-state small");
  await page.locator('[data-choice="approve"]').click();
  await expect(state).toHaveText("Added");
  await page.locator('[data-choice="reset"]').click();
  await page.locator('[data-choice="decline"]').click();
  await expect(state).toHaveText("Declined");
  await page.locator(".demo-levels button").first().click();
  await expect(state).toHaveText("Not added");
  await expect(page.locator(".demo-actions")).toBeHidden();
  const card = page.locator(".privacy-card");
  await card.getByRole("button", { name: "An AI agent" }).click();
  await expect(card.getByText("EMAIL_1")).toBeVisible();
  await expect(card.getByText("anna@example.com")).toBeHidden();
  await card.getByRole("button", { name: "You" }).click();
  await expect(card.getByText("anna@example.com")).toBeVisible();
});

test("the compact home navigation opens an industry story directly", async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 680 });
  await page.goto(trialUrl() + "/");
  const menu = page.locator(".main-nav .industry-menu");
  await menu.locator("summary").click();
  await menu.getByRole("link", { name: "Restaurant", exact: true }).click();
  await expect(page).toHaveURL(trialUrl() + "/industries/restaurant/");
  await expect(page.locator(".industry-flow img")).toHaveCount(3);
});
test("public navigation is pinned and uses the same page destinations throughout", async ({
  page,
}) => {
  const links = [
    "/apps/",
    "/platform/",
    "/assistant/",
    "/marketplace/",
    "/docs/",
    "/blog/",
    "/pricing/",
    "/about/",
  ];
  await page.setViewportSize({ width: 1440, height: 800 });
  const header = page.locator(".site-header");
  const nav = header.locator(".main-nav");
  const destinations = () =>
    nav
      .locator(":scope > a:visible")
      .evaluateAll((els) => els.map((el) => el.getAttribute("href")));
  for (const path of ["/", ...links, "/industries/", "/apps/crm/"]) {
    await page.goto(trialUrl() + path);
    expect(await destinations(), path).toEqual(links);
    await expect(nav.locator(".industry-menu summary")).toBeVisible();
    await page.evaluate(() =>
      window.scrollTo({ top: document.body.scrollHeight, behavior: "instant" }),
    );
    expect((await header.boundingBox())!.y, path).toBe(0);
  }
  await nav.getByRole("link", { name: "Pricing" }).click();
  await expect(page).toHaveURL(trialUrl() + "/pricing/");
  await page.setViewportSize({ width: 390, height: 720 });
  await page.evaluate(() =>
    window.scrollTo({ top: document.body.scrollHeight, behavior: "instant" }),
  );
  expect((await header.boundingBox())!.y).toBe(0);
  await header.locator("details.menu summary").click();
  await expect(header.locator(".menu-links a")).toHaveCount(links.length + 1);
  await header.locator(".menu-links").getByRole("link", { name: "About", exact: true }).click();
  await expect(page).toHaveURL(trialUrl() + "/about/");
  await nav.getByRole("link", { name: "Apps", exact: true }).click();
  await expect(page).toHaveURL(trialUrl() + "/apps/");
});
