import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, sep } from "node:path";
import { afterEach, describe, expect, test } from "vite-plus/test";
import { OPENAPI_PATH, OPENAPI_SOURCE, publishOpenApi } from "./openapi.ts";

/**
 * The website publishes the instance's OpenAPI document as a copy of
 * web/packages/client/openapi.json. That file is held to `obop openapi` by the Rust test
 * `the_committed_openapi_document_is_current`; these tests hold the published copy to that file.
 */
const dirs: string[] = [];
const scratch = () => {
  const d = mkdtempSync(join(tmpdir(), "obop-site-openapi-"));
  dirs.push(d);
  return d;
};
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

describe("the published OpenAPI document", () => {
  test("is valid JSON and the same bytes as the committed document", () => {
    const file = publishOpenApi(scratch());
    expect(file.split(sep).join("/").endsWith(OPENAPI_PATH)).toBe(true);
    const published = readFileSync(file);
    expect(published.equals(readFileSync(OPENAPI_SOURCE))).toBe(true);
    const doc = JSON.parse(published.toString("utf8"));
    expect(doc.openapi).toBe("3.1.0");
    expect(doc.info.title).toBe("obop instance API");
    expect(Object.keys(doc.paths).length).toBeGreaterThan(0);
  });

  test("is not served where a control plane answers with its own document", () => {
    expect(OPENAPI_PATH).not.toBe("/openapi.json");
    expect(OPENAPI_PATH.startsWith("/api/")).toBe(false);
  });

  test("refuses a source that is not JSON", () => {
    const dir = scratch();
    const bad = join(dir, "bad.json");
    writeFileSync(bad, "{ not json");
    expect(() => publishOpenApi(join(dir, "dist"), bad)).toThrow();
  });

  test("refuses JSON that is not an OpenAPI 3 document", () => {
    const dir = scratch();
    const other = join(dir, "other.json");
    writeFileSync(other, '{"swagger":"2.0"}\n');
    expect(() => publishOpenApi(join(dir, "dist"), other)).toThrow(/not an OpenAPI 3 document/);
  });
});
