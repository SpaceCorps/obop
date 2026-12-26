// @vitest-environment jsdom
// The server's English sentences about a turn, said in the person's language (problems.tsx). They are
// told by their words, so this holds them to the source they are written in: a sentence that is
// changed there and not here would come through in English, in silence.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage } from "@obop/ui";
import de from "../../locales/de/messages.json";
import { answerText, noticeText, readNote } from "./problems.tsx";
import { stops } from "./words.ts";

const AGENT = join(import.meta.dirname, "../../../../../crates/kernel/obop-agent/src");
const source = (file: string) => readFileSync(join(AGENT, file), "utf8");
const rust = readdirSync(AGENT)
  .filter((f) => f.endsWith(".rs") && f !== "tests.rs")
  .map(source)
  .join("\n");

/** A sentence as the source has it (a number or a name is `{…}` there), and as a person's chat has it. */
const SENTENCES: [written: string, said: string][] = [
  [
    "this request took more steps than one answer may ({} calls to the AI service).",
    "I stopped before finishing: this request took more steps than one answer may (8 calls to the AI service). Ask me again with a narrower request.",
  ],
  [
    "I stopped before finishing: this request used more of the AI service than one answer may.",
    "I stopped before finishing: this request used more of the AI service than one answer may. Ask me again with a narrower request.",
  ],
  [
    "this request took longer than one answer may ({} seconds).",
    "I stopped before finishing: this request took longer than one answer may (120 seconds). Ask me again with a narrower request.",
  ],
  [
    "one answer may change at most {} records at once, and this one reached that.",
    "I stopped before finishing: one answer may change at most 25 records at once, and this one reached that. What I changed is kept; ask me to continue with the rest.",
  ],
  [
    "The AI service does not know the model {name}. An",
    "The AI service does not know the model claude-x. An administrator must set it.",
  ],
  [
    "You are sending messages faster than the assistant takes them (at most {SENDS_PER_MINUTE} a minute). Wait about {wait_secs} seconds and send this again.",
    "You are sending messages faster than the assistant takes them (at most 20 a minute). Wait about 12 seconds and send this again.",
  ],
  ...[
    "The answer was cut off. Ask again with a smaller request.",
    "The chat could not be saved just now, so the assistant stopped. Anything it had already changed in your records stays changed; look before you ask again.",
    "This month's AI allowance is used. It starts again on the first of the month; until then everything else in obop keeps working.",
    "The AI service took too long to answer. Try again, or ask for something smaller.",
    "The AI service is unavailable. Try again later.",
    "The AI key was refused. An administrator must check it.",
    "The AI service did not accept the request.",
    "Data flows are switched off for this instance.",
    "Data flows could not be checked just now, so nothing was sent to the AI service. This is temporary: try again in a minute.",
    "The AI service's address is not on this instance's list of allowed hosts.",
    "The AI assistant is switched off on this instance.",
    "An administrator has not given your account access to the AI assistant.",
    "The assistant is already working on several of your chats. Wait for one to finish, then send this again.",
    "The assistant is still answering your last message in this chat. Wait for it to finish, then send this again.",
    "This chat was made before chats kept their own placeholders, so it can be read here but not continued. Start a new chat.",
    "You stopped this answer.",
    "The model that was chosen for this instance is not one it may use any more, so the default model is used. An administrator can choose another in Customize, AI agents.",
  ].map((s): [string, string] => [s, s]),
];

describe("the server's sentences about a turn", () => {
  beforeAll(async () => {
    provideCatalogue("de", de);
    await setLanguage("de", false);
  });
  afterAll(() => setLanguage("en", false));

  it.each(SENTENCES)("are the ones the server writes, and are translated: %s", (written, said) => {
    expect(rust).toContain(written);
    const shown = noticeText(said);
    expect(shown).not.toBe(said);
    expect(Object.values(de)).toContain(
      shown
        .replace(/ 25 /, " {n} ")
        .replace("claude-x", "{model}")
        .replace("12 Sekunden", "{n, plural, one {# Sekunde} other {# Sekunden}}"),
    );
  });

  it("shows a sentence nobody knows as it came, and never nothing", () => {
    expect(noticeText("Something new happened.")).toBe("Something new happened.");
    expect(noticeText("", "a_new_status")).toBe(
      "Etwas ist schiefgegangen. Bitte erneut versuchen.",
    );
  });

  it("takes a note apart: what happened, and what became of the records", () => {
    for (const part of [
      " Nothing was changed.",
      " Changed before it stopped: {}.",
      " Waiting for approval: {}.",
      " A change that ended in an error may or may not have been made ({}); look at the record before you ask again.",
    ])
      expect(source("module.rs")).toContain(part);
    expect(readNote("You stopped this answer. Nothing was changed.", "stopped")).toEqual({
      what: "Sie haben diese Antwort angehalten.",
      records: ["Es wurde nichts geändert."],
    });
    expect(
      readNote(
        "The AI service is unavailable. Try again later. Changed before it stopped: lead__create, lead__update. A change that ended in an error may or may not have been made (lead__delete); look at the record before you ask again.",
      ).records,
    ).toHaveLength(2);
  });

  it("translates what the server adds to an answer that was cut off or declined", () => {
    for (const added of [
      "[The answer was cut off at the length limit. Ask me to continue, or narrow the request.]",
      "[The assistant declined to answer this request.]",
    ]) {
      expect(source("turn.rs")).toContain(added);
      expect(answerText(`So far:\n\n${added}`)).toMatch(
        /^So far:\n\n\*(Die Antwort|Der Assistent) [^*]+\*$/,
      );
    }
  });
});

describe("the four levels", () => {
  // The server says what a level does to a script (`ai.autonomy_get`), the panel to a person in seven
  // languages. The sentences are not the same, but the levels are: same names, same order.
  it("have the names and the order the server has", () => {
    const levels = /pub const LEVELS[^=]*= \[([\s\S]*?)\n\];/.exec(source("settings.rs"))![1]!;
    const names = [...levels.matchAll(/\(\s*"([^"]+)",/g)].map((m) => m[1]);
    expect(stops().map((s) => s.label)).toEqual(names);
  });
});
