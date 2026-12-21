import { useCallback, useEffect, useId, useState } from "react";
import { Button, Icon, Notice, getLang, t } from "@obop/ui";
import { plans as fetchPlans, type Plan, type PlanId } from "./api.ts";

/** The models on a key, as the people reading know them. */
const MODEL_NAMES: Record<string, string> = {
  "claude-haiku-5-5": "Haiku",
  "claude-sonnet-5-5": "Sonnet",
  "claude-opus-5-5": "Opus",
};

/** A price in the language of the page, not of the browser: "19 €" in German, "€19" in English. */
export function money(eur: number, currency: string): string {
  return new Intl.NumberFormat(getLang(), {
    style: "currency",
    currency,
    maximumFractionDigits: 0,
  }).format(eur);
}

/**
 * An amount of the AI allowance in US dollars, the unit the proxy meters in: "$4", "$0.37". A token
 * count is not shown: it is the allowance at the price of one model (Haiku), so it is true for that
 * model only and a stronger model reaches the cap sooner (D110, audit SGN5).
 */
export function usd(n: number): string {
  return new Intl.NumberFormat(getLang(), {
    style: "currency",
    currency: "USD",
    minimumFractionDigits: Number.isInteger(n) ? 0 : 2,
    maximumFractionDigits: 2,
  }).format(n);
}

export type PlansState = {
  /** `null` until the plans arrive (or while they could not be fetched: see `failed`). */
  list: Plan[] | null;
  /** A new instance starts with a payment. */
  billing: boolean;
  /** The plans could not be fetched (no answer, or an error): `retry` asks again. */
  failed: boolean;
  retry: () => void;
};

/** The plans, and whether a new instance starts with a payment (`billing`) or at once. */
export function usePlans(): PlansState {
  const [list, setList] = useState<Plan[] | null>(null);
  const [billing, setBilling] = useState(false);
  const [failed, setFailed] = useState(false);
  const [round, setRound] = useState(0);
  useEffect(() => {
    let live = true;
    void fetchPlans().then((r) => {
      if (!live) return;
      if (r.ok) {
        setList(r.value.plans);
        setBilling(r.value.billing === true);
        setFailed(false);
      } else {
        // Not an empty list: "no plans" and "could not ask" are different things to be told.
        setFailed(true);
      }
    });
    return () => {
      live = false;
    };
  }, [round]);
  const retry = useCallback(() => {
    setFailed(false);
    setRound((n) => n + 1);
  }, []);
  return { list, billing, failed, retry };
}

/**
 * One plan as a card. The control is a native radio button, so the browser gives the group its
 * arrow keys and tells a screen reader which plan is chosen; the card is its label, but the
 * accessible name is the plan's name alone and the price and the list are its description. The
 * chosen card shows a check mark besides its colour (audit SGN13).
 */
function PlanCard({ p, chosen, onChoose }: { p: Plan; chosen: boolean; onChoose: () => void }) {
  const id = useId();
  return (
    <label className={`plan-card panel${chosen ? " chosen" : ""}`}>
      <input
        type="radio"
        name="plan"
        value={p.id}
        checked={chosen}
        onChange={onChoose}
        aria-labelledby={`${id}-name`}
        aria-describedby={`${id}-price ${id}-details`}
      />
      <span className="plan-name" id={`${id}-name`}>
        {p.name}
      </span>
      <span className="plan-check" aria-hidden="true">
        <Icon name="check-circle" size={22} />
      </span>
      <span className="plan-price" id={`${id}-price`}>
        {t("{price} a month", { price: money(p.price_eur, p.currency) })}
      </span>
      <span className="hint">{t("excluding VAT")}</span>
      <ul id={`${id}-details`}>
        <li>
          {/* A plan's count is the most an account may hold, not what its price includes:
              every instance is its own subscription (D110, audit SGN3, DOC6). */}
          {p.instances > 1
            ? t(
                "Up to {count} instances. Each one is billed on its own and has its own AI allowance.",
                {
                  count: p.instances,
                },
              )
            : t("One instance")}
        </li>
        <li>{t("AI allowance: {amount} per 30 days", { amount: usd(p.ai_cap_usd) })}</li>
        <li>
          {t("Models: {models}", {
            models: p.models.map((m) => MODEL_NAMES[m] ?? m).join(", "),
          })}
        </li>
        <li>{t("Every module on every plan")}</li>
      </ul>
    </label>
  );
}

/** The three plans as cards to choose from (a radio group, so the arrow keys move between them). */
export function PlanPicker({
  list,
  failed = false,
  onRetry,
  value,
  onChange,
}: {
  list: Plan[] | null;
  /** The plans could not be fetched: say so, and offer `onRetry`. */
  failed?: boolean;
  onRetry?: () => void;
  value: PlanId;
  onChange: (id: PlanId) => void;
}) {
  if (list === null && failed)
    return (
      <div className="plan-failed" role="alert">
        <Notice tone="warning" title={t("The plans could not be loaded.")} />
        {onRetry && (
          <Button variant="ghost" icon="replay" onClick={onRetry}>
            {t("Try again")}
          </Button>
        )}
      </div>
    );
  if (list === null) return <p className="hint">{t("Loading plans…")}</p>;
  if (list.length === 0) return <Notice tone="warning" title={t("Plans are not available.")} />;
  return (
    <fieldset className="plan-picker">
      <legend>{t("Choose a plan")}</legend>
      <div className="plan-cards">
        {list.map((p) => (
          <PlanCard key={p.id} p={p} chosen={p.id === value} onChoose={() => onChange(p.id)} />
        ))}
      </div>
      <p className="hint">
        {t(
          "How many tokens the allowance buys depends on the model. A stronger model uses it faster.",
        )}
      </p>
    </fieldset>
  );
}
