import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { expect, test } from "../support/fixtures.ts";

// The Jobs page (D100, J3), end to end in a real browser against the real server. The instance runs
// with the roles http and jobs, so the job tables exist; the build has no job handler, so nothing is
// worked off and the rows the spec writes stay as written. The rows go straight into the SQLite file
// of the app instance, in the table layout of obop-jobs, under a queue name of the test's own.

const NOW = () => Date.now();

function database() {
  const db = new DatabaseSync(join(process.env.OBOP_E2E_DIR ?? "", "app.sqlite"));
  db.exec("PRAGMA busy_timeout = 15000");
  return db;
}

type Seed = { id: string; queue: string; kind: string; state: "queued" | "running" | "dead" };

function seed(rows: (Seed & { reason?: string })[]) {
  const db = database();
  const insert = db.prepare(
    `INSERT INTO obop_jobs_job (id, queue, kind, payload, state, run_at_ms, attempts, failures,
       max_attempts, backoff_base_ms, backoff_factor, backoff_max_ms, fence, lease_owner,
       lease_until_ms, last_error, dead_reason, created_ms, updated_ms, finished_ms)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, 5, 5000, 4, 7200000, ?, ?, ?, ?, ?, ?, ?, ?)`,
  );
  const t = NOW();
  for (const r of rows) {
    const dead = r.state === "dead";
    const running = r.state === "running";
    insert.run(
      r.id,
      r.queue,
      r.kind,
      JSON.stringify({ secret_cursor: 41 }),
      r.state,
      // A waiting job far in the future so that the scheduler's neighbours never see it as due.
      r.state === "queued" ? t + 3_600_000 : t,
      dead ? 5 : running ? 1 : 0,
      dead ? 5 : 0,
      running || dead ? 1 : 0,
      running ? "worker-e2e/w0" : "",
      running ? t + 3_600_000 : 0,
      dead ? (r.reason ?? "") : "",
      dead ? (r.reason ?? "") : "",
      t,
      t,
      dead ? t : 0,
    );
  }
  db.close();
}

function remove(queue: string) {
  const db = database();
  db.prepare("DELETE FROM obop_jobs_job WHERE queue = ?").run(queue);
  db.prepare("DELETE FROM obop_jobs_queue WHERE name = ?").run(queue);
  db.close();
}

test.describe("Jobs page", () => {
  test("shows the queues, pauses and resumes one, and revives a dead letter, all in the security log", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const queue = uid("e2e")
      .replace(/[^a-z0-9]/g, "-")
      .toLowerCase();
    const why = `the provider refused for good (${queue})`;
    seed([
      { id: `${queue}-w`, queue, kind: "pull", state: "queued" },
      { id: `${queue}-r`, queue, kind: "push", state: "running" },
      { id: `${queue}-d`, queue, kind: "sync", state: "dead", reason: why },
    ]);
    try {
      await signIn("root", "/jobs");
      await expect(page.getByRole("heading", { name: "Jobs", level: 1 })).toBeAttached();
      // The instance runs the jobs roles, and the page says in one line what that does (U041):
      // the stock build has no job handler, so it does not claim that jobs run.
      await expect(
        page.getByText(
          "Background work is set up, but no app on this server has jobs to run, so a job put in a queue waits.",
        ),
      ).toBeVisible();
      const row = page.locator(`tr[data-queue="${queue}"]`);
      await expect(row).toBeVisible();
      await expect(row.locator("td").first()).toHaveText("Active");
      // Waiting 1, Running 1, Done 0, Dead 1.
      await expect(row.locator("td.num")).toHaveText(["1", "1", "0", "1"]);

      // The job that runs now, and the dead letter with its reason.
      const running = page.locator(`tr[data-job="${queue}-r"]`);
      await expect(running).toContainText("push");
      await expect(running).toContainText("worker-e2e/w0");
      const dead = page.locator(`tr[data-job="${queue}-d"]`);
      await expect(dead).toContainText(why);

      // Pause the queue: a person pauses without anyone's approval.
      await row.getByRole("button", { name: "Pause" }).click();
      await expect(row.locator("td").first()).toContainText("Paused");
      await expect(row.getByRole("button", { name: "Resume" })).toBeVisible();
      const paused = await api.run("root", "queue.get", { id: queue });
      expect(paused.paused).toBe(true);
      expect(paused.paused_reason).toBe("Paused from the Jobs page");

      // Resume it.
      await row.getByRole("button", { name: "Resume" }).click();
      await expect(row.locator("td").first()).toHaveText("Active");
      expect((await api.run("root", "queue.get", { id: queue })).paused).toBe(false);

      // Run the failed job again: it leaves the table and waits.
      await dead.getByRole("button", { name: "Run again" }).click();
      await expect(dead).toHaveCount(0);
      await expect(row.locator("td.num")).toHaveText(["2", "1", "0", "0"]);
      expect((await api.run("root", "job.get", { id: `${queue}-d` })).state).toBe("queued");

      // Every change is in the security log, with who did it.
      const log = (await api.run("root", "security_event.list", { limit: 1000 })) as any[];
      const mine = log.filter((e) => e.user === queue || e.user === `${queue}-d`);
      expect(mine.map((e) => e.kind).sort()).toEqual([
        "job_revived",
        "queue_paused",
        "queue_resumed",
      ]);
      expect(mine.every((e) => e.actor === "root")).toBe(true);
    } finally {
      remove(queue);
    }
  });

  test("a schedule is paused and resumed, and a dead job revived, from the record", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const queue = uid("e2e")
      .replace(/[^a-z0-9]/g, "-")
      .toLowerCase();
    const name = `${queue}-s`;
    seed([{ id: `${queue}-d`, queue, kind: "sync", state: "dead", reason: "refused for good" }]);
    try {
      await api.create("root", "schedule", { name, queue, kind: "pull", timetable: "@every 1h" });
      const panel = page.getByRole("complementary", { name: /record$/ });
      // A step that needs a person's approval carries a shield whose words are part of the
      // button's name (Resume, Run again), so the name is matched from its start.
      const action = (label: string) =>
        panel.locator(".actionrow").getByRole("button", { name: new RegExp(`^${label}`) });
      const paused = async () => (await api.run("root", "schedule.get", { id: name })).paused;

      // Pause asks for the reason, then runs with the schedule's id.
      await signIn("root", `/jobs/schedule?view=list&id=${name}`);
      await action("Pause").click();
      const ask = page.getByRole("dialog", { name: "Pause" });
      await ask.getByRole("textbox").fill("Paused from the record");
      await ask.getByRole("button", { name: "Pause", exact: true }).click();
      await expect.poll(paused).toBe(true);
      await action("Resume").click();
      await expect.poll(paused).toBe(false);

      // Running a job again has no way back, so it asks first.
      await page.goto(`/#/jobs/job?view=list&id=${queue}-d`);
      await action("Run again").click();
      await page
        .getByRole("alertdialog", { name: "Run again" })
        .getByRole("button", { name: "Run again", exact: true })
        .click();
      await expect
        .poll(async () => (await api.run("root", "job.get", { id: `${queue}-d` })).state)
        .toBe("queued");
    } finally {
      await api.run("root", "schedule.delete", { id: name });
      remove(queue);
    }
  });

  test("the lists of queues, jobs and schedules are the generated pages, and a job opens with its payload", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const queue = uid("e2e")
      .replace(/[^a-z0-9]/g, "-")
      .toLowerCase();
    seed([{ id: `${queue}-w`, queue, kind: "pull", state: "queued" }]);
    try {
      await signIn("root", `/jobs/job?view=list&id=${queue}-w`);
      // The record opens in the side panel, read only, with its state and its queue in the list.
      await expect(page.getByText("Read only for you")).toBeVisible();
      await expect(page.getByText(queue).first()).toBeVisible();
      await expect(page.getByText("Set by the system")).toBeVisible();
      // The payload is the stored JSON, as text.
      const job = (await api.run("root", "job.get", { id: `${queue}-w` })) as any;
      expect(JSON.parse(job.payload)).toEqual({ secret_cursor: 41 });
      await page.goto("/#/jobs/schedule");
      await expect(page.getByRole("heading", { name: "Schedules" }).first()).toBeVisible();
      await page.goto("/#/jobs/queue");
      await expect(page.getByText(queue).first()).toBeVisible();
      // A queue is made by a job that names it: neither New nor Import (U031).
      await expect(page.getByRole("button", { name: "New", exact: true })).toHaveCount(0);
      await expect(page.getByRole("button", { name: /^Import/ })).toHaveCount(0);
    } finally {
      remove(queue);
    }
  });

  test("a person without the jobs group does not see the app and the server refuses the commands", async ({
    page,
    signIn,
    api,
    allowHttpErrors,
  }) => {
    allowHttpErrors(403);
    await signIn("sam");
    await page.getByRole("button", { name: "Open the app launcher" }).click();
    const launcher = page.getByRole("dialog", { name: "Apps" });
    await expect(launcher).toBeVisible();
    await expect(launcher.getByRole("link", { name: /^Jobs/ })).toHaveCount(0);
    const token = await api.token("sam");
    for (const id of ["queue/list", "job/list", "queue/pause", "job/revive"]) {
      const r = await api.post(`/api/${id}`, { id: "x" }, token);
      // The server answers "not found" to a person who may not see a command, so that it does not
      // say which commands exist; 403 is also a refusal. Either way nothing ran.
      expect([403, 404], id).toContain(r.status);
    }
  });

  test("fits a phone: no sideways scroll at 390 px", async ({ page, signIn, uid }) => {
    const queue = uid("e2e")
      .replace(/[^a-z0-9]/g, "-")
      .toLowerCase();
    seed([
      { id: `${queue}-r`, queue, kind: "push", state: "running" },
      {
        id: `${queue}-d`,
        queue,
        kind: "sync",
        state: "dead",
        reason: "a reason long enough to wrap on a phone ".repeat(4),
      },
    ]);
    try {
      await page.setViewportSize({ width: 390, height: 800 });
      await signIn("root", "/jobs");
      await expect(page.locator(`tr[data-queue="${queue}"]`)).toBeVisible();
      const overflow = await page.evaluate(
        () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
      );
      expect(overflow).toBeLessThanOrEqual(0);
    } finally {
      remove(queue);
    }
  });
});
