// The guides are keyed by the id of a provider in the Rust catalogue: a key that names no provider
// would show nothing, silently. The catalogue is read as text, so no build is needed.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vite-plus/test";
import {
  clientGuide,
  connectGuide,
  googleSignInGuide,
  microsoftSignInGuide,
  PAGES,
  type Guide,
} from "./providerGuides.ts";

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

  // Written out in full, not from PAGES, so that a mistyped or removed address fails here.
  it("lead every form to exactly these pages", () => {
    const google = "https://console.cloud.google.com";
    const entra = "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps";
    const googleClient = ["Create the OAuth client at Google", `${google}/auth/clients/create`];
    const googleConsentFirst = [
      "Set up the consent screen first, if Google asks",
      `${google}/auth/overview`,
    ];
    const registration = [
      [
        "Register an application at Microsoft",
        `${entra}/CreateApplicationBlade/quickStartType~/null/isMSAApp~/false`,
      ],
      ["Registered already? Open your app registrations", `${entra}/ApplicationsListBlade`],
    ];
    const pages = (guide: Guide) =>
      [guide.link, ...(guide.also ?? [])].map((l) => [l.label, l.href]);
    const found: Record<string, string[][]> = {
      "sign in with Google": pages(googleSignInGuide()),
      "sign in with Microsoft": pages(microsoftSignInGuide()),
    };
    for (const id of ids) {
      const connect = connectGuide(id);
      if (connect) found[`connect ${id}`] = pages(connect);
      const client = clientGuide(id);
      if (client) found[`client ${id}`] = pages(client);
    }
    expect(found).toEqual({
      "sign in with Google": [googleClient, googleConsentFirst],
      "sign in with Microsoft": registration,
      "connect slack_webhook": [["Create a Slack app", "https://api.slack.com/apps?new_app=1"]],
      "connect stripe": [
        ["Create a restricted key at Stripe", "https://dashboard.stripe.com/apikeys"],
        ["Add the shop’s webhook at Stripe", "https://dashboard.stripe.com/webhooks"],
      ],
      "connect sendgrid": [
        ["Create an API key at SendGrid", "https://app.sendgrid.com/settings/api_keys"],
      ],
      "connect mailgun": [
        ["Open your domains at Mailgun", "https://app.mailgun.com/app/domains"],
        ["API keys of the whole account", "https://app.mailgun.com/settings/api_security"],
      ],
      "connect postmark": [
        ["Open your servers at Postmark", "https://account.postmarkapp.com/servers"],
      ],
      "connect docuseal": [
        ["Open the API keys of DocuSeal Cloud", "https://console.docuseal.com/api"],
        ["EU account: open the EU console", "https://console.docuseal.eu/api"],
      ],
      "connect zapier": [["Create a Zap at Zapier", "https://zapier.com/app/editor"]],
      "connect microsoft_files": registration,
      "connect microsoft_graph_app": registration,
      "client gmail_send": [
        googleClient,
        ["Enable the Gmail API", `${google}/apis/library/gmail.googleapis.com`],
        ["Open the consent screen at Google", `${google}/auth/audience`],
      ],
      "client google_oauth": [googleClient, googleConsentFirst],
      "client microsoft_graph_mail": registration,
      "client microsoft_oauth": registration,
    });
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
