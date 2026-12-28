/* The names of accounts as the server takes them, checked in the page so that a refusal stands at
   its field in the person's language (U034). */

/** A username: letters, digits and . _ - @, at most 64 (obop-auth `valid_name`). */
export const USERNAME = /^[A-Za-z0-9._\-@]{1,64}$/;

/** The name of a service account once trimmed and in lower case (obop-auth `clean_name`). */
export const SERVICE_NAME = /^[a-z0-9][a-z0-9._-]{0,47}$/;

const LETTERS: Record<string, string> = { ß: "ss", ø: "o", ł: "l", đ: "d", æ: "ae", œ: "oe" };
/** German writes the umlauts out where only ASCII goes. */
const GERMAN: Record<string, string> = { ä: "ae", ö: "oe", ü: "ue" };

/**
 * A name that fits, made from what was typed ("Lea Neumann" becomes "lea.neumann"): lower case,
 * the marks of letters taken off, every run of other characters replaced by `join`. Empty when
 * nothing is left.
 */
export function suggestName(typed: string, lang: string, join: "." | "-", max = 64): string {
  const letters = lang.startsWith("de") ? { ...LETTERS, ...GERMAN } : LETTERS;
  return (
    typed
      .normalize("NFC")
      .toLowerCase()
      .replace(/\P{ASCII}/gu, (c) => letters[c] ?? c)
      .normalize("NFD")
      .replace(/\p{M}/gu, "")
      // A service account's name takes no "@".
      .replace(join === "." ? /[^a-z0-9_@.-]+/g : /[^a-z0-9_.-]+/g, join)
      .replace(/^[^a-z0-9]+|[^a-z0-9]+$/g, "")
      .slice(0, max)
      .replace(/[^a-z0-9]+$/, "")
  );
}
