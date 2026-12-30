// Launched by Playwright's `webServer`: `node support/serve.ts app|platform|trial|...`.
// Playwright starts web servers before globalSetup, so the accounts have to be created here, by the
// same process that then starts the server, to be sure they exist before the first request.
// Builds nothing; the binary and the static directories must exist already.
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { join } from "node:path";
import { startGoogle } from "./google.ts";
import { startIdp } from "./idp.ts";
import { startLlmProxy } from "./llmproxy.ts";
import { startPaidStripe } from "./paid-stripe.ts";
import { WRONG_BUSINESS_PRICE, startStripe } from "./stripe.ts";
import {
  aiModel,
  aiModelUrl,
  backofficeAdminDist,
  brand,
  backofficeDist,
  fakeModelBinary,
  google,
  googleIdpUrl,
  gssoIdpUrl,
  gssoUrl,
  googleUrl,
  llmProxy,
  llmProxyUrl,
  nextMinor,
  nextPatch,
  obopBinary,
  paidUrl,
  payUrl,
  plansStripeUrl,
  plansUrl,
  secretKey,
  shopOwner,
  sso,
  siteDir,
  paidStripe,
  paidStripeUrl,
  stripe,
  stripeUrl,
  updateToken,
  users,
} from "./env.ts";
import { register } from "./shutdown.ts";

const [kind] = process.argv.slice(2);
const dir = process.env.OBOP_E2E_DIR;
if (!dir) throw new Error("OBOP_E2E_DIR is not set; start the suite with `playwright test`");
mkdirSync(dir, { recursive: true });
const bin = obopBinary();

// The marketplace the update specs fill (D63): `index.json` and `packages/<id>.toml` in a directory
// the specs write to, served as the app's OBOP_MARKETPLACE_URL.
if (kind === "market") {
  const root = join(dir, "market");
  mkdirSync(join(root, "packages"), { recursive: true });
  writeFileSync(join(root, "index.json"), "[]");
  const server = createServer((req, res) => {
    const path = (req.url ?? "/").split("?")[0] ?? "/";
    const file =
      path === "/index.json"
        ? join(root, "index.json")
        : /^\/packages\/[a-z0-9_]+\.toml$/.test(path)
          ? join(root, path)
          : "";
    if (!file || !existsSync(file)) {
      res.statusCode = 404;
      res.end("not found");
      return;
    }
    res.setHeader("content-type", path.endsWith(".json") ? "application/json" : "text/plain");
    res.end(readFileSync(file));
  });
  server.listen(Number(process.env.OBOP_E2E_MARKET_PORT), "127.0.0.1");
  const stop = () => {
    server.close();
    server.closeAllConnections();
  };
  const stopped = register(dir, kind, stop);
  server.on("close", () => {
    stopped();
    process.exit(0);
  });
  for (const sig of ["SIGTERM", "SIGINT"] as const) process.on(sig, stop);
  await new Promise(() => {});
}

// A stand-in for Microsoft Entra on loopback for the Microsoft sign-in specs (D91).
if (kind === "idp") {
  const server = startIdp(Number(process.env.OBOP_E2E_IDP_PORT));
  const stop = () => {
    server.close();
    server.closeAllConnections();
  };
  const stopped = register(dir, kind, stop);
  server.on("close", () => {
    stopped();
    process.exit(0);
  });
  for (const sig of ["SIGTERM", "SIGINT"] as const) process.on(sig, stop);
  await new Promise(() => {});
}

// A stand-in for Google on loopback for the "Continue with Google" specs of the control plane. It
// holds the one redirect address the control plane registered, and refuses any other.
if (kind === "gidp") {
  const server = startGoogle(
    Number(process.env.OBOP_E2E_GIDP_PORT),
    `${googleUrl()}/api/platform/google/callback`,
  );
  const stop = () => {
    server.close();
    server.closeAllConnections();
  };
  const stopped = register(dir, kind, stop);
  server.on("close", () => {
    stopped();
    process.exit(0);
  });
  for (const sig of ["SIGTERM", "SIGINT"] as const) process.on(sig, stop);
  await new Promise(() => {});
}

// The stand-in for Google of the instance of tests/google-sso.spec.ts (D125).
if (kind === "gssoidp") {
  const server = startGoogle(
    Number(process.env.OBOP_E2E_GSSOIDP_PORT),
    `${gssoUrl()}/api/auth/oidc/callback`,
  );
  const stop = () => {
    server.close();
    server.closeAllConnections();
  };
  const stopped = register(dir, kind, stop);
  server.on("close", () => {
    stopped();
    process.exit(0);
  });
  for (const sig of ["SIGTERM", "SIGINT"] as const) process.on(sig, stop);
  await new Promise(() => {});
}

// A stand-in for Stripe on loopback for the payment specs of the control plane (D114). It sends its
// signed events to the control plane that sells plans.
if (kind === "stripe") {
  const server = startStripe(
    Number(process.env.OBOP_E2E_STRIPE_PORT),
    `${payUrl()}/api/platform/stripe/webhook`,
    WRONG_BUSINESS_PRICE,
  );
  const stop = () => {
    server.close();
    server.closeAllConnections();
  };
  const stopped = register(dir, kind, stop);
  server.on("close", () => {
    stopped();
    process.exit(0);
  });
  for (const sig of ["SIGTERM", "SIGINT"] as const) process.on(sig, stop);
  await new Promise(() => {});
}

function run(args: string[], input?: string, env?: Record<string, string>) {
  const r = spawnSync(bin, args, { input, encoding: "utf8", env: { ...process.env, ...env } });
  if (r.status !== 0) throw new Error(`obop ${args.join(" ")} failed:\n${r.stdout}\n${r.stderr}`);
}

// The scripted model behind the AI assistant (D110), started for the `ai` instance only, before the
// server that asks it, and stopped with it.
let model: ChildProcess | undefined;
async function startModel(port: string | undefined): Promise<ChildProcess> {
  const bin = fakeModelBinary();
  if (!bin)
    throw new Error(
      "the stand-in for the AI model is not built; run `cargo build -p obop-agent --example fake_anthropic` (or set OBOP_E2E_FAKE_AI_BIN)",
    );
  const child = spawn(bin, [String(port)], { stdio: "inherit" });
  const died = new Promise<never>((_, fail) => {
    child.once("error", fail);
    child.once("exit", (code) => fail(new Error(`the AI model stand-in exited with ${code}`)));
  });
  // Any answer means it listens: the stand-in greets whatever it is asked.
  const up = (async () => {
    for (;;) {
      if (
        await fetch(`${aiModelUrl()}/`).then(
          (r) => r.ok,
          () => false,
        )
      )
        return;
      await new Promise((r) => setTimeout(r, 100));
    }
  })();
  await Promise.race([up, died]);
  // Past the start-up, a death is no longer this function's to report: the instance's tests say so.
  died.catch(() => {});
  return child;
}

// The stand-in for Stripe that runs beside the `plans` control plane and is stopped with it.

let args: string[];
const extraEnv: Record<string, string> = {};
// Stand-ins that live and die with the server that asks them.
const standIns: Server[] = [];
if (kind === "app" || kind === "passkeys" || kind === "language" || kind === "brand") {
  const db = `sqlite://${join(dir, `${kind}.sqlite`)}`;
  // The language and brand instances need an administrator and a restricted person, nobody else.
  const accounts =
    kind === "language" || kind === "brand" ? [users.root, users.sam] : Object.values(users);
  for (const u of accounts)
    run(["admin", "create", u.name, "--groups", u.groups, "--db", db], `${u.password}\n`);
  const port = {
    app: process.env.OBOP_E2E_APP_PORT,
    passkeys: process.env.OBOP_E2E_PASSKEY_PORT,
    language: process.env.OBOP_E2E_LANGUAGE_PORT,
    brand: process.env.OBOP_E2E_BRAND_PORT,
  }[kind];
  args = ["serve", "--addr", `127.0.0.1:${port}`, "--db", db, "--static", backofficeDist];
  if (kind === "passkeys") {
    // Reached as http://localhost:<port> by the browser; the instance says so.
    extraEnv.OBOP_PUBLIC_URL = `http://localhost:${process.env.OBOP_E2E_PASSKEY_PORT}`;
  } else if (kind === "language") {
    extraEnv.OBOP_PUBLIC_URL = `http://127.0.0.1:${process.env.OBOP_E2E_LANGUAGE_PORT}`;
  } else if (kind === "brand") {
    // The instance brand (docs/spec/branding.md): the name, a message and the logo are set at the
    // terminal, as an operator sets them before anyone signs in, and the OAuth pages show them.
    extraEnv.OBOP_PUBLIC_URL = `http://127.0.0.1:${process.env.OBOP_E2E_BRAND_PORT}`;
    const logo = join(dir, "brand-logo.svg");
    writeFileSync(logo, brand.artwork);
    run([
      "admin",
      "brand",
      "configure",
      "--name",
      brand.name,
      "--message",
      `en=${brand.message}`,
      "--logo-file",
      logo,
      "--db",
      db,
    ]);
  } else {
    // Updating the instance (D63): it holds the update token of an instance the control plane
    // knows, a directory for the backup before an update, and a marketplace the specs fill.
    extraEnv.OBOP_UPDATE_URL = `http://127.0.0.1:${process.env.OBOP_E2E_PLATFORM_PORT}`;
    extraEnv.OBOP_UPDATE_TOKEN = updateToken;
    extraEnv.OBOP_BACKUP_DIR = join(dir, "backups");
    extraEnv.OBOP_MARKETPLACE_URL = `http://127.0.0.1:${process.env.OBOP_E2E_MARKET_PORT}`;
    // The job runner (D100, J3): the scheduler and the workers run in this instance, so the job
    // tables exist and the Jobs page has a store to read. The build has no job handler, so nothing
    // is worked off; the Jobs spec writes the rows it wants to see straight into the SQLite file.
    extraEnv.OBOP_ROLES = "http,jobs";
  }
} else if (kind === "sso") {
  // The Microsoft sign-in instance (D91): this server trusts the stand-in on loopback as its
  // Microsoft authority, has the tenant and the app registration configured, and the people of the
  // spec bound to their object ids. The break-glass administrators enrol an authenticator app in the
  // spec (the CLI cannot), and the spec makes an account sign in with Microsoft only.
  const db = `sqlite://${join(dir, "sso.sqlite")}`;
  const authority = `http://127.0.0.1:${process.env.OBOP_E2E_IDP_PORT}`;
  const env = {
    OBOP_SECRET_KEY: secretKey,
    OBOP_OIDC_TEST_AUTHORITY: authority,
    OBOP_CONNECTORS_ALLOW_LOOPBACK: "1",
  };
  for (const u of Object.values(sso.users))
    run(["admin", "create", u.name, "--groups", u.groups, "--db", db], `${u.password}\n`);
  run(
    [
      "admin",
      "sso",
      "configure",
      "--tenant",
      sso.tenant,
      "--client-id",
      sso.clientId,
      "--secret-stdin",
      "--db",
      db,
    ],
    `${sso.clientSecret}\n`,
    env,
  );
  for (const who of ["bea", "ada", "bob"] as const)
    run(["admin", "sso", "bind", who, sso.identities[who].oid, "--db", db], undefined, env);
  args = [
    "serve",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_SSO_PORT}`,
    "--db",
    db,
    "--static",
    backofficeDist,
  ];
  extraEnv.OBOP_PUBLIC_URL = `http://127.0.0.1:${process.env.OBOP_E2E_SSO_PORT}`;
  extraEnv.OBOP_OIDC_TEST_AUTHORITY = authority;
} else if (kind === "ssoadmin") {
  // The administrator's screen for Microsoft sign-in (tests/sso-admin.spec.ts): the accounts of the
  // sso instance and the same stand-in for Microsoft as its authority, but nothing configured and
  // nobody bound: the spec does all of that through the page.
  const db = `sqlite://${join(dir, "ssoadmin.sqlite")}`;
  for (const u of Object.values(sso.users))
    run(
      ["admin", "create", u.name, "--groups", u.groups, "--db", db],
      `${u.password}
`,
    );
  args = [
    "serve",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_SSOADMIN_PORT}`,
    "--db",
    db,
    "--static",
    backofficeDist,
  ];
  extraEnv.OBOP_PUBLIC_URL = `http://127.0.0.1:${process.env.OBOP_E2E_SSOADMIN_PORT}`;
  extraEnv.OBOP_OIDC_TEST_AUTHORITY = `http://127.0.0.1:${process.env.OBOP_E2E_IDP_PORT}`;
} else if (kind === "gsso") {
  // Sign in with Google on an instance (tests/google-sso.spec.ts, D125): an administrator and a
  // person, nothing set up, and the stand-in for Google as its Google.
  const db = `sqlite://${join(dir, "gsso.sqlite")}`;
  for (const u of [sso.users.root1, sso.users.bea])
    run(["admin", "create", u.name, "--groups", u.groups, "--db", db], `${u.password}\n`);
  args = [
    "serve",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_GSSO_PORT}`,
    "--db",
    db,
    "--static",
    backofficeDist,
  ];
  extraEnv.OBOP_PUBLIC_URL = gssoUrl();
  extraEnv.OBOP_GOOGLE_TEST_BASE = gssoIdpUrl();
} else if (kind === "ai") {
  // The AI assistant (tests/ai-panel.spec.ts, D110): an instance that is given a model, the scripted
  // `fake_anthropic` on loopback (plain http to loopback is allowed by OBOP_CONNECTORS_ALLOW_LOOPBACK,
  // set below for every instance). An administrator, a restricted person who sells, and a second
  // person, nobody else; the other instances have no model.
  const db = `sqlite://${join(dir, "ai.sqlite")}`;
  for (const u of [users.root, users.sam, users.dana])
    run(["admin", "create", u.name, "--groups", u.groups, "--db", db], `${u.password}\n`);
  model = await startModel(process.env.OBOP_E2E_AIMODEL_PORT);
  args = [
    "serve",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_AI_PORT}`,
    "--db",
    db,
    "--static",
    backofficeDist,
  ];
  extraEnv.OBOP_PUBLIC_URL = `http://127.0.0.1:${process.env.OBOP_E2E_AI_PORT}`;
  extraEnv.OBOP_AI_BASE_URL = aiModelUrl();
  extraEnv.OBOP_AI_KEY = aiModel.key;
  extraEnv.OBOP_AI_MODEL = aiModel.name;
  // Two more to choose from, so that the panel offers a choice; the stand-in answers to any name.
  extraEnv.OBOP_AI_MODELS = "claude-haiku-5-5,claude-opus-5-6";
} else if (kind === "shop") {
  // A web shop: public site at /, back office at /admin/, the two shop packages, demo content
  // with generated pictures, and the demo payment provider (no money moves, no card is asked).
  const db = `sqlite://${join(dir, "shop.sqlite")}`;
  run(["modules", "install-from", "website", "--db", db]);
  run(["modules", "install-from", "ecommerce", "--db", db]);
  run(["site", "seed", "--db", db]);
  run(["site", "set", "payment_methods", "fake,manual", "--db", db]);
  run([
    "site",
    "set",
    "payment_instructions",
    "Pay by bank transfer to the shop account.",
    "--db",
    db,
  ]);
  run(
    ["admin", "create", shopOwner.name, "--groups", shopOwner.groups, "--db", db],
    `${shopOwner.password}\n`,
  );
  args = [
    "serve",
    "--public-site",
    "--admin-prefix",
    "/admin",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_SHOP_PORT}`,
    "--db",
    db,
    "--static",
    backofficeAdminDist,
  ];
} else if (kind === "platform") {
  const db = `sqlite://${join(dir, "platform.sqlite")}`;
  // Two published releases, a patch that fits every installed module and a minor that does not
  // (the modules declare the current series), and the app instance registered with its token
  // (D63). The fake provisioner takes a moment to "redeploy" so the progress can be seen.
  for (const [version, notes] of [
    [nextPatch, "Bug fixes and small improvements."],
    [
      nextMinor,
      "A new minor version. Modules written for the earlier series must be updated first.",
    ],
  ] as const)
    run([
      "platform",
      "release",
      "publish",
      "--version",
      version,
      "--image",
      `ghcr.io/spacecorps/obop:${version}`,
      "--notes",
      notes,
      "--db",
      db,
    ]);
  run(
    [
      "platform",
      "register-instance",
      "e2e-app",
      "--url",
      `http://127.0.0.1:${process.env.OBOP_E2E_APP_PORT}`,
      "--external-id",
      "fake-e2e-app",
      "--image",
      "ghcr.io/spacecorps/obop:current",
      "--token-stdin",
      "--db",
      db,
    ],
    `${updateToken}\n`,
  );
  extraEnv.OBOP_FAKE_UPGRADE_DELAY_MS = "2500";
  // The tests sign many accounts up from this one machine; the limit of five an hour for each
  // address would refuse the sixth (docs/DEPLOY.md, "Sign-ups").
  extraEnv.OBOP_PLATFORM_SIGNUPS_PER_HOUR = "1000";
  extraEnv.OBOP_CONTROL_URL = `http://127.0.0.1:${process.env.OBOP_E2E_PLATFORM_PORT}`;
  args = [
    "platform",
    "serve",
    "--provisioner",
    "fake",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_PLATFORM_PORT}`,
    "--db",
    db,
    "--static",
    siteDir,
  ];
} else if (kind === "trial") {
  // The free trial (tests/trial.spec.ts, OR-53): a control plane with no Stripe, a trial of 14 days
  // of which two may exist at once, a fake provisioner, and no forum or status page.
  const db = `sqlite://${join(dir, "trial.sqlite")}`;
  extraEnv.OBOP_PLATFORM_SIGNUPS_PER_HOUR = "1000";
  extraEnv.OBOP_CONTROL_URL = `http://127.0.0.1:${process.env.OBOP_E2E_TRIAL_PORT}`;
  extraEnv.OBOP_TRIAL_DAYS = "14";
  extraEnv.OBOP_TRIAL_MAX_INSTANCES = "2";
  extraEnv.OBOP_COMMUNITY = "0";
  args = [
    "platform",
    "serve",
    "--provisioner",
    "fake",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_TRIAL_PORT}`,
    "--db",
    db,
    "--static",
    siteDir,
  ];
} else if (kind === "google") {
  // "Continue with Google" (tests/google.spec.ts): a control plane as `trial` has it, which also has
  // an OAuth client for the stand-in for Google (`gidp`) and reaches it at its loopback address.
  // Its public address is its own, so the redirect address it registers is the one the stand-in holds.
  const db = `sqlite://${join(dir, "google.sqlite")}`;
  extraEnv.OBOP_PLATFORM_SIGNUPS_PER_HOUR = "1000";
  extraEnv.OBOP_CONTROL_URL = googleUrl();
  extraEnv.OBOP_HOSTED_OWNER_LOGIN = "1";
  extraEnv.OBOP_PUBLIC_URL = googleUrl();
  extraEnv.OBOP_TRIAL_DAYS = "14";
  extraEnv.OBOP_TRIAL_MAX_INSTANCES = "50";
  extraEnv.OBOP_COMMUNITY = "0";
  extraEnv.OBOP_GOOGLE_CLIENT_ID = google.clientId;
  extraEnv.OBOP_GOOGLE_CLIENT_SECRET = google.clientSecret;
  extraEnv.OBOP_GOOGLE_TEST_BASE = googleIdpUrl();
  args = [
    "platform",
    "serve",
    "--provisioner",
    "fake",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_GOOGLE_PORT}`,
    "--db",
    db,
    "--static",
    siteDir,
  ];
} else if (kind === "pay") {
  // The control plane that sells plans (tests/pay.spec.ts, D114): billing is on, with the stand-in
  // for Stripe (`stripe`) at its loopback address, a fake provisioner, no trial and no AI proxy.
  const db = `sqlite://${join(dir, "pay.sqlite")}`;
  extraEnv.OBOP_PLATFORM_SIGNUPS_PER_HOUR = "1000";
  extraEnv.OBOP_CONTROL_URL = payUrl();
  extraEnv.OBOP_PUBLIC_URL = payUrl();
  extraEnv.OBOP_COMMUNITY = "0";
  extraEnv.OBOP_STRIPE_SECRET_KEY = stripe.secretKey;
  extraEnv.OBOP_STRIPE_WEBHOOK_SECRET = stripe.webhookSecret;
  extraEnv.OBOP_STRIPE_PRICE_SOLO = stripe.prices.solo;
  extraEnv.OBOP_STRIPE_PRICE_TEAM = stripe.prices.team;
  extraEnv.OBOP_STRIPE_PRICE_BUSINESS = stripe.prices.business;
  extraEnv.OBOP_STRIPE_API_BASE = stripeUrl();
  args = [
    "platform",
    "serve",
    "--provisioner",
    "fake",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_PAY_PORT}`,
    "--db",
    db,
    "--static",
    siteDir,
  ];
} else if (kind === "plans") {
  // A free trial beside plans that can be bought (tests/trial-plan.spec.ts, D115): a control plane
  // whose Stripe is the stand-in this launcher runs beside it, on loopback.
  const db = `sqlite://${join(dir, "plans.sqlite")}`;
  standIns.push(
    startStripe(
      Number(process.env.OBOP_E2E_PLANS_STRIPE_PORT),
      `${plansUrl()}/api/platform/stripe/webhook`,
    ),
  );
  extraEnv.OBOP_PLATFORM_SIGNUPS_PER_HOUR = "1000";
  extraEnv.OBOP_CONTROL_URL = plansUrl();
  extraEnv.OBOP_PUBLIC_URL = plansUrl();
  extraEnv.OBOP_TRIAL_DAYS = "14";
  extraEnv.OBOP_TRIAL_MAX_INSTANCES = "50";
  extraEnv.OBOP_COMMUNITY = "0";
  extraEnv.OBOP_STRIPE_API_BASE = plansStripeUrl();
  extraEnv.OBOP_STRIPE_SECRET_KEY = stripe.secretKey;
  extraEnv.OBOP_STRIPE_WEBHOOK_SECRET = stripe.webhookSecret;
  extraEnv.OBOP_STRIPE_PRICE_SOLO = stripe.prices.solo;
  extraEnv.OBOP_STRIPE_PRICE_TEAM = stripe.prices.team;
  extraEnv.OBOP_STRIPE_PRICE_BUSINESS = stripe.prices.business;
  args = [
    "platform",
    "serve",
    "--provisioner",
    "fake",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_PLANS_PORT}`,
    "--db",
    db,
    "--static",
    siteDir,
  ];
} else if (kind === "paid") {
  // The paid way (tests/paid.spec.ts, D110): a control plane with every Stripe setting and an
  // llmproxy, a fake provisioner, and the two stand-ins it asks, which listen before it starts.
  // Stripe's test mode gives a key half a dollar unless the operator says the proxy has funds.
  const db = `sqlite://${join(dir, "paid.sqlite")}`;
  standIns.push(
    startPaidStripe(
      Number(process.env.OBOP_E2E_PAID_STRIPE_PORT),
      `${paidUrl()}/api/platform/stripe/webhook`,
    ),
    startLlmProxy(Number(process.env.OBOP_E2E_LLMPROXY_PORT)),
  );
  extraEnv.OBOP_PLATFORM_SIGNUPS_PER_HOUR = "1000";
  extraEnv.OBOP_PUBLIC_URL = paidUrl();
  extraEnv.OBOP_COMMUNITY = "0";
  extraEnv.OBOP_STRIPE_API_BASE = paidStripeUrl();
  extraEnv.OBOP_STRIPE_SECRET_KEY = paidStripe.secretKey;
  extraEnv.OBOP_STRIPE_WEBHOOK_SECRET = paidStripe.webhookSecret;
  extraEnv.OBOP_STRIPE_PRICE_SOLO = paidStripe.prices.solo.id;
  extraEnv.OBOP_STRIPE_PRICE_TEAM = paidStripe.prices.team.id;
  extraEnv.OBOP_STRIPE_PRICE_BUSINESS = paidStripe.prices.business.id;
  extraEnv.OBOP_STRIPE_TEST_FUNDS = "1";
  extraEnv.OBOP_LLMPROXY_URL = llmProxyUrl();
  extraEnv.OBOP_LLMPROXY_MASTER_KEY = llmProxy.masterKey;
  args = [
    "platform",
    "serve",
    "--provisioner",
    "fake",
    "--addr",
    `127.0.0.1:${process.env.OBOP_E2E_PAID_PORT}`,
    "--db",
    db,
    "--static",
    siteDir,
  ];
} else
  throw new Error(
    "usage: serve.ts app|passkeys|language|brand|sso|ssoadmin|ai|idp|gidp|gsso|gssoidp|stripe|shop|platform|trial|google|pay|plans|paid|market",
  );

// Connectors: the specs run a receiver on loopback, which is refused unless the operator allows it.
// The secret key is a 32-byte key in the form two-factor authentication and connectors both accept.
const child = spawn(bin, args, {
  stdio: "inherit",
  env: {
    ...process.env,
    ...extraEnv,
    OBOP_SECRET_KEY: secretKey,
    OBOP_REQUIRE_MFA_FOR_ADMINS: "0",
    OBOP_CONNECTORS_ALLOW_LOOPBACK: "1",
    OBOP_DEMO_PAYMENTS: "1",
    // Only the language instance has a default language; a value in the developer's shell must
    // not reach the others, whose specs read English.
    OBOP_DEFAULT_LANGUAGE: kind === "language" ? "sv" : "",
    // Likewise only the `ai` instance has a model (set in extraEnv): the others say "AI is not set
    // up", and a key or a switch in the developer's shell must not change that.
    // Only the `trial`, `google` and `plans` control planes offer a trial; they leave out the forum,
    // as the `pay` and `paid` ones do in extraEnv. A value in the developer's shell must not turn
    // either on for the others.
    ...(kind === "trial" || kind === "google" || kind === "plans"
      ? {}
      : {
          OBOP_TRIAL_DAYS: "",
          OBOP_TRIAL_MAX_INSTANCES: "",
          OBOP_TRIAL_PER_ACCOUNT_PER_DAY: "",
          OBOP_COMMUNITY: "",
        }),
    // Only the `pay`, `plans` and `paid` control planes sell plans, and only `paid` has an llmproxy
    // (all of it is set in extraEnv): a real key in the developer's shell must never reach a server
    // of this suite, or point one of them at a real Stripe.
    OBOP_STRIPE_API_BASE: "",
    OBOP_STRIPE_SECRET_KEY: "",
    OBOP_STRIPE_WEBHOOK_SECRET: "",
    OBOP_STRIPE_PRICE_SOLO: "",
    OBOP_STRIPE_PRICE_TEAM: "",
    OBOP_STRIPE_PRICE_BUSINESS: "",
    OBOP_STRIPE_TEST_FUNDS: "",
    OBOP_LLMPROXY_URL: "",
    OBOP_LLMPROXY_MASTER_KEY: "",
    OBOP_ALLOW_FREE_HOSTED: "",
    // Only the `google` control plane has a Google client and a stand-in to ask; a value in the
    // developer's shell must not turn "Continue with Google" on for the others, or half-set it.
    ...(kind === "google"
      ? {}
      : { OBOP_GOOGLE_CLIENT_ID: "", OBOP_GOOGLE_CLIENT_SECRET: "", OBOP_GOOGLE_TEST_BASE: "" }),
    OBOP_AI: "",
    OBOP_AI_BASE_URL: "",
    OBOP_AI_KEY: "",
    OBOP_AI_MODEL: "",
    OBOP_AI_MODELS: "",
    OBOP_AI_PLAN: "",
    OBOP_AI_AUTONOMY: "",
    OBOP_PUBLIC_URL:
      kind === "shop"
        ? `http://127.0.0.1:${process.env.OBOP_E2E_SHOP_PORT}`
        : `http://127.0.0.1:${process.env.OBOP_E2E_APP_PORT}`,
    ...extraEnv,
  },
});
// Stops when Playwright signals it, or when the global teardown asks (see support/shutdown.ts).
const stopStandIns = () => {
  for (const s of standIns) {
    s.close();
    s.closeAllConnections();
  }
};
const stopAll = (sig: NodeJS.Signals) => {
  child.kill(sig);
  model?.kill();
  stopStandIns();
};
const stopped = register(dir, kind, () => stopAll("SIGTERM"));
for (const sig of ["SIGTERM", "SIGINT"] as const) process.on(sig, () => stopAll(sig));
child.on("exit", (code) => {
  model?.kill();
  stopStandIns();
  stopped();
  process.exit(code ?? 0);
});
