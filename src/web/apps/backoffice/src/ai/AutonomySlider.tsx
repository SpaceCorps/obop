// "How much should your agents do for you?": the slider of four stops (D110, spec section 4). A
// real slider for a keyboard and a screen reader (`role="slider"`, arrows, Home, End, a spoken
// value that names the stop and says what it means), with the ends named and the one-sentence
// meaning of the chosen stop written under it. Used by the first-run step, the assistant's chip
// and Customize.
import { useId, type KeyboardEvent } from "react";
import { t } from "@obop/ui";
import type { Autonomy } from "./aiApi.ts";
import { stops } from "./words.ts";
import "./ai.css";

const LAST = 3;

export function AutonomySlider({
  value,
  onChange,
  disabled,
  label,
}: {
  value: Autonomy;
  onChange: (level: Autonomy) => void;
  disabled?: boolean;
  /** The accessible name; default "How much the agent does". */
  label?: string;
}) {
  const id = useId();
  const all = stops();
  const here = all[value]!;
  const set = (n: number) => {
    const next = Math.min(LAST, Math.max(0, n)) as Autonomy;
    if (!disabled && next !== value) onChange(next);
  };
  const key = (e: KeyboardEvent<HTMLDivElement>) => {
    const to: Record<string, number> = {
      ArrowRight: value + 1,
      ArrowUp: value + 1,
      PageUp: value + 1,
      ArrowLeft: value - 1,
      ArrowDown: value - 1,
      PageDown: value - 1,
      Home: 0,
      End: LAST,
    };
    const next = to[e.key];
    if (next === undefined) return;
    e.preventDefault();
    set(next);
  };
  return (
    <div className="ai-slider" data-disabled={disabled || undefined}>
      <div className="ai-slider-ends" aria-hidden="true">
        <span>{t("Most restricted")}</span>
        <span>{t("Most freedom")}</span>
      </div>
      <div
        className="ai-slider-track"
        role="slider"
        tabIndex={disabled ? -1 : 0}
        aria-label={label ?? t("How much the agent does")}
        aria-valuemin={0}
        aria-valuemax={LAST}
        aria-valuenow={value}
        aria-valuetext={`${here.label}. ${here.sentence}`}
        aria-orientation="horizontal"
        aria-disabled={disabled || undefined}
        aria-describedby={`${id}-meaning`}
        onKeyDown={key}
      >
        <span className="ai-slider-rail" aria-hidden="true" />
        <span
          className="ai-slider-fill"
          aria-hidden="true"
          style={{ inlineSize: `${(value / LAST) * 100}%` }}
        />
        {all.map((s) => (
          <button
            key={s.level}
            type="button"
            tabIndex={-1}
            aria-hidden="true"
            disabled={disabled}
            className={`ai-slider-stop${s.level <= value ? " passed" : ""}`}
            style={{ insetInlineStart: `${(s.level / LAST) * 100}%` }}
            onClick={() => set(s.level)}
          />
        ))}
        <span
          className="ai-slider-thumb"
          aria-hidden="true"
          style={{ insetInlineStart: `${(value / LAST) * 100}%` }}
        />
      </div>
      <ol className="ai-slider-names" aria-hidden="true">
        {all.map((s) => (
          <li key={s.level} className={s.level === value ? "on" : undefined}>
            <button type="button" tabIndex={-1} disabled={disabled} onClick={() => set(s.level)}>
              {s.label}
            </button>
          </li>
        ))}
      </ol>
      <p id={`${id}-meaning`} className="ai-slider-meaning">
        <strong>{here.label}.</strong> {here.sentence}
      </p>
    </div>
  );
}
