import { useCallback, useEffect, useId, useRef, useState } from "react";
import {
  Badge,
  Button,
  ConfirmDialog,
  Dialog,
  Input,
  Notice,
  Switch,
  Textarea,
  t,
  useWorded,
} from "@obop/ui";
import { call } from "./api.ts";
import { googleSignInGuide } from "./providerGuides.ts";
import { SetupGuide } from "./ProviderSetup.tsx";
import { Refusal } from "./Refusal.tsx";
import { account, type Notify } from "./SecurityAccount.tsx";
import { serverMessage } from "./serverMessage.ts";
import { copyText } from "./signLinks.ts";
import { redirectAddress } from "./SsoAdmin.tsx";

/* Customize > Security: "Sign in with Google" for administrators (D125). One Google OAuth client,
   set up, switched, changed and removed with the commands of the model `google_sign_in`
   (`list`, `configure`, `clear`). Connecting a person to a Google address is a dialog of People
   (`PeopleSso.tsx`). As for Microsoft, the client secret goes to the server once and is never
   read back (the server answers `secret_set` and nothing more). */

/** What the server says about the Google client (`google_sign_in.list`). */
export type GoogleProvider = {
  client_id: string;
  enabled: boolean;
  secret_set: boolean;
  /** The Workspace domains that may sign in, separated by commas; empty: every connected account. */
  allowed_domains: string;
};

export type GoogleState =
  | { kind: "loading" }
  | { kind: "none" }
  | { kind: "set"; provider: GoogleProvider }
  /** The instance cannot say (an old server without the model, or a failure). */
  | { kind: "unknown"; absent: boolean };

const CLIENT_ID = /^[A-Za-z0-9._-]+\.apps\.googleusercontent\.com$/;
/** Whether `s` looks like the client id of a Google OAuth client, the way the server reads one. */
export const isGoogleClientId = (s: string) => s.trim().length <= 200 && CLIENT_ID.test(s.trim());

/** The client of this instance, or what stops us from knowing it. */
export async function readGoogle(token: string): Promise<GoogleState> {
  const r = await call(token, "google_sign_in.list", {});
  if (r.kind !== "ok") return { kind: "unknown", absent: r.kind === "error" && r.status === 404 };
  const rows = Array.isArray(r.value)
    ? r.value
    : ((r.value as { rows?: unknown[] } | null)?.rows ?? []);
  const row = rows[0] as Partial<GoogleProvider> | undefined;
  if (!row) return { kind: "none" };
  return {
    kind: "set",
    provider: {
      client_id: String(row.client_id ?? ""),
      enabled: row.enabled === true,
      secret_set: row.secret_set === true,
      allowed_domains: String(row.allowed_domains ?? ""),
    },
  };
}

/** How many connected accounts have no password, or null when the list could not be read. */
async function countWithoutPassword(token: string): Promise<number | null> {
  const r = await account<{ users: { passwordless?: boolean; google_state?: string }[] }>(
    token,
    "GET",
    "/users",
  );
  return r.ok
    ? r.value.users.filter((u) => u.passwordless === true && u.google_state === "connected").length
    : null;
}

const withoutPassword = (count: number) =>
  t(
    "{count, plural, one {# person has no password and cannot sign in without Google.} other {# people have no password and cannot sign in without Google.}}",
    { count },
  );

/** The server's refusal in the language shown now, or the fallback sentence. */
function refusal(r: { kind: string; message?: string }, fallback: () => string): string {
  return (r.kind === "error" && r.message && serverMessage(r.message)) || fallback();
}

/** The set-up and change form. */
function GoogleFormDialog({
  token,
  provider,
  onClose,
  onSaved,
}: {
  token: string;
  provider: GoogleProvider | null;
  onClose: () => void;
  onSaved: () => void;
}) {
  const [clientId, setClientId] = useState(provider?.client_id ?? "");
  const [secret, setSecret] = useState("");
  const [domains, setDomains] = useState(provider?.allowed_domains ?? "");
  const [asked, setAsked] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useWorded();
  const address = useRef<HTMLTextAreaElement>(null);
  const addressHint = useId();
  const form = useRef<HTMLFormElement>(null);
  const inflight = useRef(false);
  const [copied, setCopied] = useState<"ok" | "failed" | null>(null);
  const stored = provider?.secret_set === true;

  const clientError =
    asked && !isGoogleClientId(clientId)
      ? t("This is not a Google client ID: it ends in .apps.googleusercontent.com.")
      : undefined;
  const secretError =
    asked && !stored && secret.trim() === "" ? t("Enter the client secret.") : undefined;
  useEffect(() => {
    if (attempt > 0) form.current?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus();
  }, [attempt]);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(null), 4000);
    return () => clearTimeout(timer);
  }, [copied]);

  async function save() {
    if (inflight.current) return;
    setAsked(true);
    if (!isGoogleClientId(clientId) || (!stored && secret.trim() === "")) {
      setAttempt((a) => a + 1);
      return;
    }
    inflight.current = true;
    setBusy(true);
    setError(null);
    const r = await call(token, "google_sign_in.configure", {
      client_id: clientId.trim(),
      // Left empty on a change: the server keeps the sealed secret it has.
      ...(secret.trim() === "" ? {} : { client_secret: secret.trim() }),
      // Always sent: an emptied field means every connected account.
      allowed_domains: domains.trim(),
    });
    inflight.current = false;
    setBusy(false);
    if (r.kind === "ok") {
      setSecret("");
      onSaved();
      onClose();
    } else setError(() => refusal(r, () => t("Could not save the Google sign-in.")));
  }

  async function copy() {
    setCopied((await copyText(redirectAddress(), address.current)) ? "ok" : "failed");
  }

  return (
    <Dialog
      title={provider ? t("Change Google sign-in") : t("Set up Google sign-in")}
      size="md"
      onClose={busy ? () => {} : onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            {t("Cancel")}
          </Button>
          <Button variant="primary" loading={busy} onClick={() => void save()}>
            {t("Save")}
          </Button>
        </>
      }
    >
      <form
        ref={form}
        className="stack"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <SetupGuide guide={googleSignInGuide()} />
        <div className="sso-address">
          <div className="sso-address-row">
            <Textarea
              ref={address}
              label={t("Redirect address")}
              aria-describedby={addressHint}
              value={redirectAddress()}
              readOnly
              rows={2}
              spellCheck={false}
            />
            <Button aria-label={t("Copy redirect address")} onClick={() => void copy()}>
              {t("Copy")}
            </Button>
          </div>
          <p className="hint" id={addressHint}>
            {`${t(
              "In the Google Cloud console, create an OAuth client of the type Web application and add this as an authorised redirect URI. It must be the address people type to reach this instance.",
            )} ${t(
              "This is the address of the page you are on. If sign-in later fails with a redirect address mismatch, ask whoever runs the server to set its public address.",
            )}`}
          </p>
          <span className="hint" role="status">
            {copied === "ok"
              ? t("Copied")
              : copied === "failed"
                ? t("Could not copy. Select the address and copy it.")
                : ""}
          </span>
        </div>
        <Input
          label={t("Client ID")}
          hint={t("Copy it from the OAuth client. It ends in .apps.googleusercontent.com.")}
          value={clientId}
          onChange={(e) => setClientId(e.target.value)}
          error={clientError}
          autoComplete="off"
          spellCheck={false}
          required
        />
        <Input
          label={t("Client secret")}
          hint={
            stored
              ? t("Leave empty to keep the stored secret.")
              : t("From the same OAuth client. It is stored encrypted and never shown again.")
          }
          type="password"
          value={secret}
          onChange={(e) => setSecret(e.target.value)}
          error={secretError}
          autoComplete="new-password"
          data-1p-ignore
          data-lpignore="true"
          spellCheck={false}
          required={!stored}
        />
        <Input
          label={t("Allowed domains (optional)")}
          hint={t(
            "Google Workspace domains, separated by commas, for example example.com. Leave empty to allow every Google account you connect.",
          )}
          value={domains}
          onChange={(e) => setDomains(e.target.value)}
          autoComplete="off"
          spellCheck={false}
        />
        {error && <Refusal message={error} />}
      </form>
    </Dialog>
  );
}

/** Administrators: set up Sign in with Google. Shown after the Microsoft sign-in. */
export function GoogleSignInSection({
  token,
  notify,
  onChanged,
  refreshKey = 0,
}: {
  token: string;
  notify: Notify;
  /** Called after a change, so that People shows the column when there is something to show. */
  onChanged?: () => void;
  refreshKey?: number;
}) {
  const id = useId();
  const [state, setState] = useState<GoogleState>({ kind: "loading" });
  const [editing, setEditing] = useState(false);
  const [busy, setBusy] = useState(false);
  const [removeError, setRemoveError] = useWorded();
  // The question before the button leaves the sign-in page or the client is removed; `people` is
  // how many have no password (null: not known).
  const [asking, setAsking] = useState<{ what: "off" | "remove"; people: number | null } | null>(
    null,
  );
  const heading = useRef<HTMLHeadingElement>(null);
  const [focusHeading, setFocusHeading] = useState(0);

  const load = useCallback(async () => setState(await readGoogle(token)), [token]);
  useEffect(() => void load(), [load, refreshKey]);
  useEffect(() => {
    if (focusHeading > 0) heading.current?.focus();
  }, [focusHeading]);

  if (state.kind === "loading" || (state.kind === "unknown" && state.absent)) return null;
  const provider = state.kind === "set" ? state.provider : null;

  async function ask(what: "off" | "remove") {
    setRemoveError(null);
    setBusy(true);
    const people = await countWithoutPassword(token);
    setBusy(false);
    // Turning the button off with nobody stranded needs no question.
    if (what === "off" && people === 0) return apply(false);
    setAsking({ what, people });
  }

  async function apply(on: boolean) {
    if (!provider) return;
    setBusy(true);
    const r = await call(token, "google_sign_in.configure", {
      client_id: provider.client_id,
      enabled: on,
    });
    setBusy(false);
    if (r.kind === "ok") notify(on ? t("Google sign-in is on.") : t("Google sign-in is off."));
    else
      notify(
        refusal(r, () => t("Could not save the Google sign-in.")),
        "error",
      );
    await load();
    if (r.kind === "ok") onChanged?.();
  }

  async function remove() {
    setBusy(true);
    setRemoveError(null);
    const r = await call(token, "google_sign_in.clear", {});
    setBusy(false);
    if (r.kind === "ok") {
      setAsking(null);
      notify(t("Google sign-in removed."));
      await load();
      setFocusHeading((k) => k + 1);
      onChanged?.();
    } else setRemoveError(() => refusal(r, () => t("Could not remove the Google sign-in.")));
  }

  return (
    <section className="stack" aria-labelledby={`${id}-h`}>
      <div className="people-head">
        <h3 id={`${id}-h`} ref={heading} tabIndex={-1} className="overline">
          {t("Sign in with Google")}
        </h3>
        {state.kind !== "unknown" && (
          <Badge tone={!provider ? "neutral" : provider.enabled ? "success" : "warning"}>
            {!provider ? t("Not set up") : provider.enabled ? t("On") : t("Off")}
          </Badge>
        )}
      </div>
      <p className="hint">
        {t(
          "People sign in with their Google account. It creates no account and gives no permission: connect each person under People.",
        )}
      </p>
      {state.kind === "unknown" && (
        <Notice tone="warning" title={t("Sign in with Google")}>
          {t("Google sign-in could not be loaded. Try again.")}{" "}
          <Button size="sm" onClick={() => void load()}>
            {t("Try again")}
          </Button>
        </Notice>
      )}
      {state.kind === "none" && (
        <div className="actionrow">
          <Button variant="primary" onClick={() => setEditing(true)}>
            {t("Set up Google sign-in")}
          </Button>
        </div>
      )}
      {provider && (
        <>
          <dl className="sso-summary">
            <div>
              <dt>{t("Client ID")}</dt>
              <dd>
                <code>{provider.client_id}</code>
              </dd>
            </div>
            <div>
              <dt>{t("Client secret")}</dt>
              <dd>{provider.secret_set ? t("Stored") : t("Not stored")}</dd>
            </div>
            <div>
              <dt>{t("Allowed domains")}</dt>
              <dd>{provider.allowed_domains || t("Any connected account")}</dd>
            </div>
          </dl>
          <Switch
            label={t("Show the button on the sign-in page")}
            checked={provider.enabled}
            disabled={busy}
            onChange={(e) => void (e.target.checked ? apply(true) : ask("off"))}
          />
          <div className="actionrow sso-actions">
            <Button variant="ghost" onClick={() => setEditing(true)}>
              {t("Change settings")}
            </Button>
            <Button variant="ghost" className="danger-text" onClick={() => void ask("remove")}>
              {t("Remove")}
            </Button>
          </div>
        </>
      )}
      {editing && (
        <GoogleFormDialog
          token={token}
          provider={provider}
          onClose={() => setEditing(false)}
          onSaved={() => {
            notify(
              provider === null
                ? t("Google sign-in saved. The button is on: now connect each person under People.")
                : t("Google sign-in saved."),
            );
            void load().then(() => provider === null && setFocusHeading((k) => k + 1));
            onChanged?.();
          }}
        />
      )}
      {asking?.what === "remove" && (
        <ConfirmDialog
          title={t("Remove Google sign-in?")}
          confirmLabel={t("Remove")}
          busy={busy}
          onConfirm={() => void remove()}
          onClose={() => setAsking(null)}
        >
          <div className="stack">
            <p>{t("The button leaves the sign-in page. Connections stay.")}</p>
            {asking.people !== null && asking.people > 0 && <p>{withoutPassword(asking.people)}</p>}
            {removeError && <Refusal message={removeError} />}
          </div>
        </ConfirmDialog>
      )}
      {asking?.what === "off" && (
        <ConfirmDialog
          title={t("Turn off Google sign-in?")}
          confirmLabel={t("Turn off")}
          busy={busy}
          onConfirm={() => void apply(false).then(() => setAsking(null))}
          onClose={() => setAsking(null)}
        >
          <div className="stack">
            <p>{t("The button leaves the sign-in page.")}</p>
            {asking.people !== null && asking.people > 0 && <p>{withoutPassword(asking.people)}</p>}
          </div>
        </ConfirmDialog>
      )}
    </section>
  );
}
