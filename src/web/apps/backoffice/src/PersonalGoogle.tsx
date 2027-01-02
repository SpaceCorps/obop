import { useEffect, useState } from "react";
import { Button, Notice, t, useWorded } from "@obop/ui";
import { call } from "./api.ts";

type Status = { connected: boolean; gmail: boolean; calendar: boolean; setup?: string };

export function PersonalGoogle({
  token,
  calendarOnly = false,
}: {
  token: string;
  calendarOnly?: boolean;
}) {
  const [status, setStatus] = useState<Status>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useWorded();
  useEffect(() => {
    let active = true;
    setStatus(undefined);
    void call(token, "personal_google.status").then((r) => {
      if (active && r.kind === "ok") setStatus(r.value as Status);
    });
    return () => {
      active = false;
    };
  }, [token]);
  if (!status) return null;
  async function change(connect: boolean) {
    setBusy(true);
    setError(null);
    const r = await call(
      token,
      connect ? "personal_google.connect" : "personal_google.disconnect",
      connect && calendarOnly ? { calendar_only: true } : {},
    );
    setBusy(false);
    if (r.kind !== "ok") {
      setError(
        r.kind === "error" ? r.message : () => t("Could not start Google consent. Try again."),
      );
      return;
    }
    if (!connect) {
      setStatus({ connected: false, gmail: false, calendar: false });
      return;
    }
    const url = new URL((r.value as { url: string }).url);
    const state = url.searchParams.get("state");
    if (!state || !/^[a-f0-9]{48}$/.test(state)) {
      setError(() => t("Could not start Google consent. Try again."));
      return;
    }
    // The Google callback needs a top-level, same-browser navigation.
    document.cookie =
      "personal_google_state=" +
      state +
      "; Max-Age=600; Path=/oauth/personal-google; SameSite=Lax" +
      (location.protocol === "https:" ? "; Secure" : "");
    window.location.assign(url.href);
  }
  return (
    <section className="stack" aria-labelledby="personal-google">
      <h3 id="personal-google" className="overline">
        {calendarOnly ? t("Google Calendar") : t("Gmail and Google Calendar")}
      </h3>
      <p>
        {status.connected
          ? [
              status.gmail && t("Gmail connected"),
              status.calendar && t("Primary calendar connected"),
            ]
              .filter(Boolean)
              .join(" · ")
          : calendarOnly
            ? t("Show events from your primary Google Calendar.")
            : t(
                "Connect your own Google account to search invoices and check your schedule in chat.",
              )}
      </p>
      <p className="muted">
        {t(
          "Read-only access. The assistant sends requested emails, attachment text and event details to the configured AI service. Answers can remain in chat history.",
        )}
      </p>
      {calendarOnly && status.gmail && (
        <Notice tone="warning">
          {t(
            "Reconnecting here replaces your Gmail connection. Disconnecting removes both permissions.",
          )}
        </Notice>
      )}
      {status.setup && (
        <p lang="en" className="muted">
          {status.setup}
        </p>
      )}
      {error && <Notice tone="danger">{error}</Notice>}
      <div className="row" style={{ flexWrap: "wrap" }}>
        {!status.setup && (
          <Button disabled={busy} onClick={() => void change(true)}>
            {status.connected ? t("Reconnect Google") : t("Connect Google")}
          </Button>
        )}
        {status.connected && (
          <Button disabled={busy} onClick={() => void change(false)}>
            {t("Disconnect Google")}
          </Button>
        )}
      </div>
      {status.connected && (
        <p className="muted">
          <a href="https://myaccount.google.com/permissions" target="_blank" rel="noreferrer">
            {t("Remove access at Google")}
          </a>
          .
        </p>
      )}
    </section>
  );
}
