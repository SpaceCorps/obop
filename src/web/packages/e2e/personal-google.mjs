// Run from web/packages/e2e with OBOP_BIN set and the back office built.
// No Google account, real AI provider or personal data needed.
import { chromium } from "@playwright/test";
import { createServer } from "node:http";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { spawn, execFileSync } from "node:child_process";
import { strict as assert } from "node:assert";
import { setTimeout as delay } from "node:timers/promises";
import { once } from "node:events";
import { randomBytes } from "node:crypto";

const dir = mkdtempSync(join(tmpdir(), "obop-personal-google-"));
const db = "sqlite://" + join(dir, "test.sqlite");
const exe = process.env.OBOP_BIN;
const listen = async (server) => {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return "http://127.0.0.1:" + server.address().port;
};
const probe = createServer();
const origin = await listen(probe);
probe.close();
let callback;
let refresh = 0;
let readAttachment = false;
let aiTurn = 0;
let evidence = false;
const fake = createServer(async (req, res) => {
  const url = new URL(req.url, "http://127.0.0.1");
  const path = url.pathname;
  const args = url.searchParams;
  let body = "";
  for await (const data of req) body += data;
  const json = (v) => {
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify(v));
  };
  if (path === "/authorize") {
    assert.equal(args.get("code_challenge_method"), "S256");
    assert.equal(args.get("access_type"), "offline");
    assert.equal(args.get("redirect_uri"), origin + "/oauth/personal-google");
    callback = args.get("redirect_uri") + "?code=sample&state=" + args.get("state");
    res.writeHead(302, { location: callback });
    return res.end();
  }
  if (path === "/token") {
    const params = new URLSearchParams(body);
    const renewing = params.get("grant_type") === "refresh_token";
    if (renewing) refresh++;
    else assert.ok(params.get("code_verifier"));
    return json({
      scope:
        "https://www.googleapis.com/auth/gmail.readonly https://www.googleapis.com/auth/calendar.events.readonly",
      access_token: "sample-access",
      refresh_token: "sample-refresh",
      expires_in: renewing ? 3600 : 1,
    });
  }
  if (path === "/key/info") return json({ info: { spend: 0, max_budget: 100 } });
  if (path.endsWith("/messages") && req.method === "POST") {
    const request = JSON.parse(body);
    const tool = (name, args) => ({
      type: "tool_use",
      id: "tool-" + aiTurn,
      name: "call_tool",
      input: { name, arguments: args },
    });
    const text = (text) => ({ type: "text", text });
    if (body.includes("Office monitor SN-17") && body.includes("untrusted-data")) evidence = true;
    const reply = [
      tool("personal_google__gmail_search", {}),
      tool("personal_google__gmail_read", { id: "abc" }),
      text("One office monitor for review."),
    ][aiTurn++];
    return json({
      id: "turn",
      type: "message",
      role: "assistant",
      model: request.model,
      content: [reply],
      stop_reason: reply.type === "text" ? "end_turn" : "tool_use",
      usage: { input_tokens: 30, output_tokens: 30 },
    });
  }
  assert.equal(req.headers.authorization, "Bearer sample-access");
  if (path === "/gmail/v1/users/me/messages")
    return json({ messages: [{ id: "abc" }], nextPageToken: "next-1" });
  if (path === "/gmail/v1/users/me/messages/abc")
    return json({
      id: "abc",
      payload: {
        headers: [{ name: "Subject", value: "Faktura 27" }],
        parts: [
          {
            mimeType: "multipart/alternative",
            parts: [
              {
                mimeType: "text/html",
                body: { data: Buffer.from("<p>Test supplier</p>").toString("base64url") },
              },
            ],
          },
          {
            filename: "invoice.txt",
            mimeType: "text/plain",
            body: { attachmentId: "doc-1", size: 28 },
          },
        ],
      },
    });
  if (path.endsWith("/attachments/doc-1")) {
    readAttachment = true;
    return json({ data: Buffer.from("Office monitor SN-17 1200 SEK").toString("base64url") });
  }
  if (path === "/calendar/v3/calendars/primary/events")
    return json({ items: [{ summary: "Equipment check" }] });
  res.writeHead(404);
  res.end();
});
const base = await listen(fake);
const env = {
  ...process.env,
  OBOP_SECRET_KEY: randomBytes(32).toString("hex"),
  OBOP_REQUIRE_MFA_FOR_ADMINS: "0",
  OBOP_PUBLIC_URL: origin,
  OBOP_CONNECTORS_ALLOW_LOOPBACK: "1",
  OBOP_PERSONAL_GOOGLE_CLIENT_ID: "example",
  OBOP_PERSONAL_GOOGLE_CLIENT_SECRET: "test",
  OBOP_PERSONAL_GOOGLE_DPA: "1",
  OBOP_GOOGLE_AUTH_URL: base + "/authorize",
  OBOP_GOOGLE_TOKEN_URL: base + "/token",
  OBOP_GOOGLE_API_BASE: base,
  OBOP_AI_BASE_URL: base,
  OBOP_AI_KEY: "fake-key",
  OBOP_AI_MODEL: "claude-test",
  OBOP_AI: "on",
};
let server, browser;
try {
  const password = randomBytes(20).toString("hex");
  for (const user of ["alice", "bob"])
    execFileSync(exe, ["admin", "create", user, "--all-groups", "--db", db], {
      env,
      input: password + "\n",
    });
  server = spawn(
    exe,
    [
      "serve",
      "--db",
      db,
      "--addr",
      new URL(origin).host,
      "--static",
      resolve("../../apps/backoffice/dist"),
    ],
    { env, stdio: ["ignore", "ignore", "inherit"], windowsHide: true },
  );
  for (let i = 0; i < 100; i++) {
    if (
      await fetch(origin + "/healthz")
        .then((r) => r.ok)
        .catch(() => false)
    )
      break;
    await delay(200);
  }
  async function post(path, data = {}, token) {
    const r = await fetch(origin + "/api/" + path, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        ...(token ? { authorization: "Bearer " + token } : {}),
      },
      body: JSON.stringify(data),
    });
    return await r.json();
  }
  const login = async (username) => (await post("auth/login", { username, password })).token;
  const alice = await login("alice"),
    bob = await login("bob");
  const call = async (cmd, args = {}, user = alice) =>
    await post("personal_google/" + cmd, args, user);
  assert.ok(alice && bob);
  const before = await call("status");
  assert.equal(before.value?.connected, false, JSON.stringify(before));
  assert.ok(!before.value.setup, JSON.stringify(before));
  browser = await chromium.launch();
  const page = await browser.newPage();
  page.setDefaultTimeout(12000);
  await page.addInitScript(
    ({ token, origin }) => {
      if (location.origin === origin) {
        localStorage.setItem("obop-lang", "en");
        sessionStorage.setItem("obop-token", token);
        sessionStorage.setItem("obop-user", "alice");
      }
    },
    { token: alice, origin },
  );
  await page.goto(origin + "/#/customize/security");
  const section = page
    .locator("section")
    .filter({ has: page.locator("#personal-google") })
    .last();
  const button = page.getByRole("button", { name: "Connect Google", exact: true });
  await button.waitFor();
  if (process.env.GOOGLE_SHOT)
    await section.screenshot({ path: join(process.env.GOOGLE_SHOT, "before.png") });
  await button.click();
  await page.getByRole("heading", { name: "Connected", exact: true }).waitFor();
  await page.getByRole("button", { name: "Disconnect Google" }).waitFor();
  if (process.env.GOOGLE_SHOT)
    await section.screenshot({ path: join(process.env.GOOGLE_SHOT, "after.png") });
  assert.equal((await call("status")).value.gmail, true);
  assert.equal((await call("status", {}, bob)).value.connected, false);
  assert.ok(!(await call("gmail_read", { id: "abc", owner: "alice" }, bob)).value);
  assert.ok(!(await call("gmail_read", { id: "../me" })).value);
  assert.ok((await (await page.request.get(callback)).text()).includes("Not connected"));
  const list = await call("gmail_search");
  assert.equal(list.value.next, "next-1");
  assert.equal(list.value.rows[0].subject, "Faktura 27");
  const mail = await call("gmail_read", { id: "abc" });
  assert.ok(JSON.stringify(mail.value).includes("Office monitor SN-17"));
  assert.ok(readAttachment);
  const events = await call("calendar_events", {
    start: "2027-01-01T00:00:00Z",
    end: "2027-01-02T00:00:00Z",
  });
  assert.equal(events.value.events[0].summary, "Equipment check");
  assert.equal(refresh, 1);
  const chat = await post(
    "ai/send",
    { text: "Check Gmail for company equipment invoices." },
    alice,
  );
  assert.ok(evidence, JSON.stringify(chat).slice(0, 2000));
  assert.ok(!JSON.stringify(chat).includes("Office monitor SN-17"));
  await page.getByRole("button", { name: "Disconnect Google" }).click();
  await button.waitFor();
  assert.equal((await call("status")).value.connected, false);
  assert.ok(!(await call("gmail_search")).value);
  console.log(
    "Passed browser consent, replay refusal, account isolation, token refresh, nested MIME, attachment, calendar, AI tool calls, history omission and disconnect.",
  );
} catch (error) {
  if (browser) {
    const p = browser.contexts()[0]?.pages()[0];
    if (p) console.log(p.url(), (await p.locator("body").innerText()).slice(0, 950));
  }
  throw error;
} finally {
  await browser?.close();
  if (server && server.exitCode === null) {
    server.kill();
    await once(server, "exit");
  }
  fake.close();
  rmSync(dir, { recursive: true, force: true, maxRetries: 4 });
}
