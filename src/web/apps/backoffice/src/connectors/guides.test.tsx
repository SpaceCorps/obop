// @vitest-environment jsdom
// The way to a provider's page at the top of the forms where its credentials are pasted: the wizard,
// the policy of an OAuth service and the Google Drive page, mounted for real over a stand-in for the
// data layer. Every value here is invented.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import type { App } from "../Chrome.tsx";
import { Catalog } from "./Catalog.tsx";
import { GoogleDrive } from "./GoogleDrive.tsx";
import type { Provider } from "./model.ts";
import { Wizard } from "./Wizard.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const world = vi.hoisted(() => ({
  tables: {} as Record<string, Record<string, unknown>[]>,
  models: new Map(),
}));
vi.mock("../data.tsx", () => ({
  useData: () => ({
    token: "session-token",
    mutations: 0,
    models: world.models,
    run: vi.fn(),
    notify: vi.fn(),
    bump: () => {},
    invalidate: () => {},
  }),
  useRows: (model: string) => ({
    rows: world.tables[model] ?? [],
    loaded: true,
    reload: () => {},
  }),
}));

const service = (id: string, extra: Partial<Provider> = {}): Provider => ({
  id,
  name: id,
  category: "generic",
  maturity: "generic_adapter",
  engine: "webhook_out",
  auth_kind: "webhook_out",
  direction: "outbound",
  max_classes: "none,internal",
  purpose: "What it is for",
  description: "What it is",
  legal_name: "The company that runs it",
  country: "verify",
  dpa_url: "",
  eu_adequate: "verify",
  verify_note: "",
  allowed_hosts: "",
  config_fields: "[]",
  setup: "",
  webhook_scheme: "",
  oauth_scopes: "",
  enabled: true,
  users_may_use: false,
  dpa_recorded: false,
  legal_basis_text: "",
  ...extra,
});

let container: HTMLDivElement;
let root: Root;

const render = (node: React.ReactNode) =>
  act(async () => {
    root.render(node);
    await new Promise((done) => setTimeout(done, 0));
  });
const links = (within: ParentNode) =>
  [...within.querySelectorAll("a")].map((a) => ({
    name: a.textContent,
    href: a.getAttribute("href"),
    target: a.getAttribute("target"),
    rel: a.getAttribute("rel"),
  }));
const newTab = (name: string, href: string) => ({
  name: `${name} (opens in a new tab)`,
  href,
  target: "_blank",
  rel: "noopener noreferrer",
});
const dialog = () => document.body.querySelector<HTMLElement>('[role="dialog"]')!;

beforeEach(async () => {
  provideCatalogue("en", {});
  await setLanguage("en", false);
  world.tables = {};
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  document.body.innerHTML = "";
  vi.unstubAllGlobals();
});

describe("the settings step of the wizard", () => {
  const wizard = (provider: Provider) => (
    <Wizard
      providers={[provider]}
      initial={provider.id}
      isAdmin
      onClose={() => {}}
      onDone={() => {}}
    />
  );

  it("starts with the pages at Stripe, in a new tab, above the fields", async () => {
    await render(wizard(service("stripe")));
    expect(links(dialog())).toEqual([
      newTab("Create a restricted key at Stripe", "https://dashboard.stripe.com/apikeys"),
      newTab("Add the shop’s webhook at Stripe", "https://dashboard.stripe.com/webhooks"),
    ]);
    const form = dialog().querySelector(".wform")!;
    expect(form.firstElementChild!.className).toBe("setup-guide");
    expect(form.querySelector(".setup-guide a")!.className).toBe("btn primary");
    expect(form.querySelectorAll(".setup-guide ol li")).toHaveLength(3);
    // The wizard shows no redirect address: these keys come back by copy and paste.
    expect(form.querySelector(".setup-guide-redirect")).toBeNull();
  });

  it.each([
    ["slack_webhook", "https://api.slack.com/apps?new_app=1"],
    ["sendgrid", "https://app.sendgrid.com/settings/api_keys"],
    ["mailgun", "https://app.mailgun.com/app/domains"],
    ["postmark", "https://account.postmarkapp.com/servers"],
    ["docuseal", "https://console.docuseal.com/api"],
    ["zapier", "https://zapier.com/app/editor"],
    [
      "microsoft_files",
      "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/CreateApplicationBlade/quickStartType~/null/isMSAApp~/false",
    ],
  ])("leads %s to its page", async (id, href) => {
    await render(wizard(service(id)));
    const main = dialog().querySelector(".setup-guide a")!;
    expect([
      main.getAttribute("href"),
      main.getAttribute("target"),
      main.getAttribute("rel"),
    ]).toEqual([href, "_blank", "noopener noreferrer"]);
    expect(main.textContent).toMatch(/\(opens in a new tab\)$/);
  });

  it("shows no guide for a provider without a page", async () => {
    await render(wizard(service("webhook_out")));
    expect(dialog().querySelector(".setup-guide")).toBeNull();
    expect(dialog().querySelector("a")).toBeNull();
  });
});

describe("the policy of an OAuth service", () => {
  const catalog = (
    <Catalog
      app={{ notify: () => {} } as unknown as App}
      isAdmin
      onConnect={() => {}}
      onSetup={() => {}}
    />
  );
  const openPolicy = async (provider: Provider) => {
    world.tables = { connector_provider: [provider] };
    await render(catalog);
    const policy = [...container.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Policy",
    );
    expect(policy).toBeTruthy();
    await act(async () => policy!.click());
  };

  it("leads to the client at Google and names the redirect address it needs", async () => {
    await openPolicy(service("gmail_send", { engine: "mail", auth_kind: "oauth2" }));
    expect(links(dialog().querySelector(".setup-guide")!)).toEqual([
      newTab(
        "Create the OAuth client at Google",
        "https://console.cloud.google.com/auth/clients/create",
      ),
      newTab(
        "Enable the Gmail API",
        "https://console.cloud.google.com/apis/library/gmail.googleapis.com",
      ),
      newTab("Open the consent screen at Google", "https://console.cloud.google.com/auth/overview"),
    ]);
    const redirect = dialog().querySelector(".setup-guide-redirect")!;
    expect(redirect.querySelector("code")!.textContent).toBe(`${location.origin}/oauth/callback`);
    expect(redirect.querySelector("button")!.textContent).toContain("Copy redirect address");
  });

  it("asks a multitenant application of Microsoft, which signs in at the common address", async () => {
    await openPolicy(service("microsoft_graph_mail", { engine: "mail", auth_kind: "oauth2" }));
    const guide = dialog().querySelector(".setup-guide")!;
    expect(links(guide).map((l) => l.href)).toEqual([
      "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/CreateApplicationBlade/quickStartType~/null/isMSAApp~/false",
      "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade",
    ]);
    expect(guide.textContent).toContain("choose the multitenant option");
  });

  it("shows no guide for a service that takes no OAuth client", async () => {
    await openPolicy(service("webhook_out"));
    expect(dialog().querySelector(".setup-guide")).toBeNull();
  });
});

describe("the Google Drive page", () => {
  it("puts each page at Google where its step is", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        Response.json({
          settings: {
            state: "not_configured",
            client_id: "",
            secret_set: false,
            account: "",
            redirect_uri: "https://obop.example.com/oauth/callback",
            connection: null,
            last_error: "",
            browse_group: "platform.admin",
            workspace_id: "",
            workspace_name: "",
            write_group: "platform.admin",
            write_granted: false,
            source: "admin",
          },
        }),
      ),
    );
    await render(<GoogleDrive />);
    const steps = [...container.querySelectorAll("ol li")];
    expect(steps.map((li) => links(li))).toEqual([
      [
        newTab(
          "Enable the Google Drive API",
          "https://console.cloud.google.com/apis/library/drive.googleapis.com",
        ),
      ],
      [
        newTab(
          "Open the consent screen at Google",
          "https://console.cloud.google.com/auth/overview",
        ),
      ],
      [
        newTab(
          "Create the OAuth client at Google",
          "https://console.cloud.google.com/auth/clients/create",
        ),
      ],
      [],
    ]);
  });
});
