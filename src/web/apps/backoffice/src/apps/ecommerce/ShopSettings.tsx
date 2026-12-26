// The settings of the public shop and website: the `site` object of the instance settings (name,
// footer, ways to pay, checkout, legal pages). Read with `setting.get`, saved with
// `setting.update`, which only administrators may call. Only what was changed is written, so a
// field left alone keeps the default of the server (obop-site-render/src/settings.rs), which
// checks every value again.
import { useEffect, useState, type ChangeEvent } from "react";
import { Button, Card, Checkbox, Input, Notice, Skeleton, Textarea, t, useWorded } from "@obop/ui";
import { readSettings, search, updateSettings, type Settings } from "../../api.ts";
import { useData } from "../../data.tsx";
import { serverMessage } from "../../serverMessage.ts";
import "./ecommerce.css";

const KEYS = [
  "title",
  "tagline",
  "footer_text",
  "payment_methods",
  "payment_instructions",
  "payment_hold_days",
  "default_country",
  "shop_currency",
  "checkout_note",
  "terms_url",
  "privacy_url",
  "withdrawal_url",
] as const;
type Key = (typeof KEYS)[number];
type Form = Record<Key, string>;

/** The longest text the server shows of each of these. */
const MAX: Partial<Record<Key, number>> = {
  title: 80,
  tagline: 160,
  footer_text: 300,
  checkout_note: 300,
  payment_instructions: 1000,
};

const siteOf = (s: Settings) => (s as Settings & { site?: Record<string, unknown> }).site ?? {};

function formOf(s: Settings): Form {
  const site = siteOf(s);
  const f = {} as Form;
  for (const k of KEYS) {
    const v = site[k];
    f[k] = typeof v === "string" ? v : typeof v === "number" ? String(v) : "";
  }
  // The server offers bank transfer when the settings name no way to pay.
  if (!f.payment_methods.trim()) f.payment_methods = "manual";
  return f;
}

const methodsOf = (raw: string) =>
  raw
    .toLowerCase()
    .split(/[,\s]+/)
    .filter(Boolean);

/** The server's rule for a link on the site: an https address without credentials, or a path. */
function linkOk(u: string) {
  const https = u.startsWith("https://") && !u.includes("@");
  const path = u.startsWith("/") && !u.startsWith("//");
  return u.length <= 500 && !/[\s"'<>`\\\p{Cc}]/u.test(u) && (https || path);
}

/** Why the server would not use `value` for `key`, in words; nothing when it would. */
function problem(key: Key, value: string): string | undefined {
  const max = MAX[key];
  if (max && [...value].length > max) return t("At most {max} characters.", { max });
  if (key === "payment_methods")
    return methodsOf(value).length ? undefined : t("Choose at least one way to pay.");
  const v = value.trim();
  if (!v) return undefined;
  switch (key) {
    case "shop_currency":
      return /^[a-z]{3}$/i.test(v)
        ? undefined
        : t("Enter a three-letter currency code, such as EUR.");
    case "default_country":
      return /^[a-z]{2}$/i.test(v) ? undefined : t("Enter a two-letter country code, such as DE.");
    case "payment_hold_days":
      return /^\d+$/.test(v) && Number(v) >= 1 && Number(v) <= 60
        ? undefined
        : t("Enter a whole number from 1 to 60.");
    case "terms_url":
    case "privacy_url":
    case "withdrawal_url":
      return linkOk(v)
        ? undefined
        : t("Enter an address that starts with https:// or a path that starts with /.");
    default:
      return undefined;
  }
}

/** The value written for what was typed; empty text goes back to the default. */
function stored(key: Key, value: string): string | number {
  const v = value.trim();
  if (key === "shop_currency" || key === "default_country") return v.toUpperCase();
  if (key === "payment_hold_days") return v ? Number(v) : "";
  return v;
}

export function ShopSettings() {
  const d = useData();
  const [saved, setSaved] = useState<Form | null>(null);
  const [form, setForm] = useState<Form | null>(null);
  const [error, setError] = useWorded();
  const [stripe, setStripe] = useState(false);
  const [busy, setBusy] = useState(false);
  // Administrators see Customize; only they may change the instance settings.
  const isAdmin = d.apps.some((a) => a.id === "customize");
  // The checkout is the shop's: a website without eCommerce has none.
  const shop = d.models.has("ecommerce_listing");
  const title = shop ? t("Shop settings") : t("Site settings");

  useEffect(() => {
    let live = true;
    void readSettings(d.token).then((r) => {
      if (!live) return;
      if (r.kind !== "ok") return setError(() => serverMessage(r.message));
      const f = formOf(r.settings);
      setSaved(f);
      setForm(f);
    });
    // Card payment works only when the instance has a connected Stripe connection.
    if (shop && isAdmin)
      void search(d.token, "connection", {
        filter: [
          { field: "provider", op: "eq", value: "stripe" },
          { field: "state", op: "eq", value: "connected" },
          { field: "owner_scope", op: "eq", value: "instance" },
        ],
        limit: 1,
      }).then((r) => {
        if (live) setStripe(!("error" in r) && r.total > 0);
      });
    return () => {
      live = false;
    };
  }, [d.token, shop, isAdmin]);

  const changed = form && saved ? KEYS.filter((k) => form[k] !== saved[k]) : [];
  const invalid = !!form && changed.some((k) => problem(k, form[k]));

  const set = (k: Key, v: string) => setForm((f) => (f ? { ...f, [k]: v } : f));
  const field = (k: Key) => ({
    value: form![k],
    disabled: !isAdmin || busy,
    error: problem(k, form![k]),
    onChange: (e: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => set(k, e.target.value),
  });

  const save = async () => {
    if (!form || !changed.length || invalid || busy) return;
    const patch = Object.fromEntries(changed.map((k) => [k, stored(k, form[k])]));
    setBusy(true);
    const r = await updateSettings(d.token, (fresh) => ({ site: { ...siteOf(fresh), ...patch } }));
    setBusy(false);
    if (r.kind !== "ok") return d.notify(serverMessage(r.message), "error");
    const f = formOf(r.settings);
    setSaved(f);
    setForm(f);
    d.notify(t("Settings saved"), "ok");
  };

  const methods = form ? methodsOf(form.payment_methods) : [];
  const pay = (m: string, on: boolean) =>
    set("payment_methods", (on ? [...methods, m] : methods.filter((x) => x !== m)).join(","));

  return (
    <section className="main panel shop-settings" aria-label={title}>
      <header className="home-head">
        <div>
          <h1>{title}</h1>
          <p className="hint">
            {t("What visitors of the public site see. An empty field uses the default.")}
          </p>
        </div>
      </header>
      <div className="home-body">
        {error ? (
          <Notice tone="danger">{error}</Notice>
        ) : !form ? (
          <Skeleton rows={6} cols={1} />
        ) : (
          <form
            className="shop-settings-form"
            noValidate
            onSubmit={(e) => {
              e.preventDefault();
              void save();
            }}
          >
            {!isAdmin && <Notice>{t("An administrator can change these settings.")}</Notice>}
            <Card as="section" className="shop-settings-card">
              <h2>{t("Name and footer")}</h2>
              <Input label={t("Site name")} {...field("title")} />
              <Input
                label={t("Tagline")}
                hint={t("One line under the name.")}
                {...field("tagline")}
              />
              <Textarea label={t("Footer text")} rows={2} {...field("footer_text")} />
            </Card>
            {shop && (
              <>
                <Card as="section" className="shop-settings-card">
                  <h2>{t("Payment")}</h2>
                  <fieldset className="shop-settings-methods">
                    <legend>{t("Ways to pay")}</legend>
                    <Checkbox
                      label={t("Bank transfer or invoice")}
                      checked={methods.includes("manual")}
                      disabled={!isAdmin || busy}
                      onChange={(e) => pay("manual", e.target.checked)}
                    />
                    <Checkbox
                      label={t("Card (Stripe)")}
                      hint={
                        isAdmin && !stripe
                          ? t(
                              "Connect Stripe under Connectors first; until then buyers cannot pay by card.",
                            )
                          : undefined
                      }
                      checked={methods.includes("stripe")}
                      disabled={!isAdmin || busy || (!stripe && !methods.includes("stripe"))}
                      onChange={(e) => pay("stripe", e.target.checked)}
                    />
                    {problem("payment_methods", form.payment_methods) && (
                      <p className="error" role="alert">
                        {problem("payment_methods", form.payment_methods)}
                      </p>
                    )}
                  </fieldset>
                  <Textarea
                    label={t("Payment instructions")}
                    hint={t(
                      "Shown to a buyer who pays by bank transfer: account, reference, due date.",
                    )}
                    rows={4}
                    {...field("payment_instructions")}
                  />
                  <Input
                    label={t("Days an unpaid order is held")}
                    hint={t(
                      "An unpaid bank transfer order keeps its stock this long (7 by default).",
                    )}
                    inputMode="numeric"
                    {...field("payment_hold_days")}
                  />
                </Card>
                <Card as="section" className="shop-settings-card">
                  <h2>{t("Checkout")}</h2>
                  <Input
                    label={t("Default country")}
                    hint={t("Two-letter code preselected at checkout, such as DE.")}
                    autoComplete="off"
                    {...field("default_country")}
                  />
                  <Input
                    label={t("Shop currency")}
                    hint={t("Empty: the currency of the published products, else the company’s.")}
                    autoComplete="off"
                    {...field("shop_currency")}
                  />
                  <Input
                    label={t("Checkout note")}
                    hint={t("A sentence above the order button.")}
                    {...field("checkout_note")}
                  />
                </Card>
                <Card as="section" className="shop-settings-card">
                  <h2>{t("Legal pages")}</h2>
                  <p className="hint">
                    {t(
                      "Linked above the order button. Give the address of your own page, such as /terms.",
                    )}
                  </p>
                  <Input label={t("Terms and conditions")} {...field("terms_url")} />
                  <Input label={t("Privacy policy")} {...field("privacy_url")} />
                  <Input label={t("Right of withdrawal")} {...field("withdrawal_url")} />
                </Card>
              </>
            )}
            {isAdmin && (
              <div className="shop-settings-actions">
                <Button
                  type="submit"
                  variant="primary"
                  loading={busy}
                  disabled={!changed.length || invalid}
                >
                  {t("Save")}
                </Button>
              </div>
            )}
          </form>
        )}
      </div>
    </section>
  );
}
