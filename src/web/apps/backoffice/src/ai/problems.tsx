// Why a turn did not end in an answer, in the person's language.
//
// The server says it twice: as the status and the sentence of the reply, and, when the turn had
// begun, as a message it writes into the chat (`note` holds the status). Both are in English, because
// the server keeps one text for every reader of the chat. The sentences are fixed
// (`obop-agent`: `turn.rs`, `llm.rs`, `chat.rs`, `egress.rs`, `stop.rs`), so each is known here by its
// words and said again in the language of the screen, the way serverMessage.ts does it for the rest
// of the back office. A sentence that is not known is shown as it came: nothing is dropped.
import type { ReactNode } from "react";
import { Button, Icon, Notice, t } from "@obop/ui";
import { href } from "../route.ts";
import type { AiMessage } from "./aiApi.ts";
import type { Note } from "./aiState.ts";
import { commandName } from "./words.ts";

const KNOWN: readonly [RegExp, (m: RegExpExecArray) => string][] = [
  [
    /took more steps than one answer may/,
    () =>
      t(
        "I stopped before finishing: this request took more steps than one answer may. Ask me again with a narrower request.",
      ),
  ],
  [
    /used more of the AI service than one answer may/,
    () =>
      t(
        "I stopped before finishing: this request used more of the AI service than one answer may. Ask me again with a narrower request.",
      ),
  ],
  [
    /took longer than one answer may/,
    () =>
      t(
        "I stopped before finishing: this request took longer than one answer may. Ask me again with a narrower request.",
      ),
  ],
  [
    /one answer may change at most (\d+) records/,
    (m) =>
      t(
        "I stopped before finishing: one answer may change at most {n} records at once, and this one reached that. What I changed is kept; ask me to continue with the rest.",
        { n: Number(m[1]) },
      ),
  ],
  [
    /^The answer was cut off\. Ask again/,
    () => t("The answer was cut off. Ask again with a smaller request."),
  ],
  [
    /^The chat could not be saved just now/,
    () =>
      t(
        "The chat could not be saved just now, so the assistant stopped. Anything it had already changed in your records stays changed; look before you ask again.",
      ),
  ],
  [
    /^This month's AI allowance is used/,
    () => t("This month's AI allowance is used. Everything else keeps working."),
  ],
  [
    /^The AI service took too long/,
    () => t("The AI service took too long to answer. Try again, or ask for something smaller."),
  ],
  [/^The AI service is unavailable/, () => t("The AI service is unavailable. Try again later.")],
  [/^The AI key was refused/, () => t("The AI key was refused. An administrator must check it.")],
  [
    /^The AI service does not know the model (\S+)\. An/,
    (m) =>
      t("The AI service does not know the model {model}. An administrator must set it.", {
        model: m[1]!,
      }),
  ],
  [/^The AI service did not accept/, () => t("The AI service did not accept the request.")],
  [
    /^Data flows are switched off/,
    () => t("Data flows are switched off for this instance, so nothing is sent to the AI service."),
  ],
  [
    /^Data flows could not be checked/,
    () =>
      t(
        "Data flows could not be checked just now, so nothing was sent to the AI service. Try again in a minute.",
      ),
  ],
  [
    /address is not on this instance's list/,
    () => t("The AI service's address is not on this instance's list of allowed hosts."),
  ],
  [
    /^An administrator has not given your account access/,
    () => t("An administrator has not given your account access to the AI assistant."),
  ],
  [
    /^The AI assistant is switched off/,
    () => t("The AI assistant is switched off on this instance."),
  ],
  [
    /several of your chats/,
    () =>
      t(
        "The assistant is already working on several of your chats. Wait for one to finish, then send this again.",
      ),
  ],
  [
    /still answering your last message/,
    () =>
      t(
        "The assistant is still answering your last message in this chat. Wait for it to finish, then send this again.",
      ),
  ],
  [
    /messages faster than the assistant takes them.*about (\d+) seconds/,
    (m) =>
      t(
        "You are sending messages faster than the assistant takes them. Wait about {n, plural, one {# second} other {# seconds}} and send this again.",
        { n: Number(m[1]) },
      ),
  ],
  [
    /before chats kept their own placeholders/,
    () =>
      t(
        "This chat is from an older version of the assistant. You can read it, but not continue it. Start a new chat.",
      ),
  ],
  [/^You stopped this answer/, () => t("You stopped this answer.")],
  [
    /^The model that was chosen for this instance is not one/,
    () =>
      t(
        "The model that was chosen is not one this instance may use any more, so the default model is used. An administrator can choose another in Customize, AI agents.",
      ),
  ],
];

/** What a status means when the server gave no sentence with it. */
function plainly(status: string): string {
  switch (status) {
    case "allowance_used":
      return t("This month's AI allowance is used. Everything else keeps working.");
    case "stopped":
      return t("You stopped this answer.");
    case "gone":
      return t("This chat was deleted. Your message is still here: send it to start a new chat.");
    case "unavailable":
      return t("The AI service is unavailable. Try again later.");
    case "disabled":
      return t("The AI assistant is switched off on this instance.");
    default:
      return t("Something went wrong. Try again.");
  }
}

/** The server's sentence in the person's language, or as it came when it is not a known one. */
export function noticeText(sentence: string, status = ""): string {
  const said = sentence.trim();
  if (!said) return plainly(status);
  for (const [re, say] of KNOWN) {
    const m = re.exec(said);
    if (m) return say(m);
  }
  return said;
}

/**
 * What the server adds to an answer, in brackets (`turn.rs`): said in the person's language and drawn
 * in italics, so that it reads as a remark about the answer and not as part of it.
 */
const ADDED: readonly [string, () => string][] = [
  [
    "The answer was cut off at the length limit. Ask me to continue, or narrow the request.",
    () =>
      t("The answer was cut off at the length limit. Ask me to continue, or narrow the request."),
  ],
  [
    "The assistant declined to answer this request.",
    () => t("The assistant declined to answer this request."),
  ],
];
export const answerText = (content: string): string =>
  ADDED.reduce((text, [said, say]) => text.replace(`[${said}]`, () => `*${say()}*`), content);

/** The names of the commands in one of the server's lists: "lead__create, invoice__post". */
const named = (list: string) => list.split(", ").map(commandName).join(", ");

/** What the server adds to a note about the records (`module.rs`, `note_row`), and its words here. */
const TAILS: readonly [RegExp, (list: string) => string][] = [
  [/ Nothing was changed\./, () => t("Nothing was changed.")],
  [
    / Changed before it stopped: ([\w, ]+)\./,
    (l) => t("Changed before it stopped: {steps}.", { steps: named(l) }),
  ],
  [
    / Waiting for approval: ([\w, ]+)\./,
    (l) => t("Waiting for approval: {steps}.", { steps: named(l) }),
  ],
  [
    / A change that ended in an error may or may not have been made \(([\w, ]+)\); look at the record before you ask again\./,
    (l) =>
      t(
        "A change that ended in an error may or may not have been made ({steps}). Look at the record before you ask again.",
        { steps: named(l) },
      ),
  ],
];

/** A note of the server's, taken apart: what happened, and what became of the records. */
export function readNote(content: string, status = ""): { what: string; records: string[] } {
  let rest = content;
  const records: string[] = [];
  for (const [re, say] of TAILS) {
    const m = re.exec(rest);
    if (!m) continue;
    rest = rest.replace(m[0], "");
    records.push(say(m[1] ?? ""));
  }
  return { what: noticeText(rest, status), records };
}

/** The endings after which the same question may well be answered: the button asks it again. */
const WORTH_AGAIN = new Set(["unavailable", "failed", "stopped", "rejected", "disabled"]);

/** The message the server wrote for a turn that ended without an answer. */
export function TurnNote({ m, onRetry }: { m: AiMessage; onRetry?: () => void }) {
  const status = m.note ?? "";
  const { what, records } = readNote(m.content, status);
  return (
    <div className="ai-note" data-status={status}>
      <Icon name={status === "stopped" ? "info" : "warning"} size={18} />
      <div className="ai-note-text">
        <strong>{what}</strong>
        {records.map((r) => (
          <span key={r}>{r}</span>
        ))}
      </div>
      {onRetry && WORTH_AGAIN.has(status) && (
        <Button icon="replay" onClick={onRetry}>
          {t("Try again")}
        </Button>
      )}
    </div>
  );
}

type Kind = "allowance" | "not_configured" | "other";
/** What a note is about: the two that take the composer away, and everything else. */
export function kindOf(note: Note): Kind {
  const is = (...names: string[]) => names.includes(note.status) || names.includes(note.code ?? "");
  if (is("allowance_used", "ai_allowance_used")) return "allowance";
  if (is("not_configured", "ai_not_configured")) return "not_configured";
  return "other";
}

/**
 * What the panel says above the composer when a turn did not end in an answer and the thread does
 * not say it, or when the assistant cannot be asked at all. The allowance and the set-up are told
 * apart by the server's status or code, never by its English.
 */
export function ProblemNotice({
  note,
  maySetUp,
  onCheck,
  onNewChat,
}: {
  note: Note;
  /** Whether this person may set the assistant up; unknown until the catalogue has answered. */
  maySetUp?: boolean;
  /** Ask the server again: the allowance may have started again, the answer may have come. */
  onCheck?: () => void;
  /** Go on in a new chat, with the words that are in the composer. */
  onNewChat?: () => void;
}) {
  const kind = kindOf(note);
  const button = (label: string, press?: () => void): ReactNode =>
    press && (
      <Button className="ai-problem-act" onClick={press}>
        {label}
      </Button>
    );
  if (kind === "allowance")
    return (
      <Notice
        tone="warning"
        title={t("This month's AI allowance is used")}
        action={button(t("Check again"), onCheck)}
      >
        {t("You can read your chats. The assistant answers again when the allowance starts again.")}
      </Notice>
    );
  if (kind === "not_configured")
    return (
      <Notice
        tone="warning"
        title={t("AI is not set up")}
        action={
          maySetUp ? (
            <a href={href({ app: "customize", model: "ai", tab: "ai" })}>
              {t("Open the AI settings")}
            </a>
          ) : undefined
        }
      >
        {maySetUp === false
          ? t("The assistant is not set up on this instance. Ask your administrator to set it up.")
          : t("The assistant is not set up on this instance.")}
      </Notice>
    );
  if ((note.status === "network" || note.status === "error") && note.stored)
    return (
      <Notice tone="warning" action={button(t("Check again"), onCheck)}>
        {t(
          "The answer did not arrive. Your message was saved, and the assistant may still be working. Open the chat again in a moment.",
        )}
      </Notice>
    );
  if (note.status === "network")
    return <Notice tone="danger" title={t("The server could not be reached. Try again.")} />;
  if (note.status === "gone") return <Notice tone="info">{plainly("gone")}</Notice>;
  if (note.status === "read_only")
    return (
      <Notice tone="info" action={button(t("New chat"), onNewChat)}>
        {noticeText(note.notice, note.status)}
      </Notice>
    );
  const calm = ["busy", "disabled", "rate_limited", "stopped"].includes(note.status);
  return (
    <Notice tone={calm ? "info" : note.status === "capped" ? "warning" : "danger"}>
      {noticeText(note.notice, note.status)}
    </Notice>
  );
}
