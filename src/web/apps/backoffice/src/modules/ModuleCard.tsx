import { Badge, Button, Icon, t } from "@obop/ui";
import { AppIcon, appHref } from "../Chrome.tsx";
import { useDataIfAny } from "../data.tsx";
import { onLauncher } from "../nav.ts";
import { appColor } from "../theme.ts";
import { CoreBadge, LicenseBadge, MaturityBadge, SourceBadge } from "./badges.tsx";
import { dependencyLine, installState, keyOf } from "./status.ts";
import type { Row } from "./types.ts";

export type CardActions = {
  onInstall: (r: Row) => void;
  onUpdate: (r: Row) => void;
  onUninstall: (r: Row) => void;
  /** Undo the last update (D63). */
  onRollback: (r: Row) => void;
  /** Update every module that can be updated now. */
  onUpdateAll: () => void;
};

/** A link into the module's app, when it has one on the launcher (U044). */
function OpenApp({ row }: { row: Row }) {
  const app = useDataIfAny()?.apps.find((a) => a.id === keyOf(row) && onLauncher(a));
  return app ? (
    <a className="btn small" href={appHref(app)}>
      {t("Open")}
    </a>
  ) : null;
}

/** The buttons of a module, shared by the card and the detail panel. */
export function ModuleButtons({
  row,
  kind,
  actions,
}: {
  row: Row;
  /** `installed` rows come from the installed list, `market` rows from the marketplace. */
  kind: "installed" | "market";
  actions: CardActions;
}) {
  if (kind === "installed") {
    if (row.source === "builtin")
      return (
        <>
          <OpenApp row={row} />
          <span className="hint">{t("Part of the core")}</span>
        </>
      );
    return (
      <>
        <OpenApp row={row} />
        {row.update_available && (
          <Button
            variant={row.update_compatible === false ? "secondary" : "primary"}
            size="sm"
            onClick={() => actions.onUpdate(row)}
          >
            {t("Update to {version}", { version: row.update_available })}
          </Button>
        )}
        {row.rollback_version && row.rollback_available && (
          <Button size="sm" icon="undo" onClick={() => actions.onRollback(row)}>
            {t("Roll back")}
          </Button>
        )}
        <Button size="sm" onClick={() => actions.onUninstall(row)}>
          {t("Uninstall")}
        </Button>
      </>
    );
  }
  const state = installState(row);
  if (state === "installed")
    return (
      <>
        <OpenApp row={row} />
        <Button size="sm" icon="check" disabled>
          {t("Installed")}
        </Button>
      </>
    );
  if (state === "update")
    return (
      <Button variant="primary" size="sm" onClick={() => actions.onUpdate(row)}>
        {t("Update to {version}", { version: row.update_available ?? "" })}
      </Button>
    );
  // Blocked and incompatible modules open the same dialog, which says what stops them.
  return (
    <Button variant="primary" size="sm" onClick={() => actions.onInstall(row)}>
      {t("Install")}
    </Button>
  );
}

/**
 * One module as a card: icon, name, summary, version, author, licence, maturity, whether it works
 * with the running core, where it comes from and how it relates to other modules. The name is the
 * link to the detail panel and stretches over the whole card; the buttons sit above it.
 */
export function ModuleCard({
  row,
  kind,
  title,
  summary,
  core,
  nameOf,
  href,
  selected,
  actions,
}: {
  row: Row;
  kind: "installed" | "market";
  title: string;
  summary: string;
  core: string;
  nameOf: (id: string) => string;
  href: string;
  selected: boolean;
  actions: CardActions;
}) {
  const line = dependencyLine(row, nameOf);
  const version = kind === "market" && row.installed_version ? row.installed_version : row.version;
  return (
    <article className={`card mod-card${selected ? " selected" : ""}`} aria-label={title}>
      <div className="mod-top">
        <AppIcon
          app={{ id: keyOf(row), name: row.name, color: appColor(keyOf(row), undefined, row.name) }}
          size={44}
        />
        <div className="mod-title">
          <h3>
            <a
              className="mod-link"
              href={href}
              data-module={keyOf(row)}
              aria-current={selected ? "true" : undefined}
            >
              {title}
            </a>
          </h3>
          <span className="hint tabular">
            {version}
            {row.author ? ` · ${row.author}` : ""}
          </span>
        </div>
      </div>
      <p className="mod-summary">{summary}</p>
      <div className="mod-badges">
        <LicenseBadge row={row} />
        <MaturityBadge maturity={row.maturity} />
        <CoreBadge row={row} core={core} />
        <SourceBadge source={row.source} />
        {row.launcher === false && row.source !== "builtin" && (
          <Badge tone="neutral" dot={false} className="mod-badge">
            {t("Extension")}
          </Badge>
        )}
      </div>
      <p className="hint mod-deps">{line || t("Needs no other module.")}</p>
      {(row.supported_modules?.length ?? 0) > 0 && (
        <p className="hint mod-deps">
          {t("Works with {modules}", {
            modules: (row.supported_modules ?? []).map((m) => nameOf(m.id) || m.name).join(", "),
          })}
        </p>
      )}
      {kind === "installed" && row.update_available && (
        <p
          className={`mod-update ${row.update_compatible === false ? "blocked" : "ready"}`}
          role="status"
        >
          <Icon name={row.update_compatible === false ? "warning" : "arrow-up"} size={14} />
          {row.update_compatible === false
            ? t("Update to {version} is blocked: {reason}", {
                version: row.update_available,
                reason: row.update_blockers?.[0]?.message ?? "",
              })
            : t("Update to {version} is ready.", { version: row.update_available })}
        </p>
      )}
      <div className="mod-actions">
        <ModuleButtons row={row} kind={kind} actions={actions} />
      </div>
    </article>
  );
}
