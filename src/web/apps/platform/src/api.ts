import type { Factor } from "@obop/ui";

export type Instance = {
  owner_login?: boolean;
  id: string;
  name: string;
  slug: string;
  status:
    | "awaiting_payment"
    | "provisioning"
    | "running"
    | "past_due"
    | "suspended"
    | "failed"
    | "deleting";
  url: string;
  /**
   * Where the person signs in to the instance: its back office. The control plane says it, since
   * it depends on how the instance was started (under /admin/ for one from the image, at the root
   * for one made on this machine). Absent from an older control plane.
   */
  admin_url?: string;
  error: string;
  /** What the background job is doing right now. */
  phase: string;
  /** D110: the plan, how much the agent does on its own (0 to 3), the end of the paid period. */
  plan: PlanId | "trial" | "";
  autonomy: number;
  paid_until: number;
  /** The end of a free trial (seconds since the epoch), after which the instance is deleted; 0 when it is no trial. */
  trial_ends_at?: number;
  /** The instance has an AI key, so its allowance can be read. */
  ai: boolean;
  /**
   * The instance has a subscription, so the billing portal exists. On a free trial it says that a
   * payment for a plan is on its way (a bank debit takes days): the trial becomes the plan when it
   * arrives.
   */
  billing: boolean;
  /**
   * What is to be paid now: `due` (the instance itself, or the change to `pending_plan`; `pay`
   * gives the page), `on_its_way` (a bank payment takes days) or nothing. Absent from an older
   * control plane.
   */
  payment?: "" | "due" | "on_its_way";
  /** The plan the instance moves to when its payment arrives. */
  pending_plan?: PlanId | "";
};

export type PlanId = "solo" | "team" | "business";

/** What is chosen when a new instance is made: a plan, or the free trial (OR-53). */
export type PlanChoice = PlanId | "trial";

/** The free trial of this control plane: how long it lasts, and whether there is room for one more. */
export type TrialOffer = { days: number; open: boolean };

export type Plan = {
  id: PlanId;
  name: string;
  price_eur: number;
  currency: string;
  instances: number;
  ai_cap_usd: number;
  approx_tokens: number;
  models: string[];
  rpm: number;
  /** False while the plan cannot be bought: its price at Stripe is not the one shown here. */
  offered?: boolean;
};

export type AiUsage = {
  spend_usd: number;
  cap_usd: number;
  approx_tokens_used: number;
  approx_tokens_cap: number;
  resets_at: string | null;
};

export type Result<T> =
  | { ok: true; value: T }
  | { ok: false; error: string; status: number; code: string };

/** The code of a call that got no answer at all: status 0, `serverMessage` words it. */
export const NETWORK = "network";

async function request<T>(
  token: string,
  method: string,
  path: string,
  body?: object,
): Promise<Result<T>> {
  let res: Response;
  try {
    res = await fetch(path, {
      method,
      headers: {
        "content-type": "application/json",
        ...(token ? { authorization: `Bearer ${token}` } : {}),
      },
      body: body ? JSON.stringify(body) : undefined,
    });
  } catch {
    // The network dropped, the server is restarting or the request was blocked. Never a
    // rejection: a page must not freeze on "loading" or stay busy because a request was lost
    // (D110, audit SGN12). Whether the server saw it first is unknown.
    return { ok: false, error: NETWORK, status: 0, code: NETWORK };
  }
  const json = await res.json().catch(() => ({}));
  return res.ok
    ? { ok: true, value: json as T }
    : { ok: false, error: json.error ?? res.statusText, status: res.status, code: json.code ?? "" };
}

export const signup = (email: string, password: string) =>
  request<{ token: string }>("", "POST", "/api/platform/signup", { email, password });
/** A sign-in step: a session, or the demand for a second factor (D53). */
export type LoginStep = { token?: string; mfa_required?: boolean; mfa_token?: string };
export const login = (email: string, password: string) =>
  request<LoginStep>("", "POST", "/api/platform/login", { email, password });
export const loginMfa = (mfaToken: string, factor: Factor) =>
  request<LoginStep>("", "POST", "/api/platform/login/mfa", { mfa_token: mfaToken, ...factor });
export const list = (token: string) =>
  request<{ instances: Instance[] }>(token, "GET", "/api/platform/instances");
/**
 * The return from Google: the one-time code that the address came back with (`#google=`) for a
 * session, or the demand for a second factor, as a sign-in with a password gives. The browser
 * sends the cookie that came with the code along with it.
 */
export const providerExchange = (provider: import("./google.tsx").Provider, code: string) =>
  request<LoginStep>("", "POST", `/api/platform/${provider}/exchange`, { code });
/**
 * Only an explicit owner_login offer lets an external account skip the instance password.
 */
export type Me = {
  owner_login?: boolean;
  provider?: import("./google.tsx").Provider;
  email: string;
  password?: boolean;
};
export const me = (token: string) => request<Me>(token, "GET", "/api/platform/me");
/**
 * The reply carries the instance's fields, and `checkout_url` when payment comes first.
 * `adminPassword` is the password of the instance's administrator, asked for only when the account
 * has none (`Me.password` false); it is the account's own password otherwise.
 */
export const create = (
  token: string,
  name: string,
  plan: PlanChoice,
  autonomy: number,
  adminPassword?: string,
  industry?: string,
) =>
  request<Instance & { checkout_url: string | null }>(token, "POST", "/api/platform/instances", {
    name,
    plan,
    autonomy,
    ...(adminPassword ? { admin_password: adminPassword } : {}),
    ...(industry ? { industry } : {}),
  });
/**
 * The plans, whether a new instance starts with a payment (`billing`), the free trial if there is
 * one (`trial`), and whether the plans can be bought at all (`plans_open`: with no Stripe they
 * cannot, and the cards are for the day they can). `google` says that Google sign-in is set up:
 * the button is not shown on a control plane that has no Google client.
 */
export const plans = () =>
  request<{
    plans: Plan[];
    billing?: boolean;
    trial?: TrialOffer | null;
    plans_open?: boolean;
    google?: boolean;
    microsoft?: boolean;
  }>("", "GET", "/api/platform/plans");
/**
 * Where the person pays what the instance waits for: Stripe's open page, or a new one when that is
 * over. `pay_url` is null when nothing is left to pay (the payment came in the meantime).
 */
export const launch = (token: string, id: string) =>
  request<{ action: string; ticket: string }>(
    token,
    "POST",
    `/api/platform/instances/${encodeURIComponent(id)}/launch`,
    {},
  );
export const pay = (token: string, id: string) =>
  request<Instance & { pay_url: string | null }>(
    token,
    "POST",
    `/api/platform/instances/${id}/pay`,
    {},
  );
export const billingPortal = (token: string, id: string) =>
  request<{ url: string }>(token, "POST", `/api/platform/instances/${id}/billing-portal`, {});
/**
 * Turn a free trial into a plan in place (D115): the address of the page where it is paid for. The
 * trial is what it was until the payment is there.
 */
export const subscribe = (token: string, id: string, plan: PlanId) =>
  request<{ checkout_url: string }>(token, "POST", `/api/platform/instances/${id}/subscribe`, {
    plan,
  });
/** What deleting an account came to: gone, or going when so many instances are taken down. */
export type AccountEnded = { deleted: boolean; instances: number };
/**
 * Delete the account that is signed in, with its instances and everything in them (D115). The
 * session is over with the answer.
 */
export const deleteAccount = (token: string, password: string, factor: Factor) =>
  request<AccountEnded>(token, "POST", "/api/platform/account/delete", { password, ...factor });
/**
 * The same for an account that signs in with Google and has no password: `proof` is what the
 * address came back with (`#google_confirm=`), and the browser sends the cookie that came with it.
 */
export const deleteAccountWithProvider = (
  token: string,
  proof: string,
  provider: import("./google.tsx").Provider,
) => request<AccountEnded>(token, "POST", `/api/platform/${provider}/delete-account`, { proof });
export const aiUsage = (token: string, id: string) =>
  request<AiUsage>(token, "GET", `/api/platform/instances/${id}/ai-usage`);
export const remove = (token: string, id: string) =>
  request<Instance>(token, "POST", `/api/platform/instances/${id}/delete`, {});
