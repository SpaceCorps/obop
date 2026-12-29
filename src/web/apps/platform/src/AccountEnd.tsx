import { useEffect, useState, type ReactNode } from "react";
import {
  Button,
  Dialog,
  Input,
  Notice,
  rich,
  t,
  twoFactorMessage,
  useWorded,
  type Factor,
  type TwoFactorApi,
} from "@obop/ui";
import {
  NETWORK,
  deleteAccount,
  deleteAccountWithProvider,
  type AccountEnded,
  type Instance,
} from "./api.ts";
import { ProviderConfirm, type Provider } from "./google.tsx";
import { serverMessage } from "./serverMessage.ts";

const BOLD = { b: (c: ReactNode) => <strong>{c}</strong> };

/** The entry, at the end of what a person can do about their account. */
export function AccountEndEntry({ onStart }: { onStart: () => void }) {
  return (
    <section className="account-end-entry">
      <h3>{t("Delete account")}</h3>
      <p className="hint">
        {t(
          "Deletes your account and its instances, with everything in them. This cannot be undone.",
        )}
      </p>
      <div>
        <Button onClick={onStart}>{t("Delete account")}</Button>
      </div>
    </section>
  );
}

/**
 * The person deletes their account (D115): what goes, what stays, and who they are once more, since
 * none of it can be taken back. An account with a password is asked for it (and for its second
 * factor when it has one); one that signs in with Google has been at Google again, and `proof` is
 * what it came back with.
 */
export function AccountEnd({
  token,
  email,
  instances,
  hasPassword,
  provider = "google",
  twoFactor,
  proof: cameBackWith,
  onClose,
  onEnded,
}: {
  token: string;
  email: string;
  /** Everything of the account that still stands. */
  instances: Instance[];
  hasPassword: boolean;
  provider?: Provider;
  twoFactor: TwoFactorApi;
  proof: string | null;
  onClose: () => void;
  /** The account is gone, or on its way: the session is over. */
  onEnded: (how: AccountEnded) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useWorded();
  // What Google said works once, for ten minutes: an answer that says it is used up sends the
  // person there again.
  const [proof, setProof] = useState(cameBackWith);
  // Whether the account has a second factor. Unknown until it was asked, and asked again when the
  // form is sent and the first answer was lost.
  const [factorOn, setFactorOn] = useState<boolean | null>(null);
  const [recovery, setRecovery] = useState(false);
  useEffect(() => {
    if (!hasPassword) return;
    let live = true;
    void twoFactor.status().then((r) => live && r.ok && setFactorOn(r.value.enabled));
    return () => {
      live = false;
    };
  }, [hasPassword, twoFactor]);

  async function withPassword(f: FormData) {
    let on = factorOn;
    if (on === null) {
      const r = await twoFactor.status();
      if (!r.ok) return setError(() => twoFactorMessage(r));
      on = r.value.enabled;
      setFactorOn(on);
      // The box for the code was not there yet.
      if (on) return setError(() => t("Enter the 6-digit code from your authenticator app."));
    }
    const value = String(f.get("code") ?? "").trim();
    const factor: Factor = !on ? {} : recovery ? { recovery_code: value } : { code: value };
    const r = await deleteAccount(token, String(f.get("password") ?? ""), factor);
    if (r.ok) return onEnded(r.value);
    // A sentence of its own for what this account cannot do; the shared words for the rest.
    setError(() =>
      r.code === "invalid_input" || r.code === "" || r.code === NETWORK
        ? serverMessage(r.error, r.code)
        : twoFactorMessage(r),
    );
  }

  async function withProvider(code: string) {
    const r = await deleteAccountWithProvider(token, code, provider);
    if (r.ok) return onEnded(r.value);
    if (r.status === 401 || r.code === "invalid_input") setProof(null);
    setError(() =>
      r.status === 401
        ? t("That took too long, or was used already. Confirm with {provider} again.", {
            provider: provider === "microsoft" ? "Microsoft" : "Google",
          })
        : serverMessage(r.error, r.code),
    );
  }

  return (
    <Dialog
      title={t("Delete your account?")}
      onClose={busy ? () => {} : onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            {t("Cancel")}
          </Button>
          {(hasPassword || proof) && (
            <Button variant="danger" type="submit" form="account-end" loading={busy}>
              {t("Delete account")}
            </Button>
          )}
        </>
      }
    >
      <form
        id="account-end"
        className="account-end"
        onSubmit={async (e) => {
          e.preventDefault();
          const f = new FormData(e.currentTarget);
          setBusy(true);
          setError(null);
          try {
            if (hasPassword) await withPassword(f);
            else if (proof) await withProvider(proof);
          } finally {
            setBusy(false);
          }
        }}
      >
        <p>{t("This is deleted for good:")}</p>
        <ul>
          <li>{t("Your account {email}. You are signed out everywhere.", { email })}</li>
          {instances.map((i) => (
            <li key={i.id}>
              {i.billing
                ? rich(
                    "The instance <b>{name}</b> with everything in it. Its subscription is cancelled.",
                    { name: i.name },
                    BOLD,
                  )
                : rich("The instance <b>{name}</b> with everything in it.", { name: i.name }, BOLD)}
            </li>
          ))}
        </ul>
        <p>
          {t(
            "This cannot be undone. A record without your name stays: that an instance existed, when, on which plan, and its customer number at the payment service. Backups hold your data until they are replaced.",
          )}
        </p>
        {hasPassword ? (
          <>
            <Input
              label={t("Password")}
              name="password"
              type="password"
              autoComplete="current-password"
              required
              // Not `autoFocus`: the dialog this one replaces gives the focus back to its own opener
              // as it goes, and this mark is what the new dialog looks for afterwards.
              data-autofocus
            />
            {factorOn && (
              <>
                <Input
                  key={recovery ? "recovery" : "code"}
                  label={recovery ? t("Recovery code") : t("6-digit code")}
                  name="code"
                  inputMode={recovery ? undefined : "numeric"}
                  autoComplete={recovery ? "off" : "one-time-code"}
                  pattern={recovery ? undefined : "[0-9 ]*"}
                  maxLength={recovery ? undefined : 7}
                  spellCheck={false}
                  required
                />
                <div>
                  <Button variant="ghost" size="sm" onClick={() => setRecovery(!recovery)}>
                    {recovery ? t("Use an authenticator code") : t("Use a recovery code")}
                  </Button>
                </div>
              </>
            )}
          </>
        ) : proof ? (
          <p>
            {t("{provider} confirmed that it is you.", {
              provider: provider === "microsoft" ? "Microsoft" : "Google",
            })}
          </p>
        ) : (
          <>
            <p>
              {t(
                "You sign in with {provider}. Confirm there that it is you. You then come back here.",
                { provider: provider === "microsoft" ? "Microsoft" : "Google" },
              )}
            </p>
            <div>
              <ProviderConfirm provider={provider} />
            </div>
          </>
        )}
        {error && <Notice tone="danger" title={error} />}
      </form>
    </Dialog>
  );
}

/** What the sign-in page says to a person whose account they have just deleted. */
export function AccountEndedNotice({ how }: { how: AccountEnded }) {
  return (
    <Notice
      tone="success"
      title={how.deleted ? t("Your account is deleted.") : t("Your account is being deleted.")}
    >
      {!how.deleted &&
        t(
          "Its instances are taken down first, which takes a few minutes. You can close this page.",
        )}
    </Notice>
  );
}
