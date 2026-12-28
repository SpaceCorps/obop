/* Where the credentials of another company's service are made, and what to do there, shown at the top
   of the set-up forms (ProviderSetup.tsx). Only pages checked against the provider's own documentation
   or repositories are listed; a provider without one gets no guide. The addresses live here and not
   in the server: they are the provider's, and change without a release of ours. */
import { t } from "@obop/ui";

export type GuideLink = { href: string; label: string };

export type Guide = {
  /** The page where the thing is made: the main button. */
  link: GuideLink;
  /** Pages that may be needed first, or instead. */
  also?: GuideLink[];
  /** Short numbered steps: what to choose there and what to copy back. */
  steps: string[];
};

const GOOGLE = "https://console.cloud.google.com";
const ENTRA = "https://entra.microsoft.com/#view/Microsoft_AAD_RegisteredApps";

export const PAGES = {
  googleClient: `${GOOGLE}/auth/clients/create`,
  googleConsent: `${GOOGLE}/auth/overview`,
  // Where "Publish app" is: the page for the steps that publish the consent screen.
  googleAudience: `${GOOGLE}/auth/audience`,
  googleDriveApi: `${GOOGLE}/apis/library/drive.googleapis.com`,
  gmailApi: `${GOOGLE}/apis/library/gmail.googleapis.com`,
  entraRegister: `${ENTRA}/CreateApplicationBlade/quickStartType~/null/isMSAApp~/false`,
  entraApps: `${ENTRA}/ApplicationsListBlade`,
  slack: "https://api.slack.com/apps?new_app=1",
  stripeKeys: "https://dashboard.stripe.com/apikeys",
  stripeWebhooks: "https://dashboard.stripe.com/webhooks",
  sendgridKeys: "https://app.sendgrid.com/settings/api_keys",
  mailgunDomains: "https://app.mailgun.com/app/domains",
  mailgunKeys: "https://app.mailgun.com/settings/api_security",
  postmarkServers: "https://account.postmarkapp.com/servers",
  docuseal: "https://console.docuseal.com/api",
  docusealEu: "https://console.docuseal.eu/api",
  zapier: "https://zapier.com/app/editor",
} as const;

// Each call words the guide in the language shown now, so none of this is kept from one render to the
// next.

const googleClient = (): GuideLink => ({
  href: PAGES.googleClient,
  label: t("Create the OAuth client at Google"),
});
const googleConsentFirst = (): GuideLink => ({
  href: PAGES.googleConsent,
  label: t("Set up the consent screen first, if Google asks"),
});
const entraRegister = (): GuideLink => ({
  href: PAGES.entraRegister,
  label: t("Register an application at Microsoft"),
});
const entraApps = (): GuideLink => ({
  href: PAGES.entraApps,
  label: t("Registered already? Open your app registrations"),
});

/** The steps of a Google OAuth client of the type Web application, after its page is open. */
const googleClientSteps = (): string[] => [
  t("Choose the application type “Web application” and give the client a name."),
  t("Add the redirect address below as an authorised redirect URI."),
  t(
    "Create the client, then copy the client ID and the client secret into the fields below. Google shows the secret only when it is created.",
  ),
];

const singleTenant = () =>
  t("Give it a name. Under “Supported account types”, choose the single tenant option.");
const multipleTenants = () =>
  t(
    "Give it a name. Under “Supported account types”, choose “Multiple Entra ID tenants”: the sign-in uses Microsoft’s common address.",
  );
const webRedirect = () =>
  t(
    "Under “Redirect URI”, choose the platform “Web”, paste the redirect address below and choose “Register”.",
  );
const copyIds = () =>
  t(
    "Choose “Register”, then copy “Directory (tenant) ID” and “Application (client) ID” from the Overview page into the fields below.",
  );
const newSecret = () =>
  t(
    "Under “Certificates & secrets”, choose “New client secret” and copy its “Value” (not the “Secret ID”) into the client secret field.",
  );

/** Sign in with Google (GoogleAdmin.tsx). The dialog shows the redirect address itself. */
export const googleSignInGuide = (): Guide => ({
  link: googleClient(),
  also: [googleConsentFirst()],
  steps: googleClientSteps(),
});

/** Sign in with Microsoft (SsoAdmin.tsx). The dialog shows the redirect address itself. */
export const microsoftSignInGuide = (): Guide => ({
  link: entraRegister(),
  also: [entraApps()],
  steps: [
    singleTenant(),
    webRedirect(),
    t(
      "Copy “Directory (tenant) ID” and “Application (client) ID” from the Overview page into the fields below.",
    ),
    newSecret(),
  ],
});

/**
 * The connectors whose key, secret or webhook address a person pastes into the fields of the
 * connection, by the id of the provider in the catalogue (`obop-connectors/src/catalog.rs`).
 */
const CONNECT: Record<string, () => Guide> = {
  slack_webhook: () => ({
    link: { href: PAGES.slack, label: t("Create a Slack app") },
    steps: [
      t("Create the app, turn on “Incoming Webhooks” and add a webhook to a channel."),
      t("Copy the webhook URL into the field below."),
    ],
  }),
  stripe: () => ({
    link: { href: PAGES.stripeKeys, label: t("Create a restricted key at Stripe") },
    also: [{ href: PAGES.stripeWebhooks, label: t("Add the shop’s webhook at Stripe") }],
    steps: [
      t(
        "Choose “Create secret key” and custom permissions: write access to “Customers” and, for the web shop, to “Checkout Sessions” and “Charges and Refunds”.",
      ),
      t("Copy the key into the field below. In live mode Stripe shows it only once."),
      t(
        "For the web shop, add a webhook endpoint too and copy its signing secret. The events are listed under the field for that secret.",
      ),
    ],
  }),
  sendgrid: () => ({
    link: { href: PAGES.sendgridKeys, label: t("Create an API key at SendGrid") },
    steps: [
      t("Create an API key with the permission “Mail Send” only."),
      t("Copy the key into the field below. SendGrid shows it only once."),
    ],
  }),
  mailgun: () => ({
    link: { href: PAGES.mailgunDomains, label: t("Open your domains at Mailgun") },
    also: [{ href: PAGES.mailgunKeys, label: t("API keys of the whole account") }],
    steps: [
      t("Open your sending domain, then “Sending API keys” in its settings, and add a key."),
      t(
        "Copy the key and the domain into the fields below. For a domain in the EU region, enter eu as the region.",
      ),
    ],
  }),
  postmark: () => ({
    link: { href: PAGES.postmarkServers, label: t("Open your servers at Postmark") },
    steps: [
      t("Open your server, then “API Tokens”."),
      t("Copy the server API token into the field below."),
    ],
  }),
  docuseal: () => ({
    link: { href: PAGES.docuseal, label: t("Open the API keys of DocuSeal Cloud") },
    also: [{ href: PAGES.docusealEu, label: t("EU account: open the EU console") }],
    steps: [
      t(
        "Copy the API key into the field below. On your own DocuSeal server, find it under “Settings”, then “API”.",
      ),
      t(
        "On DocuSeal Cloud, the Submissions URL is https://api.docuseal.com/submissions (EU: https://api.docuseal.eu/submissions).",
      ),
      t("After connecting, add a webhook in DocuSeal with the header x-docuseal-secret."),
    ],
  }),
  zapier: () => ({
    link: { href: PAGES.zapier, label: t("Create a Zap at Zapier") },
    steps: [
      t("Choose the trigger “Webhooks by Zapier” with the event “Catch Hook”."),
      t("Copy the webhook URL it shows into the field below."),
    ],
  }),
  microsoft_files: () => ({
    link: entraRegister(),
    also: [entraApps()],
    steps: [
      singleTenant(),
      copyIds(),
      t(
        "Under “API permissions”, add the Microsoft Graph application permission “Sites.Selected” (one site only) or “Files.ReadWrite.All” (every site), and grant admin consent.",
      ),
      // The role on the site cannot be given on the screen above: only Microsoft Graph does that.
      t(
        "With “Sites.Selected”, an administrator must also give the application the role “write” on your site, once, through Microsoft Graph (see the deployment guide). Until then it reaches no site.",
      ),
      newSecret(),
    ],
  }),
  microsoft_graph_app: () => ({
    link: entraRegister(),
    also: [entraApps()],
    steps: [
      singleTenant(),
      copyIds(),
      t(
        "Under “API permissions”, add the Microsoft Graph application permissions your build needs, and grant admin consent.",
      ),
      newSecret(),
    ],
  }),
};

/** The OAuth connectors whose client id and secret are entered in the policy of the provider. */
const CLIENT: Record<string, () => Guide> = {
  gmail_send: () => ({
    link: googleClient(),
    also: [
      { href: PAGES.gmailApi, label: t("Enable the Gmail API") },
      { href: PAGES.googleAudience, label: t("Open the consent screen at Google") },
    ],
    steps: [
      t("Enable the Gmail API, then set up and publish the consent screen."),
      ...googleClientSteps(),
    ],
  }),
  google_oauth: () => ({
    link: googleClient(),
    also: [googleConsentFirst()],
    steps: googleClientSteps(),
  }),
  // Microsoft signs these in at its common address, which only a multitenant application may use.
  microsoft_graph_mail: () => ({
    link: entraRegister(),
    also: [entraApps()],
    steps: [
      multipleTenants(),
      webRedirect(),
      t("Under “API permissions”, add the delegated Microsoft Graph permission “Mail.Send”."),
      t("Copy “Application (client) ID” from the Overview page into the client ID field."),
      newSecret(),
    ],
  }),
  microsoft_oauth: () => ({
    link: entraRegister(),
    also: [entraApps()],
    steps: [
      multipleTenants(),
      webRedirect(),
      t("Copy “Application (client) ID” from the Overview page into the client ID field."),
      newSecret(),
    ],
  }),
};

export const connectGuide = (provider: string): Guide | undefined =>
  Object.hasOwn(CONNECT, provider) ? CONNECT[provider]!() : undefined;

export const clientGuide = (provider: string): Guide | undefined =>
  Object.hasOwn(CLIENT, provider) ? CLIENT[provider]!() : undefined;
