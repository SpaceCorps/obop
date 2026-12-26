import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const SITE_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
/** Cargo and pnpm share src/. Documentation and Git metadata live one level above it. */
export const WORKSPACE = resolve(SITE_ROOT, "../../..");
export const REPO_ROOT = resolve(WORKSPACE, "..");
/** The assembled VitePress source tree (generated, not committed). */
export const SRC = resolve(SITE_ROOT, ".src");
/** Generated data the theme imports (apps, docs navigation, page manifest). */
export const GEN = resolve(SITE_ROOT, ".generated");
export const DIST = resolve(SITE_ROOT, "dist");

/** Public origin used for canonical URLs, the sitemap and social cards. */
export const SITE_URL = (process.env["OBOP_SITE_URL"] ?? "https://obop.dev").replace(/\/$/, "");
export const GITHUB = "https://github.com/SpaceCorps/obop";

/**
 * The control plane serves the sign-up app at /app/ beside this site, and the buttons "Try it free"
 * and "Sign in" lead there. A site that is served on its own has none (deploy/site.Dockerfile sets
 * OBOP_SITE_SIGNUP=0): then those buttons are left out.
 */
export const SIGN_UP = process.env["OBOP_SITE_SIGNUP"] !== "0";
/** A page, or its Markdown copy, has a link to the sign-up app. */
export const leadsToSignUp = (page: string) => /href="?\/app\/|\]\(\/app\//.test(page);

/** The core version (D55): the workspace package version in Cargo.toml, the one number the server reports too. */
export const CORE_VERSION: string = (() => {
  const toml = readFileSync(resolve(WORKSPACE, "Cargo.toml"), "utf8");
  const m = /^\[workspace\.package\][^[]*?^version = "([^"]+)"/ms.exec(toml);
  if (!m) throw new Error("no [workspace.package] version in Cargo.toml");
  return m[1]!;
})();
