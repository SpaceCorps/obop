import { t } from "@obop/ui";

/**
 * Signing in with Google, the browser's half (a request of the owner, 2026-12-22). The person goes
 * to the control plane's `/api/platform/google/start`, which sends them on to Google; Google sends
 * them back to the control plane, which sends them here with the result in the fragment of the
 * address: `#google=<one-time code>` or `#google_error=<word>`. A fragment never reaches a server
 * or a `Referer`; the code is worth nothing to anyone but the browser that went to Google (a cookie
 * that came back with the code is asked for when it is spent), and it is spent once.
 */

/**
 * What the address came back from Google with: the code of a sign-in to spend, the proof that the
 * person who is signed in was there (`GoogleConfirm`), or the reason there is neither.
 */
export type GoogleReturn = { code: string } | { confirm: string } | { error: string };

/**
 * Read the fragment of the address. The control plane writes nothing else after `#google=`,
 * `#google_confirm=` and `#google_error=`, so anything that is not exactly one of the three is not
 * for this and is left alone.
 */
export function readGoogleReturn(hash: string): GoogleReturn | null {
  const m = /^#(google|google_confirm|google_error)=([A-Za-z0-9_-]{1,128})$/.exec(hash);
  if (!m) return null;
  if (m[1] === "google") return { code: m[2]! };
  return m[1] === "google_confirm" ? { confirm: m[2]! } : { error: m[2]! };
}

/**
 * What a failed return from Google says, in the person's language. The words are those the control
 * plane puts after `#google_error=`; a word that is not known reads as a plain failure.
 */
export function googleProblem(word: string): string {
  switch (word) {
    case "cancelled":
      return t("Google sign-in was cancelled.");
    case "exists":
      return t(
        "An account with this email address already exists. Sign in with its email and password.",
      );
    case "another":
      return t(
        "An account with this email address already signs in with another Google account. Continue with that one.",
      );
    case "limited":
      return t("Too many sign-ups from this address. Try again later.");
    case "unavailable":
      return t(
        "Google sign-in is not available right now. Try again in a minute, or use your email and password.",
      );
    case "address":
      return t(
        "This email address cannot be used for an account here. Try another Google account.",
      );
    case "unverified":
      return t("Google has not confirmed this email address, so it cannot be used here.");
    case "not_yours":
      return t("That is not the Google account you sign in with here.");
    default:
      return t("Google sign-in did not work. Try again, or use your email and password.");
  }
}

/** The four-colour mark of Google, as its brand guidelines draw it on a button. */
function GoogleMark() {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 48 48"
      aria-hidden="true"
      focusable="false"
      className="google-mark"
    >
      <path
        fill="#EA4335"
        d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z"
      />
      <path
        fill="#4285F4"
        d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z"
      />
      <path
        fill="#FBBC05"
        d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z"
      />
      <path
        fill="#34A853"
        d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z"
      />
    </svg>
  );
}

/** For a person who is signed in and is asked who they are once more. It signs nobody in. */
export function GoogleConfirm() {
  return (
    <a className="btn google-btn" href="/api/platform/google/confirm">
      <GoogleMark />
      {t("Confirm with Google")}
    </a>
  );
}

/**
 * The button. It is a link: going to Google is a navigation, so it works as one (a new tab, a
 * copied address) and needs no script.
 */
export function GoogleButton() {
  return (
    <a className="btn large google-btn" href="/api/platform/google/start">
      <GoogleMark />
      {t("Continue with Google")}
    </a>
  );
}
