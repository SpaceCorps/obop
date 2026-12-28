// The questions the assistant asks with options to choose from (D110, the tool `ask_user`): their
// shape as a message carries them, and the text a person's choices are sent as.

export type AiOption = { label: string; description?: string };
export type AiQuestion = {
  header: string;
  question: string;
  options: AiOption[];
  /** More than one option may be chosen. */
  multiple?: boolean;
};

const text = (v: unknown): string => (typeof v === "string" ? v : "");

/** The questions of a message; a field of another shape, or none, is no question. */
export function questionsOf(m: { questions?: unknown }): AiQuestion[] {
  if (!Array.isArray(m.questions)) return [];
  return m.questions.flatMap((q: unknown) => {
    const o = (q ?? {}) as Record<string, unknown>;
    const options = (Array.isArray(o.options) ? o.options : []).flatMap((x: unknown) => {
      const p = (x ?? {}) as Record<string, unknown>;
      return text(p.label)
        ? [{ label: text(p.label), description: text(p.description) || undefined }]
        : [];
    });
    return text(o.question) && options.length
      ? [
          {
            header: text(o.header),
            question: text(o.question),
            options,
            multiple: o.multiple === true,
          },
        ]
      : [];
  });
}

/**
 * The message whose questions the person can still answer: the last one with questions, while they
 * have said nothing since. Null when there is none.
 */
export function askingOf(
  messages: readonly { id: string; role: string; questions?: unknown }[],
): string | null {
  for (let i = messages.length - 1; i >= 0; i--) {
    const m = messages[i]!;
    if (m.role === "user") return null;
    if (questionsOf(m).length) return m.id;
  }
  return null;
}

/** What the person has chosen for one question so far: options by their place, and words of their own. */
export type Choice = { picked: readonly number[]; other: string };
export const NO_CHOICE: Choice = { picked: [], other: "" };

/**
 * The answer to one question, or null while there is none. Where one may be chosen, a chosen option
 * counts before typed words; where several may, both do.
 */
export function answerOf(q: AiQuestion, c: Choice): string | null {
  const labels = q.options.flatMap((o, i) => (c.picked.includes(i) ? [o.label] : []));
  const typed = c.other.trim();
  const said = q.multiple
    ? [...labels, ...(typed ? [typed] : [])]
    : labels.length
      ? labels.slice(0, 1)
      : typed
        ? [typed]
        : [];
  return said.length ? said.join(", ") : null;
}

/**
 * The message that answers all the questions: the answer alone for one question, else one line
 * "header: answer" for each. Null while one of them has no answer.
 */
export function composeAnswers(
  questions: readonly AiQuestion[],
  choices: readonly Choice[],
): string | null {
  const said = questions.map((q, i) => answerOf(q, choices[i] ?? NO_CHOICE));
  if (!said.length || said.some((a) => a === null)) return null;
  if (questions.length === 1) return said[0]!;
  return questions.map((q, i) => `${q.header || q.question}: ${said[i]}`).join("\n");
}
