// The questions the assistant asks, under the message that asks them: per question a short label, the
// question, the options as cards to click, and a field for an answer of one's own. One question
// with one choice is answered by the click itself; otherwise the choices are sent together. A
// question that cannot be answered any more (answered, or the chat cannot go on) is only shown.
import { useId, useState, type KeyboardEvent } from "react";
import { rovingKeys, t } from "@obop/ui";
import { composeAnswers, NO_CHOICE, type AiQuestion, type Choice } from "./questions.ts";

/** The longest answer in one's own words. */
const OTHER_MAX = 1000;

export function Questions({
  questions,
  onAnswer,
}: {
  questions: readonly AiQuestion[];
  /** Send the answer as the person's message; absent: the questions are only shown. */
  onAnswer?: (text: string) => void;
}) {
  if (!questions.length) return null;
  return (
    <div className="ai-questions" role="group" aria-label={t("Questions from the assistant")}>
      {onAnswer ? (
        <Ask questions={questions} onAnswer={onAnswer} />
      ) : (
        questions.map((q, i) => (
          <div key={i} className="ai-question">
            <Head q={q} />
            <ul className="ai-options">
              {q.options.map((o, n) => (
                <li key={n} className="ai-option">
                  <span className="ai-option-text">
                    <span className="ai-option-label">{o.label}</span>
                    {o.description && <small>{o.description}</small>}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        ))
      )}
    </div>
  );
}

function Head({ q, id }: { q: AiQuestion; id?: string }) {
  return (
    <div className="ai-question-head" id={id}>
      {q.header && <span className="ai-question-tag">{q.header}</span>}
      <span>{q.question}</span>
    </div>
  );
}

function Ask({
  questions,
  onAnswer,
}: {
  questions: readonly AiQuestion[];
  onAnswer: (text: string) => void;
}) {
  const [choices, setChoices] = useState<Choice[]>(() => questions.map(() => NO_CHOICE));
  // One question with one choice needs no second click.
  const instant = questions.length === 1 && !questions[0]!.multiple;
  const answer = composeAnswers(questions, choices);
  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        if (answer) onAnswer(answer);
      }}
    >
      {questions.map((q, i) => (
        <Question
          key={i}
          q={q}
          choice={choices[i] ?? NO_CHOICE}
          onChoice={(c) => setChoices((all) => all.map((x, n) => (n === i ? c : x)))}
          onInstant={instant ? onAnswer : undefined}
        />
      ))}
      {!instant && (
        <div className="ai-answers">
          <button type="submit" className="btn primary" disabled={!answer}>
            {t("Send answers")}
          </button>
        </div>
      )}
    </form>
  );
}

function Question({
  q,
  choice,
  onChoice,
  onInstant,
}: {
  q: AiQuestion;
  choice: Choice;
  onChoice: (c: Choice) => void;
  /** A click or Enter answers at once. */
  onInstant?: (text: string) => void;
}) {
  const id = useId();
  const multiple = !!q.multiple;
  const picked = (i: number) => choice.picked.includes(i);
  // One stop for the Tab key in a set of radios: the chosen one, else the first.
  const stop = choice.picked[0] ?? 0;
  const pick = (i: number) => {
    if (onInstant) return onInstant(q.options[i]!.label);
    if (!multiple) return onChoice({ ...choice, picked: [i] });
    onChoice({
      ...choice,
      picked: picked(i) ? choice.picked.filter((n) => n !== i) : [...choice.picked, i],
    });
  };
  // The arrows move among radios and choose as they go; where a choice is sent at once they only
  // move, so that nothing is sent by looking around.
  const arrows = (e: KeyboardEvent<HTMLDivElement>) =>
    void (
      rovingKeys(e, '[role="radio"]', "vertical", !onInstant) ||
      rovingKeys(e, '[role="radio"]', "horizontal", !onInstant)
    );
  const typed = choice.other.trim();
  const own = !!typed && (multiple || choice.picked.length === 0);
  return (
    <div className="ai-question">
      <Head q={q} id={`${id}-q`} />
      <div
        className="ai-options"
        role={multiple ? "group" : "radiogroup"}
        aria-labelledby={`${id}-q`}
        onKeyDown={multiple ? undefined : arrows}
      >
        {q.options.map((o, i) => (
          <button
            key={i}
            type="button"
            role={multiple ? "checkbox" : "radio"}
            aria-checked={picked(i)}
            aria-labelledby={`${id}-${i}`}
            aria-describedby={o.description ? `${id}-${i}-d` : undefined}
            tabIndex={multiple || i === stop ? 0 : -1}
            className="ai-option"
            onClick={() => pick(i)}
          >
            <span className="ai-option-mark" aria-hidden="true" />
            <span className="ai-option-text">
              <span className="ai-option-label" id={`${id}-${i}`}>
                {o.label}
              </span>
              {o.description && <small id={`${id}-${i}-d`}>{o.description}</small>}
            </span>
          </button>
        ))}
      </div>
      <div className="ai-other" data-on={own || undefined}>
        <label htmlFor={`${id}-other`}>{t("Other")}</label>
        <input
          id={`${id}-other`}
          type="text"
          value={choice.other}
          maxLength={OTHER_MAX}
          placeholder={t("Type your answer")}
          onChange={(e) =>
            onChoice(
              multiple
                ? { ...choice, other: e.target.value }
                : { picked: [], other: e.target.value },
            )
          }
          onKeyDown={
            onInstant
              ? (e) => {
                  if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
                  e.preventDefault();
                  if (typed) onInstant(typed);
                }
              : undefined
          }
        />
        {onInstant && (
          <button type="button" className="btn" disabled={!typed} onClick={() => onInstant(typed)}>
            {t("Send")}
          </button>
        )}
      </div>
    </div>
  );
}
