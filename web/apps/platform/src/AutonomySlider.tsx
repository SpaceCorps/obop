import { useId } from "react";
import { msg, t } from "@obop/ui";

/**
 * How much the agent does on its own (D110): four stops from "Most restricted" to "Most
 * freedom". A native range input, so the keyboard, the screen reader and the touch behaviour are
 * the browser's; the words under it say what the chosen stop means. Kept local to this app (the
 * back office has its own copy of the control).
 */
export const AUTONOMY_STOPS = [
  { label: msg("Read only"), says: msg("Reads and answers. It can change nothing.") },
  {
    label: msg("Read and draft"),
    // Level 1 applies a plain create or update at once; what it cannot do is a commit: post, send,
    // pay, confirm, delete or move a status. The words say so, not "drafts" (docs/DEPLOY.md, "The
    // agent", the level table; audit SGN14).
    says: msg(
      "Creates and edits records at once, without asking. It cannot post, send, pay, confirm, delete or move a status.",
    ),
  },
  {
    label: msg("Assistant"),
    says: msg("Proposes every change. Each one waits for your approval."),
  },
  {
    label: msg("Full"),
    says: msg(
      "Creates and edits records at once, without asking. Posting, sending, paying, deleting, moving a status and anything else that needs approval still wait for you.",
    ),
  },
] as const;

export const DEFAULT_AUTONOMY = 2;

export function AutonomySlider({
  value,
  onChange,
}: {
  value: number;
  onChange: (level: number) => void;
}) {
  const id = useId();
  const stop = AUTONOMY_STOPS[value] ?? AUTONOMY_STOPS[DEFAULT_AUTONOMY];
  return (
    <div className="autonomy">
      <label htmlFor={id} className="autonomy-title">
        {t("How much should your agents do for you?")}
      </label>
      <input
        id={id}
        className="autonomy-range"
        type="range"
        min={0}
        max={AUTONOMY_STOPS.length - 1}
        step={1}
        value={value}
        aria-valuetext={`${t(stop.label)}. ${t(stop.says)}`}
        onChange={(e) => onChange(Number(e.currentTarget.value))}
      />
      <div className="autonomy-ends" aria-hidden="true">
        <span>{t("Most restricted")}</span>
        <span>{t("Most freedom")}</span>
      </div>
      {/* The words are the slider's value text, said once when the value changes; no live region
          and no description repeat them (audit SGN13). */}
      <p className="autonomy-says">
        <strong>{t(stop.label)}</strong> {t(stop.says)}
      </p>
    </div>
  );
}
