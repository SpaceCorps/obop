import { expect, test } from "../support/fixtures.ts";

// "Bill time" on a project (docs/ISSUES.md K62): the project names its customer and hourly rate
// (projects 0.6.0), and the button turns its approved, billable time of a period into a draft
// invoice through `time_billing.create_invoice`, first as a preview (the dry run).

test("a project's approved time becomes a draft invoice from the project (K62)", async ({
  page,
  signIn,
  api,
  uid,
}) => {
  const root = await api.token("root");
  const had = new Set(((await api.run("root", "module.list")) as any[]).map((m) => m.id));
  for (const id of ["projects", "timesheets"])
    if (!had.has(id)) await api.run("root", "marketplace_listing.install", { id });
  try {
    const customer = await api.create("root", "party", { name: uid("Werft") });
    const project = await api.create("root", "projects_project", {
      name: uid("Training"),
      customer_id: customer.id,
      hourly_rate: 9500,
    });
    const task = await api.create("root", "projects_task", {
      title: uid("Session"),
      project_id: project.id,
    });
    // An approved, billable entry in the month before today (the dialog's period).
    const now = new Date();
    const day = new Date(Date.UTC(now.getFullYear(), now.getMonth() - 1, 10))
      .toISOString()
      .slice(0, 10);
    const entry = await api.create("root", "timesheets_entry", {
      task_id: task.id,
      worker: "ann",
      worked_on: day,
      minutes: 90,
      billable: true,
    });
    await api.run("root", "timesheets_entry.submit", { id: entry.id });
    await api.run("root", "timesheets_entry.approve", { id: entry.id });

    await signIn("root", `/projects/projects_project?id=${project.id}`);
    await page.getByRole("button", { name: "Bill time" }).click();
    const dialog = page.getByRole("dialog", { name: "Bill time" });
    await expect(dialog.getByRole("combobox", { name: "Customer" })).toHaveValue(customer.name);
    await expect(dialog.getByLabel(/Hourly rate/)).toHaveValue("95.00");
    // The period is typed as every other date of the back office (the region's order, with its
    // calendar), not in the browser's own date box.
    await expect(dialog.locator('input[type="date"]')).toHaveCount(0);
    const from = dialog.getByRole("textbox", { name: "From" });
    await expect(from).not.toHaveValue(/^\d{4}-/);
    await expect(from).toHaveValue(/\d{2}.\d{2}.\d{4}/);
    await dialog.getByRole("button", { name: "Preview" }).click();
    await expect(dialog.locator(".prj-bill-preview li")).toContainText(`${task.title}: 1.50 h`);
    await expect(dialog.locator(".prj-bill-total")).toContainText("142.50");
    await dialog.getByRole("button", { name: "Create draft invoice" }).click();
    await expect(dialog).toBeHidden();
    const billed = (await api.run("root", "time_billing.get", { entry: entry.id })) as any;
    expect(billed.billed).toBe(true);
    const invoice = (await api.run("root", "invoice.get", { id: billed.invoice_id })) as any;
    expect(invoice.state).toBe("draft");
    expect(invoice.party_id).toBe(customer.id);
  } finally {
    for (const id of ["timesheets", "projects"])
      if (!had.has(id)) await api.post("/api/module/uninstall", { id }, root);
  }
});

test("a project without a customer or a rate has them asked in words, not by field id", async ({
  page,
  signIn,
  api,
  uid,
}) => {
  const root = await api.token("root");
  const had = new Set(((await api.run("root", "module.list")) as any[]).map((m) => m.id));
  for (const id of ["projects", "timesheets"])
    if (!had.has(id)) await api.run("root", "marketplace_listing.install", { id });
  try {
    // Made before the page opens: the picker lists the contacts it has loaded, and for a name it
    // does not know its first option is "Create", which selects only after a save.
    const customer = await api.create("root", "party", { name: uid("Werft") });
    const project = await api.create("root", "projects_project", { name: uid("Bare") });
    await signIn("root", `/projects/projects_project?id=${project.id}`);
    await page.getByRole("button", { name: "Bill time" }).click();
    const dialog = page.getByRole("dialog", { name: "Bill time" });
    await dialog.getByRole("button", { name: "Preview" }).click();
    await expect(dialog).toContainText("Choose the customer to bill");
    await dialog.getByRole("combobox", { name: "Customer" }).fill(customer.name);
    await page.getByRole("option", { name: customer.name }).first().click();
    await dialog.getByRole("button", { name: "Preview" }).click();
    await expect(dialog).toContainText("Enter the hourly rate as an amount, such as 95.00");
    await expect(dialog).not.toContainText("hourly_rate_minor");
  } finally {
    for (const id of ["timesheets", "projects"])
      if (!had.has(id)) await api.post("/api/module/uninstall", { id }, root);
  }
});

test("a refused bill links the time to approve and offers the period that has time (U225, U226)", async ({
  page,
  signIn,
  api,
  uid,
  allowHttpErrors,
}) => {
  allowHttpErrors(400);
  const root = await api.token("root");
  const had = new Set(((await api.run("root", "module.list")) as any[]).map((m) => m.id));
  for (const id of ["projects", "timesheets"])
    if (!had.has(id)) await api.run("root", "marketplace_listing.install", { id });
  try {
    const customer = await api.create("root", "party", { name: uid("Werft") });
    const now = new Date();
    const day = (monthsBack: number, d: number) =>
      new Date(Date.UTC(now.getFullYear(), now.getMonth() - monthsBack, d))
        .toISOString()
        .slice(0, 10);
    const entry = async (project: string, worked_on: string, note: string, to: string) => {
      const task = await api.create("root", "projects_task", {
        title: uid("Review"),
        project_id: project,
      });
      const e = await api.create("root", "timesheets_entry", {
        task_id: task.id,
        worker: "ann",
        worked_on,
        minutes: 90,
        billable: true,
        description: note,
      });
      if (to !== "draft") await api.run("root", "timesheets_entry.submit", { id: e.id });
      if (to === "approved") await api.run("root", "timesheets_entry.approve", { id: e.id });
    };
    const billable = (name: string) =>
      api.create("root", "projects_project", {
        name: uid(name),
        customer_id: customer.id,
        hourly_rate: 9500,
      });

    // Last month, the dialog's period: a draft and an entry that waits for approval.
    const open = await billable("Audit");
    const draft = uid("still a draft");
    const waiting = uid("waits");
    await entry(open.id, day(1, 10), draft, "draft");
    await entry(open.id, day(1, 11), waiting, "submitted");
    await signIn("root", `/projects/projects_project?id=${open.id}`);
    await page.getByRole("button", { name: "Bill time" }).click();
    const dialog = page.getByRole("dialog", { name: "Bill time" });
    await dialog.getByRole("button", { name: "Preview" }).click();
    await expect(dialog.getByRole("alert")).toHaveText(
      "1 billable time entry in this period is not submitted yet (ann). 1 more waits for approval. Have them submitted and approved, or take Billable off them.",
    );
    await expect(
      dialog.getByRole("link", { name: "Open the entries waiting for approval" }),
    ).toBeVisible();
    await dialog.getByRole("link", { name: "Open the drafts" }).click();
    await expect(dialog).toBeHidden();
    await expect(page).toHaveURL(/timesheets_entry\?view=list/);
    await expect(page.getByText(draft)).toBeVisible();
    await expect(page.getByText(waiting)).toHaveCount(0);

    // Nothing last month: the refusal offers the period that has time.
    const older = await billable("Older");
    await entry(older.id, day(3, 12), uid("older"), "approved");
    await entry(older.id, day(3, 14), uid("older too"), "approved");
    await page.goto(`/#/projects/projects_project?id=${older.id}`);
    await page.getByRole("button", { name: "Bill time" }).click();
    await dialog.getByRole("button", { name: "Preview" }).click();
    await expect(dialog.getByRole("alert")).toContainText("There is unbilled time from");
    await dialog.getByRole("button", { name: /^Use .+ to .+$/ }).click();
    await expect(dialog.locator(".prj-bill-total")).toContainText("2 entries");
    await expect(dialog.getByRole("alert")).toHaveCount(0);
  } finally {
    for (const id of ["timesheets", "projects"])
      if (!had.has(id)) await api.post("/api/module/uninstall", { id }, root);
  }
});

test.describe("on a touch screen", () => {
  test.use({ hasTouch: true });

  test("the choice of invoice lines is a 44 px target", async ({ page, signIn, api, uid }) => {
    const root = await api.token("root");
    const had = new Set(((await api.run("root", "module.list")) as any[]).map((m) => m.id));
    for (const id of ["projects", "timesheets"])
      if (!had.has(id)) await api.run("root", "marketplace_listing.install", { id });
    try {
      const project = await api.create("root", "projects_project", { name: uid("Touch") });
      await signIn("root", `/projects/projects_project?id=${project.id}`);
      expect(await page.evaluate(() => matchMedia("(pointer: coarse)").matches)).toBe(true);
      await page.getByRole("button", { name: "Bill time" }).click();
      const dialog = page.getByRole("dialog", { name: "Bill time" });
      for (const name of ["One per task", "One per time entry"]) {
        // The layout height, not the box drawn while the dialog's opening scale runs.
        const button = dialog.locator(".switcher button", { hasText: name });
        const height = await button.evaluate((b) => (b as HTMLElement).offsetHeight);
        expect(height, name).toBeGreaterThanOrEqual(44);
      }
    } finally {
      for (const id of ["timesheets", "projects"])
        if (!had.has(id)) await api.post("/api/module/uninstall", { id }, root);
    }
  });
});
