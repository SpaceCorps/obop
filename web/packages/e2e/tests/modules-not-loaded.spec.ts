import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { join } from "node:path";
import type { Page } from "@playwright/test";
import { backofficeDist, probeBinary, secretKey } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

// D98 C3, item 2: an installed package that needs a module which is switched off is not loaded, and
// Customize > Modules names it under "Package health". The first test reads the shared instance,
// where nothing is missing, and changes nothing. The second runs an instance of its own with a
// customer's binary in miniature (`examples/customer_probe`, the module `probe` compiled in as
// optional): a package that needs `probe` is installed with the module on, and the server then runs
// with it off, and on again. Its database is in the run directory and goes with it.

const MODULES = "/customize/modules?tab=modules";
const HEALTHY =
  "Nothing is missing on the server that answered: every installed package is loaded there.";
const PASSWORD = "a long enough password 1";
const PACKAGE = `[module]
id = "pkg_needs"
version = "0.1.0"
name = "Needs the probe"
description = "A package of this test"
author = "Example"
summary = "A package of this test"
license = "MIT"
requires_core = "*"

[module.dependencies]
probe = "*"

[[model]]
name = "pkg_needs_note"
description = "A model of the package"
read_group = "pkg_needs.user"
write_group = "pkg_needs.user"

  [[model.field]]
  name = "title"
  description = "A title"
  class = "none"
`;

const health = (page: Page) => page.getByRole("region", { name: "Package health" });

async function noSidewaysScroll(page: Page) {
  const wide = await page.evaluate(
    () => document.documentElement.scrollWidth > document.documentElement.clientWidth,
  );
  expect(wide, "sideways scroll").toBe(false);
}

test("a healthy instance says that nothing is missing, and only an administrator may ask", async ({
  page,
  signIn,
  api,
}) => {
  expect(await api.run("root", "module.not_loaded")).toEqual({ not_loaded: [] });
  expect((await api.post("/api/module/not_loaded", {})).status).toBe(401);
  // A command the caller may not run looks like one that does not exist.
  expect((await api.post("/api/module/not_loaded", {}, await api.token("sam"))).status).toBe(404);
  await signIn("root", MODULES);
  await expect(health(page)).toContainText(HEALTHY);
  await expect(health(page).getByRole("listitem")).toHaveCount(0);
});

type Instance = { child: ChildProcess; log: () => string };

async function freePort(): Promise<number> {
  return new Promise((ok, fail) => {
    const s = createServer();
    s.once("error", fail);
    s.listen(0, "127.0.0.1", () => {
      const a = s.address();
      s.close(() => (a && typeof a === "object" ? ok(a.port) : fail(new Error("no port"))));
    });
  });
}

test.describe("a package that needs a switched-off module", () => {
  const bin = probeBinary();
  // CI builds the example before the suite; a run on a machine without it says why it was left out.
  test.skip(
    !bin && !process.env.CI,
    "build it first: cargo build -p obop --example customer_probe",
  );

  let running: Instance | undefined;

  const env = (optional: string, origin = ""): NodeJS.ProcessEnv => ({
    ...process.env,
    PROBE_OPTIONAL: "1",
    OBOP_OPTIONAL_MODULES: optional,
    OBOP_SECRET_KEY: secretKey,
    OBOP_REQUIRE_MFA_FOR_ADMINS: "0",
    OBOP_DEFAULT_LANGUAGE: "",
    OBOP_PUBLIC_URL: origin,
  });

  function run(args: string[], optional: string, input?: string) {
    const r = spawnSync(bin!, args, { input, encoding: "utf8", env: env(optional) });
    if (r.status !== 0)
      throw new Error(`customer_probe ${args.join(" ")} failed:\n${r.stdout}\n${r.stderr}`);
  }

  async function serve(db: string, port: number, optional: string): Promise<Instance> {
    const origin = `http://127.0.0.1:${port}`;
    const child = spawn(
      bin!,
      ["serve", "--addr", `127.0.0.1:${port}`, "--db", db, "--static", backofficeDist],
      { env: env(optional, origin), stdio: ["ignore", "ignore", "pipe"] },
    );
    let log = "";
    child.stderr!.on("data", (d: Buffer) => (log += d.toString()));
    const deadline = Date.now() + 60_000;
    for (;;) {
      if (child.exitCode !== null) throw new Error(`the server exited:\n${log}`);
      const up = await fetch(`${origin}/healthz`)
        .then((r) => r.ok)
        .catch(() => false);
      if (up) break;
      if (Date.now() > deadline) throw new Error(`the server did not start:\n${log}`);
      await new Promise((r) => setTimeout(r, 200));
    }
    return { child, log: () => log };
  }

  async function stop(i: Instance | undefined) {
    // A killed child has a signal and no exit code, and its "exit" event has passed.
    if (!i || i.child.exitCode !== null || i.child.signalCode !== null) return;
    const gone = new Promise((done) => i.child.once("exit", done));
    i.child.kill();
    await gone;
  }

  test.afterAll(async () => {
    await stop(running);
  });

  test("is named with the module on the Modules page, and not once the module is on again", async ({
    page,
    request,
  }, info) => {
    expect(bin && existsSync(bin), "the customer_probe example is built").toBeTruthy();
    const dir = join(process.env.OBOP_E2E_DIR!, "not-loaded");
    mkdirSync(dir, { recursive: true });
    const db = `sqlite://${join(dir, "probe.sqlite")}`;
    const file = join(dir, "pkg_needs.toml");
    writeFileSync(file, PACKAGE);
    run(
      ["admin", "create", "root", "--groups", "platform.admin", "--db", db],
      "probe",
      `${PASSWORD}\n`,
    );
    run(["modules", "install", file, "--db", db], "probe");

    const port = await freePort();
    const origin = `http://127.0.0.1:${port}`;
    running = await serve(db, port, "");
    expect(running.log()).toContain("could not load installed module pkg_needs");

    const login = await request.post(`${origin}/api/auth/login`, {
      data: { username: "root", password: PASSWORD },
    });
    expect(login.status()).toBe(200);
    const { token } = (await login.json()) as { token: string };
    // The open routes say what they always say.
    expect(await (await request.get(`${origin}/healthz`)).json()).toEqual({ status: "ok" });
    expect(await (await request.get(`${origin}/readyz`)).json()).toEqual({ status: "ready" });

    await page.addInitScript((t) => {
      sessionStorage.setItem("obop-token", t);
      sessionStorage.setItem("obop-user", "root");
    }, token);
    await page.goto(`${origin}/#${MODULES}`);
    const entry = health(page).getByRole("listitem");
    await expect(health(page)).toContainText("1 installed package is not loaded");
    await expect(entry).toHaveCount(1);
    await expect(entry).toContainText("Needs the probe");
    await expect(entry).toContainText("pkg_needs");
    await expect(entry).toContainText("it needs the module probe, which is compiled in and");
    await expect(health(page)).not.toContainText(HEALTHY);

    for (const width of [390, 1280]) {
      await page.setViewportSize({ width, height: width < 600 ? 844 : 900 });
      await expect(entry).toBeVisible();
      await noSidewaysScroll(page);
      await page.screenshot({ path: info.outputPath(`not-loaded-${width}.png`) });
    }

    // Switched on again: the package loads and the page says that nothing is missing.
    await stop(running);
    running = await serve(db, port, "probe");
    expect(running.log()).not.toContain("could not load installed module");
    await page.reload();
    await expect(health(page)).toContainText(HEALTHY);
    await expect(health(page).getByRole("listitem")).toHaveCount(0);
    for (const width of [1280, 390]) {
      await page.setViewportSize({ width, height: width < 600 ? 844 : 900 });
      await noSidewaysScroll(page);
      await page.screenshot({ path: info.outputPath(`healthy-${width}.png`) });
    }
    await stop(running);
  });
});
