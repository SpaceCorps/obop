// Paths, credentials and URLs shared by the Playwright config, the server launcher and the tests.
// The config process picks the temp directory and the ports once and exports them as environment
// variables, so the workers it spawns (which load the config again) see the same values.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const workspace = resolve(dirname(fileURLToPath(import.meta.url)), "../../../..");

/** The debug build at the workspace root: `obop.exe` on Windows, `obop` elsewhere. */
export function defaultBinary(platform: NodeJS.Platform = process.platform): string {
  return resolve(workspace, platform === "win32" ? "target/debug/obop.exe" : "target/debug/obop");
}

/** The binary under test: `$OBOP_BIN`, else the debug build at the workspace root. */
export function obopBinary(): string {
  const bin = process.env.OBOP_BIN ?? defaultBinary();
  if (!existsSync(bin))
    throw new Error(`obop binary not found at ${bin}; run \`cargo build\` or set OBOP_BIN`);
  return bin;
}

/**
 * A customer's binary in miniature (D98): the stock obop plus a probe module that can be compiled
 * in as optional (`crates/obop/examples/customer_probe`). `$OBOP_E2E_PROBE_BIN`, else the debug
 * example at the workspace root; `null` when it was not built.
 */
export function probeBinary(platform: NodeJS.Platform = process.platform): string | null {
  const exe = platform === "win32" ? "customer_probe.exe" : "customer_probe";
  const bin = process.env.OBOP_E2E_PROBE_BIN ?? resolve(workspace, "target/debug/examples", exe);
  return existsSync(bin) ? bin : null;
}

/**
 * The stand-in for the model behind the AI assistant (D110): `crates/kernel/obop-agent/examples/
 * fake_anthropic`, which answers the Messages shape of the Anthropic API with a fixed script and
 * calls no real model. `$OBOP_E2E_FAKE_AI_BIN`, else the debug example at the workspace root;
 * `null` when it was not built.
 */
export function fakeModelBinary(platform: NodeJS.Platform = process.platform): string | null {
  const exe = platform === "win32" ? "fake_anthropic.exe" : "fake_anthropic";
  const bin = process.env.OBOP_E2E_FAKE_AI_BIN ?? resolve(workspace, "target/debug/examples", exe);
  return existsSync(bin) ? bin : null;
}

/**
 * The core version under test: the workspace version in Cargo.toml (D55). A build that is told apart
 * from others on the same machine carries build metadata ("0.2.4+name"), which no version compares by.
 */
const [coreMajor, coreMinor, corePatch] = (() => {
  const m = /^version = "(\d+)\.(\d+)\.(\d+)(?:\+[\w.-]+)?"/m.exec(
    readFileSync(resolve(workspace, "Cargo.toml"), "utf8"),
  );
  if (!m) throw new Error("no workspace version in Cargo.toml");
  return [Number(m[1]), Number(m[2]), Number(m[3])];
})();
export const coreVersion = `${coreMajor}.${coreMinor}.${corePatch}`;
/** The core range a module written for this series declares: `^0.2`. */
export const coreSeries = `^${coreMajor}.${coreMinor}`;
/** The releases the control plane publishes to the instance under test (D63). */
export const nextPatch = `${coreMajor}.${coreMinor}.${corePatch + 1}`;
export const nextMinor = `${coreMajor}.${coreMinor + 1}.0`;
/** The update token the app instance holds for its control plane. A throwaway test value. */
export const updateToken = `obu_${"0123456789abcdef".repeat(4)}`;

export const backofficeDist = resolve(workspace, "web/apps/backoffice/dist");
/** The same app built for /admin/ (`OBOP_ADMIN_BASE=/admin/ vp build --outDir dist-admin`): the shop instance serves it. */
export const backofficeAdminDist = resolve(workspace, "web/apps/backoffice/dist-admin");
export const siteDir = resolve(workspace, "web/site");

export function requireBuilt(): void {
  for (const [dir, how] of [
    [backofficeDist, "(cd web/apps/backoffice && vp build)"],
    [
      backofficeAdminDist,
      "(cd web/apps/backoffice && OBOP_ADMIN_BASE=/admin/ vp build --outDir dist-admin)",
    ],
    [siteDir, "deploy/build-site.sh"],
  ] as const)
    if (!existsSync(resolve(dir, "index.html")))
      throw new Error(`${dir} is missing; run ${how} first`);
  const problem = adminBuildProblem(
    readFileSync(resolve(backofficeAdminDist, "index.html"), "utf8"),
  );
  if (problem) throw new Error(`${backofficeAdminDist}/index.html ${problem}`);
}

/** The `attribute` values of the `element` tags of `html`, in the order they are written. */
function references(html: string, element: "script" | "link", attribute: "src" | "href"): string[] {
  return [...html.matchAll(new RegExp(String.raw`<${element}\b[^>]*>`, "gi"))].flatMap(([tag]) =>
    [...tag.matchAll(new RegExp(String.raw`\b${attribute}="([^"]*)"`, "gi"))].map(([, url]) => url),
  );
}

/**
 * Why the document of the /admin/ build is not one, or `null`. Git Bash on Windows rewrites an
 * argument or a variable that looks like a path, so `OBOP_ADMIN_BASE=/admin/ vp build` writes
 * `/Program Files/Git/admin/assets/...` into the page: a blank screen, and one failing test that
 * hides the six after it. `MSYS_NO_PATHCONV=1` in front of the command stops the rewriting.
 *
 * The page is right when it has a script from /admin/assets/ and every `src` of a `<script>` and
 * every `href` of a `<link>` that points into `assets/` starts with /admin/assets/: one good
 * reference beside a wrong one, or the string in a piece of text, does not make it so.
 */
export function adminBuildProblem(html: string): string | null {
  const scripts = references(html, "script", "src");
  const wrong = [...scripts, ...references(html, "link", "href")].filter(
    (url) => url.includes("assets/") && !url.startsWith("/admin/assets/"),
  );
  if (wrong.length === 0 && scripts.some((url) => url.startsWith("/admin/assets/"))) return null;
  return (
    (wrong.length > 0 ? `loads ${wrong[0]}` : "has no script from /admin/assets/") +
    ", and does not load its files from /admin/assets/ (built without OBOP_ADMIN_BASE=/admin/? " +
    "In Git Bash on Windows put MSYS_NO_PATHCONV=1 in front of the command)"
  );
}

/** Test accounts, created with the CLI before the instance starts. Test values only. */
export const users = {
  root: { name: "root", password: "e2e root password 1", groups: "platform.admin" },
  sam: {
    name: "sam",
    password: "e2e sam password 1",
    groups: "base.user,crm.user,sales.user,product.user",
  },
  // Reads dashboards but not sales or invoicing, so a tile over those models shows "No access".
  dana: {
    name: "dana",
    password: "e2e dana password 1",
    groups: "base.user,crm.user,product.user,dashboards.user",
  },
  // Holds the groups of the fixed-id module "wfagent" (see the agent tests), so it can issue an agent
  // token that may read and write that module.
  ivy: {
    name: "ivy",
    password: "e2e ivy password 1",
    groups: "wfagent.user,wfagent.manager",
  },
  // Two-factor specs (tests/mfa.spec.ts). Each spec owns its user: a lockout or an enrolment must
  // never leak into another spec, and users cannot be created while the instance runs.
  tess: { name: "tess", password: "e2e tess password 1", groups: "base.user" },
  lock: { name: "lock", password: "e2e lock password 1", groups: "base.user" },
  quinn: { name: "quinn", password: "e2e quinn password 1", groups: "base.user" },
  nova: { name: "nova", password: "e2e nova password 1", groups: "platform.admin" },
  // An employee: reads the people records but sees only her own leave requests (model.spec.ts).
  eve: { name: "eve", password: "e2e eve password 1", groups: "base.user,hr.user" },
  // Connects her own accounts (connectors.user) and nothing else: the connectors specs use her to
  // check that a person sees only her own connections and may withdraw her consent.
  // Account specs (tests/security.spec.ts): one changes her own password and ends sessions, the
  // other is disabled, enabled and given a temporary password by the administrator.
  // Passkey specs (tests/passkeys.spec.ts): each owns her passkeys, so one spec never sees another's.
  pia: { name: "pia", password: "e2e pia password 1!", groups: "base.user" },
  pax: { name: "pax", password: "e2e pax password 1!", groups: "base.user" },
  pom: { name: "pom", password: "e2e pom password 1!", groups: "base.user" },
  jo: { name: "jo", password: "e2e jo password 1!", groups: "base.user" },
  pat: { name: "pat", password: "e2e pat password 1!", groups: "base.user" },
  // Mileage specs (tests/mileage.spec.ts): drew records and submits trips, mina reviews them.
  drew: { name: "drew", password: "e2e drew password 1", groups: "base.user,mileage.driver" },
  mina: {
    name: "mina",
    password: "e2e mina password 1",
    groups: "base.user,mileage.driver,mileage.reviewer",
  },
  // Sends mail and reads the deliveries (mail.admin, mail.sender) without platform.admin
  // (tests/fix-n6-mail.spec.ts): the list's Send must ask her for every field it needs.
  mel: {
    name: "mel",
    password: "e2e mel password 1",
    groups: "base.user,mail.admin,mail.sender",
  },
  // The publisher of a read-only model: holds the write group of the fixed-id module "ropub" by name
  // (tests/read-only-models.spec.ts), which root, holding every group, does not.
  roy: {
    name: "roy",
    password: "e2e roy password 1",
    groups: "ropub.user,ropub.manager",
  },
  cora: {
    name: "cora",
    password: "e2e cora password 1",
    groups: "base.user,crm.user,connectors.user",
  },
  // A direct grant for the private business export. Deliberately not an administrator.
  vera: { name: "vera", password: "e2e vera password 1", groups: "base.user,api.export_owner" },
} as const;
export type UserName = keyof typeof users;

/**
 * The web shop instance (tests/shop.spec.ts): a second server with the public site on, the website
 * and ecommerce packages installed, demo content seeded and the demo payment provider switched on.
 * Its own database and its own owner account.
 */
export const shopOwner = { name: "owner", password: "e2e shop owner 1", groups: "platform.admin" };

/**
 * The Microsoft sign-in instance (tests/sso.spec.ts, D91): a server of its own, reached together
 * with a stand-in for Microsoft Entra on loopback (support/idp.ts). The stand-in is not Entra; it
 * speaks the protocol as D91 reads it. Test values only.
 */
export const sso = {
  tenant: "11111111-2222-3333-4444-555555555555",
  clientId: "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
  clientSecret: "e2e-sso-client-secret-3f9a",
  // The people at "Microsoft": object ids, and whether the stand-in reports a second factor (amr).
  identities: {
    bea: { oid: "0b0b0b0b-0001-4000-8000-000000000001", mfa: true },
    ada: { oid: "0a0a0a0a-0002-4000-8000-000000000002", mfa: true },
    bob: { oid: "0c0c0c0c-0003-4000-8000-000000000003", mfa: true },
    stranger: { oid: "0d0d0d0d-0004-4000-8000-000000000004", mfa: true },
  },
  // Accounts of the instance. root1..3 are the break-glass administrators (they enrol an
  // authenticator app in the spec); bea, ada and bob are bound to the identities above.
  users: {
    root1: { name: "root1", password: "e2e sso root1 password", groups: "platform.admin" },
    root2: { name: "root2", password: "e2e sso root2 password", groups: "platform.admin" },
    root3: { name: "root3", password: "e2e sso root3 password", groups: "platform.admin" },
    bea: { name: "bea", password: "e2e sso bea password 1", groups: "base.user" },
    ada: { name: "ada", password: "e2e sso ada password 1", groups: "base.user" },
    bob: { name: "bob", password: "e2e sso bob password 1", groups: "base.user" },
  },
} as const;
export const ssoUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_SSO_PORT}`;
/** The instance of tests/sso-admin.spec.ts: the same accounts, but no Microsoft sign-in set up. */
export const ssoAdminUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_SSOADMIN_PORT}`;
export const idpUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_IDP_PORT}`;

export const appUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_APP_PORT}`;
/**
 * The instance with the AI assistant on (tests/ai-panel.spec.ts, D110): the accounts root, sam and
 * dana, and a model at `OBOP_AI_BASE_URL` that is the scripted `fake_anthropic` on loopback. Every
 * other instance has no model, so its assistant says that AI is not set up.
 */
export const aiUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_AI_PORT}`;
/** The scripted model of the AI instance, and the throwaway key and model name the instance is given. */
export const aiModelUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_AIMODEL_PORT}`;
export const aiModel = { key: "e2e-model-key-0001", name: "e2e-scripted-model" } as const;
export const shopUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_SHOP_PORT}`;
/** The instance with `OBOP_DEFAULT_LANGUAGE=sv` (tests/default-language.spec.ts). */
export const languageUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_LANGUAGE_PORT}`;
/**
 * The instance with a brand (tests/brand-oauth.spec.ts, docs/spec/branding.md): the name MOHV, a
 * message under the lead of the sign-in page and the placeholder "M" as its logo, set with
 * `obop admin brand configure` before the server starts.
 */
export const brand = {
  name: "MOHV",
  message: "Welcome to the team",
  artwork:
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" rx="14" fill="#495670"/><path d="M 16 48 L 16 16 L 24 16 L 32 30 L 40 16 L 48 16 L 48 48 L 41 48 L 41 29 L 32 44 L 23 29 L 23 48 Z" fill="#ffffff"/></svg>',
} as const;
export const brandUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_BRAND_PORT}`;
export const platformUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_PLATFORM_PORT}`;
/** The control plane that offers the free trial and nothing to buy (OR-53). */
export const trialUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_TRIAL_PORT}`;
/**
 * The control plane that offers "Continue with Google" against a stand-in for Google
 * (tests/google.spec.ts): the OAuth client it is given and the two servers. The stand-in is
 * `support/google.ts`; the client id has the shape Google's has and the secret is a throwaway.
 */
export const google = {
  clientId: "e2e-client-0001.apps.googleusercontent.com",
  clientSecret: "e2e-google-client-secret-0001",
} as const;
/**
 * The instance of tests/google-sso.spec.ts (Sign in with Google, D125) and the stand-in for Google it
 * asks, a second `support/google.ts` with this instance's redirect address.
 */
export const gssoUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_GSSO_PORT}`;
export const gssoIdpUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_GSSOIDP_PORT}`;
export const googleUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_GOOGLE_PORT}`;
export const googleIdpUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_GIDP_PORT}`;
/**
 * The control plane that sells plans against a stand-in for Stripe (tests/pay.spec.ts, D114): the
 * settings it is given and the two servers. The stand-in is `support/stripe.ts`; the values have the
 * shape of Stripe's test mode and are throwaways.
 */
export const stripe = {
  secretKey: "sk_test_e2e",
  webhookSecret: "whsec_e2e",
  prices: { solo: "price_e2e_solo", team: "price_e2e_team", business: "price_e2e_business" },
} as const;
export const payUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_PAY_PORT}`;
export const stripeUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_STRIPE_PORT}`;
/**
 * The control plane that offers the free trial beside plans that can be bought
 * (tests/trial-plan.spec.ts, D115), and the stand-in for Stripe of its own that it asks.
 */
export const plansUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_PLANS_PORT}`;
export const plansStripeUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_PLANS_STRIPE_PORT}`;
/**
 * The control plane that is paid through Stripe and buys the AI keys of its instances from an
 * llmproxy (tests/paid.spec.ts, D110), and what the operator would have set up for it: Stripe's keys
 * and its three monthly prices, and the master key of the proxy. The stand-ins are
 * `support/paid-stripe.ts` and `support/llmproxy.ts`. Every value is made up; the key and the secret have
 * the prefixes of Stripe's test mode, which is what the control plane reads the mode from.
 */
export const paidStripe = {
  secretKey: "sk_test_e2e_stand_in",
  webhookSecret: "whsec_e2e_stand_in",
  currency: "eur",
  /** In cents, as Stripe counts. */
  prices: {
    solo: { id: "price_e2eSolo", name: "obop Solo", amount: 1900 },
    team: { id: "price_e2eTeam", name: "obop Team", amount: 4900 },
    business: { id: "price_e2eBusiness", name: "obop Business", amount: 12900 },
  },
} as const;
export const llmProxy = { masterKey: "e2e-llmproxy-master-key" } as const;
export const paidUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_PAID_PORT}`;
export const paidStripeUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_PAID_STRIPE_PORT}`;
export const llmProxyUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_LLMPROXY_PORT}`;
/** A small marketplace the specs fill (D63): packages the app instance can update to. */
export const marketUrl = () => `http://127.0.0.1:${process.env.OBOP_E2E_MARKET_PORT}`;
export const marketDir = () => join(process.env.OBOP_E2E_DIR ?? "", "market");

/**
 * The server secret the instance seals two-factor secrets with (D53). A throwaway test value; the
 * suite also sets OBOP_REQUIRE_MFA_FOR_ADMINS=0 so the admin `root` signs in without a second
 * factor, as the other 125 tests expect. The two-factor spec turns the policy on where it needs it.
 */
export const secretKey = "0123456789abcdef".repeat(4);
