import { SelfHosted } from "./SelfHosted.tsx";
import { Industry, readIndustry, rememberIndustry, type Choice } from "./Industry.tsx";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import {
  AppIcon,
  Badge,
  Button,
  Checkbox,
  ConfirmDialog,
  Icon,
  Input,
  LanguageMenu,
  Logo,
  Notice,
  Dialog,
  Spinner,
  TwoFactorPanel,
  TwoFactorStep,
  createTwoFactorApi,
  giveFocusBack,
  msg,
  rich,
  t,
  twoFactorMessage,
  useWorded,
  type Factor,
  type Wording,
} from "@obop/ui";
import {
  NETWORK,
  aiUsage,
  billingPortal,
  create,
  providerExchange,
  list,
  login,
  loginMfa,
  me,
  pay,
  launch,
  remove,
  signup,
  type AccountEnded,
  type AiUsage,
  type Instance,
  type Me,
  type PlanChoice,
} from "./api.ts";
import { AccountEnd, AccountEndEntry, AccountEndedNotice } from "./AccountEnd.tsx";
import { AutonomySlider, DEFAULT_AUTONOMY } from "./AutonomySlider.tsx";
import {
  GoogleButton,
  MicrosoftButton,
  providerProblem,
  readProviderReturn,
  type ProviderReturn,
} from "./google.tsx";
import { NAME_MAX, checkName, suggestedName } from "./names.ts";
import { PlanPicker, dateOf, isOffered, usd, usePlans } from "./plans.tsx";
import {
  TrialUpgrade,
  gettingItsPlan,
  readStripeReturn,
  type StripeReturn,
} from "./TrialUpgrade.tsx";
import {
  clock,
  mayBeGoogleAccount,
  nameProblem,
  needsInstancePassword,
  phaseSeconds,
  phaseStep,
  phaseText,
  serverMessage,
  STEPS,
} from "./serverMessage.ts";

/**
 * Where an instance's back office is when the control plane did not say (`admin_url`): its address
 * and `/admin/`, the base the image's back office is built for.
 */
export function backOfficeUrl(url: string): string {
  return `${url.replace(/\/+$/, "")}/admin/`;
}

function stored(): string {
  try {
    return sessionStorage.getItem("obop-platform-token") ?? "";
  } catch {
    return "";
  }
}

function remember(token: string) {
  try {
    if (token) sessionStorage.setItem("obop-platform-token", token);
    else sessionStorage.removeItem("obop-platform-token");
  } catch {
    /* storage unavailable: the session lasts until reload */
  }
}

/**
 * What a screen reader is told while the focus stays where it is. One region that is on the page from
 * the start: one that comes together with its words is often not read. A wording, so a switch of
 * language rewords it, and counted, so the same words said a second time are read a second time.
 */
function useSaid(): [ReactNode, (words: Wording) => void] {
  const [said, setSaid] = useState<{ n: number; words: Wording } | null>(null);
  const say = useCallback(
    (words: Wording) => setSaid((before) => ({ n: (before?.n ?? 0) + 1, words })),
    [],
  );
  return [
    <p key="said" className="sr-only" role="status">
      {said && <span key={said.n}>{said.words()}</span>}
    </p>,
    say,
  ];
}

/**
 * A button is disabled while the work it started runs, and loses the focus by it. It gets it back,
 * unless something else has it by then.
 */
function keepFocus(at: Element | null) {
  const now = document.activeElement;
  if (!now || now === document.body) giveFocusBack(at as HTMLElement | null);
}

/** The two links every sentence about making an account names. */
const TERMS = {
  terms: (c: ReactNode) => (
    <a href="/terms/" target="_blank" rel="noreferrer">
      {c}
    </a>
  ),
  privacy: (c: ReactNode) => (
    <a href="/privacy/" target="_blank" rel="noreferrer">
      {c}
    </a>
  ),
};

function Auth({
  industry,
  onToken,
  providerReturn,
  ended,
}: {
  industry: Choice;
  onToken: (token: string) => void;
  /** What the address came back from Google with, when it did (`readProviderReturn`). */
  providerReturn: ProviderReturn | null;
  /** The person has just deleted their account. */
  ended: AccountEnded | null;
}) {
  // The website's "Sign in" link ends in #sign-in, and a person whom Google brought back to an
  // account that exists is told how to sign in to it: both get the form for that.
  const [mode, setMode] = useState<"signup" | "login">(() =>
    window.location.hash === "#sign-in" ||
    (providerReturn &&
      "error" in providerReturn &&
      ["exists", "another"].includes(providerReturn.error))
      ? "login"
      : "signup",
  );
  // The password and its second box. The second one is checked when the person leaves it and when
  // the form is sent, never while they are still typing it (a request of the owner, 2026-12-22).
  const [typed, setTyped] = useState("");
  const [again, setAgain] = useState("");
  const [againSeen, setAgainSeen] = useState(false);
  // The free trial, said before the account is made, so nobody signs up for something they did
  // not see. Not asked for again after sign-in: the list there asks on its own.
  const {
    trial,
    plansOpen,
    google: googleOn,
    microsoft: microsoftOn,
    failed: plansFailed,
    retry: retryPlans,
  } = usePlans();
  // The same reply says whether there is a provider button. Without it a person whose account has no
  // password finds no way in, so it is asked for again until it comes.
  useEffect(() => {
    if (!plansFailed) return;
    const timer = setTimeout(retryPlans, 5000);
    return () => clearTimeout(timer);
  }, [plansFailed, retryPlans]);
  // Kept as a wording, so a switch of language rewords a shown error (D9).
  const [error, setError] = useWorded();
  const [region, say] = useSaid();
  // The error is one that a person with an account made with Google reads on this form.
  const [tryGoogle, setTryGoogle] = useState(false);
  const [busy, setBusy] = useState(false);
  // Set after the password of an account that has two-factor authentication on.
  const [step, setStep] = useState<string | null>(null);
  // The code of the return from Google is spent once, here, and the page says so meanwhile. The
  // ref keeps a second run of the effect (StrictMode runs effects twice in development) from
  // spending it again.
  const [finishing, setFinishing] = useState(
    () => providerReturn !== null && "code" in providerReturn,
  );
  const returned = useRef(false);
  useEffect(() => {
    if (!providerReturn || returned.current) return;
    returned.current = true;
    if ("error" in providerReturn) {
      setError(() => providerProblem(providerReturn.error, providerReturn.provider));
      return;
    }
    // They were at Google to confirm something for a session that ended meanwhile.
    if ("confirm" in providerReturn) {
      setError(() => t("You are not signed in"));
      return;
    }
    void (async () => {
      const r = await providerExchange(providerReturn.provider, providerReturn.code);
      setFinishing(false);
      // No answer, or a server in trouble, is worth another try in a minute.
      if (!r.ok)
        return setError(() =>
          providerProblem(
            r.code === NETWORK || r.status >= 500 ? "unavailable" : "failed",
            providerReturn.provider,
          ),
        );
      if (r.value.mfa_required && r.value.mfa_token) return setStep(r.value.mfa_token);
      if (r.value.token) onToken(r.value.token);
      else setError(() => providerProblem("failed", providerReturn.provider));
    })();
  }, [providerReturn, onToken, setError]);
  async function code(factor: Factor): Promise<Wording | null> {
    if (!step) return null;
    const r = await loginMfa(step, factor);
    if (r.ok && r.value.token) {
      onToken(r.value.token);
      return null;
    }
    const failed = r.ok ? "" : r.code;
    if (failed === "mfa_expired") {
      setStep(null);
      setError(() => twoFactorMessage({ status: 401, code: failed }));
      return null;
    }
    const status = r.ok ? 0 : r.status;
    const refused = () => twoFactorMessage({ status, code: failed });
    say(refused);
    return refused;
  }
  const free = trial?.open
    ? t(
        "{days, plural, one {Try it free for # day. No card needed.} other {Try it free for # days. No card needed.}}",
        { days: trial.days },
      )
    : null;
  return (
    <main className="auth-wrap">
      {region}
      <aside className="auth-brand">
        <h1 className="auth-logo-lg">
          <Logo variant="full" size={28} title="obop" />
        </h1>
        <p className="auth-claim">{t("One business, one platform.")}</p>
        <ul>
          {free && (
            <li>
              <Icon name="check-circle" size={18} /> {free}
            </li>
          )}
          <li>
            <Icon name="website" size={18} />{" "}
            {t("Your own instance, with its own database and address")}
          </li>
          <li>
            <Icon name="shield-check" size={18} />{" "}
            {t("Agents get personal data masked or withheld")}
          </li>
          <li>
            <Icon name="sparkle" size={18} /> {t("Agents that propose, humans that approve")}
          </li>
        </ul>
      </aside>
      {finishing ? (
        <div className="auth" role="status">
          <h1 className="auth-logo">
            <Logo variant="full" size={30} title="obop" />
          </h1>
          <p className="auth-wait">
            <Spinner />{" "}
            {t("Signing you in with {provider}…", {
              provider: providerReturn?.provider === "microsoft" ? "Microsoft" : "Google",
            })}
          </p>
        </div>
      ) : step ? (
        <div className="auth">
          <h1 className="auth-logo">
            <Logo variant="full" size={30} title="obop" />
          </h1>
          <TwoFactorStep
            key={step}
            onSubmit={code}
            onBack={() => {
              setStep(null);
              setError(null);
            }}
          />
          <LanguageMenu align="start" />
        </div>
      ) : (
        <form
          className="auth"
          onSubmit={async (e) => {
            e.preventDefault();
            const f = new FormData(e.currentTarget);
            const email = String(f.get("email"));
            const password = String(f.get("password"));
            // Read from the form, not from state: a password manager may fill both boxes without
            // the page hearing a keystroke. Nothing is sent while the two differ.
            if (mode === "signup" && String(f.get("confirm")) !== password) {
              setAgainSeen(true);
              document.getElementById("auth-confirm")?.focus();
              say(() => t("The passwords do not match."));
              return;
            }
            const at = document.activeElement;
            setBusy(true);
            setError(null);
            try {
              const r =
                mode === "signup" ? await signup(email, password) : await login(email, password);
              setTryGoogle(!r.ok && mayBeGoogleAccount(r.error));
              if (!r.ok) return setError(() => serverMessage(r.error, r.code));
              if ("mfa_required" in r.value && r.value.mfa_required && r.value.mfa_token)
                return setStep(r.value.mfa_token);
              if (r.value.token) onToken(r.value.token);
            } finally {
              // However the call ended, the button is usable again (D110, audit SGN12).
              setBusy(false);
              keepFocus(at);
            }
          }}
        >
          <h1 className="auth-logo">
            <Logo variant="full" size={30} title="obop" />
          </h1>
          <div className="auth-head">
            <h2>{mode === "signup" ? t("Create your account") : t("Sign in")}</h2>
            {/* A phone does not draw the claims beside the form: what the person came for is here. */}
            {mode === "signup" && free && <p className="auth-free">{free}</p>}
            <p className="hint">{t("Create and manage obop instances from this server.")}</p>
          </div>
          {trial && <Industry slug={industry} />}
          {ended && <AccountEndedNotice how={ended} />}
          {/* Nothing can be made here today: said before the account, not after it. */}
          {mode === "signup" && trial && !trial.open && !plansOpen && (
            <Notice tone="warning" title={t("Free trials are full right now. Try again later.")} />
          )}
          {(googleOn || microsoftOn) && (
            <>
              {googleOn && <GoogleButton />}
              {microsoftOn && <MicrosoftButton />}
              <div className="auth-or" role="separator">
                <span>{t("or")}</span>
              </div>
            </>
          )}
          <Input
            id="auth-email"
            label={t("Email")}
            name="email"
            type="email"
            autoComplete="email"
            required
            autoFocus
          />
          <Input
            label={t("Password")}
            name="password"
            type="password"
            autoComplete={mode === "signup" ? "new-password" : "current-password"}
            minLength={12}
            required
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            hint={mode === "signup" ? t("At least 12 characters.") : undefined}
          />
          {mode === "signup" && (
            <Input
              id="auth-confirm"
              label={t("Confirm password")}
              name="confirm"
              type="password"
              autoComplete="new-password"
              required
              value={again}
              onChange={(e) => setAgain(e.target.value)}
              onBlur={() => setAgainSeen(true)}
              error={
                againSeen && again !== "" && again !== typed
                  ? t("The passwords do not match.")
                  : undefined
              }
            />
          )}
          {error && (
            <Notice tone="danger" title={error}>
              {(googleOn || microsoftOn) &&
                tryGoogle &&
                t("Use the same sign-in method you used to create your account.")}
            </Notice>
          )}
          {mode === "signup" && (
            <p className="hint">
              {rich(
                "By creating an account you accept the <terms>terms</terms> and the <privacy>privacy notice</privacy>.",
                {},
                TERMS,
              )}
            </p>
          )}
          {/* The provider button does not know this form from the other one: it signs a person in,
              and makes the account of one who has none. */}
          {mode === "login" && (googleOn || microsoftOn) && (
            <p className="hint">
              {rich(
                "Using a sign-in provider creates an account if you have none. By creating an account you accept the <terms>terms</terms> and the <privacy>privacy notice</privacy>.",
                {},
                TERMS,
              )}
            </p>
          )}
          <Button type="submit" variant="primary" size="lg" loading={busy}>
            {mode === "signup" ? t("Create account") : t("Sign in")}
          </Button>
          <Button
            variant="ghost"
            onClick={() => {
              setError(null);
              // The second box starts empty each time the sign-up form comes back.
              setAgain("");
              setAgainSeen(false);
              setMode(mode === "signup" ? "login" : "signup");
              // The other form starts above this button.
              document.getElementById("auth-email")?.focus();
            }}
          >
            {mode === "signup" ? t("I already have an account") : t("Create an account")}
          </Button>
          <SelfHosted />
          <LanguageMenu align="start" />
        </form>
      )}
    </main>
  );
}

/**
 * Live progress of an instance being set up or torn down. Not a live region: its clock would be read
 * out every second. The page says each new phase once (`useNews`).
 */
export function Progress({ instance }: { instance: Instance }) {
  const started = useRef(Date.now());
  const [, tick] = useState(0);
  // A phase this app does not know leaves the list where it is.
  const told = phaseStep(instance.phase);
  const [step, setStep] = useState(told ?? 0);
  if (told !== null && told !== step) setStep(told);
  useEffect(() => {
    const timer = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(timer);
  }, []);
  // One clock: this page's, or the job's when that is ahead (the page was opened again meanwhile).
  const secs = Math.max(
    Math.floor((Date.now() - started.current) / 1000),
    phaseSeconds(instance.phase),
  );
  const elapsed = clock(String(Math.floor(secs / 60)), String(secs % 60).padStart(2, "0"));
  if (instance.status === "deleting") {
    return (
      <div className="progress">
        <span className="spinner" aria-hidden="true" /> {phaseText(instance.phase || "Deleting")}{" "}
        <span className="hint">({elapsed})</span>
      </div>
    );
  }
  return (
    <div className="progress">
      <ol className="steps-live" aria-label={t("Setting up")}>
        {STEPS.map((step_, n) => (
          <li
            key={step_}
            className={n < step ? "done" : n === step ? "now" : ""}
            aria-current={n === step ? "step" : undefined}
          >
            <span className="step-mark" aria-hidden="true">
              {n < step ? (
                <Icon name="check" size={12} strokeWidth={2.5} />
              ) : n === step ? (
                <span className="spinner" />
              ) : null}
            </span>
            {t(step_)}
          </li>
        ))}
      </ol>
      <p className="hint">
        {t("{phase} · {elapsed} elapsed. A first build takes a few minutes.", {
          phase: phaseText(instance.phase || "Queued"),
          elapsed,
        })}
      </p>
    </div>
  );
}

const STATUS = {
  running: ["success", msg("Running")],
  awaiting_payment: ["warning", msg("Waiting for payment")],
  provisioning: ["info", msg("Setting up")],
  past_due: ["warning", msg("Payment failed")],
  suspended: ["danger", msg("Suspended")],
  failed: ["danger", msg("Failed")],
  deleting: ["warning", msg("Deleting")],
} as const;

/** The heading of an instance in the list: the name its buttons carry, and a place for the focus. */
const headingOf = (id: string) => `instance-${id}`;

/** Where an instance is, in words: while it is set up, the step it is at. */
const stateOf = (i: Instance) =>
  i.status === "provisioning" ? phaseText(i.phase || "Queued") : t(STATUS[i.status][1]);

/**
 * Says what changed in the list since it was last read, each instance by its name: a sighted person
 * sees "Running" and its button come up, one who listens would wait in silence. `null` is a list that
 * has not come yet, and what the first list says is on the page to be read.
 */
function useNews(instances: Instance[] | null, say: (words: Wording) => void) {
  const before = useRef<Instance[] | null>(null);
  useEffect(() => {
    const was = before.current;
    before.current = instances;
    if (!instances || !was) return;
    const news = [
      ...instances
        .filter((i) => {
          const old = was.find((o) => o.id === i.id);
          return !old || stateOf(old) !== stateOf(i);
        })
        .map((i) => () => t("{name}: {state}", { name: i.name, state: stateOf(i) })),
      ...was
        .filter((old) => !instances.some((i) => i.id === old.id))
        .map((old) => () => t("{name} is deleted.", { name: old.name })),
    ];
    if (news.length) say(() => news.map((words) => words()).join(" "));
  }, [instances, say]);
}

/**
 * The words for a person who comes back from the payment page. The money is said to be here only when
 * the control plane has started the instance with it: Stripe's message can be late, and a bank debit
 * takes days, so until then the page says what it waits for. `instance` is the one they paid for,
 * for a new instance (`success`) as for a free trial that was to become a plan (`plan`).
 */
function AfterPayment({ what, instance }: { what: string; instance: Instance | undefined }) {
  if (what === "cancelled" || what === "kept")
    return <Notice tone="info" title={t("Payment was cancelled. Nothing was charged.")} />;
  if (what === "plan") {
    // A trial with `billing` says on its card that the payment is on its way.
    if (!instance || (instance.plan === "trial" && instance.billing)) return null;
    return instance.plan === "trial" ? (
      <Notice
        tone="info"
        title={t("Waiting for the payment to be confirmed. Until then the trial stays as it is.")}
      />
    ) : (
      <Notice
        tone="success"
        title={t("Payment received. The instance is on its plan now, with everything in it.")}
      />
    );
  }
  if (what !== "success") return null;
  if (instance?.status === "awaiting_payment")
    return (
      <Notice
        tone="info"
        title={t("Thank you. Your instance is set up as soon as the payment is confirmed.")}
      />
    );
  if (instance?.status === "provisioning")
    return <Notice tone="success" title={t("Payment received. Your instance is being set up.")} />;
  if (instance?.status === "running")
    return <Notice tone="success" title={t("Payment received.")} />;
  return null;
}

/**
 * What an instance has used of this month's AI allowance, as a bar with its amounts in words. The
 * month is the calendar month in UTC: the proxy starts the allowance again on the first
 * (docs/DEPLOY.md, "The month of the allowance"). The proxy meters money, so the meter shows money:
 * `spend_usd` of `cap_usd`. A token count
 * would be true for one model only (audit SGN5). A spend a little over the cap, which the proxy only
 * stops at the next call, is shown as the whole allowance, never as more than it.
 */
export function Allowance({ token, instance }: { token: string; instance: Instance }) {
  const [use, setUse] = useState<AiUsage | null>(null);
  useEffect(() => {
    let live = true;
    void aiUsage(token, instance.id).then((r) => live && setUse(r.ok ? r.value : null));
    return () => {
      live = false;
    };
  }, [token, instance.id]);
  if (!use || !(use.cap_usd > 0)) return null;
  const used = Math.min(Math.max(use.spend_usd, 0), use.cap_usd);
  const share = used / use.cap_usd;
  const text = t("{used} of {cap} of this month's AI allowance used", {
    used: usd(used),
    cap: usd(use.cap_usd),
  });
  return (
    <div className="allowance">
      <div
        className={`allowance-bar${share >= 0.9 ? " high" : ""}`}
        role="meter"
        aria-label={t("AI allowance")}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={Math.round(share * 100)}
        aria-valuetext={text}
      >
        <span style={{ inlineSize: `${share * 100}%` }} />
      </div>
      <span className="hint">{text}</span>
    </div>
  );
}

export function App() {
  // A provider returns a code or an error in the fragment. Read once, and taken
  // out of the address at once, so a code does not stay in the history or in a copied link.
  const [fromProvider, setFromProvider] = useState(() => readProviderReturn(window.location.hash));
  const [industry, setIndustry] = useState(() => readIndustry(!!fromProvider));
  useEffect(() => {
    rememberIndustry(industry);
    if (!industry && !new URLSearchParams(window.location.search).has("industry")) return;
    const url = new URL(window.location.href);
    if (industry) url.searchParams.set("industry", industry);
    else url.searchParams.delete("industry");
    window.history.replaceState(null, "", url);
  }, [industry]);
  useEffect(() => {
    if (!fromProvider) return;
    window.history.replaceState(null, "", window.location.pathname + window.location.search);
    // A code is a sign-in the person made at Google a moment ago, so it goes before a session this
    // tab still holds, which may be another account's. That one is over, whatever the code gives:
    // a reload must not bring the other account back.
    if ("code" in fromProvider) remember("");
  }, [fromProvider]);
  const [token, setTokenState] = useState(() =>
    fromProvider && "code" in fromProvider ? "" : stored(),
  );
  // The person signed in on this page a moment ago, and the form that had the focus is gone.
  const [fresh, setFresh] = useState(false);
  const setToken = useCallback((next: string) => {
    remember(next);
    setTokenState(next);
    setFresh(next !== "");
    // The return from Google has done its work by now. Kept, it would be read again when the person
    // signs out in this same page: the spent code sent a second time, or an old refusal shown.
    setFromProvider(null);
  }, []);
  // Stripe sends the person back with ?checkout=success or cancelled, and with plan or kept when it
  // was about a free trial. Kept here and not with the session: one that ended while the person was
  // paying is signed in again first, and the page then still says that the payment came. Signing
  // out ends it: the next person here paid for nothing.
  const [fromStripe, setFromStripe] = useState(() => readStripeReturn(window.location.search));
  useEffect(() => {
    if (fromStripe) window.history.replaceState(null, "", window.location.pathname);
  }, [fromStripe]);
  // An account that was deleted here: the sign-in page says so until somebody signs in.
  const [ended, setEnded] = useState<AccountEnded | null>(null);
  if (!token)
    return (
      <Auth
        industry={industry}
        onToken={(next) => {
          setEnded(null);
          setToken(next);
        }}
        providerReturn={fromProvider}
        ended={ended}
      />
    );
  // The token is the key: nothing of one account (its instances, a name or a password half typed,
  // an error) is still on the page when somebody signs in to another one.
  return (
    <SignedIn
      industry={industry}
      clearIndustry={() => setIndustry(undefined)}
      key={token}
      token={token}
      setToken={setToken}
      providerReturn={fromProvider}
      back={fromStripe}
      arrived={fresh || fromStripe !== null}
      onSignOut={() => {
        setFromStripe(null);
        setToken("");
      }}
      onEnded={(how) => {
        setEnded(how);
        setFromStripe(null);
        setToken("");
      }}
    />
  );
}

function SignedIn({
  industry,
  clearIndustry,
  token,
  setToken,
  providerReturn,
  back,
  arrived,
  onSignOut,
  onEnded,
}: {
  token: string;
  industry: Choice;
  clearIndustry: () => void;
  /** Keep another session, or none (`""`): the person is signed out. */
  setToken: (token: string) => void;
  /** What going to Google came to, for a person who kept the session they had. */
  providerReturn: ProviderReturn | null;
  /** What going to Stripe came to, or nothing. */
  back: StripeReturn | null;
  /** The person comes from the sign-in form or from Stripe: the focus starts at the title. */
  arrived: boolean;
  /** The person chose to sign out (a session that ended goes through `setToken`). */
  onSignOut: () => void;
  /** The person deleted the account. */
  onEnded: (how: AccountEnded) => void;
}) {
  // `null` until the list has come: "You have no instances yet." is said only when it is so.
  const [known, setInstances] = useState<Instance[] | null>(null);
  const instances = known ?? [];
  // An error of the list (a deletion, Stripe's page) stands above it, one of the form in the form.
  const [error, setError] = useWorded();
  const [createError, setCreateError] = useWorded();
  const [region, say] = useSaid();
  useNews(known, say);
  // Where the focus is after each step. A person who signed in starts at the title. The one who
  // made an instance or deletes one goes to its heading (`goTo`), and back to the title when the
  // instance the focus is on has gone (`inRow`): the form or the button they used is gone too.
  const title = useRef<HTMLHeadingElement>(null);
  const goTo = useRef<string | null>(null);
  const inRow = useRef<string | null>(null);
  useEffect(() => {
    if (arrived) title.current?.focus();
  }, [arrived]);
  useEffect(() => {
    const now = document.activeElement;
    const free = !now || now === document.body;
    const to = goTo.current && document.getElementById(headingOf(goTo.current));
    if (to) {
      goTo.current = null;
      if (free || now.matches("form.create button[type=submit]")) to.focus({ preventScroll: true });
    } else if (free && known && inRow.current && !known.some((i) => i.id === inRow.current)) {
      inRow.current = null;
      // The row goes when the server is done with it, which is not a moment the person chose.
      title.current?.focus({ preventScroll: true });
    }
  }, [known]);
  const [toDelete, setToDelete] = useState<Instance | null>(null);
  // The free trial a plan is being chosen for.
  const [toBuy, setToBuy] = useState<Instance | null>(null);
  const [security, setSecurity] = useState(false);
  // The person is about to delete the account. Back from confirming it at Google, they still are.
  const [ending, setEnding] = useState(
    () => providerReturn !== null && "confirm" in providerReturn,
  );
  const [toast, setToast] = useState<string | null>(null);
  // One object for the session: the panel starts over when it is handed another one, and the QR code
  // or the recovery codes it shows once would be gone at the next poll or message of this page.
  const twoFactor = useMemo(() => createTwoFactorApi("/api/platform", token), [token]);
  // What the person picked, if anything.
  const [picked, setPicked] = useState<PlanChoice | null>(null);
  const [autonomy, setAutonomy] = useState(DEFAULT_AUTONOMY);
  const [paying, setPaying] = useState(false);
  // The instance whose payment page is being opened.
  const [opening, setOpening] = useState("");
  // The name as typed. The address it becomes is shown while it is typed (D110, audit SGN9).
  const [typedName, setName] = useState<string | null>(null);
  const [nameSeen, setNameSeen] = useState(false);
  const {
    list: planList,
    billing: payFirst,
    trial: offer,
    plansOpen,
    failed: plansFailed,
    retry: retryPlans,
  } = usePlans();
  // Mirror the control plane's live trial rule, including failed deletions.
  const hasTrial = instances.some((i) => i.plan === "trial" && (i.status !== "failed" || !!i.url));
  const trial = hasTrial ? null : offer;
  const submitting = useRef(false);
  const [awaitingList, setAwaitingList] = useState(false);
  const request = useRef(0);
  // Until they pick: the trial when there is one to start, else the first plan that is offered.
  const buyable = planList?.filter(isOffered).map((p) => p.id);
  const plan: PlanChoice =
    picked && (picked === "trial" ? !!trial : !buyable || buyable.includes(picked))
      ? picked
      : trial && (trial.open || !plansOpen)
        ? "trial"
        : (buyable?.[0] ?? "solo");
  // A trial that is full cannot be started: the card says so, and the button waits. The same when
  // no plan is offered at all.
  const trialFull = plan === "trial" && trial !== null && !trial.open;
  const nothingToBuy = plan !== "trial" && buyable?.length === 0;
  const [account, setAccount] = useState<Me | null>(null);
  const hasPassword = account?.password !== false;
  const ownerLogin = !hasPassword && account?.owner_login === true;
  const [directLogin, setDirectLogin] = useState(false);
  const askPassword = !hasPassword && (!ownerLogin || directLogin);
  const providerName = account?.provider === "microsoft" ? "Microsoft" : "Google";
  // A late account response must never replace a name the person edited or cleared.
  const name =
    typedName ?? (known?.length === 0 && account?.email ? suggestedName(account.email) : "");
  // The suggestion can come when the person is already in the empty field. It is selected then, as
  // on focus, so that what they type takes its place instead of being added to its end.
  const nameField = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => {
    const field = nameField.current;
    if (name && typedName === null && field && field === document.activeElement) field.select();
  }, [name, typedName]);
  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const ask = async (wait: number) => {
      const r = await me(token);
      if (!live) return;
      if (r.ok) setAccount(r.value);
      else if (r.status === 0 || r.status >= 500)
        timer = setTimeout(() => void ask(Math.min(wait * 2, 30_000)), wait);
    };
    void ask(2000);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [token]);
  // The password of the instance, for such an account, and its second box (checked like the
  // second box of the sign-up form: when it is left and when the form is sent).
  const [adminPassword, setAdminPassword] = useState("");
  const [adminAgain, setAdminAgain] = useState("");
  const [adminAgainSeen, setAdminAgainSeen] = useState(false);

  const refresh = useCallback(async () => {
    const sequence = ++request.current;
    const r = await list(token);
    if (r.ok && sequence === request.current) {
      setInstances(r.value.instances);
      setAwaitingList(false);
    }
    // Only an ended session signs the person out. A lost request or a server that is
    // restarting leaves the list as it was; the next poll asks again.
    else if (!r.ok && r.status === 401) setToken("");
  }, [token, setToken]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // The trial the person comes back from paying for. It is a trial until Stripe confirms the
  // payment to the control plane, which takes a moment, or days for a bank debit (`billing`).
  const bought = back?.what === "plan" ? instances.find((i) => i.id === back.instance) : undefined;
  const confirming = bought?.plan === "trial" && !bought.billing;

  // Poll while anything is still being set up, and until the first list has come.
  const busy =
    awaitingList ||
    known === null ||
    known.some(
      (i) =>
        i.status === "provisioning" ||
        i.status === "deleting" ||
        (i.status === "awaiting_payment" && back?.what === "success") ||
        (i === bought && confirming) ||
        gettingItsPlan(i),
    );
  useEffect(() => {
    if (!busy) return;
    const timer = setInterval(() => void refresh(), 2000);
    return () => clearInterval(timer);
  }, [busy, refresh]);

  // The payment page of an instance that waits for its payment, or of a change of plan that does.
  // The address is asked for at the click: the one of an hour ago may be a page that is over.
  // Only the signed launch ticket crosses origins. Keep both sessions and the ticket out of URLs.
  const openOffice = async (instance: Instance) => {
    setOpening(instance.id);
    try {
      const result = await launch(token, instance.id);
      if (!result.ok) return setError(() => serverMessage(result.error, result.code));
      const form = document.createElement("form");
      form.action = new URL("/api/auth/oidc/hosted", instance.url).href;
      if (form.action !== result.value.action || !result.value.ticket)
        return setError(() => t("You are not signed in"));
      form.method = "post";
      const field = document.createElement("input");
      field.type = "hidden";
      field.name = "ticket";
      field.value = result.value.ticket;
      form.append(field);
      document.body.append(form);
      try {
        form.submit();
      } finally {
        form.remove();
      }
    } finally {
      setOpening("");
    }
  };

  const payNow = async (id: string) => {
    setOpening(id);
    try {
      const r = await pay(token, id);
      if (r.ok && r.value.pay_url) {
        window.location.assign(r.value.pay_url);
        return;
      }
      setError(r.ok ? null : () => serverMessage(r.error, r.code));
      // Nothing left to pay, or a refusal: what the instance waits for may have changed.
      await refresh();
    } finally {
      setOpening("");
    }
  };

  // What the name becomes, as the server will read it.
  const verdict = checkName(name);

  return (
    <div className="shell">
      <header className="p-top">
        <h1 className="p-brand">
          <a href="/">
            <Logo variant="full" size={24} title="obop" />
          </a>
        </h1>
        <span className="grow" />
        <SelfHosted />
        <LanguageMenu />
        <Button variant="ghost" icon="shield-check" onClick={() => setSecurity(true)}>
          {t("Security")}
        </Button>
        <Button variant="ghost" icon="log-out" onClick={onSignOut}>
          {t("Sign out")}
        </Button>
      </header>
      <main
        className="platform"
        onFocus={(e) => {
          inRow.current =
            e.target.closest<HTMLElement>("li[data-instance]")?.dataset.instance ?? null;
        }}
      >
        {region}
        <div className="p-head">
          <h2 ref={title} tabIndex={-1}>
            {t("Your instances")}
          </h2>
          <p className="hint">
            {account?.email && <>{t("Signed in as {email}.", { email: account.email })} </>}
            {hasPassword
              ? t("Sign in to an instance with the same email and password.")
              : !ownerLogin &&
                !instances.some((i) => i.owner_login) &&
                t("Sign in to an instance with your email and the password you chose for it.")}
          </p>
        </div>
        {/* The person went to Google with this session in the tab, and nothing came of it. */}
        {providerReturn && "error" in providerReturn && (
          <Notice
            tone="warning"
            title={providerProblem(providerReturn.error, providerReturn.provider)}
          />
        )}
        {back && known && (
          <AfterPayment what={back.what} instance={known.find((i) => i.id === back.instance)} />
        )}
        {error && <Notice tone="danger" title={error} />}
        {known?.length === 0 && (
          <div className="p-empty panel">
            <span className="empty-art" aria-hidden="true">
              <Icon name="website" size={20} />
            </span>
            <div>
              <p className="p-empty-title">{t("You have no instances yet.")}</p>
              {!trialFull && (
                <p className="hint">{t("Name one below. It is ready in a few minutes.")}</p>
              )}
            </div>
          </div>
        )}
        {(known === null || awaitingList) && <p role="status">{t("Checking your instances…")}</p>}
        <ul className="instances" hidden={instances.length === 0}>
          {instances.map((i) => {
            const [tone, text] = STATUS[i.status];
            const working = i.status === "provisioning" || i.status === "deleting";
            const nameOf = (id?: string) => planList?.find((p) => p.id === id)?.name;
            const planName = i.plan === "trial" ? t("Free trial") : nameOf(i.plan);
            const nextPlan = i.pending_plan && (nameOf(i.pending_plan) ?? i.pending_plan);
            return (
              <li key={i.id} className="panel" data-instance={i.id}>
                <div className="inst-main">
                  <AppIcon id="website" name={i.name} size={40} />
                  <div className="inst-text">
                    <div className="inst-title">
                      <h3 id={headingOf(i.id)} tabIndex={-1}>
                        {i.name}
                      </h3>
                      <Badge tone={tone}>{t(text)}</Badge>
                      {planName && <Badge>{planName}</Badge>}
                    </div>
                    <div className="hint">
                      {i.status === "running" && (
                        <a href={i.url} target="_blank" rel="noreferrer">
                          {i.url}
                        </a>
                      )}
                      {i.status === "failed" && serverMessage(i.error)}
                      {i.status === "awaiting_payment" &&
                        (i.payment === "on_its_way"
                          ? t(
                              "Your payment is on its way. A bank payment can take a few days; your instance is set up when it arrives.",
                            )
                          : t("The instance is created when the payment goes through."))}
                      {i.status === "past_due" &&
                        t(
                          "The last payment failed. Update your payment method to keep the instance.",
                        )}
                      {/* No code keeps or purges a suspended instance's data for any period, so
                          no number of days is promised here (D110, audit SGN10). */}
                      {i.status === "suspended" &&
                        t("The subscription ended. The data is kept. How long is not decided yet.")}
                    </div>
                    {/* A free trial says it in its own words, further down. */}
                    {nextPlan && i.payment && i.plan !== "trial" && (
                      <div className="hint">
                        {i.payment === "due"
                          ? t("The change to the {plan} plan waits for its payment.", {
                              plan: nextPlan,
                            })
                          : t(
                              "The change to the {plan} plan takes effect when its payment arrives.",
                              { plan: nextPlan },
                            )}
                      </div>
                    )}
                    {i.plan === "trial" && i.status === "running" && (
                      <p className="hint">
                        {t(
                          "For extra protection, we recommend adding a passkey or an authenticator in the Security settings of your trial. You can do this later.",
                        )}
                      </p>
                    )}
                    {i.plan === "trial" &&
                      !!i.trial_ends_at &&
                      !i.billing &&
                      (i.status === "running" || i.status === "provisioning") && (
                        <div className="hint">
                          {t(
                            "The trial ends on {date}. Then the instance and everything in it is deleted.",
                            { date: dateOf(i.trial_ends_at) },
                          )}
                        </div>
                      )}
                    {i.plan === "trial" && i.billing && i.status === "running" && (
                      <div className="hint">
                        {t(
                          "A payment for this instance is on its way. It becomes your plan when the payment arrives.",
                        )}
                      </div>
                    )}
                    {gettingItsPlan(i) && (
                      <div className="hint" role="status">
                        {t(
                          "The instance restarts with the settings of its plan. This takes a few minutes.",
                        )}
                      </div>
                    )}
                  </div>
                  {/* Only linked instances accept a one-time launch from this dashboard. */}
                  {i.status === "running" && i.url && i.owner_login && (
                    <Button
                      variant="primary"
                      icon="external"
                      loading={opening === i.id}
                      aria-label={t("Open back office: {name}", { name: i.name })}
                      onClick={() => void openOffice(i)}
                    >
                      {t("Open back office")}
                    </Button>
                  )}
                  {i.status === "running" && i.url && !i.owner_login && (
                    <a
                      className="btn primary"
                      href={i.admin_url || backOfficeUrl(i.url)}
                      target="_blank"
                      rel="noreferrer"
                      aria-label={t("Open back office: {name}", { name: i.name })}
                    >
                      <Icon name="external" size={16} /> {t("Open back office")}
                    </a>
                  )}
                  {i.payment === "due" && (
                    <Button
                      variant={i.status === "awaiting_payment" ? "primary" : "ghost"}
                      icon="external"
                      loading={opening === i.id}
                      aria-label={t("Pay now: {name}", { name: i.name })}
                      onClick={() => void payNow(i.id)}
                    >
                      {t("Pay now")}
                    </Button>
                  )}
                  {/* Only where plans can be bought: on a server with no payment provider a trial
                      ends, and nothing is offered that cannot be had. */}
                  {payFirst && i.plan === "trial" && i.status === "running" && !i.billing && (
                    <Button
                      aria-label={t("Choose a plan for {name}", { name: i.name })}
                      onClick={() => setToBuy(i)}
                    >
                      {t("Choose a plan")}
                    </Button>
                  )}
                  {i.billing && (
                    <Button
                      variant="ghost"
                      icon="external"
                      id={`billing-${i.id}`}
                      aria-labelledby={`billing-${i.id} ${headingOf(i.id)}`}
                      onClick={async () => {
                        const r = await billingPortal(token, i.id);
                        if (r.ok) window.location.assign(r.value.url);
                        else setError(() => serverMessage(r.error, r.code));
                      }}
                    >
                      {/* Stripe's page cannot start a subscription that ended again: what is
                          left there for this person is the invoices. */}
                      {i.status === "suspended" ? t("Invoices") : t("Billing")}
                    </Button>
                  )}
                  <Button
                    variant="ghost"
                    id={`delete-${i.id}`}
                    aria-labelledby={`delete-${i.id} ${headingOf(i.id)}`}
                    disabled={working}
                    onClick={() => setToDelete(i)}
                  >
                    {i.status === "deleting" ? t("Deleting…") : t("Delete")}
                  </Button>
                </div>
                {i.ai && i.status === "running" && <Allowance token={token} instance={i} />}
                {working && <Progress instance={i} />}
              </li>
            );
          })}
        </ul>
        {hasTrial && (
          <p className="hint" role="status">
            {t("You already have a free trial. Open it above when it is ready.")}
          </p>
        )}
        {known !== null && !awaitingList && (!hasTrial || (plansOpen && !!buyable?.length)) && (
          <form
            className="create panel"
            aria-busy={paying}
            inert={paying}
            onSubmit={async (e) => {
              e.preventDefault();
              if (submitting.current || planList === null || trialFull || nothingToBuy) return;
              if (!verdict.ok) {
                const { problem } = verdict;
                setNameSeen(true);
                document.getElementById("new-name")?.focus();
                say(() => nameProblem(problem));
                return;
              }
              // Read from the form, as on the sign-up form: a password manager may fill both boxes
              // without the page hearing a keystroke.
              const f = new FormData(e.currentTarget);
              const chosen = String(f.get("admin_password") ?? "");
              if (askPassword && String(f.get("admin_confirm") ?? "") !== chosen) {
                setAdminAgainSeen(true);
                document.getElementById("admin-confirm")?.focus();
                say(() => t("The passwords do not match."));
                return;
              }
              const at = document.activeElement;
              submitting.current = true;
              setPaying(true);
              try {
                const r = await create(
                  token,
                  name,
                  plan,
                  autonomy,
                  askPassword ? chosen : undefined,
                  plan === "trial" ? industry : undefined,
                );
                if (r.ok && r.value.checkout_url) {
                  // Stripe takes the payment and sends the person back here.
                  window.location.assign(r.value.checkout_url);
                  return;
                }
                if (r.ok) {
                  clearIndustry();
                  goTo.current = r.value.id;
                  setAwaitingList(true);
                  setCreateError(null);
                  setName("");
                  setNameSeen(false);
                  setDirectLogin(false);
                  setAdminPassword("");
                  setAdminAgain("");
                  setAdminAgainSeen(false);
                } else if (r.code === NETWORK) {
                  // No answer: the server may or may not have made the instance.
                  setCreateError(() =>
                    t("Could not tell whether the instance was created. Check the list above."),
                  );
                } else {
                  // Sent before it was known that the account has no password: now there are boxes.
                  if (needsInstancePassword(r.error))
                    setAccount((a) => ({
                      ...a,
                      email: a?.email ?? "",
                      password: false,
                      owner_login: false,
                    }));
                  setCreateError(() => serverMessage(r.error, r.code));
                }
                await refresh();
              } finally {
                // However the call ended, the button is usable again (D110, audit SGN12).
                submitting.current = false;
                setPaying(false);
                keepFocus(at);
              }
            }}
          >
            <h3>{t("New instance")}</h3>
            {plan === "trial" && <Industry slug={industry} />}
            <PlanPicker
              preset={!!industry}
              list={planList}
              failed={plansFailed}
              onRetry={retryPlans}
              value={plan}
              onChange={setPicked}
              trial={trial}
              plansOpen={plansOpen}
            />
            <Input
              id="new-name"
              ref={nameField}
              label={t("Name")}
              name="name"
              value={name}
              onFocus={(event) => {
                if (typedName === null) event.currentTarget.select();
              }}
              onChange={(e) => setName(e.target.value)}
              onBlur={() => setNameSeen(true)}
              placeholder={t("Acme Trading")}
              autoComplete="off"
              required
              maxLength={NAME_MAX}
              hint={
                verdict.ok
                  ? t("Name in its address: {slug}", { slug: verdict.slug })
                  : t("3 to 30 characters. It becomes part of the address.")
              }
              error={
                nameSeen && name.trim() !== "" && !verdict.ok
                  ? nameProblem(verdict.problem)
                  : undefined
              }
            />
            {ownerLogin && (
              <>
                <p className="hint">
                  {t("Use {provider} to sign in here, then select “Open back office”.", {
                    provider: providerName,
                  })}
                </p>
                <Checkbox
                  label={t("Add a password for direct sign-in (optional)")}
                  checked={directLogin}
                  onChange={(e) => {
                    setDirectLogin(e.target.checked);
                    setAdminPassword("");
                    setAdminAgain("");
                    setAdminAgainSeen(false);
                  }}
                />
              </>
            )}
            {askPassword && (
              <>
                {/* Says to a password manager whose password this is. */}
                <input
                  type="text"
                  name="username"
                  autoComplete="username"
                  value={account?.email ?? ""}
                  readOnly
                  hidden
                />
                <Input
                  label={t("Password for the instance")}
                  name="admin_password"
                  type="password"
                  autoComplete="new-password"
                  minLength={12}
                  required
                  value={adminPassword}
                  onChange={(e) => setAdminPassword(e.target.value)}
                  hint={
                    ownerLogin
                      ? t("At least 12 characters.")
                      : t(
                          "Your account signs in with {provider} and has no password. This is the password you sign in to the instance with, together with your email. At least 12 characters.",
                          { provider: providerName },
                        )
                  }
                />
                <Input
                  id="admin-confirm"
                  label={t("Confirm password")}
                  name="admin_confirm"
                  type="password"
                  autoComplete="new-password"
                  required
                  value={adminAgain}
                  onChange={(e) => setAdminAgain(e.target.value)}
                  onBlur={() => setAdminAgainSeen(true)}
                  error={
                    adminAgainSeen && adminAgain !== "" && adminAgain !== adminPassword
                      ? t("The passwords do not match.")
                      : undefined
                  }
                />
              </>
            )}
            {/* A trial has no AI agent, so there is nothing to say how much it may do. */}
            {plan !== "trial" && <AutonomySlider value={autonomy} onChange={setAutonomy} />}
            {createError && <Notice tone="danger" title={createError} />}
            <Button
              type="submit"
              variant="primary"
              icon="plus"
              loading={paying}
              disabled={planList === null || trialFull || nothingToBuy}
            >
              {plan === "trial"
                ? t("Start free trial")
                : payFirst
                  ? t("Pay and create")
                  : t("Create")}
            </Button>
          </form>
        )}
      </main>
      {security && (
        <Dialog title={t("Account security")} onClose={() => setSecurity(false)} size="lg">
          {/* Two-factor of an account here is turned off with its password. One that has none
              could never turn it off again (the server refuses to begin it): its second factor is
              the one of the Google account. */}
          {hasPassword ? (
            <TwoFactorPanel api={twoFactor} notify={(text) => setToast(text)} />
          ) : (
            <p>
              {t(
                "You sign in with {provider}. Turn on 2-Step Verification in your {provider} Account to protect this sign-in.",
                { provider: providerName },
              )}
            </p>
          )}
          {toast && (
            <p className="hint" role="status">
              {toast}
            </p>
          )}
          <AccountEndEntry
            onStart={() => {
              setSecurity(false);
              setEnding(true);
            }}
          />
        </Dialog>
      )}
      {/* Not before it is known what the account has and how its person signs in: the dialog says
          what goes. */}
      {ending && known && account && (
        <AccountEnd
          token={token}
          email={account.email}
          instances={instances}
          hasPassword={hasPassword}
          provider={account.provider ?? "google"}
          twoFactor={twoFactor}
          proof={
            providerReturn &&
            "confirm" in providerReturn &&
            providerReturn.provider === (account.provider ?? "google")
              ? providerReturn.confirm
              : null
          }
          onClose={() => setEnding(false)}
          onEnded={onEnded}
        />
      )}
      {toBuy && (
        <TrialUpgrade
          token={token}
          instance={toBuy}
          plans={planList}
          onClose={() => setToBuy(null)}
        />
      )}
      {toDelete && (
        <ConfirmDialog
          title={t("Delete instance?")}
          confirmLabel={t("Delete instance")}
          onClose={() => setToDelete(null)}
          onConfirm={() => {
            const i = toDelete;
            setToDelete(null);
            setError(null);
            goTo.current = i.id;
            // Show the change at once; the teardown continues in the background.
            setInstances(
              (all) =>
                all &&
                all.map((x) => (x.id === i.id ? { ...x, status: "deleting", phase: "Queued" } : x)),
            );
            void (async () => {
              const r = await remove(token, i.id);
              if (!r.ok) setError(() => serverMessage(r.error, r.code));
              await refresh();
            })();
          }}
        >
          <p>
            {rich(
              "Delete <b>{name}</b> and all of its data? This cannot be undone.",
              { name: toDelete.name },
              { b: (c) => <strong>{c}</strong> },
            )}
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}
