import { expect, open, test } from "../support/fixtures.ts";
import { commandUrl } from "../support/urls.ts";

const leadRow = (page: import("@playwright/test").Page, title: string) =>
  page.getByRole("grid", { name: "Lead list" }).getByRole("row", { name: new RegExp(title) });

/** Let a request reach the server, and keep the answer from the page until `release` is called. */
async function holdAnswer(page: import("@playwright/test").Page, url: RegExp) {
  let release = () => {};
  const released = new Promise<void>((done) => (release = done));
  let reached = () => {};
  const atServer = new Promise<void>((done) => (reached = done));
  await page.route(url, async (route) => {
    const response = await route.fetch();
    reached();
    await released;
    await route.fulfill({ response });
  });
  return { atServer, release };
}

test.describe("records in a built-in module (CRM leads)", () => {
  test("create a lead: required field is validated, then the record appears in the list", async ({
    page,
    signIn,
    uid,
  }) => {
    const title = uid("Create lead");
    await signIn("root");
    await open(page, "/crm/lead?view=list");
    await page.getByRole("button", { name: "New", exact: true }).click();
    const panel = page.getByRole("complementary", { name: "Lead record" });
    await expect(panel.getByRole("heading", { name: "New lead" })).toBeVisible();

    // Title is required: submitting empty shows the message beside the field and creates nothing.
    await panel.getByRole("button", { name: "Create" }).click();
    await expect(panel.getByRole("alert").filter({ hasText: "Title is required" })).toBeVisible();
    await expect(page.locator(".toast")).toContainText("Title is required");

    await panel.getByLabel("Title").fill(title);
    await panel.getByLabel("Contact name").fill("Dana Example");
    await panel.getByLabel("Expected revenue").fill("1234.50");
    // The stage is governed (D48): a new lead starts as New, and the steps only show the way.
    const bar = panel.getByRole("list", { name: "Stage" });
    await expect(bar.locator("li[aria-current=step]")).toHaveText("New");
    await expect(bar.getByRole("button")).toHaveCount(0);
    await panel.getByRole("button", { name: "Create" }).click();

    await expect(page.locator(".toast").filter({ hasText: "Lead created" })).toBeVisible();
    const row = leadRow(page, title);
    await expect(row).toBeVisible();
    // Beside the open panel the list keeps its title, amount and stage columns.
    await expect(panel.getByLabel("Contact name")).toHaveValue("Dana Example");
    await expect(row).toContainText("€1,234.50");
    await expect(row).toContainText("New");
    // The panel stays open on the saved record, now in edit mode.
    await expect(panel.getByRole("heading", { name: title })).toBeVisible();
    await expect(panel.getByRole("button", { name: "Save" })).toBeDisabled();

    // Then the lead moves on through its next step, the one filled button.
    const qualify = panel.locator(".actionrow").getByRole("button", { name: "Qualify" });
    await expect(qualify).toHaveClass(/primary/);
    await qualify.click();
    await expect(page.locator(".toast").filter({ hasText: "Lead qualified" })).toBeVisible();
    await expect(row).toContainText("Qualified");
  });

  test("a bad amount is caught in the form; a number the server refuses is shown inline from its 400", async ({
    page,
    signIn,
    uid,
    allowHttpErrors,
  }) => {
    allowHttpErrors(400);
    const title = uid("Invalid lead");
    await signIn("root", "/crm/lead?view=list&id=new");
    const panel = page.getByRole("complementary", { name: "Lead record" });
    await panel.getByLabel("Title").fill(title);

    await panel.getByLabel("Expected revenue").fill("abc");
    await panel.getByRole("button", { name: "Create" }).click();
    await expect(
      panel.getByRole("alert").filter({ hasText: "must be an amount like 12.50" }),
    ).toBeVisible();

    // The form accepts this amount, but it does not fit the server's integer: its message lands on the field.
    await panel.getByLabel("Expected revenue").fill("99999999999999999999.99");
    await panel.getByRole("button", { name: "Create" }).click();
    // It names the field by its label, not by the server's name for it (B12).
    const inline = panel.getByRole("alert").filter({ hasText: /^Expected revenue must be/ });
    await expect(inline).toBeVisible();
    await expect(inline).not.toContainText("lead.");
    await expect(panel.getByLabel("Expected revenue")).toHaveAttribute("aria-invalid", "true");
    await expect(leadRow(page, title)).toHaveCount(0);

    // Fixing the value clears the message and saves.
    await panel.getByLabel("Expected revenue").fill("10");
    await expect(inline).toHaveCount(0);
    await panel.getByRole("button", { name: "Create" }).click();
    await expect(leadRow(page, title)).toContainText("€10.00");
  });

  test("edit a lead: Save persists it and Discard throws the draft away", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const title = uid("Edit lead");
    await api.create("root", "lead", { title, stage: "new", expected_revenue_minor: 5000 });
    await signIn("root", "/crm/lead?view=list");
    await leadRow(page, title).getByRole("gridcell").nth(1).click();
    const panel = page.getByRole("complementary", { name: "Lead record" });
    await expect(panel.getByRole("heading", { name: title })).toBeVisible();
    await expect(panel.getByRole("button", { name: "Save" })).toBeDisabled();

    await panel.getByLabel("Title").fill(`${title} renamed`);
    await expect(panel.getByRole("button", { name: "Save" })).toBeEnabled();
    await panel.getByRole("button", { name: "Discard" }).click();
    await expect(panel.getByLabel("Title")).toHaveValue(title);

    await panel.getByLabel("Title").fill(`${title} renamed`);
    await panel.getByLabel("Expected revenue").fill("75");
    await page.keyboard.press("ControlOrMeta+s");
    await expect(page.locator(".toast").filter({ hasText: "Saved" })).toBeVisible();
    const row = leadRow(page, `${title} renamed`);
    await expect(row).toContainText("€75.00");

    const stored = (await api.list("root", "lead")).find((l) => l.title === `${title} renamed`);
    expect(stored?.expected_revenue_minor).toBe(7500);
  });

  test("leaving a form with unsaved edits asks first, and Keep editing keeps the draft", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const title = uid("Guarded lead");
    await api.create("root", "lead", { title });
    await signIn("root", "/crm/lead?view=list");
    await leadRow(page, title).getByRole("gridcell").nth(1).click();
    const panel = page.getByRole("complementary", { name: "Lead record" });
    await panel.getByLabel("Title").fill("Unsaved change");

    await page.keyboard.press("Escape");
    const confirm = page.getByRole("alertdialog").or(page.locator(".confirm"));
    await expect(confirm).toBeVisible();
    await page.getByRole("button", { name: "Keep editing" }).click();
    await expect(panel.getByLabel("Title")).toHaveValue("Unsaved change");

    await page.getByRole("button", { name: "Discard" }).click();
    await page.keyboard.press("Escape");
    await expect(panel).toHaveCount(0);
  });

  test("Back with unsaved edits asks once, and Discard changes shows the page before", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const title = uid("Lead left by Back");
    const lead = await api.create("root", "lead", { title });
    await signIn("root", "/crm/lead?view=list");
    await leadRow(page, title).getByRole("gridcell").nth(1).click();
    await expect(page).toHaveURL(new RegExp(`id=${lead.id}`));
    const panel = page.getByRole("complementary", { name: "Lead record" });
    await panel.getByLabel("Title").fill("Unsaved change");

    await page.goBack();
    const ask = page.getByRole("alertdialog");
    await expect(ask).toBeVisible();
    // Nothing moves before the answer.
    await expect(panel.getByLabel("Title")).toHaveValue("Unsaved change");
    await ask.getByRole("button", { name: "Discard changes" }).click();
    await expect(ask).toHaveCount(0);
    await expect(panel).toHaveCount(0);
    await expect(page).not.toHaveURL(/id=/);
    await expect(leadRow(page, title)).toBeVisible();
    expect((await api.run("root", "lead.get", { id: lead.id })).title).toBe(title);
  });

  for (const full of [false, true])
    test(`Back with unsaved edits leaves the history as it was (${full ? "full page" : "side panel"})`, async ({
      page,
      signIn,
      api,
      uid,
    }) => {
      const lead = await api.create("root", "lead", { title: uid("Lead in the history") });
      await signIn("root", "/product/product?view=list");
      const go = async (hash: string) => {
        await page.evaluate((to) => (location.hash = to), hash);
        await expect(page).toHaveURL((url) => url.hash === hash);
      };
      const list = "#/crm/lead?view=list";
      const record = `${list}&id=${lead.id}${full ? "&full=1" : ""}`;
      const title = page.locator("#f-lead-title");
      const ask = page.getByRole("alertdialog");
      const answer = async (name: string) => {
        await ask.getByRole("button", { name }).click();
        await expect(ask).toHaveCount(0);
      };
      await go(list);
      await go(record);
      await title.fill("Unsaved change");

      // Keep editing: still on the record, and the next Back asks about the list again.
      await page.goBack();
      await answer("Keep editing");
      await expect(page).toHaveURL((url) => url.hash === record);
      await expect(title).toHaveValue("Unsaved change");
      await page.goBack();
      // A record that can be saved from here is asked about with Save and continue beside it (U106).
      await answer("Discard changes");
      await expect(page).toHaveURL((url) => url.hash === list);
      await expect(title).toHaveCount(0);

      // The page before the list is next, not the record again; Forward finds the list and the record.
      await page.goBack();
      await expect(page).toHaveURL((url) => url.hash.startsWith("#/product/product"));
      await page.goForward();
      await expect(page).toHaveURL((url) => url.hash === list);
      await page.goForward();
      await expect(page).toHaveURL((url) => url.hash === record);
      await expect(ask).toHaveCount(0);
    });

  test("Escape while the record is being saved asks nothing: the form closes once it is saved", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const title = uid("Saved on the way");
    await signIn("root", "/crm/lead?view=list");
    await page.getByRole("button", { name: "New", exact: true }).click();
    const panel = page.getByRole("complementary", { name: "Lead record" });
    await panel.getByLabel("Title").fill(title);

    // The server has the lead before the page hears of it, as on a slow line or a busy machine.
    const answer = await holdAnswer(page, commandUrl("lead", "create"));
    await panel.getByRole("button", { name: "Create" }).click();
    await answer.atServer;
    expect((await api.list("root", "lead")).filter((l) => l.title === title)).toHaveLength(1);

    // The form is still the new one, and it is saving (the button that had the focus is off).
    await expect(panel.getByRole("button", { name: "Create" })).toBeDisabled();
    await page.keyboard.press("Escape");
    // "Leave and discard them?" would be a question about changes that are already stored.
    await expect(panel.getByRole("button", { name: "Create" })).toBeDisabled();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);

    answer.release();
    await expect(panel).toHaveCount(0);
    await expect(page.locator(".toast").filter({ hasText: "Lead created" })).toBeVisible();
    await expect(leadRow(page, title)).toBeVisible();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
    // Nothing is left over the page.
    await page.getByRole("button", { name: "New", exact: true }).click();
    await expect(panel.getByRole("heading", { name: "New lead" })).toBeVisible();
    await page.unrouteAll({ behavior: "wait" });
  });

  test("Escape closes the open record wherever the focus is", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const title = uid("Closed from outside");
    await api.create("root", "lead", { title });
    await signIn("root", "/crm/lead?view=list");
    await leadRow(page, title).getByRole("gridcell").nth(1).click();
    const panel = page.getByRole("complementary", { name: "Lead record" });
    await expect(panel.getByRole("heading", { name: title })).toBeVisible();

    await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
    expect(await page.evaluate(() => document.activeElement === document.body)).toBe(true);
    await page.keyboard.press("Escape");
    await expect(panel).toHaveCount(0);
  });

  test("an action button runs a command on the record", async ({ page, signIn, api, uid }) => {
    const title = uid("Won lead");
    const lead = await api.create("root", "lead", { title, stage: "new" });
    await signIn("root", `/crm/lead?view=list&id=${lead.id}`);
    const panel = page.getByRole("complementary", { name: "Lead record" });
    await panel.getByRole("button", { name: "Mark won" }).click();
    await expect(page.locator(".toast").filter({ hasText: "Marked as won" })).toBeVisible();
    await expect(leadRow(page, title)).toContainText("Won");
  });
});

test.describe("inline edit in the list", () => {
  test("with Edit in list, click a cell, type, Enter saves; Escape cancels; a bad value shows an inline error", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const title = uid("Inline lead");
    await api.create("root", "lead", {
      title,
      contact_name: "Original Name",
      expected_revenue_minor: 1000,
    });
    await signIn("root", "/crm/lead?view=list");
    // A click on a cell opens the record; "Edit in list" makes it edit the cell in place.
    await page.getByRole("button", { name: "Edit in list" }).click();
    const row = leadRow(page, title);
    const cell = (f: string) => row.locator(`td[data-f="${f}"]`);
    await expect(cell("contact_name")).toHaveText("Original Name");

    await cell("contact_name").click();
    const input = page.locator("td.editing input");
    await expect(input).toBeFocused();
    await input.fill("Edited Name");
    await page.keyboard.press("Enter");
    await expect(cell("contact_name")).toHaveText("Edited Name");

    await cell("contact_name").click();
    await page.locator("td.editing input").fill("Never saved");
    await page.keyboard.press("Escape");
    await expect(cell("contact_name")).toHaveText("Edited Name");

    await cell("expected_revenue_minor").click();
    await page.locator("td.editing input").fill("not money");
    await page.keyboard.press("Enter");
    await expect(page.locator(".ie-error")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.locator(".ie-error")).toHaveCount(0);

    // The stored value is what the list shows.
    const stored = (await api.list("root", "lead")).find((l) => l.title === title);
    expect(stored?.contact_name).toBe("Edited Name");
    expect(stored?.expected_revenue_minor).toBe(1000);
    // The choice is kept for the next visit; turn it off again.
    await page.getByRole("button", { name: "Done", exact: true }).click();
  });
});
