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
    says: msg("Also drafts records. Nothing is posted, sent or paid."),
  },
  {
    label: msg("Assistant"),
    says: msg("Proposes every change. Each one waits for your approval."),
  },
  {
    label: msg("Full"),
    says: msg("Applies drafts at once. Sending, paying and anything external still wait for you."),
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
        aria-valuetext={t(stop.label)}
        aria-describedby={`${id}-says`}
        onChange={(e) => onChange(Number(e.currentTarget.value))}
      />
      <div className="autonomy-ends" aria-hidden="true">
        <span>{t("Most restricted")}</span>
        <span>{t("Most freedom")}</span>
      </div>
      <p id={`${id}-says`} className="autonomy-says" aria-live="polite">
        <strong>{t(stop.label)}</strong> {t(stop.says)}
      </p>
    </div>
  );
}
