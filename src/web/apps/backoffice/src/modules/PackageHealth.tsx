import { useId } from "react";
import { Button, Icon, Notice, t } from "@obop/ui";
import { serverMessage } from "../serverMessage.ts";

/** One row of `module.not_loaded`: an installed package the answering server has not loaded. */
export type NotLoadedPackage = { id: string; name: string; version: string; reason: string };

/** What the server answered: not yet, a list (empty when nothing is missing), or an error. */
export type Health =
  | { kind: "loading" }
  | { kind: "ok"; rows: NotLoadedPackage[] }
  | { kind: "error"; message: string };

/** Whether the server that answered said that it has not loaded the package `id`. */
export function isNotLoaded(health: Health, id: string): boolean {
  return health.kind === "ok" && health.rows.some((r) => r.id === id);
}

/**
 * Customize > Modules, "Package health": whether every installed package is loaded, and for each
 * one that is not, why (a module it needs is switched off, say). "Nothing is missing" is said only
 * for an empty answer, and only for the one server process that answered (each process answers for
 * itself, and a rolling restart can leave two with different lists); an answer that did not come
 * says that it is not known.
 */
export function PackageHealth({ health, onRetry }: { health: Health; onRetry: () => void }) {
  const id = useId();
  if (health.kind === "loading") return null;
  return (
    <section className="stack mods-health" aria-labelledby={`${id}-h`}>
      <h3 id={`${id}-h`} className="overline">
        {t("Package health")}
      </h3>
      {health.kind === "error" ? (
        <Notice
          tone="danger"
          title={t("It could not be checked whether every installed package is loaded")}
          action={
            <Button size="sm" onClick={onRetry}>
              {t("Try again")}
            </Button>
          }
        >
          {serverMessage(health.message)}
        </Notice>
      ) : health.rows.length === 0 ? (
        <p className="mods-health-ok">
          <Icon name="check-circle" size={16} />
          <span>
            {t(
              "Nothing is missing on the server that answered: every installed package is loaded there.",
            )}
          </span>
        </p>
      ) : (
        <>
          <Notice
            tone="warning"
            title={t(
              "{count, plural, one {# installed package is not loaded} other {# installed packages are not loaded}}",
              { count: health.rows.length },
            )}
          >
            {t(
              "What is stored is kept. The screens and commands of a package stay away until it loads.",
            )}
          </Notice>
          <ul className="mods-notloaded" aria-label={t("Packages that are not loaded")}>
            {health.rows.map((r) => (
              <li key={r.id}>
                <p>
                  <strong>{r.name}</strong> <code>{r.id}</code>{" "}
                  <span className="hint tabular">{r.version}</span>
                </p>
                <p>{serverMessage(r.reason)}</p>
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}
