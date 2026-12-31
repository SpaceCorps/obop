import { Suspense, lazy, useEffect, useId, useRef, useState } from "react";
import {
  getInstanceCurrency,
  meta,
  resetDamagedSettings,
  updateSettings,
  type AppLayout,
  type ModuleMeta,
  type Settings,
  type Theme,
} from "./api.ts";
import { AppIcon, type App } from "./Chrome.tsx";
import { appTitle } from "./labels.ts";
import { onLauncher } from "./nav.ts";
import { DetailPanel } from "./modules/DetailPanel.tsx";
import { ModulesPage } from "./modules/ModulesPage.tsx";
import type { ModulesRoute } from "./modules/types.ts";
import { useModulesView } from "./modules/view.ts";
import { keyOf } from "./modules/status.ts";
import { IdentityTab } from "./Identity.tsx";
import { MailTab } from "./mail/MailTab.tsx";
import { BuildTab } from "./ModuleBuilder.tsx";
import { SecurityTab } from "./Security.tsx";
import { AiSettings } from "./ai/AiSettings.tsx";
import { UpdatesPage } from "./updates/UpdatesPage.tsx";
import {
  PRODUCT_DOC_TABS,
  holdsMailServers,
  productDocsVisible,
  visibleTabs,
} from "./productDocs.ts";
import { MissedPage } from "./MissedPage.tsx";
import { href } from "./route.ts";
import { MODEL_TABS, TABS } from "./customizeTabs.ts";
import { ContrastReport } from "./brand/ContrastReport.tsx";
import { ACCENTS, applyTheme, hasPersonalTheme, rememberTheme, resolveTheme } from "./theme.ts";
import {
  PALETTES,
  SITE_ACCENT,
  Badge,
  Button,
  Chip,
  ConfirmDialog,
  Icon,
  Notice,
  LanguageSelect,
  RegionSelect,
  Segmented,
  Select,
  Skeleton,
  Switch,
  Tabs,
  compareText,
  fmt,
  isPseudo,
  panelId,
  setInstanceDefaults,
  t,
  useI18n,
  type ToastAction,
} from "@obop/ui";

const GuidePage = lazy(() => import("./Guide.tsx").then((m) => ({ default: m.Guide })));
const GUIDE_LINK = href({ app: "customize", model: "guide", tab: "guide" });

const BrandBook = lazy(() =>
  import("./brand/BrandBook.tsx").then((m) => ({ default: m.BrandBook })),
);

type Props = {
  token: string;
  /** Ends this browser's session (after "sign out everywhere"). */
  onSignOut?: () => void;
  tab: string;
  section: string;
  /** The heading of the guide that the address names. */
  anchor: string;
  apps: App[];
  modules: ModuleMeta[];
  settings: Settings;
  /** What the server holds as settings cannot be read, so `settings` are the defaults. */
  settingsDamaged?: boolean;
  isAdmin: boolean;
  /** Who is signed in (the name the sign-in gave). */
  me?: string;
  /** Where the Modules tab is (its list, the open module and the panel tab). */
  modulesRoute: ModulesRoute;
  goModules: (r: Partial<ModulesRoute>) => void;
  go: (tab: string) => void;
  goSection: (section: string) => void;
  goAnchor: (id: string) => void;
  onSettings: (s: Settings) => void;
  onModulesChanged: () => void;
  notify: (t: string, tone?: "ok" | "error" | "info", opts?: { action?: ToastAction }) => void;
};

/**
 * Scroll the section whose heading reads `text` into view, and keep it there while the sections
 * above it load and push it down (about two seconds), unless the person scrolls first.
 */
export function revealHeading(text: string): () => void {
  let timer = 0;
  let stop = false;
  const started = Date.now();
  const quit = () => {
    stop = true;
  };
  const look = () => {
    if (stop) return;
    const h = [...document.querySelectorAll<HTMLElement>(".content h2, .content h3")].find(
      (x) => x.textContent?.trim() === text,
    );
    if (h) {
      // People's heading shares its line with the New person button: the whole line (U037).
      const row = h.closest<HTMLElement>(".people-head") ?? h;
      // Where "start" puts it: the top of the scrolling panel, or of the window on a phone.
      const top = Math.max(row.closest(".content")?.getBoundingClientRect().top ?? 0, 0);
      if (Math.abs(row.getBoundingClientRect().top - top) > 24)
        row.scrollIntoView({ block: "start" });
    }
    if (Date.now() - started < 2500) timer = window.setTimeout(look, 100);
  };
  addEventListener("wheel", quit, { once: true, passive: true });
  addEventListener("touchstart", quit, { once: true, passive: true });
  addEventListener("keydown", quit, { once: true });
  timer = window.setTimeout(look, 50);
  return () => {
    stop = true;
    window.clearTimeout(timer);
    removeEventListener("wheel", quit);
    removeEventListener("touchstart", quit);
    removeEventListener("keydown", quit);
  };
}

export function Customize(p: Props) {
  // Everyone gets their own theme and the read-only brand book; the rest changes the instance. The
  // Brand book and the Guide go when the instance hides them, and the address of a tab that is not
  // shown opens the first one that is.
  const tabs = visibleTabs(TABS, {
    isAdmin: p.isAdmin,
    docs: productDocsVisible(),
    mail: holdsMailServers(p.modules),
  });
  const byModel = MODEL_TABS[p.tab];
  const asked = byModel?.tab ?? p.tab;
  const known = tabs.some((x) => x.id === asked);
  const tab = known ? asked : tabs[0]!.id;
  // A tab that does not exist opens the first one, and says so (U032). The hidden documents are
  // left out: App sends their address to Theme.
  const missed = !!asked && !known && !PRODUCT_DOC_TABS.includes(asked);
  const heading = byModel?.heading && tab === byModel.tab ? t(byModel.heading) : "";
  useEffect(() => (heading ? revealHeading(heading) : undefined), [heading]);
  const current = tabs.find((x) => x.id === tab)!;
  const view = useModulesView({
    token: p.token,
    enabled: tab === "modules" && p.isAdmin,
    meta: p.modules,
    route: p.modulesRoute,
    go: p.goModules,
    notify: p.notify,
    onChanged: p.onModulesChanged,
  });
  return (
    <>
      <section className="main panel customize" aria-label={t("Customize")}>
        <div className="controlpanel">
          <div className="cp-top">
            <div className="crumbs">
              <span>{t("Customize")}</span>
              <Icon name="chevron-right" size={12} />
              <strong>{t(current.label)}</strong>
            </div>
          </div>
          <Tabs
            label={t("Customize")}
            idPrefix="cz"
            value={tab as (typeof TABS)[number]["id"]}
            onChange={(id) => p.go(id)}
            tabs={tabs.map((x) => ({ id: x.id, label: t(x.label), icon: x.icon }))}
          />
        </div>
        <div
          className="content pad"
          role="tabpanel"
          id={panelId("cz")}
          aria-labelledby={`cz-tab-${tab}`}
        >
          {missed && <MissedPage />}
          {p.isAdmin && p.settingsDamaged && <DamagedSettings {...p} />}
          {tab === "theme" && <ThemeTab {...p} />}
          {tab === "apps" && <AppsTab {...p} />}
          {tab === "identity" && <IdentityTab token={p.token} notify={p.notify} />}
          {tab === "modules" && (
            <ModulesPage view={view} guideHref={GUIDE_LINK} goBuild={() => p.go("build")} />
          )}
          {tab === "updates" && <UpdatesPage token={p.token} notify={p.notify} />}
          {tab === "build" && <BuildTab {...p} />}
          {tab === "security" && <SecurityTab {...p} />}
          {tab === "ai" && (
            <AiSettings token={p.token} apps={p.apps} modules={p.modules} notify={p.notify} />
          )}
          {tab === "mail" && (
            <MailTab
              token={p.token}
              notify={p.notify}
              readsConnections={p.modules.some((m) =>
                m.models.some((x) => x.name === "connection"),
              )}
            />
          )}
          {tab === "guide" && (
            <Suspense fallback={<Skeleton rows={6} cols={3} />}>
              <GuidePage anchor={p.anchor} goAnchor={p.goAnchor} notify={p.notify} />
            </Suspense>
          )}
          {tab === "brand" && (
            <Suspense fallback={<Skeleton rows={6} cols={3} />}>
              <BrandBook section={p.section} goSection={p.goSection} notify={p.notify} />
            </Suspense>
          )}
        </div>
      </section>
      {tab === "modules" && view.selected && (
        <DetailPanel
          key={keyOf(view.selected.row)}
          row={view.selected.row}
          kind={view.selected.kind}
          panel={p.modulesRoute.panel}
          setPanel={(panel) => p.goModules({ panel })}
          onClose={() => p.goModules({ id: "" })}
          core={view.core}
          title={view.nameOf(keyOf(view.selected.row))}
          description={view.descriptionOf(view.selected.row)}
          nameOf={view.nameOf}
          index={view.rowsById}
          hrefFor={view.hrefFor}
          actions={view.actions}
          token={p.token}
        />
      )}
    </>
  );
}

/** The way out when what is stored as settings cannot be read, which no save can mend by itself. */
function DamagedSettings({ token, onSettings, notify }: Props) {
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  const reset = async () => {
    setBusy(true);
    setFailed(false);
    const r = await resetDamagedSettings(token);
    setBusy(false);
    if (r.kind !== "ok") return setFailed(true);
    setAsking(false);
    notify(t("The settings can be saved again"));
    onSettings(r.settings);
  };
  return (
    <>
      <Notice
        tone="warning"
        title={t("The settings of this instance cannot be read")}
        action={
          <Button onClick={() => setAsking(true)}>{t("Start again from the defaults")}</Button>
        }
      >
        {t(
          "What is stored is damaged. Everyone sees the defaults, and no setting can be saved until this is solved.",
        )}
      </Notice>
      {asking && (
        <ConfirmDialog
          title={t("Start again from the defaults?")}
          confirmLabel={t("Start again")}
          busy={busy}
          error={failed ? t("Could not save") : undefined}
          onConfirm={() => void reset()}
          onClose={() => {
            setAsking(false);
            setFailed(false);
          }}
        >
          <p>
            {t(
              "The theme, the order and names of the apps, the language, the sign-in policy and the switches of the assistant have to be set again. Records are not touched.",
            )}
          </p>
        </ConfirmDialog>
      )}
    </>
  );
}

const CURRENCIES = [
  "EUR",
  "USD",
  "GBP",
  "CHF",
  "PLN",
  "SEK",
  "DKK",
  "NOK",
  "CZK",
  "HUF",
  "CAD",
  "AUD",
  "JPY",
];

function LanguageSection({ settings, isAdmin, token, onSettings, notify }: Props) {
  const i18n = useI18n();
  const id = useId();
  // What the server uses now (D95), which is what a new record gets.
  const [currency, setCurrency] = useState(getInstanceCurrency() || settings.currency || "EUR");
  const currencies = CURRENCIES.includes(currency) ? CURRENCIES : [...CURRENCIES, currency];
  const names = new Intl.DisplayNames([isPseudo(i18n.lang) ? "en" : i18n.lang], {
    type: "currency",
  });
  return (
    <section className="stack" aria-labelledby={`${id}-h`}>
      <h3 id={`${id}-h`} className="overline">
        {t("Language & region")}
      </h3>
      <LanguageSelect value={i18n.lang} onChange={(l) => void i18n.setLanguage(l)} />
      <RegionSelect
        value={i18n.region}
        onChange={i18n.setRegion}
        hint={t("Numbers, dates and money, independent of the language.")}
      />
      <p className="hint" aria-live="polite">
        {t("Example: {number} · {date} · {money}", {
          number: fmt.number(1234567.89),
          date: fmt.date("2026-03-05"),
          money: fmt.money(123450),
        })}
      </p>
      {isAdmin && (
        <Select
          label={t("Currency of this instance")}
          hint={t("Used for amounts unless a record has a currency of its own.")}
          value={currency}
          onChange={(e) => setCurrency(e.target.value)}
        >
          {currencies.map((c) => (
            <option key={c} value={c}>
              {c} · {names.of(c)}
            </option>
          ))}
        </Select>
      )}
      <div className="actionrow">
        {i18n.personal && (
          <Button onClick={() => void i18n.resetLanguage()}>{t("Use the instance default")}</Button>
        )}
        {isAdmin && (
          <Button
            onClick={async () => {
              // Only the two keys of this section are written; the rest is what the server holds now.
              const r = await updateSettings(token, () => ({
                ...(isPseudo(i18n.lang) ? {} : { language: i18n.lang }),
                currency,
              }));
              if (r.kind === "ok") {
                onSettings(r.settings);
                // Ask the server what it uses now: its operator may have fixed the currency.
                await meta(token);
                const used = getInstanceCurrency() || currency;
                await setInstanceDefaults({ language: r.settings.language, currency: used });
                if (used === currency) notify(t("Set as the default for everyone"));
                else {
                  setCurrency(used);
                  notify(
                    t("The server is set up to use {currency}, so the currency did not change.", {
                      currency: used,
                    }),
                    "info",
                  );
                }
              } else notify(t("Could not save"), "error");
            }}
          >
            {t("Set instance default")}
          </Button>
        )}
      </div>
    </section>
  );
}

function ThemeTab(props: Props) {
  const { settings, isAdmin, token, onSettings, notify, go } = props;
  const [theme, setTheme] = useState(() => resolveTheme(settings.theme));
  const colorId = useId();
  // A choice is applied and kept at once, like the language below; "Reset mine" is the way back.
  const set = (patch: Theme, say = true) => {
    // A named scheme has its own mode and primary. An explicit override returns to the custom palette.
    if (!patch.palette && (patch.accent || patch.mode)) patch = { ...patch, palette: "" };
    const next = { ...theme, ...patch };
    setTheme(next);
    applyTheme(next); // live: the whole app changes as you pick
    rememberTheme(patch);
    if (say) notify(t("Saved for you"));
  };
  // The colour picker reports every step of a drag (`input`, which React's `onChange` hears) and
  // says once, with its own `change`, that the colour is chosen.
  const custom = useRef<HTMLInputElement>(null);
  useEffect(() => {
    const el = custom.current!;
    const chosen = () => notify(t("Saved for you"));
    el.addEventListener("change", chosen);
    return () => el.removeEventListener("change", chosen);
  }, [notify]);
  return (
    <div className="two theme-tab">
      <div className="stack">
        <section className="stack" aria-label={t("Theme")}>
          <div className="preset-grid">
            {ACCENTS.slice(0, 2).map((a) => (
              <button
                key={a.value}
                className="preset"
                aria-pressed={!theme.palette && theme.accent.toLowerCase() === a.value}
                onClick={() => set({ accent: a.value, mode: "system", radius: "soft" })}
              >
                <span className="preset-colors" aria-hidden="true">
                  {(a.value === SITE_ACCENT
                    ? ["#eef1ee", "#dbe4e2", "#dce3d5", SITE_ACCENT]
                    : ["#f1f1f1", "#ddd", "#aaa", a.value]
                  ).map((c) => (
                    <i key={c} style={{ background: c }} />
                  ))}
                </span>
                {a.value === SITE_ACCENT && productDocsVisible() ? "obop.dev" : t(a.name)}
              </button>
            ))}
          </div>
          <details className="presets">
            <summary>daisyUI · {theme.palette || PALETTES.length}</summary>
            <div className="preset-grid">
              {PALETTES.map((p) => (
                <button
                  key={p.name}
                  className="preset"
                  aria-label={"daisyUI " + p.name}
                  aria-pressed={theme.palette === p.name}
                  onClick={() =>
                    set({ palette: p.name, accent: p.hex, mode: p.mode, radius: "soft" })
                  }
                >
                  <span className="preset-colors" aria-hidden="true">
                    {[p.card, p.primary, p.secondary, p.accent].map((c, i) => (
                      <i key={i} style={{ background: c }} />
                    ))}
                  </span>
                  {p.name}
                </button>
              ))}
            </div>
          </details>
        </section>
        <section className="stack" aria-labelledby={`${colorId}-h`}>
          <h3 id={`${colorId}-h`} className="overline">
            {t("Colour")}
          </h3>
          <div className="swatches">
            {ACCENTS.map((a) => (
              <button
                key={a.value}
                className="swatch"
                style={{ background: a.value }}
                aria-label={t(a.name)}
                title={t(a.name)}
                aria-pressed={!theme.palette && theme.accent.toLowerCase() === a.value}
                onClick={() => set({ accent: a.value })}
              />
            ))}
            <label className="swatch custom" title={t("Custom colour")}>
              <input
                ref={custom}
                type="color"
                value={theme.accent}
                onChange={(e) => set({ accent: e.target.value }, false)}
                aria-label={t("Custom colour")}
              />
            </label>
          </div>
        </section>
        <section className="stack">
          <h3 className="overline">{t("Mode")}</h3>
          <Segmented
            label={t("Mode")}
            value={theme.mode}
            onChange={(mode) => set({ mode })}
            options={[
              { value: "system", label: t("System"), icon: "settings" },
              { value: "light", label: t("Light"), icon: "sun" },
              { value: "dark", label: t("Dark"), icon: "moon" },
            ]}
          />
        </section>
        <section className="stack">
          <h3 className="overline">{t("Density")}</h3>
          <Segmented
            label={t("Density")}
            value={theme.density}
            onChange={(density) => set({ density })}
            options={[
              { value: "comfortable", label: t("Comfortable") },
              { value: "compact", label: t("Compact") },
            ]}
          />
        </section>
        <section className="stack">
          <h3 className="overline">{t("Corners")}</h3>
          <Segmented
            label={t("Corners")}
            value={theme.radius}
            onChange={(radius) => set({ radius })}
            options={[
              { value: "sharp", label: t("Sharp") },
              { value: "soft", label: t("Soft") },
              { value: "round", label: t("Round") },
            ]}
          />
        </section>
        <LanguageSection {...props} />
        <div className="actionrow">
          {isAdmin && (
            <Button
              onClick={async () => {
                const r = await updateSettings(token, () => ({ theme }));
                if (r.kind === "ok") {
                  // First, or the page would be drawn with the person's own older choice on top.
                  rememberTheme(null);
                  onSettings(r.settings);
                  notify(t("Set as the default for everyone"));
                } else notify(t("Could not save"), "error");
              }}
            >
              {t("Set for everyone")}
            </Button>
          )}
          {hasPersonalTheme() && (
            <Button
              variant="ghost"
              onClick={() => {
                rememberTheme(null);
                const next = resolveTheme(settings.theme);
                setTheme(next);
                applyTheme(next);
                notify(t("Back to the instance default"));
              }}
            >
              {t("Reset mine")}
            </Button>
          )}
        </div>
      </div>
      <div className="stack">
        <div className="preview panel" aria-label={t("Preview")}>
          <div className="mini-top">
            <span className="dot" />
            <span className="bar" />
            <span className="mini-av" />
          </div>
          <div className="mini-grid">
            <div className="mini-side" aria-hidden="true">
              <i className="on" />
              <i />
              <i />
              <i />
            </div>
            <div className="mini-body">
              <div className="mini-card">
                <b>{t("Preview")}</b>
                <Badge tone="accent">{t("open")}</Badge>
                <Button variant="primary" size="sm">
                  {t("Primary")}
                </Button>
              </div>
              <div className="mini-card">
                <b>{t("Another card")}</b>
                <Button size="sm">{t("Secondary")}</Button>
              </div>
              <div className="mini-card">
                <Chip tone="accent">{t("Filter")}</Chip>
                <Switch label={t("Switch")} defaultChecked />
              </div>
            </div>
          </div>
        </div>
        {!theme.palette && <ContrastReport accent={theme.accent} />}
        {productDocsVisible() && (
          <>
            <Notice tone="info" title={t("Looking for the rules?")}>
              {t(
                "The Brand book shows every colour, type size, icon and component in the theme you just picked.",
              )}
            </Notice>
            <div>
              <Button iconEnd="arrow-right" onClick={() => go("brand")}>
                {t("Open the Brand book")}
              </Button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

/**
 * The colour of an app. A colour picker reports every step on the way (the browser's `input`, which
 * is what React's `onChange` hears) and says once, with its own `change`, that the choice is made:
 * the steps are only shown, and the choice is saved.
 */
function AppColour({ app, onChoose }: { app: App; onChoose: (color: string) => Promise<unknown> }) {
  const [shown, setShown] = useState<string | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const choose = useRef(onChoose);
  useEffect(() => {
    choose.current = onChoose;
  });
  useEffect(() => {
    const el = input.current!;
    // The chosen colour stays until the save is answered, so the control does not flash the old one.
    const chosen = () => void choose.current(el.value).then(() => setShown(null));
    el.addEventListener("change", chosen);
    return () => el.removeEventListener("change", chosen);
  }, []);
  return (
    <input
      ref={input}
      type="color"
      value={shown ?? (app.color.startsWith("#") ? app.color : "#6d3fd0")}
      aria-label={t("Colour of {name}", { name: app.name })}
      onChange={(e) => setShown(e.target.value)}
    />
  );
}

function AppsTab({ apps, settings, isAdmin, token, onSettings, notify }: Props) {
  // What is typed in a name field and not yet saved, by app. The field shows the app's name
  // otherwise, so it follows the language, a reset of the launcher and a rename saved elsewhere.
  const [typed, setTyped] = useState<Record<string, string>>({});
  // An app that is not on the launcher (D95) has no row: it has no tile to name or hide.
  const real = apps.filter((a) => a.id !== "customize" && onLauncher(a));
  // The order the tab was opened with, so a renamed app does not move away under the person's hands.
  // The arrows and a reset change it.
  const [order, setOrder] = useState(() => real.map((a) => a.id));
  const rows = [
    ...order.flatMap((id) => real.filter((a) => a.id === id)),
    ...real.filter((a) => !order.includes(a.id)),
  ];
  const layout = settings.apps ?? {};
  const hidden = new Set(layout.hidden ?? []);
  // A change is made to the layout the server holds when it is saved, not to the one drawn here.
  const save = async (change: (current: AppLayout) => AppLayout) => {
    const r = await updateSettings(token, (fresh) => ({ apps: change(fresh.apps ?? {}) }));
    if (r.kind === "ok") onSettings(r.settings);
    else notify(t("Could not save"), "error");
    return r.kind === "ok";
  };
  const move = async (i: number, d: number) => {
    const ids = rows.map((a) => a.id);
    const j = i + d;
    if (j < 0 || j >= ids.length) return;
    [ids[i], ids[j]] = [ids[j]!, ids[i]!];
    if (await save((l) => ({ ...l, order: ids }))) setOrder(ids);
  };
  const reset = async () => {
    if (!(await save(() => ({})))) return;
    // The launcher's own order is by name (buildApps).
    const byName = [...real].sort((a, b) => compareText(appTitle(a.module), appTitle(b.module)));
    setOrder(byName.map((a) => a.id));
  };
  const forget = (id: string) =>
    setTyped((m) => Object.fromEntries(Object.entries(m).filter(([other]) => other !== id)));
  // The name is trimmed; an empty one, or the app's own name, takes the own name back.
  const rename = async (a: App, value: string) => {
    const own = appTitle(a.module);
    const name = value.trim() || own;
    if (name !== a.name) {
      const saved = await save((l) => {
        const names = { ...l.names };
        if (name === own) delete names[a.id];
        else names[a.id] = name;
        return { ...l, names };
      });
      if (saved) notify(name === own ? t("{name} has its own name again", { name }) : t("Saved"));
    }
    // Kept until the save is answered, so the field does not flash the old name.
    forget(a.id);
  };
  if (!isAdmin)
    return (
      <Notice tone="info">
        {t("Only an administrator can change the app launcher for everyone.")}
      </Notice>
    );
  return (
    <div className="stack">
      <p className="hint">
        {t("Order, rename, recolour or hide the apps everyone sees in the launcher.")}
      </p>
      <ul className="rows app-rows">
        {rows.map((a, i) => (
          <li key={a.id} className="row app-row">
            <AppIcon app={a} size={36} />
            <input
              value={typed[a.id] ?? a.name}
              aria-label={t("Name of {name}", { name: a.name })}
              onChange={(e) => setTyped((m) => ({ ...m, [a.id]: e.target.value }))}
              onBlur={(e) => void rename(a, e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") e.currentTarget.blur();
                else if (e.key === "Escape") forget(a.id);
              }}
            />
            <AppColour
              app={a}
              onChoose={(color) => save((l) => ({ ...l, colors: { ...l.colors, [a.id]: color } }))}
            />
            <label className="check">
              <input
                type="checkbox"
                checked={!hidden.has(a.id)}
                onChange={(e) => {
                  const shown = e.target.checked;
                  void save((l) => {
                    const others = (l.hidden ?? []).filter((h) => h !== a.id);
                    return { ...l, hidden: shown ? others : [...others, a.id] };
                  });
                }}
              />
              {t("Shown")}
            </label>
            <span className="grow" />
            <Button
              variant="ghost"
              size="sm"
              icon="arrow-up"
              onClick={() => move(i, -1)}
              disabled={i === 0}
              aria-label={t("Move {name} up", { name: a.name })}
            />
            <Button
              variant="ghost"
              size="sm"
              icon="arrow-down"
              onClick={() => move(i, 1)}
              disabled={i === rows.length - 1}
              aria-label={t("Move {name} down", { name: a.name })}
            />
          </li>
        ))}
      </ul>
      <div>
        <Button onClick={reset}>{t("Reset the launcher")}</Button>
      </div>
    </div>
  );
}
