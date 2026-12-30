import { useCallback, useEffect, useId, useState } from "react";
import { Button, Icon, Notice, getLang, t } from "@obop/ui";
import { plans as fetchPlans, type Plan, type PlanChoice, type TrialOffer } from "./api.ts";

/** The models on a key, as the people reading know them. */
const MODEL_NAMES: Record<string, string> = {
  "claude-haiku-5-5": "Haiku",
  "claude-sonnet-5-6": "Sonnet",
  "claude-opus-5-6": "Opus",
};

/** A price in the language of the page, not of the browser: "19 €" in German, "€19" in English. */
export function money(eur: number, currency: string): string {
  return new Intl.NumberFormat(getLang(), {
    style: "currency",
    currency,
    maximumFractionDigits: 0,
  }).format(eur);
}

/** A date in the language of the page, not of the browser: "24 December 2026", "24. Dezember 2026". */
export function dateOf(seconds: number): string {
  return new Intl.DateTimeFormat(getLang(), { dateStyle: "long" }).format(new Date(seconds * 1000));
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
  /** The free trial of this server, when it offers one (OR-53). */
  trial: TrialOffer | null;
  /**
   * The plans can be bought. With no payment provider they cannot, and the trial is all there is:
   * the cards of the plans are then not shown, so nobody is offered what cannot be had.
   */
  plansOpen: boolean;
  /** Signing in with Google is set up on this server, so the button is shown. */
  google: boolean;
  microsoft: boolean;
  /** The plans could not be fetched (no answer, or an error): `retry` asks again. */
  failed: boolean;
  retry: () => void;
};

/** Whether a plan can be bought now (an older control plane does not say: it sells them all). */
export const isOffered = (p: Plan) => p.offered !== false;

/**
 * The plans, whether a new instance starts with a payment (`billing`) or at once, the free trial
 * if the server offers one, and whether the plans can be bought at all (`plansOpen`; a server
 * that does not say is an older one, whose plans are open).
 */
export function usePlans(): PlansState {
  const [list, setList] = useState<Plan[] | null>(null);
  const [billing, setBilling] = useState(false);
  const [trial, setTrial] = useState<TrialOffer | null>(null);
  const [plansOpen, setPlansOpen] = useState(true);
  const [microsoft, setMicrosoft] = useState(false);
  const [google, setGoogle] = useState(false);
  const [failed, setFailed] = useState(false);
  const [round, setRound] = useState(0);
  useEffect(() => {
    let live = true;
    void fetchPlans().then((r) => {
      if (!live) return;
      if (r.ok) {
        setList(r.value.plans);
        setBilling(r.value.billing === true);
        setTrial(r.value.trial ?? null);
        setPlansOpen(r.value.plans_open !== false);
        setMicrosoft(r.value.microsoft === true);
        setGoogle(r.value.google === true);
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
  return { list, billing, trial, plansOpen, google, microsoft, failed, retry };
}

/** What the free trial is, as a list: the same lines on its card and where it stands alone. */
function TrialDetails({ trial, id, preset }: { trial: TrialOffer; id: string; preset: boolean }) {
  return (
    <ul id={id}>
      <li>{preset ? t("One instance") : t("One instance, with every module")}</li>
      <li>
        {t(
          "{days, plural, one {The instance and everything in it is deleted after # day} other {The instance and everything in it is deleted after # days}}",
          { days: trial.days },
        )}
      </li>
      <li>{t("The AI agent is not part of the trial")}</li>
      <li>{t("For trying obop out, not for real customer data or personal data")}</li>
    </ul>
  );
}

/**
 * The free trial as a card. Beside the plans it is a radio like them (the browser gives the group
 * its arrow keys); `alone` is for a server whose plans cannot be bought yet, where there is
 * nothing to choose and the card is only said. A trial that is full cannot be chosen, and says why
 * where the person is looking, before they type a name (OR-53).
 */
export function TrialCard({
  trial,
  chosen = false,
  onChoose,
  alone = false,
  preset = false,
}: {
  trial: TrialOffer;
  chosen?: boolean;
  onChoose?: () => void;
  alone?: boolean;
  preset?: boolean;
}) {
  const id = useId();
  const full = !trial.open;
  const body = (
    <>
      <span className="plan-name" id={`${id}-name`}>
        {t("Free trial")}
      </span>
      {!alone && (
        <span className="plan-check" aria-hidden="true">
          <Icon name="check-circle" size={22} />
        </span>
      )}
      <span className="plan-price" id={`${id}-price`}>
        {t("{days, plural, one {Free for # day} other {Free for # days}}", { days: trial.days })}
      </span>
      <span className="hint" id={`${id}-pay`}>
        {t("No payment details needed")}
      </span>
      {full && (
        <Notice tone="warning" title={t("Free trials are full right now. Try again later.")} />
      )}
      <TrialDetails preset={preset} trial={trial} id={`${id}-details`} />
    </>
  );
  if (alone)
    return (
      <section className="plan-card panel trial-alone" aria-labelledby={`${id}-name`}>
        {body}
      </section>
    );
  return (
    <label className={`plan-card panel${chosen ? " chosen" : ""}`}>
      <input
        type="radio"
        name="plan"
        value="trial"
        checked={chosen}
        disabled={full}
        onChange={onChoose}
        aria-labelledby={`${id}-name`}
        aria-describedby={`${id}-price ${id}-pay ${id}-details`}
      />
      {body}
    </label>
  );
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
        aria-describedby={`${id}-price ${id}-vat ${id}-details`}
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
      <span className="hint" id={`${id}-vat`}>
        {t("excluding VAT")}
      </span>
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
        <li>{t("AI allowance: {amount} a month", { amount: usd(p.ai_cap_usd) })}</li>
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

/**
 * The free trial, if there is one, and the plans that are offered as cards to choose from (a radio
 * group, so the arrow keys move between them). Where the plans cannot be bought (`plansOpen` false) only the
 * trial is said, and there is nothing to choose.
 */
export function PlanPicker({
  list,
  failed = false,
  onRetry,
  value,
  onChange,
  trial = null,
  plansOpen = true,
  preset = false,
}: {
  list: Plan[] | null;
  /** The plans could not be fetched: say so, and offer `onRetry`. */
  failed?: boolean;
  onRetry?: () => void;
  value: PlanChoice;
  onChange: (choice: PlanChoice) => void;
  /** The free trial of this server, if it has one. */
  trial?: TrialOffer | null;
  /** The plans can be bought. */
  plansOpen?: boolean;
  preset?: boolean;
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
  if (!plansOpen && trial) return <TrialCard preset={preset} trial={trial} alone />;
  const offered = list.filter(isOffered);
  if (offered.length === 0 && !trial)
    return <Notice tone="warning" title={t("Plans are not available.")} />;
  return (
    <fieldset className="plan-picker">
      <legend>{t("Choose a plan")}</legend>
      <div className="plan-cards">
        {trial && (
          <TrialCard
            preset={preset}
            trial={trial}
            chosen={value === "trial"}
            onChoose={() => onChange("trial")}
          />
        )}
        {offered.map((p) => (
          <PlanCard key={p.id} p={p} chosen={p.id === value} onChoose={() => onChange(p.id)} />
        ))}
      </div>
      <p className="hint">
        {t("The AI allowance starts again on the first of each month.")}{" "}
        {t(
          "How many tokens the allowance buys depends on the model. A stronger model uses it faster.",
        )}
      </p>
    </fieldset>
  );
}
