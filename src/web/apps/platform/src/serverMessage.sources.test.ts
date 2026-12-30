import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage, type Lang } from "@obop/ui";
import { STEPS, phaseSeconds, phaseStep, phaseText, serverMessage } from "./serverMessage.ts";

// Every sentence the control plane can send a client, and every error code it sends with it, is
// either mapped to a sentence in the person's language or listed here with the reason it is not
// shown. The Rust source is read, so a sentence added or reworded there without a rule here fails
// this test instead of reaching a German or Polish reader in English (D110, audit SGN13).
const LANGS: Lang[] = ["de", "fr", "pl", "fi", "sv", "es"];

const read = (lang: string): Record<string, string> =>
  JSON.parse(readFileSync(new URL(`../locales/${lang}/messages.json`, import.meta.url), "utf8"));
/** English shows the sentence of the server as it came, but for its first letter. */
const capital = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

const rust = (path: string) =>
  readFileSync(new URL(`../../../../crates/kernel/${path}`, import.meta.url), "utf8");

afterEach(async () => {
  await setLanguage("en", false);
});

/** The sentences of the platform crate that can reach a client, as written in the source. */
function sentences(): string[] {
  const src = rust("obop-platform/src/lib.rs");
  const own = src.slice(0, src.indexOf("\n#[cfg(test)]\nmod tests {"));
  expect(own.length, "the non-test part of lib.rs was found").toBeGreaterThan(20_000);
  const literal = `"((?:[^"\\\\]|\\\\.)*)"`;
  const found = new Set<string>();
  // Paying for an instance, what Stripe says of it, and the prices of the plans (D114): files with
  // no tests in them, whose sentences for people are constants.
  const paying = ["pay", "settle", "prices"].map((f) => rust(`obop-platform/src/${f}.rs`));
  for (const [i, text] of paying.entries()) {
    const said = [
      ...text.matchAll(new RegExp(`pub(?:\\(crate\\))? const [A-Z_]+: &str =\\s*${literal}`, "g")),
    ];
    expect(said.length, "the sentences about paying were found").toBe([2, 1, 1][i]);
    for (const m of said) found.add(m[1]!);
  }
  const body = [own, ...paying].join("\n");
  for (const re of [
    new RegExp(`Err\\(\\s*${literal}`, "g"),
    new RegExp(`ok_or\\(\\s*${literal}`, "g"),
    new RegExp(`Err\\(\\s*format!\\(\\s*${literal}`, "g"),
  ])
    for (const m of body.matchAll(re)) found.add(m[1]!.replace(/\\"/g, '"'));
  // Every constant that is a sentence, whatever its name: a list of names here missed
  // `PLAN_NEEDS_SUBSCRIPTION`. One word (a table, a field) is not a sentence.
  const said = [...body.matchAll(new RegExp(`const [A-Z_]+: &str =\\s*${literal}`, "g"))]
    .map((m) => m[1]!.replace(/\\"/g, '"'))
    .filter((s) => s.includes(" "));
  expect(said.length, "the sentences that are constants were found").toBeGreaterThanOrEqual(5);
  for (const s of said) found.add(s);
  // The sentences of a refused free trial are constants of `trial.rs` (OR-53).
  const trial = rust("obop-platform/src/trial.rs");
  const consts = [
    ...trial.matchAll(new RegExp(`pub const [A-Z_]+: &str =\\s*${literal}`, "g")),
  ].filter((m) => m[1]!.includes(" "));
  expect(consts.length, "the trial's sentences were found").toBe(6);
  for (const m of consts) found.add(m[1]!.replace(/\\"/g, '"'));
  // And those of a trial that cannot become a plan now are in `subscribe.rs` (D115): four constants
  // and the refusals written in place. (The phase text among the constants is no refusal.)
  const subscribe = rust("obop-platform/src/subscribe.rs");
  const refusals = [
    ...subscribe.matchAll(
      new RegExp(
        `pub const (?:HAS_A_PLAN|NOT_RUNNING|PAYMENT_ON_ITS_WAY|TRIAL_IS_OVER): &str =\\s*${literal}`,
        "g",
      ),
    ),
  ];
  expect(refusals.length, "the sentences of subscribe.rs were found").toBe(4);
  for (const m of refusals) found.add(m[1]!);
  // The end of an account has three (`account_end.rs`, D115).
  const end = [
    ...rust("obop-platform/src/account_end.rs").matchAll(
      new RegExp(`pub const [A-Z_]+: &str =\\s*${literal}`, "g"),
    ),
  ];
  expect(end.length, "the sentences of account_end.rs were found").toBe(3);
  for (const m of end) found.add(m[1]!);
  for (const m of subscribe.matchAll(new RegExp(`(?:Err|ok_or)\\(\\s*${literal}`, "g")))
    found.add(m[1]!);
  return [...found];
}

/** Shown by the sign-up app: the template as written in Rust, and a sentence it can produce. */
const SHOWN: Record<string, string> = {
  "enter a valid email address": "enter a valid email address",
  "choose a plan: solo, team or business": "choose a plan: solo, team or business",
  "the name {slug} is taken": "the name acme is taken",
  "the {} plan allows {} instance{}; choose a bigger plan to add more":
    "the Solo plan allows 1 instance; choose a bigger plan to add more",
  "not signed in": "not signed in",
  "account not found": "account not found",
  "payment could not be started, try again in a minute":
    "payment could not be started, try again in a minute",
  "Your payment is on its way. A bank payment can take a few days; your instance is set up when it arrives.":
    "Your payment is on its way. A bank payment can take a few days; your instance is set up when it arrives.",
  "this plan cannot be bought right now, choose another or try again later":
    "this plan cannot be bought right now, choose another or try again later",
  "the instance changed while the change was being made; try again":
    "the instance changed while the change was being made; try again",
  "no such instance": "no such instance",
  "the plan is unknown": "the plan is unknown",
  "billing is not set up": "billing is not set up",
  "this instance has no subscription yet": "this instance has no subscription yet",
  "wait until provisioning finishes": "wait until provisioning finishes",
  "Billing is not available right now, try again later":
    "Billing is not available right now, try again later",
  "you already have a free trial; delete it to start another":
    "you already have a free trial; delete it to start another",
  "free trials are full right now, try again later":
    "free trials are full right now, try again later",
  "you have started too many trials today, try again tomorrow":
    "you have started too many trials today, try again tomorrow",
  // An account that signs in with Google has no password to give the instance
  // (`NEEDS_INSTANCE_PASSWORD` in `lib.rs`). The form asks for one; a page that did not know it yet
  // meets the first of these, and then asks.
  "choose a password for the instance: your account has no password":
    "choose a password for the instance: your account has no password",
  "password must be at least 12 characters": "password must be at least 12 characters",
  // A plan for a free trial that cannot be had now (`subscribe.rs`).
  "this instance already has a plan": "this instance already has a plan",
  "only a free trial that is running can become a plan":
    "only a free trial that is running can become a plan",
  "a payment for this instance is already on its way; it becomes your plan when the payment arrives":
    "a payment for this instance is already on its way; it becomes your plan when the payment arrives",
  "this free trial has ended": "this free trial has ended",
  // The end of an account (`account_end.rs`).
  "an administrator account cannot be deleted here":
    "an administrator account cannot be deleted here",
  "this account is being deleted": "this account is being deleted",
  "that is not the Google account this account signs in with":
    "that is not the Google account this account signs in with",
};

/** Not shown by the sign-up app, each with the reason. The code sentence covers a client that does. */
const NOT_SHOWN: Record<string, string> = {
  "industry presets require a trial": "the form only sends an industry with a trial",
  "invalid industry": "the form sends only string catalog keys",
  "the reference key is malformed": "an operator's start-up error of the key ring, never a reply",
  "the reference key could not be made": "an operator's start-up error of the key ring",
  "invalid instance address":
    "launch hides a bad destination behind the same 404 as an unknown instance",
  "no external identity": "launch refuses when the binding has gone and answers 404",
  "no key": "an operator's start-up error of the key ring",
  "the image must be a reference such as ghcr.io/spacecorps/obop:<commit>":
    "the operator command `obop platform upgrade-instances`, not a client reply",
  "no instance {slug}": "the operator command `obop platform upgrade-instances`",
  "the plan can only be changed while the instance is running and its payments are up to date (it is {})":
    "the sign-up app has no plan change screen",
  "the {} plan allows {} instance{}; you have {live}": "the sign-up app has no plan change screen",
  "The plan could not be changed right now; check your payment method in the billing portal and try again later":
    "the sign-up app has no plan change screen",
  "the page is in a state that says nothing":
    "why a payment page could not be closed, in the operator's log",
  "This instance has no subscription, so its plan cannot be changed. For another plan, create a new instance with it.":
    "the sign-up app has no plan change screen",
  "the instance is no longer being set up": "why an attempt stopped, in the operator's log",
  "AI is not set up": "the usage meter hides itself on any error and shows no message",
  "this instance has no AI key": "the usage meter hides itself on any error and shows no message",
  "The AI allowance is not available right now, try again later":
    "the usage meter hides itself on any error and shows no message",
  "autonomy must be 0 (read only), 1 (draft), 2 (assistant) or 3 (full)":
    "the slider sends 0 to 3 only; any other value is a client bug and shows the code's sentence",
  "free trials are not offered here":
    "the app starts a trial only when the plans reply says the server offers one",
  "paid plans are not open yet, start the free trial":
    "the app hides the plan cards while the plans cannot be bought, so it sends no plan; a stale page gets the code's sentence",
  "a free trial has no plan to change": "the sign-up app has no plan change screen",
  "the provisioner stopped unexpectedly":
    "why a service did not get the settings of its plan, in the operator's log",
  "the password chosen for the instance is not on its record":
    "why a set-up stopped, in the operator's log; the person reads the neutral sentence of a failed set-up",
};

describe("the sentences of the control plane", () => {
  it("are all either mapped or listed with the reason they are not shown", () => {
    const missing = sentences().filter((s) => !(s in SHOWN) && !(s in NOT_SHOWN));
    expect(
      missing,
      `a sentence of the platform crate the sign-up app has no rule for. Add a rule to serverMessage.ts, with ` +
        `its translations, and list it in SHOWN; or list it in NOT_SHOWN with the reason`,
    ).toEqual([]);
  });

  it("are all still in the source (no entry of the lists rots)", () => {
    const now = new Set(sentences());
    for (const s of [...Object.keys(SHOWN), ...Object.keys(NOT_SHOWN)])
      expect(now.has(s), `no longer in the platform crate: ${s}`).toBe(true);
  });

  it("are shown as received in English, with a capital", async () => {
    await setLanguage("en", false);
    for (const sample of Object.values(SHOWN))
      expect(serverMessage(sample, "error")).toBe(capital(sample));
  });

  for (const lang of LANGS) {
    it(`${lang}: every shown sentence is a sentence in the language`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      for (const sample of Object.values(SHOWN)) {
        const out = serverMessage(sample, "error");
        expect(out, sample).not.toBe(sample);
        expect(/[{}]/.test(out), `${sample} -> ${out}`).toBe(false);
      }
      // The values of a template come through: the plan and the count of the cap.
      const cap = serverMessage(
        SHOWN["the {} plan allows {} instance{}; choose a bigger plan to add more"]!,
      );
      expect(cap).toContain("Solo");
      expect(cap).toContain("1");
    });
  }
});

// What the background job of an instance reports while it works, as `phase` of the instance: the
// person watches it for minutes. The Rust sources are read, as above.
describe("the phases of a set-up and a deletion", () => {
  /** The phases as written in the source, a `{…}` of `format!` included. */
  function phases(): string[] {
    const literal = `"((?:[^"\\\\]|\\\\.)*)"`;
    const found = new Set<string>();
    for (const file of ["lib", "provision", "sliplane", "recovery", "update", "trial"]) {
      const src = rust(`obop-platform/src/${file}.rs`);
      const body = src.split("\n#[cfg(test)]\nmod tests {")[0]!;
      for (const re of [
        new RegExp(`progress\\(\\s*${literal}`, "g"),
        new RegExp(`progress\\(\\s*&format!\\(\\s*${literal}`, "g"),
        new RegExp(`set_phase\\([^,()]+,\\s*${literal}`, "g"),
        new RegExp(`"phase"(?:\\.into\\(\\))?,\\s*(?:J::from\\()?${literal}`, "g"),
        new RegExp(`const RETRYING: &str =\\s*${literal}`, "g"),
      ])
        for (const m of body.matchAll(re)) if (m[1]) found.add(m[1]);
    }
    return [...found];
  }

  /** Shown while an instance is set up: a phase the source can produce, and its step (`STEPS`). */
  const SET_UP: Record<string, [string, number]> = {
    Queued: ["Queued", 0],
    "Setting up your instance": ["Setting up your instance", 0],
    "Creating the AI key": ["Creating the AI key", 0],
    "Creating the instance": ["Creating the instance", 0],
    "Creating the database": ["Creating the database", 0],
    "Preparing the database": ["Preparing the database", 0],
    "Creating your admin account": ["Creating your admin account", 1],
    "Creating the service": ["Creating the service", 2],
    "Building and starting the service (0m 00s)": ["Building and starting the service (0m 00s)", 3],
    "Building and starting the service ({}m {:02}s)": [
      "Building and starting the service (4m 05s)",
      3,
    ],
    "Starting the server": ["Starting the server", 3],
    "Waiting for the address to resolve ({}m {:02}s)": [
      "Waiting for the address to resolve (0m 10s)",
      4,
    ],
    "Waiting for {name} to resolve": ["Waiting for acme.example.test to resolve", 4],
  };
  /** Shown while an instance is deleted. */
  const DELETION = [
    "Queued",
    "Removing the instance",
    "Removing the service",
    "Removing the database",
    "Stopping the server and removing its data",
  ];
  /**
   * Not shown here: an instance that is updated, or restarted with the settings of its plan, stays
   * `running`, and its row shows no phase (`subscribe.rs` puts its own text over what a restart
   * reports).
   */
  const UPDATE = [
    "Redeploying the instance",
    "Pointing the service at {i}",
    "Changing the settings of the service",
    "Restarting the instance",
    "Restarting with the new settings",
    "Waiting for the instance to answer",
    "Deploying the new version",
    "Waiting for the new version to answer",
    "{}: upgrading to {image}",
    "{}: {ph}",
  ];

  it("are all known to the app, and none of the lists rots", () => {
    const now = phases();
    expect(now.length, "the phases were found").toBeGreaterThan(15);
    const known = [...Object.keys(SET_UP), ...DELETION, ...UPDATE];
    expect(
      now.filter((p) => !known.includes(p)),
      "a phase the sign-up app does not know. Add it to phaseText() and phaseStep()",
    ).toEqual([]);
    expect(
      known.filter((p) => !now.includes(p)),
      "no longer in the sources",
    ).toEqual([]);
  });

  it("each has its step, and the steps only go forward in the order they are reported", () => {
    for (const [p, [sample, step]] of Object.entries(SET_UP)) {
      expect(phaseStep(sample), p).toBe(step);
      expect(step, p).toBeLessThan(STEPS.length - 1);
    }
  });

  it("a phase of a newer control plane has no step, so it does not send the list back", () => {
    expect(phaseStep("Something a later version does")).toBeNull();
  });

  for (const lang of LANGS) {
    it(`${lang}: each is in the language, with its name and without its time`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      for (const sample of [...Object.values(SET_UP).map(([s]) => s), ...DELETION]) {
        const out = phaseText(sample);
        expect(out, sample).not.toBe(sample);
        expect(/[{}]/.test(out), `${sample} -> ${out}`).toBe(false);
      }
      expect(phaseText("Waiting for acme.example.test to resolve")).toContain("acme.example.test");
      const timed = "Building and starting the service (4m 05s)";
      expect(phaseText(timed)).not.toMatch(/\d/);
      expect(phaseSeconds(timed)).toBe(245);
    });
  }
});

describe("the error codes of the control plane", () => {
  const http = rust("obop-http/src/lib.rs");
  const errFn = http.slice(http.indexOf("fn err(status"), http.indexOf("fn err(status") + 1600);
  const CODES = [
    "unauthorized",
    "not_found",
    "rate_limited",
    "invalid_input",
    "error",
    "unavailable",
  ];

  it("are the ones the app knows (read from obop-http)", () => {
    const sent = [...errFn.matchAll(/=>\s*\(\s*"(\w+)"/g)].map((m) => m[1]);
    expect(sent).toEqual(["unauthorized", "not_found", "rate_limited", "invalid_input", "error"]);
    expect(http).toContain('"unavailable"');
  });

  it("each says something in English, even for a refusal with no message", async () => {
    await setLanguage("en", false);
    for (const code of CODES) expect(serverMessage("", code), code).not.toBe("");
    // A server or a database that did not answer in time: what it is, not "something went wrong".
    expect(serverMessage("", "unavailable")).toBe("The server is busy. Try again in a moment.");
    // A message the server sent is shown as received, with a capital.
    expect(serverMessage("that is not allowed", "invalid_input")).toBe("That is not allowed");
  });

  for (const lang of LANGS) {
    it(`${lang}: each code is a sentence in the language, with or without a message`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      for (const code of CODES) {
        const bare = serverMessage("", code);
        expect(bare, code).not.toBe("");
        expect(/[{}]/.test(bare), `${code} -> ${bare}`).toBe(false);
        // An English sentence no rule knows is not shown in English to a reader of ${lang}.
        const unknown = serverMessage("some sentence a later version may add", code);
        expect(unknown, code).toBe(bare);
      }
      expect(serverMessage("", "unavailable")).toBe(serverMessage("storage_busy"));
      // Two codes with the same meaning may share a sentence; the three kinds a person acts on differ.
      const kinds = new Set(
        ["rate_limited", "unauthorized", "invalid_input"].map((c) => serverMessage("", c)),
      );
      expect(kinds.size).toBe(3);
    });
  }

  it("an unknown code and an unknown sentence are shown as received", async () => {
    provideCatalogue("de", read("de"));
    await setLanguage("de", false);
    expect(serverMessage("something new", "a_future_code")).toBe("something new");
    expect(serverMessage("something new")).toBe("something new");
  });
});

describe("the rules of serverMessage.ts", () => {
  // Why a set-up stopped goes to the operator's log and never to a person, who reads one of the
  // sentences of recovery.rs: a rule for such a reason is dead.
  it("has no rule for a reason that only the operator's log gets", () => {
    const src = readFileSync(new URL("./serverMessage.ts", import.meta.url), "utf8");
    for (const [file, reason] of [
      ["sliplane", "the service did not come up in time"],
      ["provision", "the instance did not start listening"],
    ] as const) {
      expect(rust(`obop-platform/src/${file}.rs`)).toContain(`"${reason}"`);
      expect(src).not.toContain(reason);
    }
  });

  it("no longer has the rule for a sentence the server does not send", () => {
    const src = readFileSync(new URL("./serverMessage.ts", import.meta.url), "utf8");
    // A rule is a regular expression that starts with ^; the comment that says why it went may name it.
    expect(src).not.toContain("/^an account can have");
    expect(src).toContain(
      "/^the (\\S+) plan allows (\\d+) instances?; choose a bigger plan to add more$/",
    );
    expect(rust("obop-platform/src/lib.rs")).not.toContain("an account can have");
  });
});

// Two sentences the sign-up reaches that are not in the platform crate's lib.rs: the username check
// of obop-auth (the sign-up app sends an email as the username) and the busy 503 of obop-http.
describe("the sentences of the other crates the sign-up reaches", () => {
  const FROM_AUTH = "username must be letters, digits or . _ - @";
  const FROM_HTTP = "the server is busy, try again";

  it("are still written that way in their sources", () => {
    expect(rust("obop-auth/src/lib.rs")).toContain(`"${FROM_AUTH}"`);
    expect(rust("obop-http/src/lib.rs")).toContain(`"${FROM_HTTP}"`);
  });

  it("in English: the busy one as received, with a capital, the other without a username nobody was asked for", async () => {
    await setLanguage("en", false);
    expect(serverMessage(FROM_HTTP, "unavailable")).toBe(capital(FROM_HTTP));
    expect(serverMessage(FROM_AUTH, "invalid_input")).toBe(
      "This email address cannot be used here. Only letters, digits and . _ - are allowed before the @.",
    );
  });

  for (const lang of LANGS) {
    it(`${lang}: both are sentences in the language`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      for (const [raw, code] of [
        [FROM_AUTH, "invalid_input"],
        [FROM_HTTP, "unavailable"],
      ] as const) {
        const out = serverMessage(raw, code);
        expect(out, raw).not.toBe(raw);
        expect(/[{}]/.test(out), `${raw} -> ${out}`).toBe(false);
      }
    });
  }
});
