import {
  Suspense,
  lazy,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ComponentProps,
  type ReactNode,
} from "react";
import {
  describeFor,
  usePageBrand,
  setInstanceDefaults,
  t,
  tx,
  useI18n,
  type ToastAction,
} from "@obop/ui";
import { withToast, type AppToast } from "./AppToasts.ts";
import {
  call,
  discardSsoReturn,
  getInstanceCurrency,
  meta,
  readSettings,
  restorePlace,
  type FieldMeta,
  type ModuleMeta,
  type Row,
  type Settings,
} from "./api.ts";
import { fieldTitle } from "./labels.ts";
import {
  AppIcon,
  Launcher,
  Palette,
  TopBar,
  appBlurb,
  appHref,
  buildApps,
  type App as AppT,
} from "./Chrome.tsx";
import { DataProvider, useData, type Tone } from "./data.tsx";
import { appTagline } from "./appTaglines.ts";
import { ShortcutsHost } from "./Shortcuts.tsx";
import { ErrorBoundary, OfflineBanner, OfflineNotice } from "./ErrorBoundary.tsx";
import { modelPageOf, useAppPages, type NavLink } from "./extensions.ts";
import {
  favoritesVersion,
  savedSearchLinks,
  setFavoritesOwner,
  subscribeFavorites,
} from "./favorites.ts";
import { useHostNotices } from "./host/notices.ts";
import { ModelPage } from "./ModelPage.tsx";
import {
  appHome,
  appMenu,
  groupApps,
  hasOverview,
  homeModel,
  onLauncher,
  pluralTitle,
} from "./nav.ts";
import { titleOf } from "./presentation.ts";
import { quickFilters, quickState, statusOf, today } from "./quickFilters.ts";
import { quickFilters as listFilters, withoutCovered } from "./filters.ts";
import type { Cond } from "./query.ts";
import { rememberRecord } from "./recent.ts";
import { SetupCard } from "./SetupCard.tsx";
import { parseModulesRoute } from "./modules/route.ts";
import { isApprovals } from "./approvals/route.ts";
import { AI_PAGE } from "./ai/AiPanel.tsx";
import { AiPage } from "./ai/AiEntry.tsx";
import {
  PRODUCT_DOC_TABS,
  holdsMailServers,
  isPersonalTab,
  readProductDocsHidden,
  setProductDocsHidden,
  useProductDocsVisible,
} from "./productDocs.ts";
import {
  OVERVIEW,
  href,
  isOverview,
  nav,
  overviewHref,
  sameRoute,
  useRoute,
  type Route,
} from "./route.ts";
import { EnrolmentGate } from "./Security.tsx";
import { PasswordGate } from "./SecurityAccount.tsx";
import "./registrations.ts";
import { SignIn } from "./SignIn.tsx";
import {
  ConfirmDialog,
  EmptyState,
  Icon,
  Skeleton,
  ToastRegion,
  type ConfirmRequest,
} from "./ui.tsx";
import { useFileDropGuard } from "./apps/fileDrops.ts";
import { filteredView } from "./filteredView.ts";
import { MissedPage } from "./MissedPage.tsx";
import { customizePage, pageTitle } from "./pageTitle.ts";
import { applyTheme, resolveTheme } from "./theme.ts";
import { applyBrandToPage } from "./brandPage.ts";
import { clearInstanceTheme, sessionCounter } from "./sessionGuard.ts";

// The big screens load on demand, so the first paint is small and a route shows a skeleton while its
// code arrives.
const Customize = lazy(() => import("./Customize.tsx").then((m) => ({ default: m.Customize })));
const AppOverview = lazy(() =>
  import("./AppOverview.tsx").then((m) => ({ default: m.AppOverview })),
);
const ApprovalsPage = lazy(() =>
  import("./approvals/ApprovalsPage.tsx").then((m) => ({ default: m.ApprovalsPage })),
);

/** What every route shows while it loads. */
function RouteSkeleton() {
  return (
    <section className="main panel" aria-busy="true" aria-label={t("Loading")}>
      <Skeleton rows={8} cols={4} />
    </section>
  );
}

function read(key: string): string {
  try {
    return sessionStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
}

function write(key: string, v: string) {
  try {
    if (v) sessionStorage.setItem(key, v);
    else sessionStorage.removeItem(key);
  } catch {
    /* storage unavailable: the session lasts until reload */
  }
}

function recentApps(): string[] {
  try {
    return JSON.parse(localStorage.getItem("obop-recent") ?? "[]") as string[];
  } catch {
    return [];
  }
}

export function App() {
  const [token, setTokenState] = useState(() => read("obop-token"));
  const [email, setEmail] = useState(() => read("obop-user"));
  // Saved searches are the signed-in person's (U110).
  setFavoritesOwner(email);
  const [modules, setModules] = useState<ModuleMeta[]>([]);
  const [settings, setSettings] = useState<Settings>({});
  // What the server holds as settings is no JSON object: the page is drawn from the defaults, as the
  // server's own readers do, and Customize says so.
  const [settingsDamaged, setSettingsDamaged] = useState(false);
  // The instance theme the page was last drawn with, as text.
  const drawnTheme = useRef<string | undefined>(undefined);
  const [ready, setReady] = useState(false);
  // The first read of the metadata failed (no connection, or the server answered with an error).
  const [loadFailed, setLoadFailed] = useState(false);
  // The session may only set up two-factor authentication (an administrator policy, D53).
  const [limited, setLimited] = useState(false);
  // The session may only choose a new password (an administrator reset it, B7).
  const [mustChange, setMustChange] = useState(false);
  const [route, go] = useRoute();
  // The Brand book and the Guide are hidden for an instance that asked for it (`productDocs.ts`).
  const docsVisible = useProductDocsVisible();
  const [launcher, setLauncher] = useState(false);
  const [palette, setPalette] = useState(false);
  const [menu, setMenu] = useState(false);
  const [toasts, setToasts] = useState<AppToast[]>([]);
  const [confirmReq, setConfirmReq] = useState<ConfirmRequest | null>(null);
  const toastId = useRef(0);
  // When each toast was shown, so a change of page clears the old ones and keeps a fresh one.
  const toastAt = useRef(new Map<number, number>());
  // A read that began before a sign-out must not apply what it read afterwards (K25).
  const sessions = useRef(sessionCounter()).current;
  useFileDropGuard();

  // A return from Microsoft in a tab that already holds a session has nobody to handle it.
  useEffect(() => {
    if (token) discardSsoReturn();
  }, [token]);

  const signOut = useCallback(() => {
    sessions.next();
    write("obop-token", "");
    write("obop-user", "");
    setTokenState("");
    setReady(false);
    // What the instance's metadata, settings and theme put on the page goes with the session, so
    // the sign-in screen that follows looks as one after a reload (K25).
    setModules([]);
    setSettings({});
    clearInstanceTheme(document.documentElement);
    applyBrandToPage();
    setLimited(false);
    setMustChange(false);
    // The switch belonged to the instance the person signed in to; the next sign-in reads it again.
    setProductDocsHidden(false);
    // The settings belonged to the person who signed in: the sign-in screen that follows speaks the
    // language of the server's default (or the browser's), not the one an administrator set.
    void setInstanceDefaults({});
  }, [sessions]);

  const refresh = useCallback(async () => {
    if (!token) return;
    const at = sessions.current();
    const [m, s, hideDocs] = await Promise.all([
      meta(token),
      readSettings(token),
      readProductDocsHidden(token),
    ]);
    // Signed out while the read ran: what it read belongs to the session that ended.
    if (!sessions.live(at)) return;
    if (m === null) return signOut();
    // A read of the instance settings that failed is a failed load too: the language, the currency
    // and the theme would otherwise be drawn from defaults, and every screen that shows a setting
    // (the assistant's autonomy among them) would show the default as if it were the choice. A
    // damaged text is another matter: trying again does not help, and nobody would get in.
    const settingsFailed = s.kind === "error" && !s.damaged;
    if (m === "failed" || (m !== "enrolment" && m !== "password" && settingsFailed)) {
      // Keep what is on screen after a failed refresh; show the recovery screen on a first load.
      setLoadFailed(true);
      return;
    }
    const settingsRead: Settings = s.kind === "ok" ? s.settings : {};
    setLoadFailed(false);
    setLimited(m === "enrolment");
    setMustChange(m === "password");
    if (m === "enrolment" || m === "password") return setReady(true);
    // Before the first screen: the Brand book and the Guide are never drawn and then taken away. A
    // read that failed changes nothing.
    if (hideDocs !== undefined) setProductDocsHidden(hideDocs);
    // The instance language is loaded before the first screen, so it is drawn in that language and
    // not first in the browser's (D12). A catalogue that fails to load leaves the language as it is.
    // The currency is the server's (D95): the operator's `OBOP_CURRENCY`, else the one chosen in
    // the instance settings, else EUR. The screens never decide it by themselves.
    await setInstanceDefaults({
      language: settingsRead.language,
      currency: getInstanceCurrency() || settingsRead.currency,
    }).catch(() => {});
    if (!sessions.live(at)) {
      // Put back the defaults of the sign-in screen that the stale read just replaced.
      await setInstanceDefaults({}).catch(() => {});
      return;
    }
    setModules(m);
    setSettings(settingsRead);
    setSettingsDamaged(s.kind === "error" && !!s.damaged);
    drawnTheme.current = JSON.stringify(settingsRead.theme);
    applyTheme(resolveTheme(settingsRead.theme));
    setReady(true);
  }, [token, signOut, sessions]);

  useEffect(() => void refresh(), [refresh]);

  // The bar a phone or an installed app draws around the page takes the colour of the page, in the
  // theme that is applied (light, dark, or the system's).
  useEffect(() => {
    if (!ready || typeof matchMedia !== "function") return;
    const sync = () => {
      const canvas = document.querySelector(".canvas");
      if (!canvas) return;
      const bg = getComputedStyle(canvas).backgroundColor;
      for (const m of document.querySelectorAll('meta[name="theme-color"]')) {
        m.setAttribute("content", bg);
        m.removeAttribute("media");
      }
    };
    const frame = requestAnimationFrame(sync);
    const mq = matchMedia("(prefers-color-scheme: dark)");
    mq.addEventListener("change", sync);
    return () => {
      cancelAnimationFrame(frame);
      mq.removeEventListener("change", sync);
    };
  }, [ready, settings]);

  useEffect(() => {
    const on = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setPalette((p) => !p);
      }
    };
    addEventListener("keydown", on);
    return () => removeEventListener("keydown", on);
  }, []);

  const dismiss = useCallback((id: number) => {
    toastAt.current.delete(id);
    setToasts((t) => t.filter((x) => x.id !== id));
  }, []);
  const notify = useCallback(
    (
      text: string,
      tone: Tone = "ok",
      opts?: { action?: ToastAction; about?: string; untilOk?: boolean },
    ) => {
      const id = ++toastId.current;
      toastAt.current.set(id, Date.now());
      const next = { id, text, tone, ...opts };
      setToasts((list) => withToast(list, next));
      setTimeout(() => dismiss(id), tone === "ok" && !opts?.action ? 3500 : 7000);
    },
    [dismiss],
  );
  useHostNotices(notify);

  // What a writer of the settings saved, as the server holds it now: the page's copy follows, and
  // the theme is drawn again when it is another one. A theme somebody is trying out (Customize,
  // Theme) stays when only another setting was saved. The writers read the settings afresh before
  // they save, so this copy is for drawing only, never the base of a save.
  const applySettings = useCallback((s: Settings) => {
    setSettings(s);
    setSettingsDamaged(false);
    const theme = JSON.stringify(s.theme);
    if (theme === drawnTheme.current) return;
    drawnTheme.current = theme;
    applyTheme(resolveTheme(s.theme));
  }, []);
  // A new page clears what an older one said; a toast from the last moment (the save that moved
  // here) stays.
  useEffect(() => {
    const now = Date.now();
    setToasts((t) => {
      const keep = t.filter((x) => now - (toastAt.current.get(x.id) ?? 0) < 1200);
      return keep.length === t.length ? t : keep;
    });
  }, [route.app, route.model]);
  const confirm = useCallback(
    // The default labels are worded when the dialog is drawn, in the language of that moment (D8).
    (message: string, confirmLabel?: string, cancelLabel?: string) =>
      new Promise<boolean>((resolve) =>
        setConfirmReq({
          message,
          confirmLabel,
          cancelLabel,
          resolve: (ok) => {
            setConfirmReq(null);
            resolve(ok);
          },
        }),
      ),
    [],
  );
  useEffect(() => {
    // The leave question may offer to save first (U106): a third answer of the same dialog.
    nav.ask = (message, leave, stay, save) =>
      save
        ? new Promise((resolve) => {
            const answer = (a: boolean | "save") => {
              setConfirmReq(null);
              resolve(a);
            };
            setConfirmReq({
              message,
              confirmLabel: leave,
              cancelLabel: stay,
              save: { label: save, run: () => answer("save") },
              resolve: answer,
            });
          })
        : confirm(message, leave, stay);
    return () => {
      nav.ask = null;
    };
  }, [confirm]);

  // The menu collapses on phones; picking something closes it.
  useEffect(() => setMenu(false), [route.app, route.model]);

  // An address of the Brand book or the Guide, while they are hidden, opens the first tab that is
  // shown (Theme) instead, and the address says so.
  useEffect(() => {
    if (
      ready &&
      !docsVisible &&
      route.app === "customize" &&
      PRODUCT_DOC_TABS.includes(route.tab || route.model)
    )
      go({ app: "customize", model: "theme", tab: "theme" }, { replace: true });
  }, [ready, docsVisible, route.app, route.tab, route.model, go]);

  // The platform module is what Customize is made of. Everyone sees it now (the `device` model is
  // theirs to list), so an administrator is told by `module`, the list of installed modules, which
  // only an administrator may read.
  const isAdmin = modules.some(
    (m) => m.id === "platform" && m.models.some((x) => x.name === "module"),
  );
  // The names of the apps and their order are translated and sorted when the list is built, so it is
  // built again when the language or the region changes (the root renders again, but a memo keeps its value).
  const { lang, locale } = useI18n();
  // A toast keeps the words it was written in: after a change of language the open ones go, so no
  // sentence stays in the old language (D8).
  const shownLang = useRef(lang);
  useEffect(() => {
    if (shownLang.current === lang) return;
    shownLang.current = lang;
    toastAt.current.clear();
    setToasts([]);
  }, [lang]);
  const apps = useMemo(
    () => buildApps(modules, settings, isAdmin),
    [modules, settings, isAdmin, lang, locale],
  );
  const app = apps.find((a) => a.id === route.app);
  // The generated menu of the open app. Customize and the assistant bring a way around of their own:
  // every address of the assistant is its one page, so a menu of its models would lead nowhere.
  const menuApp = app && app.id !== "customize" && app.id !== AI_PAGE ? app : undefined;
  // Everyone may set their own theme and read the brand book, and a holder of mail.admin may open
  // the Mail tab (docs/spec/mail.md 1); the rest of Customize is for admins.
  const personalCustomize =
    route.app === "customize" &&
    !isAdmin &&
    isPersonalTab(route.tab || route.model, docsVisible, holdsMailServers(modules));
  // What the open app adds to the shell: sidebar entries and pages of its own (extensions.ts).
  const ext = useAppPages(
    app && app.id !== "customize" ? { app, route, go, token, email, ready } : null,
  );
  const extPage = ext.page ?? null;
  // An app's address without a model opens its home: the overview, or its home model. An address
  // of a model the app does not have (an old link) opens the home model.
  const atHome =
    !!app && app.id !== "customize" && !route.model && appHome(app.module) === OVERVIEW;
  const model =
    app?.module.models.find((m) => m.name === route.model) ??
    (app && app.id !== "customize" ? homeModel(app.module) : undefined);
  const Page = (model && modelPageOf(model.name)) ?? ModelPage;
  // The address names a model this person has not got in the app: its home model shows, and says so.
  const missedModel =
    !!app &&
    app.id !== "customize" &&
    !!route.model &&
    !isOverview(route) &&
    !app.module.models.some((m) => m.name === route.model);

  // The tab of the browser says where the person is (U052): page, app and workspace, never the
  // text of a record. The sign-in page, the gates and the loading screen name the workspace only.
  const brand = usePageBrand();
  const title = pageTitle(
    !token || !ready || mustChange || limited ? [] : titleParts(),
    brand?.name || "obop",
  );
  useEffect(() => {
    document.title = title;
  }, [title]);

  /** The names of the page shown, in the order of the choice of the page below. */
  function titleParts(): string[] {
    if (app?.id === "customize" || personalCustomize)
      return [customizePage(route.tab || route.model), tx("app", "Customize")];
    if (route.app === AI_PAGE) return [app?.name ?? t("AI assistant")];
    if (isApprovals(route)) return [t("Approvals")];
    if (!app) return [];
    if (extPage) {
      const links = [ext.navBefore, ext.navMain, ext.navConfig, ext.navAfter].flatMap(
        (l) => l ?? [],
      );
      return [ext.title ?? links.find((l) => l.current)?.label ?? "", app.name];
    }
    // An app's home (its overview or its main list) is named by the app alone.
    if (isOverview(route) || atHome || !route.model || !model) return [app.name];
    return [pluralTitle(model, app.module.id), app.name];
  }

  const linkFor = useCallback(
    (name: string, opts?: { id?: string; st?: string }) => {
      const a = apps.find(
        (x) => x.id !== "customize" && x.module.models.some((m) => m.name === name),
      );
      if (!a) return null;
      // A link with a search shows what it finds: not on a week or a month (U223).
      const view = opts?.st
        ? filteredView(a.module.models.find((m) => m.name === name))
        : undefined;
      return href({ app: a.id, model: name, id: opts?.id, st: opts?.st, view });
    },
    [apps],
  );

  // Remember recently opened apps for the launcher.
  useEffect(() => {
    if (!app) return;
    try {
      localStorage.setItem(
        "obop-recent",
        JSON.stringify([app.id, ...recentApps().filter((x) => x !== app.id)].slice(0, 6)),
      );
    } catch {
      /* ignore */
    }
  }, [app]);

  if (!token)
    return (
      <SignIn
        onDone={(t, u) => {
          write("obop-token", t);
          write("obop-user", u);
          setEmail(u);
          setTokenState(t);
          // Back to the deep link the person began with, as a password sign-in keeps it.
          restorePlace();
        }}
      />
    );
  if (ready && mustChange)
    return (
      <PasswordGate
        token={token}
        user={email}
        onDone={() => {
          setReady(false);
          void refresh();
        }}
        onSignOut={signOut}
      />
    );
  if (ready && limited)
    return (
      <EnrolmentGate
        token={token}
        user={email}
        onDone={() => {
          setReady(false);
          void refresh();
        }}
        onSignOut={signOut}
      />
    );
  if (!ready && loadFailed)
    return (
      <div className="canvas">
        <div className="topbar" />
        <div className="workspace">
          <section className="main panel">
            <OfflineNotice />
            <EmptyState
              icon="warning"
              title={t("Could not load your workspace")}
              hint={t(
                "The server did not answer, or answered with an error. Your data is safe. Check the connection and try again.",
              )}
              action={{
                label: t("Try again"),
                onClick: () => {
                  setLoadFailed(false);
                  void refresh();
                },
              }}
              secondary={{ label: t("Sign out"), onClick: signOut }}
            />
          </section>
        </div>
      </div>
    );
  if (!ready)
    return (
      <div className="canvas">
        <div className="topbar" />
        <div className="workspace">
          <RouteSkeleton />
        </div>
      </div>
    );

  return (
    <DataProvider
      token={token}
      modules={modules}
      apps={apps}
      notify={notify}
      confirm={confirm}
      linkFor={linkFor}
    >
      <div className="canvas">
        <TopBar
          settings={settings}
          modules={modules}
          apps={apps}
          current={app}
          email={email}
          menuOpen={menu}
          hasMenu={!!menuApp}
          onMenu={() => setMenu(!menu)}
          onLauncher={() => setLauncher(true)}
          onPalette={() => setPalette(true)}
          onSignOut={signOut}
          onTheme={() => go({ app: "customize", model: "theme", tab: "theme" })}
          onBrand={() => go({ app: "customize", model: "brand", tab: "brand" })}
          onSecurity={() => go({ app: "customize", model: "security", tab: "security" })}
          token={token}
        />
        <div className="workspace">
          {menuApp && (
            <SideNav
              model={model?.name}
              id="app-menu"
              className={`sidebar${menu ? " open" : ""}`}
              aria-label={t("{app} menu", { app: menuApp.name })}
              onClick={() => setMenu(false)}
            >
              <div className="side-head">
                <AppIcon app={menuApp} size={32} />
                <strong>{menuApp.name}</strong>
              </div>
              {ext.nav ?? (
                <>
                  {ext.navBefore?.map((l) => (
                    <NavEntry key={l.key} link={l} />
                  ))}
                  <AppNav
                    app={menuApp}
                    route={route}
                    current={!extPage && !isOverview(route) && !atHome ? model?.name : undefined}
                    overview={(!extPage || !!ext.overview) && (isOverview(route) || atHome)}
                    user={email}
                    extra={ext.navMain}
                    tree={ext.navTree}
                    treeCurrent={ext.treeCurrent}
                    config={ext.navConfig}
                  />
                  {ext.navAfter?.map((l) => (
                    <NavEntry key={l.key} link={l} />
                  ))}
                </>
              )}
            </SideNav>
          )}
          <ErrorBoundary scope="page" resetKey={`${route.app}/${route.model}/${route.tab}`}>
            <Suspense fallback={<RouteSkeleton />}>
              {app?.id === "customize" || personalCustomize ? (
                <Customize
                  token={token}
                  onSignOut={signOut}
                  tab={route.tab || route.model}
                  section={route.view}
                  anchor={route.section}
                  apps={apps}
                  modules={modules}
                  settings={settings}
                  settingsDamaged={settingsDamaged}
                  isAdmin={isAdmin}
                  me={email}
                  modulesRoute={parseModulesRoute(route)}
                  goModules={(patch) => {
                    const next = { ...parseModulesRoute(route), ...patch };
                    go({
                      app: "customize",
                      model: "modules",
                      tab: "modules",
                      view: next.tab === "installed" ? "" : next.tab,
                      id: next.id,
                      section: next.panel === "overview" ? "" : next.panel,
                    });
                  }}
                  go={(tab) => go({ app: "customize", model: tab, tab })}
                  goSection={(view) => go({ app: "customize", model: "brand", tab: "brand", view })}
                  goAnchor={(section) =>
                    go(
                      { app: "customize", model: "guide", tab: "guide", section },
                      { replace: false },
                    )
                  }
                  onSettings={applySettings}
                  onModulesChanged={() => void refresh()}
                  notify={notify}
                />
              ) : route.app === AI_PAGE ? (
                <AiPage token={token} />
              ) : isApprovals(route) ? (
                <ApprovalsPage route={route} go={go} />
              ) : extPage ? (
                extPage
              ) : app && (isOverview(route) || atHome) ? (
                <AppOverview app={app} route={route} go={go} />
              ) : app && model ? (
                <Page
                  key={model.name}
                  app={app}
                  model={model}
                  route={{ ...route, model: model.name }}
                  go={go}
                  missed={missedModel}
                />
              ) : (
                <Home
                  apps={apps}
                  isAdmin={isAdmin}
                  token={token}
                  settings={settings}
                  onSettings={setSettings}
                  notify={notify}
                  missed={!!route.app && !app}
                />
              )}
            </Suspense>
          </ErrorBoundary>
        </div>
        {launcher && (
          <Launcher apps={apps} recent={recentApps()} onClose={() => setLauncher(false)} />
        )}
        {palette && <PaletteHost apps={apps} route={route} onClose={() => setPalette(false)} />}
        <ShortcutsHost />
        <RecordTracker apps={apps} route={route} />
        {confirmReq && <ConfirmDialog req={confirmReq} />}
        <OfflineBanner />
        <ToastRegion items={toasts} onDismiss={dismiss} />
      </div>
    </DataProvider>
  );
}

/** The sidebar. A click on the link of the page already shown fires no hashchange, so it asks again. */
export function SideNav({ model, onClick, ...props }: ComponentProps<"nav"> & { model?: string }) {
  const d = useData();
  return (
    <nav
      {...props}
      onClick={(e) => {
        const link = (e.target as Element).closest("a")?.getAttribute("href");
        if (link && sameRoute(link, location.hash)) d.askAgain(model);
        onClick?.(e);
      }}
    />
  );
}

/** A sidebar entry an app adds (extensions.ts). */
function NavEntry({ link }: { link: NavLink }) {
  return (
    <a href={link.href} aria-current={link.current ? "page" : undefined} title={link.title}>
      {link.label}
    </a>
  );
}

/**
 * The generated sidebar of an app (nav.ts `appMenu`): Overview when the app has one, the main
 * models in the order the module declares them under their plural names, the quick searches of a
 * single-model app, Reporting, and Configuration folded away. Child models (order lines, BOM lines)
 * are reached through their parent and are not listed, unless one is open now.
 */

/**
 * The quick searches of a one-list app's sidebar: the package's saved filters the browser can
 * read, then Open, Overdue, Mine and This month where no saved filter already covers them. Open is
 * covered by any saved filter on the status: beside those it only repeats or contradicts them.
 * This month says of which date, as the filter panel does.
 */
export function sidebarFilters(
  model: ModuleMeta["models"][number],
  user: string,
): { key: string; label: string; facets: Cond[] }[] {
  const saved = listFilters(model, model.fields, { user, today: today() })
    .filter((q) => q.kind === "saved")
    .map((q) => ({
      key: q.key,
      label: q.label,
      source: q.source,
      facets: q.conds,
      conds: q.conds,
      kind: "saved",
      field: undefined as FieldMeta | undefined,
    }));
  const status = statusOf(model)?.name;
  const byStatus = saved.some((q) => q.conds.some((c) => "f" in c && c.f === status));
  const generated = quickFilters(model, user)
    .filter((q) => !(q.key === "open" && byStatus))
    .map((q) => ({
      key: q.key,
      label: q.label,
      source: q.label,
      facets: q.facets,
      conds: q.facets,
      kind: q.key,
      field: q.field,
    }));
  return withoutCovered([...saved, ...generated], model.fields).map((q) => ({
    key: q.key,
    label:
      q.kind === "saved"
        ? q.label
        : q.field
          ? t("{field}: {range}", { field: fieldTitle(q.field), range: t("This month") })
          : tx("filter", q.label),
    facets: q.facets,
  }));
}

export function AppNav({
  app,
  route,
  current,
  overview,
  user,
  extra,
  tree,
  treeCurrent,
  config,
}: {
  app: AppT;
  route: Route;
  /** The model whose page is shown, when a model page is shown. */
  current: string | undefined;
  /** The overview page is shown. */
  overview: boolean;
  user: string;
  /** An app's own entries after its main models (extensions.ts `navMain`). */
  extra?: NavLink[];
  /** An app's own part of the sidebar after those (extensions.ts `navTree`). */
  tree?: ReactNode;
  /** An entry of `tree` is the current page (extensions.ts `treeCurrent`). */
  treeCurrent?: boolean;
  /** An app's settings pages, inside Configuration (extensions.ts `navConfig`). */
  config?: NavLink[];
}) {
  const menu = appMenu(app.module);
  const withOverview = hasOverview(app.module);
  const inConfig =
    menu.configuration.some((m) => m.name === current) || !!config?.some((l) => l.current);
  const [configOpen, setConfigOpen] = useState(inConfig);
  useEffect(() => {
    if (inConfig) setConfigOpen(true);
  }, [inConfig]);
  // A single list: its quick searches stand in for the one lonely link of the sidebar.
  const single = !withOverview && menu.main.length === 1 ? menu.main[0] : undefined;
  // The package's saved filters first (D95 `ui.filter`), then the generated ones they leave open.
  const quick = single ? sidebarFilters(single, user) : [];
  const quickOn = single && route.model === single.name ? route.st : "";
  const onQuick = quick.some((q) => quickState(q) === quickOn);
  const link = (m: ModuleMeta["models"][number]) => (
    <a
      key={m.name}
      href={href({ app: app.id, model: m.name })}
      aria-current={
        current === m.name && !(single === m && onQuick) && !treeCurrent ? "page" : undefined
      }
      title={describeFor(m)}
    >
      {pluralTitle(m, app.module.id)}
    </a>
  );
  const hiddenOpen = menu.hidden.find((m) => m.name === current);
  // The searches this person saved on the open list, listed here too (U110).
  useSyncExternalStore(subscribeFavorites, favoritesVersion);
  const openList = app.module.models.find((m) => m.name === route.model);
  const mySearches = openList ? savedSearchLinks(app.id, openList.name) : [];
  return (
    <>
      {withOverview && (
        <a href={overviewHref(app.id)} aria-current={overview ? "page" : undefined}>
          {t("Overview")}
        </a>
      )}
      {menu.main.map(link)}
      {extra?.map((l) => (
        <NavEntry key={l.key} link={l} />
      ))}
      {hiddenOpen && link(hiddenOpen)}
      {tree}
      {quick.length > 0 && single && (
        <>
          <span className="overline side-label" aria-hidden="true">
            {t("Quick filters")}
          </span>
          {quick.map((q) => {
            const st = quickState(q);
            return (
              <a
                key={q.key}
                href={href({ app: app.id, model: single.name, st, view: filteredView(single) })}
                aria-current={current === single.name && quickOn === st ? "page" : undefined}
              >
                {q.label}
              </a>
            );
          })}
        </>
      )}
      {mySearches.length > 0 && (
        <>
          <span className="overline side-label" aria-hidden="true">
            {t("My searches")}
          </span>
          {mySearches.map((s) => (
            <a
              key={s.key}
              href={s.href}
              aria-current={sameRoute(s.href, href(route)) ? "page" : undefined}
            >
              {s.name}
            </a>
          ))}
        </>
      )}
      {menu.reporting.length > 0 && (
        <>
          <span className="overline side-label" aria-hidden="true">
            {t("Reporting")}
          </span>
          {menu.reporting.map(link)}
        </>
      )}
      {(menu.configuration.length > 0 || !!config?.length) && (
        <div className={`side-group${configOpen ? " open" : ""}`}>
          <button
            type="button"
            className="side-toggle"
            aria-expanded={configOpen}
            onClick={(e) => {
              // The phone menu closes on any click inside it; this one only folds the group.
              e.stopPropagation();
              setConfigOpen(!configOpen);
            }}
          >
            <span>{t("Configuration")}</span>
            <Icon name="chevron-down" size={14} />
          </button>
          {configOpen && menu.configuration.map(link)}
          {configOpen && config?.map((l) => <NavEntry key={l.key} link={l} />)}
        </div>
      )}
    </>
  );
}

/** The palette inside the data layer: it searches records and runs the open record's actions. */
function PaletteHost(p: { apps: AppT[]; route: Route; onClose: () => void }) {
  const d = useData();
  return <Palette apps={p.apps} route={p.route} data={d} onClose={p.onClose} />;
}

/**
 * Remembers the records the person opens (recent.ts), with their titles, for the palette and the
 * overview pages. The title is made again while the record stays open and the labels of its refs
 * arrive.
 */
function RecordTracker({ apps, route }: { apps: AppT[]; route: Route }) {
  const d = useData();
  const open = route.id && route.id !== "new" ? route.id : "";
  const app = apps.find((a) => a.id === route.app && a.id !== "customize");
  const model = app?.module.models.find((m) => m.name === route.model);
  const [row, setRow] = useState<Row | null>(null);
  useEffect(() => {
    setRow(null);
    if (!open || !model) return;
    const cached = d.store.cached(model.name)?.find((r) => r.id === open);
    if (cached) return setRow(cached);
    let live = true;
    void call(d.token, `${model.name}.get`, { id: open }).then((r) => {
      if (live && r.kind === "ok" && r.value && typeof r.value === "object") setRow(r.value as Row);
    });
    return () => {
      live = false;
    };
    // Read once per record opened; the cache changing under it is not a new record.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, model]);
  useEffect(() => {
    if (!row || !app || !model || row.id !== open) return;
    const refText = (m: string, id: string) => {
      const r = d.store.peek(m)?.find((x) => x.id === id);
      return r ? d.recordLabel(m, r) : "";
    };
    const title =
      titleOf(model, row, { refText, moduleId: app.module.id }) ||
      pluralTitle(model, app.module.id);
    rememberRecord({ app: app.id, model: model.name, id: row.id, title });
    // d.version: the labels of refs that arrive make a better title.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [row, d.version]);
  return null;
}

function Home({
  apps,
  isAdmin,
  token,
  settings,
  onSettings,
  notify,
  missed,
}: {
  apps: AppT[];
  isAdmin: boolean;
  token: string;
  settings: Settings;
  onSettings: (s: Settings) => void;
  notify: (text: string, tone?: Tone) => void;
  /** The address names something that is not there for this person (U032, U105). */
  missed: boolean;
}) {
  const [q, setQ] = useState("");
  const listed = apps.filter(onLauncher);
  const recent = recentApps()
    .map((id) => listed.find((a) => a.id === id))
    .filter((a): a is AppT => !!a)
    .slice(0, 4);
  const needle = q.trim().toLowerCase();
  // The filter finds an app by the words of its summary too, which the tile does not show.
  const shown = listed.filter((a) =>
    [a.name, appTagline(a.id) ?? "", appBlurb(a)].some((s) => s.toLowerCase().includes(needle)),
  );
  const tile = (a: AppT) => (
    <a key={a.id} className="app-tile card" href={appHref(a)}>
      <AppIcon app={a} size={48} />
      <span className="app-tile-text">
        <strong>{a.name}</strong>
        <small>{appTagline(a.id) ?? appBlurb(a)}</small>
      </span>
    </a>
  );
  return (
    <section className="main panel home">
      <header className="home-head">
        <div>
          <h1>{t("Your apps")}</h1>
          <p className="hint">
            {t("Open an app, or search across all of them from the bar above.")}
          </p>
        </div>
        <div className="searchfield">
          <Icon name="search" size={16} />
          <input
            placeholder={t("Filter apps")}
            aria-label={t("Filter apps")}
            value={q}
            onChange={(e) => setQ(e.target.value)}
          />
        </div>
      </header>
      <div className="home-body">
        {missed && <MissedPage />}
        {isAdmin && !q && (
          <SetupCard
            token={token}
            settings={settings}
            onSettings={onSettings}
            hasContacts={apps.some((a) => a.id === "base")}
            notify={notify}
          />
        )}
        {!q && recent.length > 0 && (
          <section aria-label={t("Recently opened")}>
            <h2 className="overline">{t("Recently opened")}</h2>
            <div className="app-grid small">{recent.map(tile)}</div>
          </section>
        )}
        {q ? (
          <section aria-label={t("Results")}>
            <h2 className="overline">{t("Results")}</h2>
            <div className="app-grid">{shown.map(tile)}</div>
            {shown.length === 0 && <p className="hint">{t("No app matches.")}</p>}
          </section>
        ) : (
          groupApps(listed).map((g) => (
            <section key={g.id} aria-label={t(g.label)}>
              <h2 className="overline">{t(g.label)}</h2>
              <div className="app-grid">{g.apps.map(tile)}</div>
            </section>
          ))
        )}
      </div>
    </section>
  );
}
