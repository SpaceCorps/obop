import claimImage from "../../../site/public/blog/expense-claims-in-obop/claim.png";
import movesImage from "../../../site/public/blog/inventory-and-stock-moves-in-obop/stock-moves.png";
import signatureImage from "../../../site/public/blog/field-service-jobs-in-obop/sign.png";
import vehiclesImage from "../../../site/public/blog/fleet-vehicles-in-obop/vehicles.png";
import timeOffImage from "../../../site/public/blog/hr-employees-and-leave-in-obop/time-off.png";
import weekGridImage from "../../../site/public/blog/projects-and-timesheets-in-obop/week-grid.png";
import { useEffect, useRef, useState } from "react";
import { Dialog, Icon, Switch, t } from "@obop/ui";
import { call, getCoreVersion, updateSettings, type Settings, type ModuleMeta } from "../api.ts";
import { appTitle } from "../labels.ts";
import type { InstanceUpdate } from "../updates/types.ts";
import { historyFor, newer, project, repository, reportsEnabled } from "./releases.ts";
import "./about.css";

// Ship only reviewed demo pictures. A package's changelog is untrusted text, never
// HTML or a URL to be fetched by the reader's browser.
const demos = new Map([
  ["expenses@0.7.0", claimImage],
  ["inventory@0.8.1", movesImage],
  ["field_service@0.4.0", signatureImage],
  ["fleet@0.4.1", vehiclesImage],
  ["hr@0.7.0", timeOffImage],
]);
const highlights = new Map([
  [
    "0.2.8",
    {
      title: "Show what went wrong",
      body: "Use the bug beside Approvals to mark the page, hide sensitive details or remove the screenshot. GitHub opens a draft for you to review. Published issues are public and sharing cannot be undone. Administrators can enable reporting under Debug above.",
      image: new URL("./report-0.2.8.jpg", import.meta.url).href,
    },
  ],
  [
    "0.2.7",
    {
      title: "Find a theme faster",
      body: "All 35 presets open together in Settings → Theme. Collapse the list when you’re done. Long assistant replies now scroll independently so the message field stays in reach.",
      image: new URL("./themes.jpg", import.meta.url).href,
    },
  ],
  [
    "0.2.6",
    {
      title: "Review time across a whole quarter",
      body: "Switch from a weekly grid to a month or quarter to check hours across projects. Printed invoices now include seller details and VAT, and you can return to earlier assistant conversations from your account.",
      image: weekGridImage,
    },
  ],
]);

type Props = {
  token: string;
  me?: string;
  modules: ModuleMeta[];
  isAdmin: boolean;
  settings: Settings;
  settingsDamaged?: boolean;
  onSettings: (s: Settings) => void;
  anchor: string;
};
function Debug({ token, settings, settingsDamaged, onSettings }: Props) {
  const [saving, setSaving] = useState(false);
  const [failed, setFailed] = useState(false);
  async function change(checked: boolean) {
    setSaving(true);
    setFailed(false);
    const r = await updateSettings(token, () => ({ bug_reports: checked }));
    if (r.kind === "ok") onSettings(r.settings);
    else setFailed(true);
    setSaving(false);
  }
  return (
    <details className="about-debug">
      <summary>{t("Debug")}</summary>
      <Switch
        label={t("Show the bug button for everyone")}
        checked={reportsEnabled(settings)}
        disabled={saving || settingsDamaged}
        onChange={(e) => void change(e.target.checked)}
      />
      <p className="hint">
        {t("Reporters can review their screenshot before sharing it in a public GitHub issue.")}
      </p>
      {failed && <p role="alert">{t("Could not save this setting. Try again.")}</p>}
    </details>
  );
}

function Picture({ src, name }: { src: string; name: string }) {
  const [large, setLarge] = useState(false);
  const alt = t("Screenshot of {name}", { name });
  return (
    <>
      <button
        className="about-demo"
        type="button"
        aria-label={t("Enlarge screenshot of {name}", { name })}
        onClick={() => setLarge(true)}
      >
        <img alt={alt} src={src} loading="lazy" />
        <Icon name="search" size={18} />
      </button>
      {large && (
        <Dialog size="lg" className="about-picture" title={alt} onClose={() => setLarge(false)}>
          <img alt={alt} src={src} />
        </Dialog>
      )}
    </>
  );
}

export function About(p: Props) {
  const version = getCoreVersion();
  const [pending] = useState(() => historyFor(p.me ?? "")?.pending ?? {});
  const [notes, setNotes] = useState("");
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (p.anchor === "whats-new") {
      heading.current?.focus();
      heading.current?.scrollIntoView?.({ block: "start" });
    }
    window.dispatchEvent(new Event("release-notes-read"));
  }, [p.anchor, version, p.modules]);
  useEffect(() => {
    if (!p.isAdmin) return;
    let live = true;
    // Only the already cached feed. Opening About never asks a remote site to check for updates.
    void call(p.token, "instance_update.status").then((r) => {
      if (live && r.kind === "ok")
        setNotes(
          (r.value as InstanceUpdate)?.releases?.find((x) => x.version === version)?.notes ?? "",
        );
    });
    return () => {
      live = false;
    };
  }, [p.token, p.isAdmin, version]);

  const packages = p.modules
    .filter((m) => m.version && !m.versioned_with_core)
    .sort(
      (a, b) =>
        Number(!!pending[b.id]) - Number(!!pending[a.id]) || appTitle(a).localeCompare(appTitle(b)),
    );
  const current = highlights.get(version);
  const product = "obop";
  return (
    <div className="about-page stack gap-lg">
      <section className="about-product">
        <div>
          <h2>
            {product} <span className="about-version">{version}</span>
          </h2>
          <p className="hint">
            SpaceCorps · AGPL-3.0-only ·{" "}
            <a href={project} target="_blank" rel="noreferrer">
              {t("Source code")}
            </a>
          </p>
        </div>
        {p.isAdmin && <Debug {...p} />}
      </section>
      <section className="stack gap-md">
        <h2 ref={heading} tabIndex={-1}>
          {t("What’s new")}
        </h2>
        <article className="about-release">
          <div className="stack gap-sm">
            <span className="overline">
              {product} {pending["@core"] && pending["@core"] + " → "}
              {version}
            </span>
            {current && (
              <div lang="en" className="stack gap-sm">
                <h3>{current.title}</h3>
                <p>{current.body}</p>
              </div>
            )}
            {notes && (
              <details>
                <summary>{t("Release notes")}</summary>
                <p className="about-notes">{notes}</p>
              </details>
            )}
            {version && (
              <a
                href={project + "/releases/tag/v" + encodeURIComponent(version)}
                target="_blank"
                rel="noreferrer"
              >
                {t("Full release notes on GitHub")}
              </a>
            )}
          </div>
          {current && <Picture src={current.image} name={current.title} />}
        </article>
        {packages.length > 0 && <h3>{t("Modules")}</h3>}
        {packages.map((m) => {
          const name = appTitle(m);
          const image = demos.get(m.id + "@" + m.version);
          return (
            <details key={m.id} open={!!pending[m.id]} className="about-module">
              <summary>
                {name}{" "}
                <span className="about-version">
                  {pending[m.id] && pending[m.id] + " → "}
                  {m.version}
                </span>
              </summary>
              <div className="about-release">
                <p className="about-notes">
                  {m.changelog?.trim() || t("No release notes for this version.")}
                </p>
                {image && <Picture src={image} name={name} />}
              </div>
            </details>
          );
        })}
        <details className="about-module" open={!current}>
          <summary>{t("Previous versions")}</summary>
          {[...highlights]
            .filter(([v]) => newer(version, v))
            .map(([v, item]) => (
              <article className="about-release" key={v}>
                <div lang="en" className="stack gap-sm">
                  <span className="overline">
                    {product} {v}
                  </span>
                  <h3>{item.title}</h3>
                  <p>{item.body}</p>
                </div>
                <Picture src={item.image} name={item.title} />
              </article>
            ))}
          <a href={project + "/releases"} target="_blank" rel="noreferrer">
            {repository}
          </a>
        </details>
      </section>
    </div>
  );
}
