import { platformUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

test("the installed app can remember and open an independent instance without an account", async ({
  page,
  context,
}) => {
  const app = platformUrl() + "/app/";
  await page.goto(app);
  const manifest = await page.locator('link[rel="manifest"]').getAttribute("href");
  const response = await page.request.get(new URL(manifest!, app).href);
  const { start_url, scope, icons } = await response.json();
  expect(scope).toBe("/app/");
  for (const icon of icons) {
    const png = await page.request.get(new URL(icon.src, app).href);
    expect(png.headers()["content-type"]).toBe("image/png");
  }
  await page.goto(new URL(start_url, app).href);
  await page.reload();
  await expect(page.getByRole("heading", { name: "Sign in" })).toBeVisible();
  const open = page.getByRole("button", { name: "Self-hosted instances" });
  const dialog = page.getByRole("dialog");
  const input = dialog.getByLabel("Instance address");
  await open.click();
  const posts: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST") posts.push(r.url());
  });
  for (const unsafe of [
    "http://plain.test",
    "company.test/?ticket=x",
    "https://obop.dev@evil.test",
    "javascript:alert(1)",
    "company.test/admin/#secret",
  ]) {
    await input.fill(unsafe);
    await input.press("Enter");
    await expect(input).toHaveAttribute("aria-invalid", "true");
    await expect(dialog.getByRole("link")).toHaveCount(0);
  }
  const url = "https://office.example.test:8443/admin/";
  await input.fill("Office.Example.test:8443/admin");
  await input.press("Enter");
  await expect(dialog.getByRole("link")).toHaveAttribute("href", url);
  await dialog.getByRole("button", { name: "Save in this browser" }).click();
  await page.reload();
  await open.click();
  await context.route(url, (route) =>
    route.fulfill({ contentType: "text/html", body: "Independent sign-in" }),
  );
  const pending = context.waitForEvent("request", (r) => r.url() === url);
  const tab = context.waitForEvent("page");
  await dialog.getByRole("link", { name: url }).click();
  const request = await pending;
  expect(request.method()).toBe("GET");
  expect(request.headers()["referer"]).toBeUndefined();
  expect(request.headers()["authorization"]).toBeUndefined();
  const office = await tab;
  await expect(office.locator("body")).toHaveText("Independent sign-in");
  expect(await office.evaluate(() => window.opener === null)).toBe(true);
  await office.close();
  await dialog.getByRole("button", { name: /Forget/ }).click();
  await page.reload();
  await open.click();
  await expect(dialog.getByRole("link")).toHaveCount(0);
  expect(posts).toEqual([]);
});
