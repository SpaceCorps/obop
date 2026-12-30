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
