import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { once } from "node:events";
import { join } from "node:path";
import { chromium, expect, test } from "@playwright/test";
import {
  aiModel,
  aiModelUrl,
  aiUrl,
  backofficeDist,
  fakeModelBinary,
  obopBinary,
  secretKey,
  users,
} from "../support/env.ts";
import { Api } from "../support/fixtures.ts";
import { freePorts } from "../support/ports.ts";

test.skip(!fakeModelBinary() && !process.env.CI, "requires the scripted AI server");
test.use({ baseURL: aiUrl() });
const user = users.dana;
const answer = "Hello from the fake model.";

test("close the browser during a turn, reopen history and continue from the CLI", async ({
  request,
  page,
  channel,
  launchOptions,
}) => {
  test.setTimeout(60_000);
  const api = new Api(request);
  const question = "Please wait 6 seconds " + Date.now();
  const token = await api.token("dana");
  try {
    const browser = await chromium.launch({ ...launchOptions, channel });
    try {
      const first = await browser.newPage({ baseURL: aiUrl() });
      await first.addInitScript(
        ([t, u]) => {
          sessionStorage.setItem("obop-token", t!);
          sessionStorage.setItem("obop-user", u!);
        },
        [token, user.name],
      );
      await first.goto("/");
      await first.locator("button.ai-entry").click();
      const composer = first.getByRole("textbox", { name: "Message the assistant" });
      await composer.fill(question);
      await composer.press("Enter");
      await expect.poll(async () => (await api.run("dana", "ai.status")).running.length).toBe(1);
    } finally {
      await browser.close();
    }
    expect(browser.isConnected()).toBe(false);
    await expect
      .poll(async () => (await api.run("dana", "ai.status")).running.length, { timeout: 15000 })
      .toBe(0);
    await page.addInitScript(
      ([t, u]) => {
        sessionStorage.setItem("obop-token", t!);
        sessionStorage.setItem("obop-user", u!);
      },
      [token, user.name],
    );
    await page.goto("/");
    await page.locator("button.ai-entry").click();
    const dialog = page.getByRole("dialog", { name: "AI assistant" });
    await dialog.getByRole("button", { name: "Chat history" }).click();
    await dialog.locator(".ai-session", { hasText: question }).click();
    await expect(dialog.getByRole("log")).toContainText(answer);

    for (const access of ["read", "continue"]) {
      const env = {
        ...process.env,
        OBOP_CONFIG_DIR: join(process.env.OBOP_E2E_DIR!, "chat-" + access),
      };
      const cli = (args: string[], input?: string) => {
        const result = spawnSync(obopBinary(), args, {
          env,
          input,
          encoding: "utf8",
          windowsHide: true,
          timeout: 15000,
        });
        expect(result.status, result.stderr).toBe(0);
        return result.stdout;
      };
      cli(
        ["login", "--url", aiUrl(), "--user", user.name, "--chat-access", access],
        user.password + "\n",
      );
      const call = (...args: string[]) => JSON.parse(cli(["remote", "call", ...args])).value;
      const rows = call("ai_session", "search", "q=" + question).rows;
      expect(rows).toHaveLength(1);
      const session = "session=" + rows[0].id;
      const messages = () =>
        call("ai_message", "list", session).map((m: { content: string }) => m.content);
      expect(messages()).toEqual([question, answer]);
      const commands = cli(["remote", "commands"])
        .trim()
        .split("\n")
        .map((line) => line.split(" ")[0]);
      expect(commands).toHaveLength(access === "continue" ? 7 : 6);
      expect(commands.includes("ai.send")).toBe(access === "continue");
      if (access === "continue") {
        expect(call("ai", "send", session, "text=Another question").display).toBe(answer);
        expect(messages()).toEqual([question, answer, "[Agent] Another question", answer]);
      }
      const grants = await api.get("/api/auth/agent-tokens", token);
      const grant = grants.json.tokens.find(
        (t: { label: string }) => t.label === "obop-cli chat " + access,
      );
      expect(grant.scopes).toEqual(
        access === "read" ? ["chat:read"] : ["chat:continue", "chat:read"],
      );
      expect(
        (await api.post("/api/auth/agent-tokens/" + grant.id + "/revoke", {}, token)).status,
      ).toBe(200);
      const revoked = spawnSync(obopBinary(), ["remote", "call", "ai_message", "list", session], {
        env,
        encoding: "utf8",
        windowsHide: true,
        timeout: 15000,
      });
      expect(revoked.status).toBeGreaterThan(0);
      expect(revoked.stderr).toContain("401");
      cli(["logout"]);
    }
    await page.reload();
    await page.locator("button.ai-entry").click();
    await dialog.getByRole("button", { name: "Chat history" }).click();
    await dialog.locator(".ai-session", { hasText: question }).click();
    await expect(dialog.getByRole("log")).toContainText("[Agent] Another question");
  } finally {
    // The panel privacy test starts with an empty history for Dana.
    const { rows } = await api.run("dana", "ai_session.search", { q: question });
    for (const row of rows) {
      if (row.title === question) await api.run("dana", "ai_session.delete", { id: row.id });
    }
  }
});

test("killing the server mid-turn retains the transcript without replaying the interrupted turn", async ({
  playwright,
}) => {
  test.setTimeout(60_000);
  const [port] = await freePorts(1);
  const addr = "127.0.0.1:" + port;
  const baseURL = "http://" + addr;
  const db = "sqlite://" + join(process.env.OBOP_E2E_DIR!, "chat-restart.sqlite");
  const env = {
    ...process.env,
    OBOP_PUBLIC_URL: baseURL,
    OBOP_SECRET_KEY: secretKey,
    OBOP_CONNECTORS_ALLOW_LOOPBACK: "1",
    OBOP_AI: "",
    OBOP_AI_PLAN: "",
    OBOP_AI_BASE_URL: aiModelUrl(),
    OBOP_AI_KEY: aiModel.key,
    OBOP_AI_MODEL: aiModel.name,
  };
  const created = spawnSync(
    obopBinary(),
    ["admin", "create", user.name, "--groups", user.groups, "--db", db],
    { env, input: user.password + "\n", encoding: "utf8", windowsHide: true },
  );
  expect(created.status, created.stderr).toBe(0);
  let server: ChildProcess | undefined;
  const start = async () => {
    server = spawn(
      obopBinary(),
      ["serve", "--addr", addr, "--db", db, "--static", backofficeDist],
      { env, stdio: "inherit", windowsHide: true },
    );
    await expect
      .poll(
        async () =>
          fetch(baseURL).then(
            (r) => r.ok,
            () => false,
          ),
        { timeout: 15000 },
      )
      .toBe(true);
  };
  const stop = async () => {
    if (!server || server.exitCode !== null || server.signalCode !== null) return;
    const done = once(server, "exit");
    server.kill("SIGKILL");
    await done;
  };
  const client = await playwright.request.newContext({ baseURL });
  try {
    await start();
    const api = new Api(client);
    const run = (command: string, body: object = {}) => api.run("dana", command, body);
    const { session } = await run("ai.send", { text: "Before restart" });
    const messages = async () =>
      (await run("ai_message.list", { session })).map((m: { content: string }) => m.content);
    const text = "Please wait 10 seconds";
    const pending = run("ai.send", { session, text }).then(
      () => "answered",
      () => "disconnected",
    );
    await expect.poll(messages).toEqual(["Before restart", answer, text]);
    expect((await run("ai.status")).running).toContain(session);
    await stop();
    expect(await pending).toBe("disconnected");
    await start();
    expect(await messages()).toEqual(["Before restart", answer, text]);
    expect((await run("ai.send", { text: "A different chat" })).display).toBe(answer);
    expect((await run("ai.send", { session, text: "Retry" })).status).toBe("busy");
    expect(await messages()).toEqual(["Before restart", answer, text]);
  } finally {
    await stop();
    await client.dispose();
  }
});
