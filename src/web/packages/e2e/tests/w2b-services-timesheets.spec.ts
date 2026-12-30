import { expect, test, type Api } from "../support/fixtures.ts";

// Timesheets (wave 2, services, plan 3.5): time entries open on a month grid with a weekly option. Typing hours into an
// empty cell creates an entry, changing them updates it, and "Submit week" submits the week's
// drafts, one `timesheets_entry.submit` each. Every step is a command, so the API sees it all.

async function setUp(api: Api, uid: (s: string) => string) {
  const root = await api.token("root");
  for (const id of ["projects", "timesheets"]) {
    const r = await api.post("/api/marketplace_listing/install", { id }, root);
    expect([200, 409]).toContain(r.status);
  }
  const project = await api.create("root", "projects_project", { name: uid("Grid project") });
  const task = await api.create("root", "projects_task", {
    title: uid("Grid task"),
    project_id: project.id,
  });
  return { root, task };
}

async function tearDown(api: Api, root: string) {
  await api.post("/api/module/uninstall", { id: "timesheets" }, root);
  await api.post("/api/module/uninstall", { id: "projects" }, root);
}

const mine = async (api: Api, task: string) =>
  (await api.list("root", "timesheets_entry")).filter((r) => r.task_id === task);

test("a week of time is typed into the grid and submitted for approval", async ({
  page,
  signIn,
  api,
  uid,
}) => {
  const { root, task } = await setUp(api, uid);
  try {
    await signIn("root", "/timesheets/timesheets_entry");
    await expect(page.getByRole("button", { name: "This month" })).toBeVisible();
    await page.getByRole("radio", { name: "Week", exact: true }).click();
    await expect(page.getByRole("button", { name: "This week" })).toBeVisible();
    // Other specs leave untimed entries on this Monday. Use a clean week so
    // this tests ordinary submission without the separate review warning.
    await page.getByRole("button", { name: "Next week" }).click();

    // A line for the task, then 1:30 on its first day.
    await page.getByPlaceholder(/Search task/).fill(task.title);
    await page.getByRole("option", { name: new RegExp(task.title) }).click();
    const cells = page.getByRole("textbox", { name: new RegExp(`^${task.title} on `) });
    await expect(cells).toHaveCount(7);
    await cells.first().fill("1:30");
    await cells.first().press("Enter");
    await expect.poll(async () => (await mine(api, task.id)).map((r) => r.minutes)).toEqual([90]);
    await expect(cells.first()).toHaveValue("1 h 30");

    // Changing the hours updates the same entry; the line total follows.
    await cells.first().fill("2.5h");
    await cells.first().press("Enter");
    await expect.poll(async () => (await mine(api, task.id)).map((r) => r.minutes)).toEqual([150]);
    await expect(page.getByRole("row", { name: new RegExp(task.title) })).toContainText("2 h 30");

    // A bare number is hours, as on a paper timesheet: 8 on the fourth day is a working day.
    await cells.nth(3).fill("8");
    await cells.nth(3).press("Enter");
    await expect
      .poll(async () => (await mine(api, task.id)).map((r) => r.minutes).sort((x, y) => x - y))
      .toEqual([150, 480]);
    await expect(cells.nth(3)).toHaveValue("8 h");

    // Escape puts the old value back and writes nothing, in an empty cell and in a filled one.
    await cells.nth(4).fill("4");
    await cells.nth(4).press("Escape");
    await cells.nth(3).fill("3");
    await cells.nth(3).press("Escape");
    await expect(cells.nth(4)).toHaveValue("");
    await expect(cells.nth(3)).toHaveValue("8 h");
    await page.waitForTimeout(500);
    expect((await mine(api, task.id)).map((r) => r.minutes).sort((x, y) => x - y)).toEqual([
      150, 480,
    ]);

    // Submit week: the draft is submitted and its cell is no longer typed over.
    await page.getByRole("button", { name: /^Submit week \(\d+\)$/ }).click();
    await expect
      .poll(async () => (await mine(api, task.id)).map((r) => r.state))
      .toEqual(["submitted", "submitted"]);
    await expect(
      page.getByRole("button", { name: new RegExp(`^${task.title} on .*: 2 h 30$`) }),
    ).toBeVisible();
    await expect(cells).toHaveCount(5);
  } finally {
    await tearDown(api, root);
  }
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });

  test("a day is picked from the strip and its hours typed in one large box", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const { root, task } = await setUp(api, uid);
    try {
      await signIn("root", "/timesheets/timesheets_entry");
      const days = page.getByRole("tab");
      await expect.poll(() => days.count()).toBeGreaterThanOrEqual(28);
      await page.getByPlaceholder(/Search task/).fill(task.title);
      await page.getByRole("option", { name: new RegExp(task.title) }).click();
      await days.nth(1).click();
      await expect(days.nth(1)).toHaveAttribute("aria-selected", "true");
      const box = page.getByRole("textbox", { name: new RegExp(`^${task.title} on `) });
      await expect(box).toHaveCount(1);
      const height = (await box.boundingBox())?.height ?? 0;
      expect(height).toBeGreaterThanOrEqual(44);
      await box.fill("45m");
      await box.press("Enter");
      await expect.poll(async () => (await mine(api, task.id)).map((r) => r.minutes)).toEqual([45]);
      // The day tab writes its total as a clock, short enough for a 320 px phone.
      await expect(days.nth(1)).toContainText("0:45");
      // The Mine / Everyone switch is a tap target too.
      await expect(page.locator(".tsgrid .switcher button")).toHaveCount(4);
      for (const b of await page.locator(".tsgrid .switcher button").all())
        expect((await b.boundingBox())?.height ?? 0).toBeGreaterThanOrEqual(44);
      const sideways = await page.evaluate(
        () => document.documentElement.scrollWidth - window.innerWidth,
      );
      expect(sideways).toBe(0);
    } finally {
      await tearDown(api, root);
    }
  });
});

test("a past month links to its drafts, checks overlaps and submits only that month", async ({
  page,
  signIn,
  api,
  uid,
}) => {
  const { root, task } = await setUp(api, uid);
  try {
    for (const [worked_on, start_minute] of [
      ["2024-02-29", 540],
      ["2024-02-29", 570],
      ["2024-03-01", 600],
    ] as const) {
      await api.create("root", "timesheets_entry", {
        task_id: task.id,
        worked_on,
        start_minute,
        minutes: 60,
      });
    }
    await signIn("root", "/timesheets/timesheets_entry");
    const bell = page.getByRole("button", { name: "Timesheets needing attention" });
    await bell.click();
    await page.getByText(/Submit time · February 2024/).click();
    await expect(page.locator(".tsgrid-dayhead-cell")).toHaveCount(29);
    await expect(page.locator("tfoot .tsgrid-total")).toHaveText("2 h");
    // When enabled the assistant prepares a question. Nothing goes to a model in this test.
    const ask = page.getByRole("button", { name: "Ask AI to review" });
    if (await ask.isVisible()) {
      await ask.click();
      await expect(page.locator(".ai-composer textarea")).toHaveValue(
        /2024-02-01 through 2024-02-29/,
      );
      await page.keyboard.press("Escape");
    }
    await page.getByText(/Check these entries/).click();
    await expect(page.getByText("Overlapping hours")).toHaveCount(2);
    await page.getByRole("button", { name: "Submit month (2)" }).click();
    await page.getByRole("button", { name: "Check entries" }).click();
    expect((await mine(api, task.id)).every((r) => r.state === "draft")).toBe(true);
    await page.getByRole("button", { name: "Submit month (2)" }).click();
    await page.getByRole("button", { name: "Submit anyway" }).click();
    await expect(page.getByText("2 entries submitted, waiting for approval")).toBeVisible();
    await expect
      .poll(async () =>
        (await mine(api, task.id)).filter((r) => r.state === "draft").map((r) => r.worked_on),
      )
      .toEqual(["2024-03-01"]);
    await expect(page.getByText("Review for approval (2)")).toBeVisible();
    await bell.click();
    await page.getByText(/Review for approval · February 2024/).click();
    await expect(page.getByRole("radio", { name: "Everyone" })).toHaveAttribute(
      "aria-checked",
      "true",
    );
    // Another session decides both entries. Opening the reminders must reconcile
    // against current state immediately, preserving the unrelated March draft.
    const pending = (await mine(api, task.id)).filter((r) => r.state === "submitted");
    expect(pending).toHaveLength(2);
    for (const entry of pending)
      await api.run("root", "timesheets_entry.approve", { id: entry.id });
    await bell.click();
    await expect(page.getByText(/Review for approval · February 2024/)).toHaveCount(0);
    await expect(page.getByText(/Submit time · March 2024/)).toBeVisible();
    await page.keyboard.press("Escape");
    await page.getByRole("button", { name: "Next month" }).click();
    await expect(page.locator(".tsgrid-dayhead-cell")).toHaveCount(31);
    await expect(page.locator("tfoot .tsgrid-total")).toHaveText("1 h");
    await page.getByRole("button", { name: "New", exact: true }).first().click();
    await expect(page.locator(".moneyin.hourly span")).toContainText("/h");
    await expect(page.locator(".tsgrid .calhead")).toHaveText("March 2024");
    await expect(page.locator(".datefield input").first()).toHaveValue("03/01/2024");
  } finally {
    await tearDown(api, root);
  }
});
