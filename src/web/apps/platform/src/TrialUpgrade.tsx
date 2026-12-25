import { useState } from "react";
import { Button, Dialog, Notice, t, useWorded } from "@obop/ui";
import { subscribe, type Instance, type Plan, type PlanId } from "./api.ts";
import { PlanPicker, isOffered } from "./plans.tsx";
import { serverMessage } from "./serverMessage.ts";

/**
 * What going to Stripe came to, from the address it sends the person back to: `success` or
 * `cancelled` for a new instance, `plan` or `kept` for the free trial `instance`.
 */
export type StripeReturn = { what: string; instance: string };

export function readStripeReturn(search: string): StripeReturn | null {
  const q = new URLSearchParams(search);
  const what = q.get("checkout");
  return what ? { what, instance: q.get("instance") ?? "" } : null;
}

/** The trial has become a plan and its service is given the plan's settings (the phase text). */
export const gettingItsPlan = (i: Instance) =>
  i.status === "running" && i.phase === "Setting up your plan";

/**
 * From a free trial to a plan, in place (D115): the plans, and Stripe's page behind the button.
 * Shown only where plans can be bought. Nothing changes here: the control plane turns the trial
 * into the plan when Stripe confirms the payment, and a person who comes back without paying has
 * the trial they had.
 */
export function TrialUpgrade({
  token,
  instance,
  plans,
  onClose,
}: {
  token: string;
  instance: Instance;
  /** The plans; `null` while they are loaded. One that is not offered now cannot be bought. */
  plans: Plan[] | null;
  onClose: () => void;
}) {
  // What the person picked; until they do, the first plan that is offered.
  const [picked, setPicked] = useState<PlanId>("solo");
  const offered = (plans ?? []).filter(isOffered).map((p) => p.id);
  const plan = offered.includes(picked) ? picked : (offered[0] ?? picked);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useWorded();
  return (
    <Dialog
      size="lg"
      title={t("Choose a plan for {name}", { name: instance.name })}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t("Cancel")}</Button>
          <Button
            variant="primary"
            type="submit"
            form="trial-upgrade"
            loading={busy}
            disabled={offered.length === 0}
          >
            {t("Continue to payment")}
          </Button>
        </>
      }
    >
      <form
        id="trial-upgrade"
        className="trial-upgrade"
        onSubmit={async (e) => {
          e.preventDefault();
          setBusy(true);
          setError(null);
          const r = await subscribe(token, instance.id, plan);
          // Stripe takes the payment and sends the person back here. The button stays busy: the
          // page is on its way out.
          if (r.ok) return window.location.assign(r.value.checkout_url);
          setBusy(false);
          setError(() => serverMessage(r.error, r.code));
        }}
      >
        <p>
          {t(
            "The instance stays as it is, with everything in it. When the payment arrives, its end date goes away and it restarts once with the settings of the plan.",
          )}
        </p>
        <PlanPicker list={plans} value={plan} onChange={(p) => p !== "trial" && setPicked(p)} />
        {error && <Notice tone="danger" title={error} />}
      </form>
    </Dialog>
  );
}
