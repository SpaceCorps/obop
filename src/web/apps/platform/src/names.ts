// The one rule for an instance name, as the server applies it (the platform crate,
// `crates/kernel/obop-platform/src/names.rs`): the sign-up app shows the address a name becomes
// and the reason a name is refused before anything is paid (D110, audit SGN9). Both sides are
// tested against `names.fixtures.json`; change the rule in both places and in the fixtures.
//
// A name becomes the address part `<slug>`: lowercase letters a to z, digits and single hyphens,
// 3 to 30 characters. Accented Latin letters are folded to plain ones (ä to a, ß to ss), also
// when written as the letter and a combining accent. Spaces and ASCII punctuation become a
// hyphen. Any other character (Cyrillic, Greek, CJK, symbols) is refused, because turning it
// into a hyphen silently would give the person an address that looks nothing like what they
// typed.

/** Shortest and longest address part. */
export const SLUG_MIN = 3;
export const SLUG_MAX = 30;
/** The longest name as typed, in characters (it is shown in the list of instances). */
export const NAME_MAX = 80;

/** Names no instance may take: the control plane's own addresses and the ones people expect. */
export const RESERVED: readonly string[] = [
  "www",
  "app",
  "api",
  "admin",
  "administrator",
  "root",
  "status",
  "community",
  "forum",
  "docs",
  "blog",
  "help",
  "support",
  "billing",
  "login",
  "signin",
  "signup",
  "register",
  "account",
  "accounts",
  "auth",
  "oauth",
  "mail",
  "smtp",
  "imap",
  "pop",
  "ftp",
  "ns1",
  "ns2",
  "mx",
  "cdn",
  "static",
  "assets",
  "dashboard",
  "console",
  "platform",
  "control",
  "obop",
  "spacecorps",
  "security",
];

/** Why a name is not accepted; `serverMessage.ts` has the sentence of each. */
export type NameProblem = "length" | "characters" | "reserved" | "too_long";

export type NameCheck = { ok: true; slug: string } | { ok: false; problem: NameProblem };

/** The plain letters an accented Latin letter stands for, as `[letters, plain]` rows. */
const FOLD_ROWS: readonly (readonly [string, string])[] = [
  ["àáâãäåāăąÀÁÂÃÄÅĀĂĄ", "a"],
  ["æÆ", "ae"],
  ["çćĉċčÇĆĈĊČ", "c"],
  ["ďđĎĐ", "d"],
  ["èéêëēĕėęěÈÉÊËĒĔĖĘĚ", "e"],
  ["ĝğġģĜĞĠĢ", "g"],
  ["ìíîïīĭįıÌÍÎÏĪĬĮİ", "i"],
  ["ķĶ", "k"],
  ["ĺļľłĹĻĽŁ", "l"],
  ["ñńņňÑŃŅŇ", "n"],
  ["òóôõöøōŏőÒÓÔÕÖØŌŎŐ", "o"],
  ["œŒ", "oe"],
  ["ŕřŔŘ", "r"],
  ["śŝşšŚŜŞŠ", "s"],
  ["ßẞ", "ss"],
  ["ţťŢŤ", "t"],
  ["þÞ", "th"],
  ["ùúûüūŭůűųÙÚÛÜŪŬŮŰŲ", "u"],
  ["ýÿÝŸ", "y"],
  ["źżžŹŻŽ", "z"],
];

const FOLD = new Map<string, string>();
for (const [letters, plain] of FOLD_ROWS) for (const c of letters) FOLD.set(c, plain);

// The characters Rust's `char::is_whitespace` counts (the Unicode White_Space property), which
// is not quite what JavaScript's `\s` and `trim()` count (U+0085 and U+FEFF differ).
const SPACE = "[\\t-\\r \\u0085\\u00a0\\u1680\\u2000-\\u200a\\u2028\\u2029\\u202f\\u205f\\u3000]";
const SPACE_AT_ENDS = new RegExp(`^${SPACE}+|${SPACE}+$`, "gu");
const IS_SPACE = new RegExp(`^${SPACE}$`, "u");

function trimmed(name: string): string {
  return name.replace(SPACE_AT_ENDS, "");
}

/** A combining accent of the block Latin letters use (U+0300 to U+036F), as `names.rs` counts one. */
function isCombiningAccent(c: string): boolean {
  const n = c.codePointAt(0) ?? 0;
  return n >= 0x300 && n <= 0x36f;
}

/**
 * The address part of `name`, or why there is none. Does not look at the reserved list. An accented
 * letter written as two characters (the letter and a combining accent, which is how a copy from
 * some documents and some keyboards delivers it) folds to the same plain letter as the one-character
 * form; an accent with no letter before it is refused, as on the server.
 */
export function slugOf(name: string): NameCheck {
  let out = "";
  // The last character was a letter that a combining accent may sit on.
  let base = false;
  for (const c of trimmed(name)) {
    if (/^[A-Za-z0-9]$/.test(c)) {
      out += c.toLowerCase();
      base = /^[A-Za-z]$/.test(c);
    } else if (FOLD.has(c)) {
      out += FOLD.get(c);
      base = true;
    } else if (base && isCombiningAccent(c)) {
      // The letter before it is already in, plain: the accent adds nothing.
    } else if (c.charCodeAt(0) < 128 || IS_SPACE.test(c)) {
      out += "-";
      base = false;
    } else return { ok: false, problem: "characters" };
  }
  const slug = out
    .split("-")
    .filter((part) => part !== "")
    .join("-");
  return slug.length >= SLUG_MIN && slug.length <= SLUG_MAX
    ? { ok: true, slug }
    : { ok: false, problem: "length" };
}

/** The address part of a name a person may take for a new instance. */
export function checkName(name: string): NameCheck {
  if ([...trimmed(name)].length > NAME_MAX) return { ok: false, problem: "too_long" };
  const r = slugOf(name);
  if (!r.ok) return r;
  return RESERVED.includes(r.slug) ? { ok: false, problem: "reserved" } : r;
}

// This name becomes public. For personal mail, use only the first word of the
// handle. Never include a tag, the full address, or the mail provider's brand.
const PERSONAL_MAIL = new Set([
  "gmail",
  "googlemail",
  "outlook",
  "hotmail",
  "live",
  "msn",
  "icloud",
  "me",
  "mac",
  "yahoo",
  "ymail",
  "proton",
  "protonmail",
  "fastmail",
  "aol",
  "gmx",
]);

export function suggestedName(email: string): string {
  const [handle, domain] = email.toLowerCase().split("@");
  if (!handle || !domain) return "";
  const parts = domain.split(".");
  // Pick the company behind mail.example.com and common suffixes such as co.uk.
  const nested =
    parts.at(-1)?.length === 2 && /^(co|com|net|org|ac|gov|edu)$/.test(parts.at(-2) ?? "");
  const company = parts.at(nested ? -3 : -2);
  if (!company || company.startsWith("xn--")) return "";
  const personal = PERSONAL_MAIL.has(company);
  const base = personal ? handle.match(/^[a-z]+/)?.[0] : company;
  if (!base) return "";
  const title = base
    .slice(0, SLUG_MAX)
    .split("-")
    .filter(Boolean)
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
    .join(" ");
  if (!personal && checkName(title).ok) return title;
  const studio = title.slice(0, SLUG_MAX - " Studio".length).trimEnd() + " Studio";
  return title && checkName(studio).ok ? studio : "";
}
