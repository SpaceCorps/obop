import { useMemo, useState } from "react";
import { Badge, Button, EmptyState, Icon, Notice, Select, Tabs, panelId, t } from "@obop/ui";
import { productDocsVisible } from "../productDocs.ts";
import { ModuleCard } from "./ModuleCard.tsx";
import { PackageHealth, isNotLoaded } from "./PackageHealth.tsx";
import { DependencyOverview } from "./DependencyOverview.tsx";
import { PlanDialog, UninstallDialog } from "./PlanDialog.tsx";
import { RollbackDialog, UpdateAllDialog } from "./UpdateDialogs.tsx";
import { UploadArea } from "./UploadArea.tsx";
import {
  categoriesOf,
  categoryLabel,
  filterRows,
  keyOf,
  sortRows,
  withUpdates,
  type SortKey,
} from "./status.ts";
import { modulesHref } from "./route.ts";
import { cardText, type View } from "./view.ts";
import type { Row, Tab } from "./types.ts";

/**
 * Customize > Modules: the core version and what it means, Installed / Marketplace / Updates,
 * search, category and sort, one card per module, the dependency overview of the instance, and
 * the upload area. The detail panel lives beside this section (see Customize) and is driven by
 * the same `View`.
 */
export function ModulesPage({
  view,
  guideHref,
  goBuild,
}: {
  view: View;
  guideHref: string;
  goBuild: () => void;
}) {
  const { data, route, core } = view;
  const [q, setQ] = useState("");
  const [category, setCategory] = useState("");
  const [sort, setSort] = useState<SortKey>("name");
  // A new number gives an empty upload box: what was installed from it is done with.
  const [upload, setUpload] = useState(0);
  const tab = route.tab;
  const updates = useMemo(() => withUpdates(data.installed), [data.installed]);
  const source: Row[] =
    tab === "installed" ? data.installed : tab === "marketplace" ? data.market : updates;
  const nameOfRow = (r: Row) => view.nameOf(keyOf(r));
  const shown = sortRows(filterRows(source, q, category, nameOfRow), sort, nameOfRow);
  const cats = useMemo(
    () => categoriesOf([...data.installed, ...data.market]),
    [data.installed, data.market],
  );
  const filtering = q.trim() !== "" || category !== "";
  const offerMarketplace = tab === "installed" && q.trim() !== "";
  const clearFilters = {
    label: t("Clear filters"),
    onClick: () => {
      setQ("");
      setCategory("");
    },
  };
  const cardKind = tab === "marketplace" ? "market" : "installed";
  const ready = updates.filter((r) => r.update_compatible !== false);
  // A count of zero before the lists are there would be wrong.
  const counted = (n: number) => (data.loading ? undefined : n);
  // A healthy report stands below the cards, where its arrival moves nothing being looked at.
  const unhealthy =
    data.health.kind === "error" || (data.health.kind === "ok" && data.health.rows.length > 0);
  const health = <PackageHealth health={data.health} onRetry={() => void data.reload()} />;

  return (
    <div className="stack gap-lg mods">
      <header className="mods-head">
        <div className="mods-head-text">
          <h2>{t("Modules")}</h2>
          <p className="hint">
            {t(
              "Core {version} is the platform every module runs on. A module says which core versions it works with and which other modules it needs, so you see what an install brings along before you confirm it.",
              { version: core || "?" },
            )}
            {productDocsVisible() && (
              <>
                {" "}
                <a className="reflink" href={guideHref}>
                  {t("How to write a custom module?")}
                </a>
              </>
            )}
          </p>
        </div>
        <Badge
          tone="accent"
          dot={false}
          className="mods-core"
          title={t("The running core version")}
        >
          <Icon name="shield-check" size={14} />
          {t("Core {version}", { version: core || "?" })}
        </Badge>
      </header>

      {data.error && (
        <Notice
          tone="danger"
          title={t("Some module information could not be loaded")}
          action={
            <Button size="sm" onClick={() => void data.reload()}>
              {t("Try again")}
            </Button>
          }
        >
          {data.error}
        </Notice>
      )}

      {unhealthy && health}

      <Tabs
        label={t("Modules")}
        idPrefix="mods"
        value={tab}
        onChange={(id: Tab) => view.go({ tab: id, id: "" })}
        tabs={[
          { id: "installed", label: t("Installed"), count: counted(data.installed.length) },
          { id: "marketplace", label: t("Marketplace"), count: counted(data.market.length) },
          { id: "updates", label: t("Updates"), count: counted(updates.length) },
        ]}
      />

      <div
        className="stack gap-lg"
        role="tabpanel"
        id={panelId("mods")}
        aria-labelledby={`mods-tab-${tab}`}
      >
        <div className="mods-toolbar" role="search" aria-label={t("Find a module")}>
          <div className="searchfield mods-search">
            <Icon name="search" size={16} />
            <input
              placeholder={t("Search modules")}
              aria-label={t("Search modules")}
              value={q}
              onChange={(e) => setQ(e.target.value)}
            />
          </div>
          <Select
            label={t("Category")}
            value={category}
            onChange={(e) => setCategory(e.target.value)}
          >
            <option value="">{t("All categories")}</option>
            {cats.map((c) => (
              <option key={c} value={c}>
                {categoryLabel(c)}
              </option>
            ))}
          </Select>
          <Select
            label={t("Sort by")}
            value={sort}
            onChange={(e) => setSort(e.target.value as SortKey)}
          >
            <option value="name">{t("Name")}</option>
            <option value="recent">{t("Recently installed")}</option>
            <option value="needed">{t("Most needed by others")}</option>
          </Select>
        </div>

        {tab === "updates" && !data.loading && updates.length > 0 && (
          <div className="mods-updates-bar">
            <p className="hint">
              {t(
                "{ready} of {total} can be updated now. A module whose update is blocked says why on its card.",
                { ready: ready.length, total: updates.length },
              )}
            </p>
            <Button
              variant="primary"
              icon="arrow-up"
              disabled={ready.length === 0}
              onClick={() => view.actions.onUpdateAll()}
            >
              {t("Update all compatible")}
            </Button>
          </div>
        )}

        {data.loading ? (
          <ul className="mod-grid" aria-busy="true" aria-label={t("Loading modules")}>
            {Array.from({ length: 6 }, (_, i) => (
              <li key={i}>
                <div className="card mod-card skeleton-card" aria-hidden="true">
                  <span className="skeleton-line wide" />
                  <span className="skeleton-line" />
                  <span className="skeleton-line short" />
                </div>
              </li>
            ))}
          </ul>
        ) : shown.length === 0 ? (
          <EmptyState
            icon="plug"
            title={
              offerMarketplace
                ? t("No results found")
                : filtering
                  ? t("No module matches")
                  : tab === "updates"
                    ? t("Everything is up to date")
                    : tab === "marketplace"
                      ? t("The marketplace has nothing to offer")
                      : t("No modules are installed")
            }
            hint={
              filtering
                ? t("Try another word or clear the filters.")
                : tab === "updates"
                  ? t(
                      "When the marketplace offers a newer version of an installed module, it appears here.",
                    )
                  : undefined
            }
            action={
              offerMarketplace
                ? {
                    label: t("Search Marketplace"),
                    onClick: () => {
                      // Keep the search, but don't hide matches behind the installed category.
                      setCategory("");
                      view.go({ tab: "marketplace", id: "" });
                    },
                  }
                : filtering
                  ? clearFilters
                  : undefined
            }
            secondary={offerMarketplace ? clearFilters : undefined}
          />
        ) : (
          <ul className="mod-grid" aria-label={t("Modules")}>
            {shown.map((r) => (
              <li key={`${tab}-${keyOf(r)}`}>
                <ModuleCard
                  row={r}
                  kind={cardKind}
                  title={nameOfRow(r)}
                  summary={cardText(r, view.descriptionOf(r), view.summaryOf(r))}
                  core={core}
                  nameOf={view.nameOf}
                  href={modulesHref({ tab, id: keyOf(r) })}
                  selected={route.id === keyOf(r)}
                  actions={view.actions}
                />
              </li>
            ))}
          </ul>
        )}

        {!unhealthy && health}

        {tab === "installed" && !data.loading && data.installed.length > 0 && (
          <section className="stack" aria-labelledby="mods-overview-h">
            <h3 id="mods-overview-h" className="overline">
              {t("How your modules fit together")}
            </h3>
            <DependencyOverview
              rows={data.installed}
              nameOf={view.nameOf}
              hrefFor={(id) => modulesHref({ tab: "installed", id, panel: "dependencies" })}
            />
          </section>
        )}

        {tab === "marketplace" && (
          <UploadArea
            key={upload}
            token={view.token}
            nameOf={view.nameOf}
            onBuild={goBuild}
            onInstall={(manifest) =>
              view.setDialog({
                kind: "plan",
                request: { manifest },
                title: () => t("Install this package"),
                name: "",
                verb: "install",
              })
            }
          />
        )}
      </div>

      {view.dialog?.kind === "plan" && (
        <PlanDialog
          token={view.token}
          request={view.dialog.request}
          title={view.dialog.title()}
          nameOf={view.nameOf}
          rows={[...data.installed, ...data.market]}
          onClose={() => view.setDialog(null)}
          onDone={(o) => {
            const name = o.rootName || (view.dialog?.kind === "plan" ? view.dialog.name : "");
            const verb = view.dialog?.kind === "plan" ? view.dialog.verb : "install";
            if (view.dialog?.kind === "plan" && "manifest" in view.dialog.request)
              setUpload((n) => n + 1);
            void view.finished(
              o.proposed
                ? t("Waiting for a human to approve")
                : verb === "update"
                  ? t("Updated {name}", { name })
                  : t("Installed {name}", { name }),
              o.proposed ? "info" : "ok",
              !o.proposed && verb === "install" && o.rootId ? { id: o.rootId, name } : undefined,
            );
          }}
        />
      )}
      {view.dialog?.kind === "updateall" && (
        <UpdateAllDialog
          token={view.token}
          rows={updates}
          nameOf={view.nameOf}
          onClose={() => view.setDialog(null)}
          onDone={(o) =>
            void view.finished(
              o.proposed
                ? t("Waiting for a human to approve")
                : t("{count, plural, one {Updated # module} other {Updated # modules}}", {
                    count: o.updated,
                  }),
              o.proposed ? "info" : "ok",
            )
          }
        />
      )}
      {view.dialog?.kind === "rollback" && (
        <RollbackDialog
          token={view.token}
          row={view.dialog.row}
          title={view.nameOf(view.dialog.row.id)}
          onClose={() => view.setDialog(null)}
          onDone={(o) => {
            const name = view.dialog?.kind === "rollback" ? view.nameOf(view.dialog.row.id) : "";
            void view.finished(
              o.proposed ? t("Waiting for a human to approve") : t("Rolled {name} back", { name }),
              o.proposed ? "info" : "ok",
            );
          }}
        />
      )}
      {view.dialog?.kind === "uninstall" && (
        <UninstallDialog
          token={view.token}
          row={view.dialog.row}
          title={nameOfRow(view.dialog.row)}
          nameOf={view.nameOf}
          loaded={!isNotLoaded(data.health, view.dialog.row.id)}
          onClose={() => view.setDialog(null)}
          onDone={() => {
            const name = view.dialog?.kind === "uninstall" ? nameOfRow(view.dialog.row) : "";
            if (route.id === (view.dialog?.kind === "uninstall" ? keyOf(view.dialog.row) : ""))
              view.go({ id: "" });
            void view.finished(t("Removed {name}", { name }));
          }}
        />
      )}
    </div>
  );
}
