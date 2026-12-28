// The model of the chat, chosen at the top of the panel (D110): a menu of the models this instance
// may use, each with what tells its family apart. It is drawn only where there is a choice.
import { Icon, Menu, t } from "@obop/ui";
import { modelHint, modelName, shortModelName } from "./model.ts";

export function ModelPicker({
  models,
  value,
  disabled,
  onPick,
}: {
  /** The models the instance may use (`ai.status`). */
  models: readonly string[];
  /** The model the next message is answered by. */
  value: string;
  /** A turn runs: the model cannot change under it. */
  disabled?: boolean;
  onPick: (model: string) => void;
}) {
  if (models.length < 2) return null;
  const name = modelName(value);
  const short = shortModelName(value);
  return (
    <Menu
      ariaLabel={t("AI model: {model}", { model: name })}
      triggerClassName="btn small ai-model"
      disabled={disabled}
      trigger={
        <>
          <span className="ai-model-name">
            {/* The maker's name goes first where there is little room (ai.css). */}
            {name !== short && <span className="ai-model-maker">Claude </span>}
            {short}
          </span>
          <Icon name="chevron-down" size={14} />
        </>
      }
      items={models.map((id) => ({
        label: modelName(id),
        description: modelHint(id),
        checked: id === value,
        onSelect: () => onPick(id),
      }))}
    />
  );
}
