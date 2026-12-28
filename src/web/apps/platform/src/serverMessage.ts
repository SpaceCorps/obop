// The control plane answers in English. The known messages (docs/DEPLOY.md, the platform crate) are
// mapped to translatable ones; anything else is shown as received.
import { getLang, msg, t } from "@obop/ui";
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

/**
 * A sentence for the error `code` the control plane sends with every refusal (`err()` in
 * obop-http: `unauthorized`, `not_found`, `rate_limited`, `invalid_input`, `error`, and
 * `unavailable` for a database that could not be reached). It is shown when no rule below knows the
 * message, so a person who reads German is never handed an English sentence they cannot read, and
 * a refusal with no message at all still says something (audit SGN13).
 */
const CODE_SENTENCES: Record<string, () => string> = {
  rate_limited: () => t("Too many attempts. Try again in a minute."),
  unauthorized: () => t("You are not signed in"),
  not_found: () => t("That could not be found."),
  invalid_input: () => t("That was not accepted. Check what you entered and try again."),
  error: () => t("Something went wrong. Try again in a moment."),
  unavailable: () => t("The server is busy. Try again in a moment."),
};

type Rule = [RegExp, (m: RegExpExecArray) => string];

const NEEDS_INSTANCE_PASSWORD =
  /^choose a password for the instance: your account (?:signs in with Google and has none|has no password)$/;

/** Whether a refusal says that the account has no password to give the instance it asked for. */
export const needsInstancePassword = (raw: string) => NEEDS_INSTANCE_PASSWORD.test(raw);

const EMAIL_TAKEN = /^user (.+) exists$/;
const WRONG_PASSWORD = /^invalid username or password$/;

/**
 * Whether a refusal is one that a person reads who has an account made with Google and fills in the
 * email form: there is an account with the email, or the password is wrong. It is the same refusal
 * for every account, so it says nothing about this one.
 */
export const mayBeGoogleAccount = (raw: string) =>
  EMAIL_TAKEN.test(raw) || WRONG_PASSWORD.test(raw);

/**
 * The email is the name of the account here, and the shared account code speaks of a "username": a
 * box this app does not have. So this one is worded in English too. It is what a person with a
 * `+` in the address reads, whose address is a valid one.
 */
const NOT_A_NAME = /^username must be letters, digits or \. _ - @$/;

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
  // What the control plane says when an account holds as many instances as its plans allow
  // (`create_instance_with`). The old rule read "an account can have N instances", a sentence the
  // server no longer sends (audit SGN13).
  [
    /^the (\S+) plan allows (\d+) instances?; choose a bigger plan to add more$/,
    (m) =>
      t("Instance limit of the {plan} plan: {count}. Choose a bigger plan to add more.", {
        plan: m[1]!,
        count: Number(m[2]),
      }),
  ],
  [/^choose a plan: solo, team or business$/, () => t("Choose a plan")],
  // A free trial that was refused (`obop-platform/src/trial.rs`, OR-53). The other sentences of
  // that file are not shown here: the app starts a trial only when the plans reply offers one,
  // and has no plan change screen.
  [
    /^you already have a free trial; delete it to start another$/,
    () => t("You already have a free trial. Delete it to start another."),
  ],
  [
    /^free trials are full right now, try again later$/,
    () => t("Free trials are full right now. Try again later."),
  ],
  [
    /^you have started too many trials today, try again tomorrow$/,
    () => t("You have started too many trials today. Try again tomorrow."),
  ],
  [/^the plan is unknown$/, () => t("Choose a plan")],
  // A plan for a free trial that cannot be had now (`obop-platform/src/subscribe.rs`, D115).
  [
    /^this instance already has a plan$/,
    () => t("This instance already has a plan. Reload the page."),
  ],
  [
    /^only a free trial that is running can become a plan$/,
    () => t("Only a free trial that is running can become a plan."),
  ],
  [
    /^a payment for this instance is already on its way; it becomes your plan when the payment arrives$/,
    () =>
      t(
        "A payment for this instance is on its way. It becomes your plan when the payment arrives.",
      ),
  ],
  [/^this free trial has ended$/, () => t("This free trial has ended.")],
  // The end of an account (`obop-platform/src/account_end.rs`, D115).
  [
    /^an administrator account cannot be deleted here$/,
    () => t("An administrator account cannot be deleted here."),
  ],
  [/^this account is being deleted$/, () => t("This account is being deleted.")],
  [
    /^that is not the Google account this account signs in with$/,
    () => t("That is not the Google account you sign in with here."),
  ],
  // An account that signs in with Google has no password to give an instance
  // (`NEEDS_INSTANCE_PASSWORD` in `obop-platform/src/lib.rs`): the form asks for one, and a page
  // that did not know it yet is told, and then asks (`needsInstancePassword`).
  [
    NEEDS_INSTANCE_PASSWORD,
    () => t("Choose the password you will sign in to the instance with: at least 12 characters."),
  ],
  [/^account not found$/, () => t("You are not signed in")],
  [
    /^payment could not be started, try again in a minute$/,
    () => t("The payment could not be started. Try again in a minute."),
  ],
  [
    /^(?:billing is not set up|Billing is not available right now, try again later)$/,
    () => t("Billing is not available right now. Try again later."),
  ],
  // What asking for the payment page of an instance can answer (`pay.rs`, `prices.rs` and
  // `settle.rs` of the platform crate, D114).
  [
    /^Your payment is on its way\. A bank payment can take a few days; your instance is set up when it arrives\.$/,
    () =>
      t(
        "Your payment is on its way. A bank payment can take a few days; your instance is set up when it arrives.",
      ),
  ],
  [
    /^this plan cannot be bought right now, choose another or try again later$/,
    () => t("This plan cannot be bought right now. Choose another or try again later."),
  ],
  [
    /^the instance changed while the change was being made; try again$/,
    () => t("Something changed in the meantime. Try again."),
  ],
  [/^this instance has no subscription yet$/, () => t("This instance has no subscription yet.")],
  [
    NOT_A_NAME,
    () =>
      t(
        "This email address cannot be used here. Only letters, digits and . _ - are allowed before the @.",
      ),
  ],
  // The 503 of a lock or a database that did not answer in time (`unavailable()` in obop-http).
  [/^the server is busy, try again$/, () => t("The server is busy. Try again in a moment.")],
  [
    /^password must be at least 12 characters$/,
    () => t("The password must be at least 12 characters"),
  ],
  [EMAIL_TAKEN, () => t("An account with this email already exists")],
  [WRONG_PASSWORD, () => t("Invalid email or password")],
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

/**
 * A refusal of the control plane in the person's language. `raw` is its `error` text, `code` its
 * `code`. English shows the server's own sentence, with a capital (but for `NOT_A_NAME`). Another
 * language gets the rule for the sentence, else the sentence of the code, else (a code the app does
 * not know) the text as received. A refusal that carries no text still says something, by its code.
 */
export function serverMessage(raw: string | undefined | null, code?: string | null): string {
  const text = raw ?? "";
  const word = CODE_WORDS[text] ?? (code ? CODE_WORDS[code] : undefined);
  if (word) return word();
  if (text && getLang() === "en" && !NOT_A_NAME.test(text))
    return text.charAt(0).toUpperCase() + text.slice(1);
  for (const [re, fn] of RULES) {
    const m = re.exec(text);
    if (m) return fn(m);
  }
  const byCode = code ? CODE_SENTENCES[code] : undefined;
  return byCode ? byCode() : text;
}

const clock = (m: string, s: string) => t("{minutes}m {seconds}s", { minutes: m, seconds: s });

/** The steps of a set-up, as the list of an instance names them. */
export const STEPS = [
  msg("Database"),
  msg("Admin account"),
  msg("Service"),
  msg("Build and start"),
  msg("Address"),
  msg("Ready"),
];

/**
 * The step a phase of the set-up belongs to, as an index into `STEPS`; `null` for a phase this app
 * does not know (a newer control plane), which says nothing about how far the set-up is.
 */
export function phaseStep(raw: string): number | null {
  if (/^Waiting for .+ to resolve/.test(raw)) return 4;
  if (raw.startsWith("Building and starting the service") || raw === "Starting the server")
    return 3;
  switch (raw) {
    case "Creating the service":
      return 2;
    case "Creating your admin account":
      return 1;
    case "":
    case "Queued":
    case "Setting up your instance":
    case "Creating the AI key":
    case "Creating the instance":
    case "Creating the database":
    case "Preparing the database":
      return 0;
    default:
      return null;
  }
}

/** "(4m 05s)" at the end of a phase: how long the background job has been at it. */
const SINCE = / \((\d+)m (\d+)s\)$/;

/** The seconds a phase says it has taken; 0 for one that does not say. */
export function phaseSeconds(raw: string): number {
  const m = SINCE.exec(raw);
  return m ? Number(m[1]) * 60 + Number(m[2]) : 0;
}

/**
 * What the background job reports (English text from the server), in the person's language. The time
 * that some phases carry is left out: the page shows one clock (`phaseSeconds`), and the words are
 * read out when they change, which a time does every few seconds.
 */
export function phaseText(raw: string): string {
  const own = /^Waiting for (\S+) to resolve$/.exec(raw);
  if (own) return t("Waiting for {name} to resolve", { name: own[1]! });
  switch (raw.replace(SINCE, "")) {
    case "Building and starting the service":
      return t("Building and starting the service");
    case "Waiting for the address to resolve":
      return t("Waiting for the address to resolve");
    case "Queued":
      return t("Queued");
    case "Setting up your instance":
      return t("Setting up your instance");
    case "Deleting":
      return t("Deleting");
    case "Creating the AI key":
      return t("Creating the AI key");
    case "Creating the database":
    case "Preparing the database":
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
    case "Stopping the server and removing its data":
      return t("Removing the instance");
    default:
      return raw;
  }
}

export { clock };
