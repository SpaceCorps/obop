import type { ReactNode } from "react";
import { CopyButton, Icon, t } from "@obop/ui";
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
 * The top of a set-up form: the page at the provider where the credentials are made, one click away,
 * then what to choose there and what to copy back. `redirect` adds the address the provider has to be
 * told, for a form that does not show it itself.
 */
export function SetupGuide({ guide, redirect }: { guide: Guide; redirect?: string }) {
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
      {redirect && (
        <div className="setup-guide-redirect">
          <code>{redirect}</code>
          <CopyButton text={redirect} label={t("Copy redirect address")} />
          <p className="hint">
            {t(
              "This is the address of the page you are on. If sign-in later fails with a redirect address mismatch, ask whoever runs the server to set its public address.",
            )}
          </p>
        </div>
      )}
    </div>
  );
}
