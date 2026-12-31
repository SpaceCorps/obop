import { t } from "@obop/ui";
import type { AiStatus } from "./aiApi.ts";
import { modelName } from "./model.ts";

export function ModelRecommendation({ status }: { status: AiStatus }) {
  const hint = status.recommendation;
  if (!hint || !status.models?.includes(hint.model)) return null;
  const reason = {
    routine: t("Recommended for everyday tasks"),
    proposals: t("Recommended for changes you review before approval"),
    quick: t("Recommended for quick questions"),
    reads: t("Recommended for read-only analysis"),
  }[hint.kind];
  if (!reason) return null;
  return (
    <p className="hint">
      <strong>{modelName(hint.model)}</strong> · {reason}.{" "}
      {status.models.length > 1 && t("You can choose a different model for each chat.")}
    </p>
  );
}
