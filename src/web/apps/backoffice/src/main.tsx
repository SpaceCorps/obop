import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { I18nProvider, initI18n } from "@obop/ui";
import "@obop/ui/styles.css";
import "@obop/ui/studio.css";
import { App } from "./App.tsx";
import { applyBrandToPage } from "./brandPage.ts";
import { ErrorBoundary } from "./ErrorBoundary.tsx";
import { startHostEmbed } from "./host/embed.ts";
import "./style.css";
import "./controlpanel.css";
import "./list.css";
import "./kanban.css";
import "./charts.css";
import "./calendar.css";
import "./record.css";
import "./blobs.css";
import "./customize.css";
import "./passkeys.css";
import "./people.css";
import "./signlinks.css";
import "./modules/modules.css";
import "./updates/updates.css";
import "./dashboards/dashboards.css";
import "./connectors/connectors.css";
import "./jobs/jobs.css";
import "./guide.css";
import "./brand/brand.css";

// One lazy chunk per language and package: only the active language is downloaded, English is inline.
const loaders = [
  import.meta.glob("../../../packages/ui/locales/*/messages.json", { import: "default" }),
  import.meta.glob("../locales/*/messages.json", { import: "default" }),
];

// Errors that no screen catches are reported to the console only: nothing leaves the browser.
addEventListener("unhandledrejection", (e) => {
  console.error("[obop] unhandled promise rejection", e.reason);
  e.preventDefault();
});

// The brand of the page (tab title, accent of the sign-in screens) is in place before the first paint.
applyBrandToPage();
// Inside the phone host app the page speaks its bridge; in a browser this does nothing.
startHostEmbed();

void initI18n({ loaders }).then(() =>
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <ErrorBoundary scope="app">
        <I18nProvider>
          <App />
        </I18nProvider>
      </ErrorBoundary>
    </StrictMode>,
  ),
);
