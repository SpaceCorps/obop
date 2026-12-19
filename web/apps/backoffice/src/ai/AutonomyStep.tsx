// "How much should your agents do for you?": the slider with a Save button, shared by the first-run
// step (SetUp.tsx), the set-up card's step and Customize, AI. The default stop is Assistant, and
// nothing is stored until the person saves (`ai.autonomy_set`).
import { useState } from "react";
import { Button, Notice, t } from "@obop/ui";
import { autonomySet, AUTONOMY_DEFAULT, type Autonomy } from "./aiApi.ts";
import { AutonomySlider } from "./AutonomySlider.tsx";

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
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState(false);
  async function save() {
    setBusy(true);
    setFailed(false);
    const r = await autonomySet(token, level);
    setBusy(false);
    if (r.ok) onSaved(level);
    else setFailed(true);
  }
  return (
    <div className="ai-step">
      <AutonomySlider value={level} onChange={setLevel} disabled={busy} />
      {failed && <Notice tone="danger" title={t("The choice could not be saved. Try again.")} />}
      <div className="ai-step-actions">
        <Button variant="primary" loading={busy} onClick={() => void save()}>
          {saveLabel ?? t("Save")}
        </Button>
        {onSkip && (
          <Button variant="ghost" disabled={busy} onClick={onSkip}>
            {t("Decide later")}
          </Button>
        )}
      </div>
    </div>
  );
}
