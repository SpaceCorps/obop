// The model of a chat (D110): the friendly name of a model id, the short hint of its family, the
// person's last pick in this browser, and which model the picker shows and `ai.send` names.
import { tx } from "@obop/ui";

/** `claude-<family>-<major>-<minor>`, the ids of the hosted plans. */
const CLAUDE = /^claude-([a-z]+)-(\d+)-(\d+)$/;

/** `gpt-<version>` with or without its variant, the ids of OpenAI's chat models. */
const GPT = /^gpt-(\d+(?:\.\d+)?[a-z]?)((?:-[a-z]+)*)$/;

const capital = (word: string) => `${word.slice(0, 1).toUpperCase()}${word.slice(1)}`;

/** The maker's family of a model, for a list that groups them. */
export function modelMaker(id: string): "Claude" | "ChatGPT" | null {
  if (id.includes("#")) return modelMaker(id.slice(id.indexOf("#") + 1));
  if (id.startsWith("claude-")) return "Claude";
  return /^(gpt-|chat-|o\d)/.test(id) ? "ChatGPT" : null;
}

const parts = (id: string) => {
  const m = CLAUDE.exec(id);
  if (!m) return null;
  const family = m[1]!;
  return { family, name: `${family[0]!.toUpperCase()}${family.slice(1)} ${m[2]}.${m[3]}` };
};

/** "Claude Sonnet 5.6" for `claude-sonnet-5-6`; an id of another shape is shown as it is. */
export function modelName(id: string): string {
  const cut = id.indexOf("#");
  if (cut > 0) return id.slice(0, cut) + " · " + modelName(id.slice(cut + 1));
  const p = parts(id);
  if (p) return `Claude ${p.name}`;
  const g = GPT.exec(id);
  if (!g) return id;
  return [`GPT-${g[1]}`, ...g[2]!.split("-").filter(Boolean).map(capital)].join(" ");
}

/** The name without its maker ("Sonnet 5.6"), for where there is little room. */
export const shortModelName = (id: string): string => parts(id)?.name ?? modelName(id);

/** What tells the families apart, in a few words; nothing for a model of another kind. */
export function modelHint(id: string): string | undefined {
  switch (parts(id)?.family) {
    case "haiku":
      return tx("AI model", "Fastest, lowest cost");
    case "sonnet":
      return tx("AI model", "Balanced");
    case "opus":
      return tx("AI model", "Most capable, uses more of the allowance");
    default:
      return undefined;
  }
}

const KEY = "obop-ai-model";

/** The model this person picked last in this browser, if it can be read. */
export function lastPick(): string | undefined {
  try {
    return localStorage.getItem(KEY) ?? undefined;
  } catch {
    return undefined;
  }
}

export function rememberPick(id: string): void {
  try {
    localStorage.setItem(KEY, id);
  } catch {
    /* A browser that keeps nothing: the pick lasts as long as the page. */
  }
}

/**
 * The model the person chose for the chat on screen, or undefined when the instance's setting applies:
 * the one picked in this chat, else the one the chat has, else the person's last pick. A model the
 * instance no longer offers counts for none of them, and with one model there is nothing to choose.
 */
export function chosenModel(
  offered: readonly string[],
  picked: string | undefined,
  inChat: string | undefined,
  last: string | undefined,
): string | undefined {
  if (offered.length < 2) return undefined;
  return [picked, inChat, last].find((m) => m !== undefined && offered.includes(m));
}
