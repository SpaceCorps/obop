import { useEffect, useState, type ReactNode } from "react";
import { CopyButton, Icon, Notice, t } from "@obop/ui";
import { request } from "./net.ts";
import type { Guide } from "./providerGuides.ts";

/** A link to another company's page. It opens in a new tab and says so, so a half-filled form stays. */
export function ExternalLink({
  href,
  className = "ext-inline",
  children,
}: {
  href: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <a href={href} target="_blank" rel="noopener noreferrer" className={className}>
      {children}
      <Icon name="external" size={14} />
      <span className="sr-only"> {t("(opens in a new tab)")}</span>
    </a>
  );
}

/**
 * The redirect address of an OAuth connection as the server builds it: `OBOP_PUBLIC_URL` followed
 * by `/oauth/callback`, which need not be the host that this page is open on. `unset` when the
 * server has no public address, `unknown` when it did not say.
 */
export type Redirect = { kind: "set"; address: string } | { kind: "unset" } | { kind: "unknown" };

type DriveStatus = { settings?: { redirect_uri?: string | null } };

function redirectFrom(settings: DriveStatus["settings"]): Redirect {
  if (!settings) return { kind: "unknown" };
  const address = settings.redirect_uri;
  return address ? { kind: "set", address } : { kind: "unset" };
}

/**
 * Asks the server for the redirect address of its OAuth connections. The state of the Google Drive
 * page carries it, and it is the same for every OAuth connector. Undefined while it is not wanted or
 * still being read.
 */
export function useServerRedirect(token: string, wanted: boolean): Redirect | undefined {
  const [redirect, setRedirect] = useState<Redirect>();
  useEffect(() => {
    if (!wanted) return;
    let live = true;
    request("/api/drive/status", { headers: { authorization: `Bearer ${token}` } }, { retry: true })
      .then(async (r) => {
        if (!r.ok) throw new Error(String(r.status));
        return ((await r.json()) as DriveStatus).settings;
      })
      .then((settings) => live && setRedirect(redirectFrom(settings)))
      .catch(() => live && setRedirect({ kind: "unknown" }));
    return () => {
      live = false;
    };
  }, [token, wanted]);
  return redirect;
}

function RedirectAddress({ redirect }: { redirect: Redirect }) {
  if (redirect.kind === "unset")
    return (
      <Notice tone="warning" title={t("The public address is not set")}>
        {t(
          "The server does not know its own address, so it cannot start a sign-in. Set OBOP_PUBLIC_URL (for example https://obop.example.com) and restart; the address to register is then that address followed by /oauth/callback.",
        )}
      </Notice>
    );
  return (
    <div className="setup-guide-redirect">
      {redirect.kind === "set" && (
        <>
          <code>{redirect.address}</code>
          <CopyButton text={redirect.address} label={t("Copy redirect address")} />
        </>
      )}
      <p className="hint">
        {redirect.kind === "set"
          ? t(
              "This is the server’s public address followed by /oauth/callback. Register it exactly as shown.",
            )
          : t(
              "The address to register is the server’s public address followed by /oauth/callback.",
            )}
      </p>
    </div>
  );
}

/**
 * The top of a set-up form: the page at the provider where the credentials are made, one click away,
 * then what to choose there and what to copy back. `redirect` adds the address the provider has to be
 * told, for a form that does not show it itself.
 */
export function SetupGuide({ guide, redirect }: { guide: Guide; redirect?: Redirect }) {
  return (
    <div className="setup-guide">
      <div className="setup-guide-links">
        <ExternalLink href={guide.link.href} className="btn primary">
          {guide.link.label}
        </ExternalLink>
        {guide.also?.map((l) => (
          <ExternalLink key={l.href} href={l.href}>
            {l.label}
          </ExternalLink>
        ))}
      </div>
      <ol>
        {guide.steps.map((step) => (
          <li key={step}>{step}</li>
        ))}
      </ol>
      {redirect && <RedirectAddress redirect={redirect} />}
    </div>
  );
}
