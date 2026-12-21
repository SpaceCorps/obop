// The autonomy chip of the assistant's composer (D110, docs/spec/hosted-ai.md section 5): the level
// the assistant works at, and for the people who may change it a slider in a popover.
//
// The level is the instance's (setting `ai.autonomy`), so a change is for everybody, and
// `ai.autonomy_set` is for administrators. Anybody the server does not let call it gets no chip,
// where there used to be a slider that moved and snapped back without a word (audit UI9).
//
// A key press only moves the slider. The level is sent once, when the choice is made: a click on a
// stop, Enter, or the focus leaving the slider for another part of the page (Tab, or a click on the
// chip's own button). A choice that was not made is dropped, not sent, when the person closes the
// popover with Escape or presses anywhere else on the page: the click that went to the composer is
// not a decision to change what every person on the instance gets. A refusal is said in the popover
// and the slider goes back to the level the server has.
import { useEffect, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";
import { Icon, Notice, Popover, t } from "@obop/ui";
import { followSettings, type Settings } from "../api.ts";
import { mayCall } from "../approvals/planApi.ts";
import { autonomySet, type Autonomy } from "./aiApi.ts";
import { AutonomySlider } from "./AutonomySlider.tsx";
import { stops } from "./words.ts";

export function AutonomyChip({
  token,
  level,
  onChanged,
  onSettings,
}: {
  token: string;
  /** The level the instance is at now. */
  level: Autonomy;
  /** The server has a new level that was chosen here. */
  onChanged: (level: Autonomy) => void;
  /** The settings as the server holds them after the change, for the page's copy. */
  onSettings?: (s: Settings) => void;
}) {
  const [may, setMay] = useState(false);
  useEffect(() => {
    let live = true;
    setMay(false);
    void mayCall(token, "ai.autonomy_set").then((yes) => live && setMay(yes));
    return () => {
      live = false;
    };
  }, [token]);
  // Nothing to use, so nothing is drawn. The empty item keeps the bar's two ends: on a phone the hint
  // is hidden and the bar spreads its items, which would leave the send button at the wrong end.
  if (!may) return <span aria-hidden="true" />;
  const here = stops()[level]!;
  return (
    <Popover
      className="btn ai-chip"
      align="start"
      ariaLabel={t("Autonomy: {level}. Change", { level: here.label })}
      label={
        <>
          <Icon name="sparkle" size={14} />
          {here.label}
        </>
      }
    >
      {() => (
        <ChipPanel token={token} level={level} onChanged={onChanged} onSettings={onSettings} />
      )}
    </Popover>
  );
}

function ChipPanel({
  token,
  level,
  onChanged,
  onSettings,
}: {
  token: string;
  level: Autonomy;
  onChanged: (level: Autonomy) => void;
  onSettings?: (s: Settings) => void;
}) {
  // Where the slider stands while the choice is being made; nothing is sent before it is made.
  const [chosen, setChosen] = useState<Autonomy>(level);
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  // `chosen` as the handler of the event that set it can read it, before the next render.
  const latest = useRef<Autonomy>(level);
  const sending = useRef(false);
  const root = useRef<HTMLDivElement>(null);
  // A press outside the popover or Escape has dropped the choice: the focus that leaves with it
  // is not a decision, and nothing is sent. (The popover closes itself on the same press.)
  const dropped = useRef(false);
  useEffect(() => {
    const press = (e: MouseEvent) => {
      const popover = root.current?.closest(".dropdown");
      if (popover && !e.composedPath().includes(popover)) dropped.current = true;
    };
    const key = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") dropped.current = true;
    };
    addEventListener("mousedown", press, true);
    addEventListener("keydown", key, true);
    return () => {
      removeEventListener("mousedown", press, true);
      removeEventListener("keydown", key, true);
    };
  }, []);

  function choose(n: Autonomy) {
    latest.current = n;
    setChosen(n);
    setFailed(false);
  }

  /** Send the level the slider stands at, once, when it is not the one the instance has. */
  async function commit() {
    const n = latest.current;
    if (n === level || sending.current || dropped.current) return;
    sending.current = true;
    setBusy(true);
    let saved = false;
    try {
      saved = (await autonomySet(token, n)).ok;
    } catch {
      // A call that threw is a choice that was not saved, like a refusal.
    } finally {
      // Whatever happened, the slider is free again.
      sending.current = false;
      setBusy(false);
    }
    if (saved) {
      onChanged(n);
      void followSettings(token, onSettings);
    } else {
      latest.current = level;
      setChosen(level);
      setFailed(true);
    }
  }

  return (
    <div
      ref={root}
      className="ai-chip-panel"
      // A click on a stop or on a name has chosen it (the slider told `choose` first).
      onClick={() => void commit()}
      onKeyDown={(e: KeyboardEvent) => {
        if (e.key === "Enter") void commit();
      }}
      // Focus going from the slider to another part of the panel is not leaving it.
      onBlur={(e: FocusEvent<HTMLDivElement>) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) void commit();
      }}
    >
      <AutonomySlider value={chosen} onChange={choose} disabled={busy} />
      {failed && <Notice tone="danger" title={t("The choice could not be saved. Try again.")} />}
    </div>
  );
}
