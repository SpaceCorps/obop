import { test, expect } from "../support/fixtures.ts";
import { offer, pkgText, withdraw } from "../support/market.ts";

test("the instance switch enables local screenshot review and a public issue draft", async ({
  page,
  api,
  signIn,
}) => {
  const saved = await api.run("root", "setting.get", { id: "instance" });
  try {
    await signIn("root", "/customize/about");
    const bug = page.getByRole("button", { name: "Report a bug" });
    await expect(bug).toHaveCount(0);
    await page.getByText("Debug", { exact: true }).click();
    await page.getByRole("switch", { name: "Show the bug button for everyone" }).click();
    await expect(bug).toBeVisible();
    await page.reload();
    await expect(bug).toBeVisible();
    await expect(page.getByRole("heading", { name: "What’s new" })).toBeVisible();
    await page
      .getByRole("button", { name: /Enlarge screenshot/ })
      .first()
      .click();
    await expect(page.getByRole("dialog").locator("img")).toBeVisible();
    await page.keyboard.press("Escape");
    await page.getByRole("tab", { name: "Theme", exact: true }).click();
    await bug.click();
    const dialog = page.getByRole("dialog", { name: "Report a bug" });
    await expect(dialog.getByText(/sharing cannot be undone/i)).toBeVisible();
    await expect(dialog.locator(".bug-warning")).toBeInViewport({ ratio: 1 });
    const canvas = dialog.locator("canvas");
    await expect(canvas).toBeVisible();
    const rect = (await canvas.boundingBox())!;
    for (const [i, mode] of ["Select area", "Draw", "Redact"].entries()) {
      await dialog.getByRole("button", { name: mode, exact: true }).click();
      await page.mouse.move(rect.x + rect.width * (0.05 + i * 0.22), rect.y + 50);
      await page.mouse.down();
      await page.mouse.move(rect.x + rect.width * (0.22 + i * 0.22), rect.y + 96, { steps: 10 });
      await page.mouse.up();
    }
    await expect
      .poll(() =>
        canvas.evaluate((c: HTMLCanvasElement) => {
          const r = c.getBoundingClientRect();
          return [
            ...c.getContext("2d")!.getImageData(0.56 * c.width, (75 * c.height) / r.height, 1, 1)
              .data,
          ];
        }),
      )
      .toEqual([0, 0, 0, 255]);
    await dialog.getByRole("textbox").fill("Theme preview is missing & the button moved");
    // Inspect the intended URL without contacting GitHub or publishing a report.
    await page.evaluate(() => {
      window.open = (url) => {
        document.body.dataset.draft = String(url);
        return null;
      };
    });
    await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
    await dialog.getByRole("button", { name: "Copy screenshot and open GitHub" }).click();
    await expect(dialog.getByRole("status")).toContainText("Copied.");
    await expect
      .poll(() => page.evaluate(async () => (await navigator.clipboard.read())[0]?.types))
      .toContain("image/png");
    await dialog.getByRole("button", { name: "Undo" }).click();
    await dialog.getByRole("button", { name: "Remove screenshot" }).click();
    await expect(canvas).toHaveCount(0);
    await page.setViewportSize({ width: 390, height: 844 });
    await expect(dialog.locator(".bug-warning")).toBeInViewport({ ratio: 1 });
    await dialog.getByRole("button", { name: "Open GitHub" }).click();
    const url = new URL((await page.locator("body").getAttribute("data-draft"))!);
    expect(url.origin + url.pathname).toBe("https://github.com/SpaceCorps/obop/issues/new");
    expect(url.searchParams.get("body")).toContain("Theme preview is missing & the button moved");
    expect(url.searchParams.get("body")).not.toContain("root");
  } finally {
    await api.run("root", "setting.update", { id: "instance", value: saved.value });
  }
});

test("a core update creates one notification which opens the release notes", async ({
  page,
  signIn,
}) => {
  await signIn("sam", "/");
  await expect(page.getByRole("button", { name: "Account" })).toBeVisible();
  await page.evaluate(() =>
    localStorage.setItem(
      "release-notices:/:sam",
      JSON.stringify({ versions: { "@core": "0.1.0" }, pending: {} }),
    ),
  );
  await page.reload();
  const bell = page.getByRole("button", { name: "Notifications" });
  await bell.click();
  await page.getByText("Here’s what’s new").click();
  await expect(page.getByRole("heading", { name: "What’s new" })).toBeVisible();
  await expect(page.getByText(/0.1.0 →/)).toBeVisible();
  await expect(page.getByText("Debug", { exact: true })).toHaveCount(0);
  await expect(bell).toHaveCount(0);
  await page.reload();
  await expect(page.getByRole("heading", { name: "What’s new" })).toBeVisible();
  await expect(bell).toHaveCount(0);
});

test("an installed module upgrade opens its notes once, without showing the marketplace offer", async ({
  api,
  page,
  signIn,
  scratchPackage,
}) => {
  const id = await scratchPackage((id) =>
    pkgText({ id, version: "0.1.0", changelog: "First release." }),
  );
  try {
    await signIn("root", "/");
    await expect(page.getByRole("button", { name: "Account" })).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(
          (name) =>
            JSON.parse(localStorage.getItem("release-notices:/:root") ?? "{}").versions?.[name],
          id,
        ),
      )
      .toBe("0.1.0");
    offer({ id, version: "0.2.0", changelog: "Added a weekly view." });
    await api.run("root", "module.upgrade", { id });
    offer({ id, version: "0.3.0", changelog: "Future notes." });
    await page.reload();
    const bell = page.getByRole("button", { name: "Notifications" });
    await bell.click();
    await page.getByText("Here’s what’s new").click();
    await expect(page.getByText("Added a weekly view.")).toBeVisible();
    await expect(page.getByText("Future notes.")).toHaveCount(0);
    await expect(bell).toHaveCount(0);
  } finally {
    withdraw(id);
  }
});
