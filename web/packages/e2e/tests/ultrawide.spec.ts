import type { Locator, Page } from "@playwright/test";
import { platformUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

// The shell stops at one width, --shell-max (120rem, 1,920 px; docs/brand/BRAND.md section 4). On an
// ultrawide window the top bar, the sidebar, the page and its record panel stay in one centred
// column of that width: the launcher and the avatar, a page's title and its New button, stand near
// each other instead of at the window's edges. Backgrounds still span the window. Up to the cap
// nothing moves. The sign-in pages keep their two halves with the line in the middle, and their
// claim and form stay in the same column.

const CAP = 1920;
const WIDE = { width: 3440, height: 1440 };

async function box(l: Locator) {
  await expect(l).toBeVisible();
  const b = await l.boundingBox();
  expect(b).not.toBeNull();
  return b!;
}

/** Every box is inside the centred column of `CAP` px of a window `width` wide. */
async function inColumn(width: number, ...boxes: Locator[]) {
  const left = (width - CAP) / 2;
  const right = (width + CAP) / 2;
  for (const l of boxes) {
    const b = await box(l);
    expect(b.x, `${l} starts inside the column`).toBeGreaterThanOrEqual(left - 0.5);
    expect(b.x + b.width, `${l} ends inside the column`).toBeLessThanOrEqual(right + 0.5);
  }
}

const launcher = (page: Page) =>
  page.locator(".topbar").getByRole("button", { name: "Open the app launcher" });
const avatar = (page: Page) => page.locator(".topbar").getByRole("button", { name: "Account" });

test.describe("on an ultrawide window the shell is one centred column", () => {
  test.use({ viewport: WIDE });

  test("the top bar, the sidebar, a list's title and its New button stay in the column", async ({
    page,
    signIn,
  }) => {
    await signIn("root", "/crm/lead");
    const top = page.locator(".topbar");
    const panel = page.getByRole("search", { name: /search$/ });
    const title = panel.locator(".crumbs strong");
    const create = panel.getByRole("button", { name: "New", exact: true });
    const sidebar = page.getByRole("navigation", { name: "CRM menu" });
    await inColumn(WIDE.width, launcher(page), avatar(page), sidebar, title, create);

    // Centred: as far from the left edge to the launcher as from the avatar to the right edge.
    const first = await box(launcher(page));
    const last = await box(avatar(page));
    expect(Math.abs(first.x - (WIDE.width - last.x - last.width))).toBeLessThanOrEqual(1);
    // The bar's background still spans the window.
    const bar = await box(top);
    expect(bar.x).toBe(0);
    expect(bar.width).toBe(WIDE.width);
  });

  test("the back office sign-in keeps its halves and puts its claim and form in the column", async ({
    page,
  }) => {
    await page.goto("/");
    const brand = page.locator(".signin-brand");
    const claim = page.getByText("One business, one platform.");
    const submit = page.getByRole("button", { name: "Sign in", exact: true });
    await inColumn(WIDE.width, claim, page.getByLabel("Username"), submit);
    // The line between the halves is still in the middle, and the brand half starts at the edge.
    const half = await box(brand);
    expect(half.x).toBe(0);
    expect(half.width).toBe(WIDE.width / 2);
  });

  test("the control plane's sign-up keeps its halves and puts its claim and form in the column", async ({
    page,
  }) => {
    await page.goto(`${platformUrl()}/app/`);
    const brand = page.locator(".auth-brand");
    const claim = page.getByText("One business, one platform.");
    const submit = page.getByRole("button", { name: "Create account" });
    await inColumn(WIDE.width, claim, page.getByLabel("Email"), submit);
    const half = await box(brand);
    expect(half.x).toBe(0);
    expect(half.width).toBe(WIDE.width / 2);
  });
});

test.describe("up to the cap nothing moves", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("the launcher and the avatar keep their 12 px from the window's edges", async ({
    page,
    signIn,
  }) => {
    await signIn("root", "/crm/lead");
    const first = await box(launcher(page));
    const last = await box(avatar(page));
    expect(first.x).toBe(12);
    expect(Math.round(1440 - last.x - last.width)).toBe(12);
  });
});
