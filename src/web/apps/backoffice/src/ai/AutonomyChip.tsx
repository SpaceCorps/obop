// The autonomy chip of the assistant's composer (D110, docs/spec/hosted-ai.md section 5): the level
// the assistant works at, what it means, and for the people who may change it a slider in a popover.
//
// The level is the instance's (setting `ai.autonomy`), so a change is for everybody, and
// `ai.autonomy_set` is for administrators. Everybody sees the level, because it says what becomes of
// what they ask; a person the server does not let change it reads what it means and who sets it, and
// gets no slider that would move and snap back without a word (audit UI9).
//
// A key press or a click only moves the slider. The level is sent once, by the button that says whom
// it is for ("Set for everyone") or by Enter on the slider. Everything else drops the choice: Escape,
// Cancel, a press anywhere else and the focus going elsewhere, because none of them is a decision to
// change what every person on the instance gets (audit Z33). Full is asked about first. A refusal is
// said where the choice was made, and the slider goes back to the level the server has.
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Button, Icon, Notice, Popover, t } from "@obop/ui";
import type { Settings } from "../api.ts";
import { mayCall } from "../approvals/planApi.ts";
import type { Autonomy } from "./aiApi.ts";
import { AutonomySlider } from "./AutonomySlider.tsx";
import { FullQuestion } from "./FullQuestion.tsx";
import { FULL, useSaveLevel, type LevelSaver } from "./saveLevel.ts";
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
  // Until the catalogue says that this person may change the level, it is only shown.
  const [may, setMay] = useState(false);
  const [asking, setAsking] = useState(false);
  const saver = useSaveLevel(token, onSettings);
  useEffect(() => {
    let live = true;
    setMay(false);
    void mayCall(token, "ai.autonomy_set").then((yes) => live && setMay(yes));
    return () => {
      live = false;
    };
  }, [token]);
  const here = stops()[level]!;

  async function set(n: Autonomy): Promise<boolean> {
    const saved = await saver.save(n);
    if (saved) onChanged(n);
    return saved;
  }

  return (
    <>
      <Popover
        className="btn ai-chip"
        align="start"
        ariaLabel={
          may
            ? t("Autonomy: {level}. Change", { level: here.label })
            : t("Autonomy: {level}. What it means", { level: here.label })
        }
        label={
          <>
            <Icon name="sparkle" size={14} />
            {here.label}
          </>
        }
      >
        {(close) =>
          may ? (
            <ChipPanel
              level={level}
              saver={saver}
              onCancel={close}
              onSet={async (n) => {
                if (n === FULL) {
                  // The question lies over the page; the popover has nothing left to say.
                  close();
                  setAsking(true);
                } else if (await set(n)) close();
              }}
            />
          ) : (
            <div className="ai-chip-panel ai-chip-note">
              <p>
                <strong>{here.label}.</strong> {here.sentence}
              </p>
              <p className="hint">
                {t("An administrator sets this for everyone who uses this instance.")}
              </p>
            </div>
          )
        }
      </Popover>
      {asking && (
        <FullQuestion
          busy={saver.busy}
          failed={saver.failed}
          onClose={() => setAsking(false)}
          onConfirm={() => void set(FULL).then((saved) => saved && setAsking(false))}
        />
      )}
    </>
  );
}

function ChipPanel({
  level,
  saver,
  onSet,
  onCancel,
}: {
  level: Autonomy;
  saver: LevelSaver;
  /** The person made the choice: send it (or ask first, for Full). */
  onSet: (level: Autonomy) => Promise<void>;
  onCancel: () => void;
}) {
  // Where the slider stands while the choice is being made; it lives as long as the popover does.
  const [chosen, setChosen] = useState<Autonomy>(level);
  const root = useRef<HTMLDivElement>(null);
  const { busy, failed, clear } = saver;
  // The popover opens on the slider, and what an earlier try said is not about this one.
  useEffect(() => {
    clear();
    root.current?.querySelector<HTMLElement>("[role=slider]")?.focus({ preventScroll: true });
    // Only when the popover opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    if (failed) setChosen(level);
  }, [failed, level]);

  const make = () => {
    if (chosen !== level && !busy) void onSet(chosen);
  };
  return (
    <div
      ref={root}
      className="ai-chip-panel"
      onKeyDown={(e: KeyboardEvent) => {
        if (e.key !== "Enter" || (e.target as Element).getAttribute("role") !== "slider") return;
        // The key ends here: the question for Full takes the focus at once, and the rest of the same
        // key press would answer it with its Cancel button.
        e.preventDefault();
        make();
      }}
    >
      <AutonomySlider
        value={chosen}
        disabled={busy}
        onChange={(n) => {
          clear();
          setChosen(n);
        }}
      />
      <p className="hint">{t("This applies to everyone who uses this instance.")}</p>
      {failed && <Notice tone="danger" title={t("The choice could not be saved. Try again.")} />}
      <div className="ai-step-actions">
        <Button variant="primary" loading={busy} disabled={chosen === level} onClick={make}>
          {t("Set for everyone")}
        </Button>
        <Button variant="ghost" disabled={busy} onClick={onCancel}>
          {t("Cancel")}
        </Button>
      </div>
    </div>
  );
}
