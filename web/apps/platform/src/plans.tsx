import { useEffect, useState } from "react";
import { Notice, t } from "@obop/ui";
import { plans as fetchPlans, type Plan, type PlanId } from "./api.ts";

/** The models on a key, as the people reading know them. */
const MODEL_NAMES: Record<string, string> = {
  "claude-haiku-5-5": "Haiku",
  "claude-sonnet-5-5": "Sonnet",
  "claude-opus-5-5": "Opus",
};

export function money(eur: number, currency: string): string {
  return new Intl.NumberFormat(undefined, {
    style: "currency",
    currency,
    maximumFractionDigits: 0,
  }).format(eur);
}

export function tokens(n: number): string {
  return new Intl.NumberFormat(undefined, { notation: "compact", maximumFractionDigits: 0 }).format(
    n,
  );
}

/** The plans, and whether a new instance starts with a payment (`billing`) or at once. */
export function usePlans(): { list: Plan[] | null; billing: boolean } {
  const [list, setList] = useState<Plan[] | null>(null);
  const [billing, setBilling] = useState(false);
  useEffect(() => {
    let live = true;
    void fetchPlans().then((r) => {
      if (!live) return;
      setList(r.ok ? r.value.plans : []);
      setBilling(r.ok && r.value.billing === true);
    });
    return () => {
      live = false;
    };
  }, []);
  return { list, billing };
}

/** The three plans as cards to choose from (a radio group, so the arrow keys move between them). */
export function PlanPicker({
  list,
  value,
  onChange,
}: {
  list: Plan[] | null;
  value: PlanId;
  onChange: (id: PlanId) => void;
}) {
  if (list === null) return <p className="hint">{t("Loading plans…")}</p>;
  if (list.length === 0) return <Notice tone="warning" title={t("Plans are not available.")} />;
  return (
    <fieldset className="plan-picker">
      <legend>{t("Choose a plan")}</legend>
      <div className="plan-cards">
        {list.map((p) => (
          <label key={p.id} className={`plan-card panel${p.id === value ? " chosen" : ""}`}>
            <input
              type="radio"
              name="plan"
              value={p.id}
              checked={p.id === value}
              onChange={() => onChange(p.id)}
            />
            <span className="plan-name">{p.name}</span>
            <span className="plan-price">
              {t("{price} a month", { price: money(p.price_eur, p.currency) })}
            </span>
            <span className="hint">{t("excluding VAT")}</span>
            <ul>
              <li>{t("Instances: {count}", { count: p.instances })}</li>
              <li>
                {t("AI allowance: about {tokens} tokens a month", {
                  tokens: tokens(p.approx_tokens),
                })}
              </li>
              <li>
                {t("Models: {models}", {
                  models: p.models.map((m) => MODEL_NAMES[m] ?? m).join(", "),
                })}
              </li>
              <li>{t("Every module on every plan")}</li>
            </ul>
          </label>
        ))}
      </div>
    </fieldset>
  );
}
