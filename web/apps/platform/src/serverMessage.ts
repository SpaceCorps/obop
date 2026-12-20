// The control plane answers in English. The known messages (docs/DEPLOY.md, the platform crate) are
// mapped to translatable ones; anything else is shown as received.
import { getLang, t } from "@obop/ui";
import type { NameProblem } from "./names.ts";

/**
 * The code words that are not sentences, in the person's language. The server sends
 * `storage_busy` as the error of a 503 (D74), and `api.ts` says `network` when no answer came at
 * all: a code, not a sentence, so English shows a sentence too.
 */
const CODE_WORDS: Record<string, () => string> = {
  storage_busy: () => t("The server is busy. Try again in a moment."),
  storage_unavailable: () => t("The database cannot be reached right now. Try again in a moment."),
  storage_timeout: () =>
    t("The database took too long to answer. Try again, or ask for less at once."),
  network: () => t("The server cannot be reached. Check your connection and try again."),
};

/** Why a name is refused, in the person's language: the server's refusal and the live check. */
export function nameProblem(problem: NameProblem): string {
  switch (problem) {
    case "length":
      return t("The name must be 3 to 30 letters, digits or hyphens");
    case "characters":
      return t(
        "The name can only use the letters a to z (accents such as ä and é are fine), digits and hyphens",
      );
    case "reserved":
      return t("That name is reserved. Choose another.");
    case "too_long":
      return t("The name is too long (80 characters at most)");
  }
}

type Rule = [RegExp, (m: RegExpExecArray) => string];

const RULES: Rule[] = [
  [/^enter a valid email address$/, () => t("Enter a valid email address")],
  [/^name must be 3 to 30 letters, digits or hyphens$/, () => nameProblem("length")],
  [
    /^name can only use the letters a to z \(accents such as ä and é are fine\), digits and hyphens$/,
    () => nameProblem("characters"),
  ],
  [/^that name is reserved, choose another$/, () => nameProblem("reserved")],
  [/^the name is too long \(80 characters at most\)$/, () => nameProblem("too_long")],
  [/^the name (\S+) is taken$/, (m) => t("The name {name} is taken", { name: m[1]! })],
  [
    /^an account can have (\d+) instances$/,
    (m) => t("An account can have {count} instances", { count: Number(m[1]) }),
  ],
  [
    /^password must be at least 12 characters$/,
    () => t("The password must be at least 12 characters"),
  ],
  [/^user (.+) exists$/, () => t("An account with this email already exists")],
  [/^invalid username or password$/, () => t("Invalid email or password")],
  [
    /^too many attempts, try again in a minute$/,
    () => t("Too many attempts. Try again in a minute."),
  ],
  [
    /^too many sign-ups from this address, try again later$/,
    () => t("Too many sign-ups from this address. Try again later."),
  ],
  [/^not signed in$/, () => t("You are not signed in")],
  [/^no such instance$/, () => t("There is no such instance")],
  [/^wait until provisioning finishes$/, () => t("Wait until the setup has finished")],
  [/^the service did not come up in time$/, () => t("The service did not come up in time")],
  [/^the instance did not start listening$/, () => t("The instance did not start")],
  // What the control plane tells a person when a set-up or a deletion was given up: neutral
  // sentences, never the reason (that stays in the operator's log; D110, audit PRX2, PRX10).
  [
    /^Setup failed\. Your subscription was cancelled, so nothing more is charged\. The first payment has to be refunded by the operator; this is flagged\.$/,
    () =>
      t(
        "Setup failed. Your subscription was cancelled, so nothing more is charged. The first payment has to be refunded by the operator; this is flagged.",
      ),
  ],
  [
    /^Setup failed\. Your subscription is being cancelled, so nothing more is charged\. The first payment has to be refunded by the operator; this is flagged\.$/,
    () =>
      t(
        "Setup failed. Your subscription is being cancelled, so nothing more is charged. The first payment has to be refunded by the operator; this is flagged.",
      ),
  ],
  [
    /^Setup failed\. Delete this instance and create it again\.$/,
    () => t("Setup failed. Delete this instance and create it again."),
  ],
  [
    /^Deleting failed\. Try again in a few minutes\.$/,
    () => t("Deleting failed. Try again in a few minutes."),
  ],
];

export function serverMessage(raw: string | undefined | null): string {
  if (!raw) return "";
  const word = CODE_WORDS[raw];
  if (word) return word();
  if (getLang() === "en") return raw;
  for (const [re, fn] of RULES) {
    const m = re.exec(raw);
    if (m) return fn(m);
  }
  return raw;
}

const clock = (m: string, s: string) => t("{minutes}m {seconds}s", { minutes: m, seconds: s });

/** What the background job reports (English text from the server), in the person's language. */
export function phaseText(raw: string): string {
  const timed =
    /^(Building and starting the service|Waiting for the address to resolve) \((\d+)m (\d+)s\)$/.exec(
      raw,
    );
  if (timed) {
    const time = clock(timed[2]!, timed[3]!);
    return timed[1]!.startsWith("Building")
      ? t("Building and starting the service ({time})", { time })
      : t("Waiting for the address to resolve ({time})", { time });
  }
  switch (raw) {
    case "Queued":
      return t("Queued");
    case "Setting up your instance":
      return t("Setting up your instance");
    case "Deleting":
      return t("Deleting");
    case "Creating the database":
      return t("Creating the database");
    case "Creating your admin account":
      return t("Creating your admin account");
    case "Creating the service":
      return t("Creating the service");
    case "Creating the instance":
      return t("Creating the instance");
    case "Starting the server":
      return t("Starting the server");
    case "Removing the service":
      return t("Removing the service");
    case "Removing the database":
      return t("Removing the database");
    case "Removing the instance":
      return t("Removing the instance");
    default:
      return raw;
  }
}

export { clock };
