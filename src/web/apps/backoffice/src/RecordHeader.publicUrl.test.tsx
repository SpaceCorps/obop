// @vitest-environment jsdom
// "View on site" (U018, U019): a link for a published record only, also for a model whose
// publication is a yes/no field, and none while this server serves no public site.
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { meta, type FieldMeta, type ModelMeta } from "./api.ts";
import { publicUrlOf } from "./RecordHeader.tsx";

const field = (name: string, kind: string): FieldMeta => ({
  name,
  kind: kind as FieldMeta["kind"],
  description: "",
  class: "none",
  personal_data: false,
  required: false,
});
const model = (public_url: string, fields: FieldMeta[]): ModelMeta => ({
  name: "m",
  description: "",
  can_create: true,
  can_update: true,
  can_delete: true,
  fields,
  actions: [],
  ui: { public_url },
});
const listing = model("/shop/{id}-{slug}", [field("slug", "text"), field("published", "bool")]);
const page = model("/{slug}", [field("slug", "text"), field("state", "select")]);
const bell = { id: "0190b7a2-0000-7000-8000-000000000001", slug: "brass-bell" };

/** What the server says about the public site; undefined as an older server says nothing. */
async function serverSays(publicSite: boolean | undefined) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response(JSON.stringify({ modules: [], public_site: publicSite }))),
  );
  await meta("t");
}

afterEach(async () => {
  await serverSays(undefined);
  vi.unstubAllGlobals();
});

describe("the address of a record on the public site", () => {
  it("links a published listing to its page in the shop", () => {
    expect(publicUrlOf(listing, { ...bell, published: true })).toBe(
      `${location.origin}/shop/${bell.id}-brass-bell`,
    );
  });

  it("links no listing that is not published or has no slug", () => {
    expect(publicUrlOf(listing, { ...bell, published: false })).toBeNull();
    expect(publicUrlOf(listing, { ...bell })).toBeNull();
    expect(publicUrlOf(listing, { ...bell, slug: "", published: true })).toBeNull();
  });

  it("still follows the status of a page", () => {
    expect(publicUrlOf(page, { ...bell, state: "published" })).toBe(
      `${location.origin}/brass-bell`,
    );
    expect(publicUrlOf(page, { ...bell, state: "draft" })).toBeNull();
  });

  it("links nothing while the public site is off", async () => {
    await serverSays(false);
    expect(publicUrlOf(listing, { ...bell, published: true })).toBeNull();
    expect(publicUrlOf(page, { ...bell, state: "published" })).toBeNull();
    await serverSays(true);
    expect(publicUrlOf(listing, { ...bell, published: true })).not.toBeNull();
  });
});
