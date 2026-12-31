import { Fragment, useEffect, useState } from "react";
import { t } from "@obop/ui";
import type { App } from "../Chrome.tsx";
import { useData, useRows } from "../data.tsx";
import { MissedPage } from "../MissedPage.tsx";
import { modelTitle } from "../labels.ts";
import { ModelPage } from "../ModelPage.tsx";
import { OutboundNotice } from "../outbound.tsx";
import { pluralTitle } from "../plural.ts";
import { href, type Go, type Route } from "../route.ts";
import { Button, Icon } from "../ui.tsx";
import { Catalog } from "./Catalog.tsx";
import { ConnectionDetail } from "./ConnectionDetail.tsx";
import { FileStorage } from "./FileStorage.tsx";
import { GoogleDrive } from "./GoogleDrive.tsx";
import type { Provider } from "./model.ts";
import { Compliance, Overview, PreviewPage, Register } from "./Sections.tsx";
import { Wizard } from "./Wizard.tsx";

import { MessagingSetup } from "./MessagingSetup.tsx";
import {
  PROVIDER_EXTENSIONS,
  providerExtension,
  extensionName,
  type MessagingRecipe,
} from "./messagingRecipes.ts";

function extensionTitle(model: string) {
  const id = providerExtension(model);
  if (!id) return "";
  const kind = model.slice(id.length + 1);
  return `${extensionName[id]} · ${kind === "setup" ? t("Setup") : kind.replaceAll("_", " ")}`;
}

/** Pages of the app that are not a model's own list. */
const OWN = [
  "overview",
  "catalog",
  "preview",
  "register",
  "compliance",
  "file_storage",
  "google_drive",
] as const;
type Own = (typeof OWN)[number];

const title = (s: Own) =>
  s === "overview"
    ? t("Overview")
    : s === "catalog"
      ? t("Catalog")
      : s === "preview"
        ? t("Privacy preview")
        : s === "register"
          ? t("Processing register")
          : s === "file_storage"
            ? t("File storage")
            : s === "google_drive"
              ? t("Google Drive")
              : t("Compliance");

/** Which of the app's pages an address shows; one that names none shows the overview. */
function sectionOf(app: App, page: string, isAdmin: boolean, hasExtension = false): string {
  const adminOnly = ["register", "compliance", "file_storage", "google_drive"];
  const known =
    (OWN as readonly string[]).includes(page) ||
    app.module.models.some((m) => m.name === page) ||
    hasExtension;
  return known && !(adminOnly.includes(page) && !isAdmin) ? page : "overview";
}

/** The page's name for the tab; "" on the overview, the app's home, which the app alone names. */
export function connectorsTitle(app: App, page: string): string {
  if (providerExtension(page)) return extensionTitle(page);
  const admin = app.module.models.some((m) => m.name === "processing_register");
  const section = sectionOf(app, page, admin);
  if (section === "overview") return "";
  const model = app.module.models.find((m) => m.name === section);
  return model ? pluralTitle(model, modelTitle(model, app.module.id)) : title(section as Own);
}

/** The app's menu: its own pages first, then the generated lists of its records. */
export function ConnectorsNav({ app, route }: { app: App; route: Route }) {
  const d = useData();
  const has = (m: string) => d.models.has(m);
  const current = route.model || "overview";
  const link = (model: string, label: string) => (
    <a
      key={model}
      href={href({ app: app.id, model })}
      aria-current={current === model ? "page" : undefined}
    >
      {label}
    </a>
  );
  // A list is named as its page's heading names it (U042).
  const record = (m: string) => {
    const info = d.models.get(m);
    return info ? link(m, pluralTitle(info.model, modelTitle(info.model, info.module.id))) : null;
  };
  return (
    <>
      {link("overview", title("overview"))}
      {link("catalog", title("catalog"))}
      {record("connection")}
      {link("preview", title("preview"))}
      <span className="overline side-label" aria-hidden="true">
        {t("Records")}
      </span>
      {record("data_flow_log")}
      {record("sync_run")}
      {record("consent")}
      {PROVIDER_EXTENSIONS.map((id) => {
        const entries = [...d.models.values()].filter((item) => item.module.id === id);
        if (!entries.length) return null;
        return (
          <Fragment key={id}>
            <span className="overline side-label" aria-hidden="true">
              {entries[0].module.name}
            </span>
            {link(`${id}_setup`, t("Setup"))}
            {entries.map(({ model }) => record(model.name))}
          </Fragment>
        );
      })}
      {has("processing_register") && (
        <>
          <span className="overline side-label" aria-hidden="true">
            {t("Administration")}
          </span>
          {link("register", title("register"))}
          {link("compliance", title("compliance"))}
          {has("file_place") && link("file_storage", title("file_storage"))}
          {link("google_drive", title("google_drive"))}
          {record("provider_policy")}
          {record("egress_policy")}
        </>
      )}
    </>
  );
}

function Frame({ app, label, children }: { app: App; label: string; children: React.ReactNode }) {
  const { token } = useData();
  return (
    <section className="main panel cx" aria-label={app.name}>
      <h1 className="sr-only">{label}</h1>
      <div className="controlpanel">
        <div className="cp-top">
          <div className="crumbs">
            <span>{app.name}</span>
            <Icon name="chevron-right" size={12} />
            <strong>{label}</strong>
          </div>
        </div>
      </div>
      <div className="content pad">
        <OutboundNotice token={token} />
        {children}
      </div>
    </section>
  );
}

/** The Connectors app: the guided flow, the catalogue and the compliance pages around the generated records. */
export function ConnectorsApp({ app, route, go }: { app: App; route: Route; go: Go }) {
  const d = useData();
  const providers = useRows("connector_provider");
  const [wizard, setWizard] = useState<{ initial?: string; recipe?: MessagingRecipe } | null>(null);
  const [detail, setDetail] = useState<string | null>(null);
  const isAdmin = d.models.has("processing_register");
  const info = d.models.get(route.model);
  const extension = info && providerExtension(route.model) === info.module.id ? info : undefined;
  const model = extension?.model ?? app.module.models.find((m) => m.name === route.model);
  const setupId = providerExtension(route.model);
  const setup =
    setupId &&
    route.model === `${setupId}_setup` &&
    [...d.models.values()].some((item) => item.module.id === setupId)
      ? setupId
      : undefined;
  const section = sectionOf(app, route.model, isAdmin, !!extension || !!setup);
  // Said on the overview that stands in for such an address.
  const missed = !!route.model && route.model !== section;

  // Going to another page of the app (the back button, the search) closes the dialogs.
  useEffect(() => {
    setWizard(null);
    setDetail(null);
  }, [section]);

  const openWizard = (initial?: string) => setWizard({ initial });
  const wizardEl = wizard && (
    <Wizard
      providers={providers.rows as unknown as Provider[]}
      initial={wizard.initial}
      recipe={wizard.recipe}
      isAdmin={isAdmin}
      onClose={() => setWizard(null)}
      onDone={async (id) => {
        setWizard(null);
        await Promise.all(
          ["connection", "consent", "sync_run", "data_flow_log"]
            // A new bucket is a place to choose on the File storage page.
            .concat(d.models.has("file_place") ? ["file_place"] : [])
            .map((m) => d.store.load(m)),
        );
        if (id) setDetail(id);
      }}
    />
  );
  const detailEl = detail && <ConnectionDetail id={detail} onClose={() => setDetail(null)} />;

  if (setup)
    return (
      <>
        <Frame app={app} label={extensionTitle(section)}>
          <MessagingSetup
            app={app}
            extension={setup}
            providers={providers.rows as unknown as Provider[]}
            isAdmin={isAdmin}
            onRecipe={(recipe) => setWizard({ initial: recipe.provider, recipe })}
          />
        </Frame>
        {wizardEl}
        {detailEl}
      </>
    );

  if ((OWN as readonly string[]).includes(section)) {
    const s = section as Own;
    return (
      <>
        <Frame app={app} label={title(s)}>
          {missed && <MissedPage />}
          {s === "overview" && (
            <Overview
              isAdmin={isAdmin}
              onConnect={() => openWizard()}
              onOpen={setDetail}
              goCompliance={() => go({ app: app.id, model: "compliance" })}
            />
          )}
          {s === "catalog" && (
            <Catalog
              app={app}
              isAdmin={isAdmin}
              onConnect={openWizard}
              onSetup={() => go({ app: app.id, model: "google_drive" })}
            />
          )}
          {s === "file_storage" && isAdmin && (
            <FileStorage
              goDrive={() => go({ app: app.id, model: "google_drive" })}
              onConnectS3={() => openWizard("s3_storage")}
              onConnectMicrosoft={() => openWizard("microsoft_files")}
            />
          )}
          {s === "google_drive" && isAdmin && <GoogleDrive />}
          {s === "preview" && <PreviewPage />}
          {s === "register" && isAdmin && <Register />}
          {s === "compliance" && isAdmin && <Compliance />}
        </Frame>
        {wizardEl}
        {detailEl}
      </>
    );
  }
  if (!model) return null;
  return (
    <>
      <ModelPage
        key={model.name}
        app={extension ? { ...app, module: extension.module } : app}
        model={model}
        route={{ ...route, model: model.name }}
        go={go}
        extra={
          model.name === "connection" ? (
            <Button variant="primary" icon="plus" onClick={() => openWizard()}>
              {t("Connect a service")}
            </Button>
          ) : undefined
        }
        onNew={model.name === "connection" ? () => openWizard() : undefined}
      />
      {wizardEl}
      {detailEl}
    </>
  );
}
