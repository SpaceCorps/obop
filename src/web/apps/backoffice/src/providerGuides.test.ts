// The guides are keyed by the id of a provider in the Rust catalogue: a key that names no provider
// would show nothing, silently. The catalogue is read as text, so no build is needed.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";
import { clientGuide, connectGuide, PAGES, type Guide } from "./providerGuides.ts";

const catalog = join(
  fileURLToPath(new URL(".", import.meta.url)),
  "../../../../crates/kernel/obop-connectors/src",
);
/** The ids of the catalogue: the literals of `catalog.rs` and the one named constant. */
const ids = [
  ...readFileSync(join(catalog, "catalog.rs"), "utf8").matchAll(/^ {12}id: "([a-z0-9_]+)",$/gm),
  ...readFileSync(join(catalog, "app_only.rs"), "utf8").matchAll(
    /const GRAPH_APP: &str = "([a-z0-9_]+)";/g,
  ),
].map((m) => m[1]!);
const guided = (guide: (id: string) => Guide | undefined) =>
  ids.filter((id) => guide(id) !== undefined).sort();

describe("the guides to the providers' pages", () => {
  it("are kept for providers that exist, each in the form where its credentials are pasted", () => {
    expect(ids.length).toBeGreaterThan(15);
    expect(guided(connectGuide)).toEqual([
      "docuseal",
      "mailgun",
      "microsoft_files",
      "microsoft_graph_app",
      "postmark",
      "sendgrid",
      "slack_webhook",
      "stripe",
      "zapier",
    ]);
    expect(guided(clientGuide)).toEqual([
      "gmail_send",
      "google_oauth",
      "microsoft_graph_mail",
      "microsoft_oauth",
    ]);
  });

  it("know nothing of a provider that is not in the list", () => {
    expect(connectGuide("webhook_out")).toBeUndefined();
    expect(connectGuide("constructor")).toBeUndefined();
    expect(clientGuide("stripe")).toBeUndefined();
  });

  it("go to https pages only, and every one says what to do there", () => {
    for (const url of Object.values(PAGES)) expect(new URL(url).protocol, url).toBe("https:");
    for (const id of ids) {
      const guide = connectGuide(id) ?? clientGuide(id);
      if (!guide) continue;
      expect(guide.steps.length, id).toBeGreaterThan(0);
      expect(new Set(guide.steps).size, id).toBe(guide.steps.length);
    }
  });
});
