import { errors, type Locator, type Page } from "@playwright/test";
import { platformUrl } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

// The shell stops at one width, --shell-max (120rem, 1,920 px; docs/brand/BRAND.md section 4). On an
// ultrawide window the top bar, the sidebar, the page and its record panel stay in one centred
// column of that width: the launcher and the avatar, a page's title and its New button, stand near
// each other instead of at the window's edges. Backgrounds still span the window. Up to the cap
// nothing moves. The sign-in pages keep their two halves with the line in the middle, and their
// claim and form stay in the same column. The offline banner's text and toasts stay in it too.

const CAP = 1920;
const WIDE = { width: 3440, height: 1440 };

async function box(l: Locator) {
  // Responsive shell rendering can replace a visible locator between the visibility
  // check and its geometry read. Retry the fresh locator, not a stale ElementHandle.
  const found: { box: Awaited<ReturnType<Locator["boundingBox"]>> } = { box: null };
  await expect
    .poll(
      async () => {
        found.box = null;
        if (!(await l.isVisible())) return null;
        try {
          found.box = await l.boundingBox({ timeout: 250 });
        } catch (error) {
          if (!(error instanceof errors.TimeoutError)) throw error;
        }
        return found.box;
      },
      { timeout: 7000 },
    )
    .not.toBeNull();
  return found.box!;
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

test("the home panel keeps the same gap below the bar as at the sides", async ({
  page,
  signIn,
}) => {
  await signIn("root", "/");
  for (const width of [1440, 768, WIDE.width, 375]) {
    await page.setViewportSize({ width, height: 900 });
    const bar = await box(page.locator(".topbar"));
    const home = await box(page.locator(".main.home"));
    const gutter = width === 375 ? 0 : 12;
    expect(home.y - bar.y - bar.height).toBe(gutter);
    expect(home.x - Math.max(0, (width - CAP) / 2)).toBe(gutter);
  }
});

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

  test("the offline banner keeps its text and Try again in the column", async ({
    page,
    signIn,
    context,
    allowConsoleErrors,
  }) => {
    allowConsoleErrors(/net::ERR/);
    await signIn("root", "/crm/lead");
    await context.setOffline(true);
    const banner = page.getByRole("alert").filter({ hasText: "You are offline" });
    await inColumn(
      WIDE.width,
      banner.locator("svg").first(),
      banner.locator("span").first(),
      banner.getByRole("button", { name: "Try again" }),
    );
    // Its background still spans the window.
    const band = await box(banner);
    expect(band.x).toBe(0);
    expect(band.width).toBe(WIDE.width);
    await context.setOffline(false);
  });

  test("a toast sits at the column's corner, near the Save that caused it", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const title = uid("Wide toast");
    await api.create("root", "lead", { title, stage: "new" });
    await signIn("root", "/crm/lead?view=list");
    await page
      .getByRole("grid", { name: "Lead list" })
      .getByRole("row", { name: new RegExp(title) })
      .getByRole("gridcell")
      .nth(1)
      .click();
    const panel = page.getByRole("complementary", { name: "Lead record" });
    await panel.getByLabel("Title").fill(`${title} saved`);
    await page.keyboard.press("ControlOrMeta+s");
    const toast = page.locator(".toast").filter({ hasText: "Saved" });
    await inColumn(WIDE.width, toast);
    // 20 px (--space-5) in from the column's end, as it is from the window's edge below the cap.
    // Measured on the region, not the toast: the toast rises in with a slight scale, so its box
    // is a pixel off until the animation ends.
    const b = await box(page.locator(".toasts"));
    expect(Math.round((WIDE.width + CAP) / 2 - b.x - b.width)).toBe(20);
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

  test("the offline banner starts its text 16 px from the window's edges", async ({
    page,
    signIn,
    context,
    allowConsoleErrors,
  }) => {
    allowConsoleErrors(/net::ERR/);
    await signIn("root", "/crm/lead");
    await context.setOffline(true);
    const banner = page.getByRole("alert").filter({ hasText: "You are offline" });
    const icon = await box(banner.locator("svg").first());
    const retry = await box(banner.getByRole("button", { name: "Try again" }));
    expect(icon.x).toBe(16);
    expect(Math.round(1440 - retry.x - retry.width)).toBe(16);
    await context.setOffline(false);
  });
});
