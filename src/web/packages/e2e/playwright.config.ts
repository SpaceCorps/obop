import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { defineConfig } from "@playwright/test";
import { fakeModelBinary, requireBuilt } from "./support/env.ts";
import { assignPorts } from "./support/ports.ts";

// The first process to load this file (the runner) picks a fresh temp directory and free ports and
// exports them; the workers it spawns inherit the variables, so everyone agrees on them. The ports
// are picked together (see support/ports.ts), so no two servers of the run can be given the same one.
requireBuilt();
process.env.OBOP_E2E_DIR ??= mkdtempSync(join(tmpdir(), "obop-e2e-"));
await assignPorts();
const app = `http://127.0.0.1:${process.env.OBOP_E2E_APP_PORT}`;
const platform = `http://127.0.0.1:${process.env.OBOP_E2E_PLATFORM_PORT}`;
const shop = `http://127.0.0.1:${process.env.OBOP_E2E_SHOP_PORT}`;
const market = `http://127.0.0.1:${process.env.OBOP_E2E_MARKET_PORT}`;
const ai = `http://127.0.0.1:${process.env.OBOP_E2E_AI_PORT}`;
const trial = `http://127.0.0.1:${process.env.OBOP_E2E_TRIAL_PORT}`;
const googlePlane = `http://127.0.0.1:${process.env.OBOP_E2E_GOOGLE_PORT}`;
const googleIdp = `http://127.0.0.1:${process.env.OBOP_E2E_GIDP_PORT}`;
const gsso = `http://127.0.0.1:${process.env.OBOP_E2E_GSSO_PORT}`;
const gssoIdp = `http://127.0.0.1:${process.env.OBOP_E2E_GSSOIDP_PORT}`;
const payPlane = `http://127.0.0.1:${process.env.OBOP_E2E_PAY_PORT}`;
const stripe = `http://127.0.0.1:${process.env.OBOP_E2E_STRIPE_PORT}`;
const plans = `http://127.0.0.1:${process.env.OBOP_E2E_PLANS_PORT}`;
const paid = `http://127.0.0.1:${process.env.OBOP_E2E_PAID_PORT}`;

// Browser: bundled Chromium in CI; locally the system Chrome, because Playwright's browsers are not
// downloaded. PW_CHROME_PATH points at a specific executable, PW_CHANNEL picks another channel.
const local = !process.env.CI;
const browser = process.env.PW_CHROME_PATH
  ? { launchOptions: { executablePath: process.env.PW_CHROME_PATH } }
  : process.env.PW_CHANNEL
    ? { channel: process.env.PW_CHANNEL }
    : local
      ? { channel: "chrome" }
      : {};

export default defineConfig({
  testDir: "./tests",
  outputDir: "./test-results",
  // One instance and one database back the whole run, so specs run one at a time; each spec
  // creates its own uniquely named data and restores any instance-wide setting it changes.
  fullyParallel: false,
  workers: 1,
  retries: 0,
  forbidOnly: !!process.env.CI,
  timeout: 30_000,
  expect: { timeout: 7_000 },
  reporter: process.env.CI
    ? [["list"], ["html", { open: "never", outputFolder: "playwright-report" }]]
    : [["list"]],
  use: {
    baseURL: app,
    viewport: { width: 1440, height: 900 },
    colorScheme: "light",
    locale: "en-US",
    timezoneId: "UTC",
    actionTimeout: 10_000,
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
    ...browser,
  },
  globalTeardown: "./support/global-teardown.ts",
  webServer: [
    {
      command: "node support/serve.ts app",
      url: `${app}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // A second instance reached as localhost: passkeys (WebAuthn) need a host name, and the
      // other instance's public URL is 127.0.0.1.
      command: "node support/serve.ts passkeys",
      url: `http://127.0.0.1:${process.env.OBOP_E2E_PASSKEY_PORT}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // A third instance whose default language is Swedish (OBOP_DEFAULT_LANGUAGE=sv), for the
      // sign-in screens that come before the instance settings can be read.
      command: "node support/serve.ts language",
      url: `http://127.0.0.1:${process.env.OBOP_E2E_LANGUAGE_PORT}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // An instance with a brand set (name, message and logo), for the OAuth pages: the logo,
      // the tab icon and the content security policy that has to allow them.
      command: "node support/serve.ts brand",
      url: `http://127.0.0.1:${process.env.OBOP_E2E_BRAND_PORT}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // A stand-in for Microsoft Entra (discovery, keys, a page to pick who signs in, the token
      // endpoint) and an instance that trusts it as its Microsoft authority (D91).
      command: "node support/serve.ts idp",
      url: `http://127.0.0.1:${process.env.OBOP_E2E_IDP_PORT}/health`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: "node support/serve.ts sso",
      url: `http://127.0.0.1:${process.env.OBOP_E2E_SSO_PORT}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // The same accounts as the Microsoft sign-in instance, with nothing set up: the spec of the
      // administrator's screen configures it through the page.
      command: "node support/serve.ts ssoadmin",
      url: `http://127.0.0.1:${process.env.OBOP_E2E_SSOADMIN_PORT}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    // An instance that is given a model, and the scripted model it asks (`fake_anthropic`, started by
    // the same launcher), for the AI assistant's panel (D110). Left out when the stand-in is not built,
    // so a run without it still works (the spec says why it was skipped); in CI a missing build fails
    // the launcher, which names the command to run.
    ...(fakeModelBinary() || process.env.CI
      ? [
          {
            command: "node support/serve.ts ai",
            url: `${ai}/`,
            reuseExistingServer: false,
            gracefulShutdown: { signal: "SIGTERM" as const, timeout: 5_000 },
            stdout: "pipe" as const,
            stderr: "pipe" as const,
            timeout: 60_000,
          },
        ]
      : []),
    {
      // A tiny marketplace the update specs fill with newer versions of their modules.
      command: "node support/serve.ts market",
      url: `${market}/index.json`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: "node support/serve.ts shop",
      url: `${shop}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 120_000,
    },
    {
      command: "node support/serve.ts platform",
      url: `${platform}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // The control plane with the free trial on and nothing to buy (tests/trial.spec.ts).
      command: "node support/serve.ts trial",
      url: `${trial}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // A stand-in for Google's sign-in endpoints (authorization, token, keys), and the control plane
      // that trusts it as its Google (tests/google.spec.ts).
      command: "node support/serve.ts gidp",
      url: `${googleIdp}/health`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: "node support/serve.ts google",
      url: `${googlePlane}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    // Sign in with Google on an instance, and its stand-in (tests/google-sso.spec.ts).
    {
      command: "node support/serve.ts gssoidp",
      url: `${gssoIdp}/health`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: "node support/serve.ts gsso",
      url: `${gsso}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // A stand-in for Stripe (payment pages, subscriptions, signed events), and the control plane
      // that sells plans through it (tests/pay.spec.ts, D114).
      command: "node support/serve.ts stripe",
      url: `${stripe}/health`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      command: "node support/serve.ts pay",
      url: `${payPlane}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // The control plane with the free trial beside plans that can be bought, and a stand-in for
      // Stripe of its own that the same launcher runs (tests/trial-plan.spec.ts, D115).
      command: "node support/serve.ts plans",
      url: `${plans}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
    {
      // The control plane that is paid through Stripe and has an llmproxy, with a stand-in for each
      // (tests/paid.spec.ts).
      command: "node support/serve.ts paid",
      url: `${paid}/`,
      reuseExistingServer: false,
      gracefulShutdown: { signal: "SIGTERM", timeout: 5_000 },
      stdout: "pipe",
      stderr: "pipe",
      timeout: 60_000,
    },
  ],
});
