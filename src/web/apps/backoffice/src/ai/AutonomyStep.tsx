// "How much should your agents do for you?": the slider with a Save button, shared by the first-run
// step (SetUp.tsx), the set-up card's step and Customize, AI. The default stop is Assistant, and
// nothing is stored until the person saves (`ai.autonomy_set`). Full is asked about first.
import { useState } from "react";
import { Button, Notice, t } from "@obop/ui";
import { AUTONOMY_DEFAULT, type Autonomy } from "./aiApi.ts";
import { AutonomySlider } from "./AutonomySlider.tsx";
import { FullQuestion } from "./FullQuestion.tsx";
import { FULL, useSaveLevel } from "./saveLevel.ts";

export function AutonomyStep({
  token,
  initial = AUTONOMY_DEFAULT,
  saveLabel,
  onSaved,
  onSkip,
}: {
  token: string;
  initial?: Autonomy;
  saveLabel?: string;
  onSaved: (level: Autonomy) => void;
  /** Offered on the first-run step, where the choice can wait for Customize, AI. */
  onSkip?: () => void;
}) {
  const [level, setLevel] = useState<Autonomy>(initial);
  const [asking, setAsking] = useState(false);
  const { busy, failed, clear, save } = useSaveLevel(token);
  async function store() {
    if (!(await save(level))) return;
    setAsking(false);
    onSaved(level);
  }
  return (
    <div className="ai-step">
      <AutonomySlider value={level} onChange={setLevel} disabled={busy} />
      {failed && !asking && (
        <Notice tone="danger" title={t("The choice could not be saved. Try again.")} />
      )}
      <div className="ai-step-actions">
        <Button
          variant="primary"
          loading={busy}
          onClick={() => {
            // A person who saves the level the instance already has is not asked again.
            if (level === FULL && initial !== FULL) {
              clear();
              setAsking(true);
            } else void store();
          }}
        >
          {saveLabel ?? t("Save")}
        </Button>
        {onSkip && (
          <Button variant="ghost" disabled={busy} onClick={onSkip}>
            {t("Decide later")}
          </Button>
        )}
      </div>
      {asking && (
        <FullQuestion
          busy={busy}
          failed={failed}
          onClose={() => setAsking(false)}
          onConfirm={() => void store()}
        />
      )}
    </div>
  );
}
