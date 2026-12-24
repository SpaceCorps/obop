import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage, type Lang } from "@obop/ui";
import { phaseText, serverMessage } from "./serverMessage.ts";

// The control plane answers in English. A refused database call (D74) arrives as a code word
// (`{"error":"storage_busy"}`), which is a sentence in every language, English too: a person who
// signs up while the database is busy must not be shown `storage_busy`.
const LANGS: Lang[] = ["de", "fr", "pl", "fi", "sv", "es"];
const FAULTS = ["storage_busy", "storage_unavailable", "storage_timeout"];

const read = (lang: string): Record<string, string> =>
  JSON.parse(readFileSync(new URL(`../locales/${lang}/messages.json`, import.meta.url), "utf8"));

afterEach(async () => {
  await setLanguage("en", false);
});

describe("server messages of the control plane", () => {
  it("shows a refused database call as a sentence in English", async () => {
    await setLanguage("en", false);
    expect(serverMessage("storage_busy")).toBe("The server is busy. Try again in a moment.");
    expect(serverMessage("storage_unavailable")).toContain("cannot be reached");
    expect(serverMessage("storage_timeout")).toContain("took too long");
    // Its own messages are shown as received, with a capital: they stand alone on the page.
    expect(serverMessage("invalid username or password")).toBe("Invalid username or password");
  });

  for (const lang of LANGS) {
    it(`${lang}: the three code words are sentences, not the code and not English`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      for (const raw of FAULTS) {
        const out = serverMessage(raw);
        expect(out, raw).not.toBe(raw);
        expect(/[{}]/.test(out), `${raw} -> ${out}`).toBe(false);
        expect(out, raw).not.toMatch(/Try again in a moment|took too long/);
      }
      expect(serverMessage("not signed in")).not.toBe("not signed in");
    });
  }
});

// What the control plane says to a person when something it did for them went wrong. These
// sentences are written in Rust (the platform crate and obop-http) and mapped to every language
// here; a sentence that is reworded on one side only would reach a person in English, or as a
// code. The Rust sources are read, so the two cannot drift apart unnoticed (D110, audit SGN9,
// PRX2, PRX10, SGN8).
const rust = (path: string) =>
  readFileSync(new URL(`../../../../crates/kernel/${path}`, import.meta.url), "utf8");

/** The `pub const NAME: &str = "text";` sentences of recovery.rs. */
function recoverySentences(): Record<string, string> {
  const out: Record<string, string> = {};
  for (const m of rust("obop-platform/src/recovery.rs").matchAll(
    /pub const (\w+): &str =\s*"((?:[^"\\]|\\.)*)";/g,
  ))
    out[m[1]!] = m[2]!;
  return out;
}

/** The English refusals of `NameError::message` in names.rs. */
function nameSentences(): string[] {
  const src = rust("obop-platform/src/names.rs");
  const found = [...src.matchAll(/NameError::\w+ =>\s*\{?\s*"([^"]+)"/g)].map((m) => m[1]!);
  expect(found).toHaveLength(4);
  return found;
}

const SIGNUP_LIMIT = "too many sign-ups from this address, try again later";

describe("the sentences the control plane writes", () => {
  it("are read from the Rust sources, all of them", () => {
    const r = recoverySentences();
    for (const name of [
      "RETRYING",
      "SETUP_FAILED_REFUNDED",
      "SETUP_FAILED_CANCELLING",
      "SETUP_FAILED",
      "DELETE_FAILED",
    ])
      expect(r[name], name).toBeTruthy();
    expect(rust("obop-http/src/lib.rs")).toContain(SIGNUP_LIMIT);
  });

  it("are shown as written in English", async () => {
    await setLanguage("en", false);
    const r = recoverySentences();
    for (const raw of [r.SETUP_FAILED_REFUNDED!, r.SETUP_FAILED_CANCELLING!, r.SETUP_FAILED!])
      expect(serverMessage(raw)).toBe(raw);
    expect(phaseText(r.RETRYING!)).toBe(r.RETRYING);
    expect(serverMessage("network")).toBe(
      "The server cannot be reached. Check your connection and try again.",
    );
  });

  for (const lang of LANGS) {
    it(`${lang}: every one is a sentence in the language, none is English or a code`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      const r = recoverySentences();
      const raws = [
        r.SETUP_FAILED_REFUNDED!,
        r.SETUP_FAILED_CANCELLING!,
        r.SETUP_FAILED!,
        r.DELETE_FAILED!,
        SIGNUP_LIMIT,
        ...nameSentences(),
        "network",
      ];
      const seen = new Set<string>();
      for (const raw of raws) {
        const out = serverMessage(raw);
        expect(out, raw).not.toBe(raw);
        expect(/[{}]/.test(out), `${raw} -> ${out}`).toBe(false);
        seen.add(out);
      }
      // Each one has a sentence of its own (the refunded and the being-cancelled texts differ).
      expect(seen.size).toBe(raws.length);
      const phase = phaseText(r.RETRYING!);
      expect(phase).not.toBe(r.RETRYING);
      expect(/[{}]/.test(phase)).toBe(false);
    });
  }
});
