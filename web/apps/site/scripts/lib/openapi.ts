// The OpenAPI document of an obop instance, published on the website for agents that read the
// site before they have an instance. The site build has no Rust toolchain (the CI `web` job and
// deploy/site.Dockerfile), so it cannot run `obop openapi`. It copies the committed
// web/packages/client/openapi.json instead, which the Rust test
// `the_committed_openapi_document_is_current` (crates/obop/src/openapi_tests.rs) holds byte for
// byte to what `obop openapi` writes. The published copy is therefore that output, at the
// commit the site was built from.
//
// The path is not /openapi.json or /api/openapi.json: a control plane that serves the site with
// --static answers both itself with its own document (sign up, instances; obop-http lib.rs).
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { REPO_ROOT } from "./paths.ts";

/** Where the website serves the document. */
export const OPENAPI_PATH = "/openapi/instance.json";
/** The media type of an OpenAPI document in JSON, used by the Link header and the page head. */
export const OPENAPI_TYPE = "application/vnd.oai.openapi+json";
/** The committed document: the input of the TypeScript client and of this copy. */
export const OPENAPI_SOURCE = resolve(REPO_ROOT, "web/packages/client/openapi.json");

/**
 * Copies the committed document into `dist` at {@link OPENAPI_PATH}, byte for byte, and checks
 * the result: valid JSON, an OpenAPI 3.x document, the same bytes as the source. Throws otherwise,
 * so a bad copy fails the build instead of reaching obop.dev. Returns the written file.
 */
export function publishOpenApi(dist: string, source: string = OPENAPI_SOURCE): string {
  const bytes = readFileSync(source);
  const file = join(dist, OPENAPI_PATH);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, bytes);
  const written = readFileSync(file);
  if (!written.equals(bytes)) throw new Error(`${OPENAPI_PATH} differs from ${source}`);
  const doc = JSON.parse(written.toString("utf8")) as { openapi?: unknown };
  if (typeof doc.openapi !== "string" || !doc.openapi.startsWith("3.")) {
    throw new Error(`${source} is not an OpenAPI 3 document`);
  }
  return file;
}
