import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { obopBinary } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

const security = "/customize/security?tab=security";

for (const user of ["sam", "root", "vera"] as const) {
  test(`Security makes no export requests for ${user} unless the server confirms the direct grant`, async ({
    api,
    page,
    signIn,
  }) => {
    const status = await api.get("/api/auth/mfa", await api.token(user));
    expect(status.status).toBe(200);
    expect(status.json.can_export_business).toBe(user === "vera");
    if (user === "vera") {
      // An older server only supplies the existing account and two-factor fields.
      await page.route("**/api/auth/mfa", async (route) => {
        const response = await route.fetch();
        const json = (await response.json()) as Record<string, unknown>;
        delete json.can_export_business;
        await route.fulfill({ response, json });
      });
    }
    const requests: string[] = [];
    page.on("request", (r) => {
      if (new URL(r.url()).pathname.startsWith("/api/business/")) requests.push(r.url());
    });
    const policy = page.waitForResponse((response) => response.url().endsWith("/api/auth/mfa"));
    await signIn(user, security);
    await policy;
    await expect(page.getByRole("table", { name: "Your sessions" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Export business" })).toHaveCount(0);
    expect(requests).toEqual([]);
  });
}

test("a recently signed-in business owner can save and verify the whole archive", async ({
  api,
  page,
  signIn,
}) => {
  test.setTimeout(60_000);
  const status = await api.get("/api/auth/mfa", await api.token("vera"));
  expect(status.status).toBe(200);
  expect(status.json.can_export_business).toBe(true);
  await signIn("vera", security);
  const section = page.getByRole("region", { name: "Business export" });
  await expect(section).toContainText("unencrypted");
  const download = page.waitForEvent("download", { timeout: 45_000 });
  await section.getByRole("button", { name: "Export business" }).click();
  const file = await download;
  expect(file.suggestedFilename()).toMatch(/^business-[a-f0-9]{32}\.tar$/);
  const path = await file.path();
  const digest = createHash("sha256");
  for await (const chunk of createReadStream(path)) digest.update(chunk);
  await expect(section.getByRole("status")).toContainText(digest.digest("hex"));
  execFileSync(obopBinary(), ["business", "verify", path], { timeout: 10_000 });
});
