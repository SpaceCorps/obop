// Server messages (validation errors, guard refusals, sign-in failures) arrive in English. The known,
// stable patterns (docs/MODULES.md section 3.5 and the D47/D48/D49 error shapes) are mapped to
// translatable messages here; anything else is shown as received. When the server learns to send a
// code with its messages, replace the patterns by that code.
import { getLang, t, tx } from "@obop/ui";
import type { FieldMeta, ModelMeta, ModuleMeta } from "./api.ts";
import { problemText } from "./apps/accounting_se/vatProblems.ts";
import { formatDate, label, optionLabel } from "./format.ts";
import { appTitle, fieldTitle, guardMessage, modelTitle } from "./labels.ts";
import { showNumber, tooBig, tooLong, tooShort, tooSmall } from "./limits.ts";

let modules: ModuleMeta[] = [];
/** Lets messages name models and fields the way the interface does. */
export function registerMeta(m: ModuleMeta[]) {
  modules = m;
}

function modelName(name: string): string {
  for (const m of modules) {
    const hit = m.models.find((x) => x.name === name);
    if (hit) return modelTitle(hit, m.id);
  }
  return tx("model", label(name));
}

/** A model as `/api/meta` described it, with the module it belongs to; `undefined` when unknown. */
export function findModel(name: string): { model: ModelMeta; module: ModuleMeta } | undefined {
  for (const module of modules) {
    const model = module.models.find((x) => x.name === name);
    if (model) return { model, module };
  }
  return undefined;
}

/** What the guard of a model says about its lock, in the person's language, if it says. */
const lockWords = (model: string) => guardMessage(findModel(model)?.model.guard);

/** A state of the field a guard rule reads, in that field's words. */
function stateWords(model: string, raw: string, rule: "immutable_when" | "no_delete_when") {
  const found = findModel(model)?.model;
  const field = found?.guard?.[rule]?.field ?? found?.guard?.immutable_when?.field;
  return opt(
    raw,
    found?.fields.find((f) => f.name === field),
  );
}

/** The field of a model as `/api/meta` described it, or `undefined` when either is unknown. */
export function findField(model: string, field: string): FieldMeta | undefined {
  for (const m of modules) {
    const f = m.models.find((x) => x.name === model)?.fields.find((x) => x.name === field);
    if (f) return f;
  }
  return undefined;
}

/** The field a rule names as `model.field` in its first two groups. */
const named = (m: RegExpExecArray) => findField(m[1]!, m[2]!);

function fieldName(model: string, field: string): string {
  const f = findField(model, field);
  return f ? fieldTitle(f) : tx("field", label(field));
}

/** The option value without the quotes the server puts around it. */
function unquote(raw: string): string {
  return raw.replace(/^"|"$/g, "");
}

/**
 * An option value as the server quotes it ("draft"), or "(empty)", shown as the interface would:
 * with the package's own words when `field` is known (its `option_labels`), else the generic table.
 */
function opt(raw: string, field?: FieldMeta): string {
  if (raw === "(empty)" || raw === "empty") return t("empty");
  return optionLabel(unquote(raw), field);
}

/**
 * What a sentence means when it names a select field but not its model ("stage must be new to do
 * this", from a state change): every select of that name in the registered modules that offers each
 * value the sentence quotes. Models may agree on the option words and not on the field's title (or
 * the other way round), so the two are decided apart: `options` is a field to take the option words
 * from and `title` one to take the title from, each only when all those fields show it the same way
 * in the current language. Where they disagree, or there is no such field, it is `undefined` and
 * the generic table (or the humanised name) applies.
 */
function selectNamed(name: string, ...raws: string[]): { options?: FieldMeta; title?: FieldMeta } {
  const wanted = raws.filter((r) => r !== "(empty)" && r !== "empty").map(unquote);
  const hits: FieldMeta[] = [];
  for (const m of modules)
    for (const model of m.models) {
      const f = model.fields.find((x) => x.name === name && x.kind === "select");
      if (f && wanted.every((v) => f.options?.includes(v))) hits.push(f);
    }
  const agreeing = (show: (f: FieldMeta) => string): FieldMeta | undefined => {
    const first = hits[0];
    return first && hits.every((f) => show(f) === show(first)) ? first : undefined;
  };
  return {
    options: agreeing((f) => wanted.map((v) => optionLabel(v, f)).join("\u0000")),
    title: agreeing((f) => fieldTitle(f)),
  };
}

/** A module by the name the interface gives it (its id when it is not installed). */
function moduleName(id: string): string {
  const m = modules.find((x) => x.id === id);
  return m ? appTitle(m) : tx("app", label(id));
}

function values(list: string, field?: FieldMeta): string {
  return list
    .split(/,\s*/)
    .map((v) => optionLabel(unquote(v), field))
    .join(", ");
}

/**
 * The translated message for a 503 that says the database was busy, unreachable or too slow
 * (D74), or `null` for any other answer. Screens that decide by status (sign-in) use it so that
 * a busy server is not shown as a wrong password.
 */
export function storageFaultMessage(status: number, code: string | undefined): string | null {
  if (status !== 503) return null;
  return STORAGE_FAULTS[code ?? ""]?.() ?? null;
}

/**
 * The code words of a refused database call (D74), in the person's language. They are also shown
 * in English: the server's `storage_busy` is a code, not a sentence.
 */
const STORAGE_FAULTS: Record<string, () => string> = {
  storage_busy: () => t("The server is busy. Try again in a moment."),
  storage_unavailable: () => t("The database cannot be reached right now. Try again in a moment."),
  storage_timeout: () =>
    t("The database took too long to answer. Try again, or ask for less at once."),
};

const taken = (field: string) => t("{field}: another record already uses this value.", { field });

type Rule = [RegExp, (m: RegExpExecArray) => string];

// Bill time (time_billing.rs): the time of a period that is not approved yet, and a period with
// nothing to bill, with the days where unbilled time is (U225, U226).
const DRAFT_TIME =
  /^(\d+) billable time entr(?:y|ies) of this project in the period (?:is|are) not submitted yet(?: \((.*)\))?(?: and (\d+) waits? for approval)?; have (?:it|them) submitted and approved, or take Billable off (?:it|them) \(nothing was written\)$/;
const WAITING_TIME =
  /^(\d+) billable time entr(?:y|ies) of this project in the period waits? for approval; approve (?:it|them) or take Billable off (?:it|them) \(nothing was written\)$/;
const NOTHING_TO_BILL =
  /^no approved, billable, unbilled time entries of this project in the period(?: \((.+)\))?(?:; there is unbilled time from (\d{4}-\d{2}-\d{2}) to (\d{4}-\d{2}-\d{2})|(; all approved, billable time is billed already))?$/;

/** The entries that stop a time bill: how many are drafts and how many wait for approval. */
export function openTime(raw: string): { drafts: number; waiting: number } | undefined {
  const d = DRAFT_TIME.exec(raw);
  if (d) return { drafts: Number(d[1]), waiting: Number(d[3] ?? 0) };
  const w = WAITING_TIME.exec(raw);
  return w ? { drafts: 0, waiting: Number(w[1]) } : undefined;
}

/**
 * The days with unbilled time that a refusal to bill names: the two dates that end it, in whatever
 * language the server wrote it (it writes the whole refusal in the request's language when it has a
 * note about time it left out).
 */
export function unbilledPeriod(raw: string): { from: string; to: string } | undefined {
  const m = /(\d{4}-\d{2}-\d{2})\D+(\d{4}-\d{2}-\d{2})$/.exec(raw);
  return m ? { from: m[1]!, to: m[2]! } : undefined;
}

/**
 * The rules that name a field as `model.field`: they are applied in English too, so a refusal reads
 * "Customer is required" and not "sale_order.customer_id is required" (B12).
 */
const FIELD_RULES: Rule[] = [
  [
    /^(\w+)\.(\w+) is required and must be set before (\w+) can change to "([^"]*)"$/,
    (m) =>
      t("{field} is required before {state} can change to {value}", {
        field: fieldName(m[1]!, m[2]!),
        state: fieldName(m[1]!, m[3]!),
        value: optionLabel(m[4]!, findField(m[1]!, m[3]!)),
      }),
  ],
  [
    /^(\w+)\.(\w+) is required$/,
    (m) => t("{field} is required", { field: fieldName(m[1]!, m[2]!) }),
  ],
  // A value another record has (D57): quoted as the server quotes it, "that value" when the
  // person does not read it in clear, and an id (of a ref) that nobody reads.
  [
    /^(\w+)\.(\w+) must be unique: (.+?) is already used by another record(?: with the same ([\w ]+))?$/,
    (m) => {
      const field = fieldName(m[1]!, m[2]!);
      const f = named(m);
      if (m[3] === "that value" || f?.kind === "ref") return taken(field);
      const text = unquote(m[3]!).replace(/\\(["\\])/g, "$1");
      const value =
        f?.kind === "date" ? formatDate(text) : f?.kind === "select" ? optionLabel(text, f) : text;
      const same = m[4]
        ?.split(" and ")
        .map((n) => fieldName(m[1]!, n))
        .join(", ");
      return same
        ? t("{field}: {value} is already used by another record with the same {fields}.", {
            field,
            value,
            fields: same,
          })
        : t("{field}: {value} is already used by another record.", { field, value });
    },
  ],
  [
    /^(\w+)\.(\w+) must be unique: another record with that value was saved at the same moment$/,
    (m) => taken(fieldName(m[1]!, m[2]!)),
  ],
  // Field limits (D90): the length of a text, the range of a number, an amount or a decimal.
  [
    /^(\w+)\.(\w+) must be at (most|least) (\d+) characters?; this has (\d+)$/,
    (m) =>
      (m[3] === "most" ? tooLong : tooShort)(fieldName(m[1]!, m[2]!), Number(m[4]), Number(m[5])),
  ],
  [
    /^(\w+)\.(\w+) must be at (most|least) (-?[\d.]+); this is (-?[\d.]+)$/,
    (m) => {
      const f = named(m);
      const show = (raw: string) => (f ? showNumber(f, raw) : raw);
      return (m[3] === "most" ? tooBig : tooSmall)(
        fieldName(m[1]!, m[2]!),
        show(m[4]!),
        show(m[5]!),
      );
    },
  ],
  // R1: a record that would belong to someone with their own login (leave filed for a colleague).
  [
    /^This [\w ]+ has their own login, so the record would be theirs and out of your sight: ask (?:an administrator|someone with ([\w.]+(?: or [\w.]+)*)) to file it\. Nothing was saved$/,
    (m) =>
      m[1]
        ? t(
            "This person has their own login, so the record would be theirs and you could not see it. Ask someone with {groups} to file it. Nothing was saved.",
            { groups: m[1] },
          )
        : t(
            "This person has their own login, so the record would be theirs and you could not see it. Ask an administrator to file it. Nothing was saved.",
          ),
  ],
  // The bounds of a date field and the named formats of a text field (K45).
  [
    /^(\w+)\.(\w+) must be at (most|least) (\d{4}-\d{2}-\d{2}); this is (\d{4}-\d{2}-\d{2})$/,
    (m) =>
      (m[3] === "most" ? tooBig : tooSmall)(
        fieldName(m[1]!, m[2]!),
        formatDate(m[4]!),
        formatDate(m[5]!),
      ),
  ],
  [
    /^(\w+)\.(\w+) must be a currency code of ISO 4217, such as EUR$/,
    (m) =>
      t("{field} must be a currency code of ISO 4217, such as EUR", {
        field: fieldName(m[1]!, m[2]!),
      }),
  ],
  [
    /^(\w+)\.(\w+) must be a valid IBAN, such as [A-Z0-9 ]+$/,
    (m) =>
      t("{field} must be a valid IBAN, such as DE89 3704 0044 0532 0130 00", {
        field: fieldName(m[1]!, m[2]!),
      }),
  ],
  [
    /^(\w+)\.(\w+) must be a VAT number with its country prefix, such as [A-Z0-9]+$/,
    (m) =>
      t("{field} must be a VAT number with its country prefix, such as DE123456789", {
        field: fieldName(m[1]!, m[2]!),
      }),
  ],
  [
    /^(\w+)\.(\w+) must be an email address, such as name@example\.com$/,
    (m) =>
      t("{field} must be an email address, such as name@example.com", {
        field: fieldName(m[1]!, m[2]!),
      }),
  ],
  [
    /^(\w+)\.(\w+) must be a string$/,
    (m) => t("{field} must be text", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^(\w+)\.(\w+) must be an integer$/,
    (m) => t("{field} must be a whole number", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^(\w+)\.(\w+) must be an integer in minor currency units$/,
    (m) => t("{field} must be an amount", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^(\w+)\.(\w+) must be a real calendar date as YYYY-MM-DD$/,
    (m) => t("{field} must be a real date (YYYY-MM-DD)", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^(\w+)\.(\w+) must be true or false$/,
    (m) => t("{field} must be yes or no", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^(\w+)\.(\w+) must be one of: (.*)$/,
    (m) =>
      t("{field} must be one of: {options}", {
        field: fieldName(m[1]!, m[2]!),
        options: values(m[3]!, named(m)),
      }),
  ],
  [
    // A save and an import row add the id that was not found ("; there is no party x").
    /^(\w+)\.(\w+) must be the id of an existing (\w+) record(?:; there is no \w+ (.+))?$/s,
    (m) => {
      const v = { field: fieldName(m[1]!, m[2]!), model: modelName(m[3]!) };
      return m[4] === undefined
        ? t("{field} must point to an existing {model} record", v)
        : t("{field} must point to an existing {model} record, not “{value}”", {
            ...v,
            value: m[4],
          });
    },
  ],
  // A cell of an imported file that is not of the field's kind (bulk_create, J9).
  [
    /^(\w+)\.(\w+) must be (a whole number|a whole number of minor currency units such as cents, without a decimal point|true or false), not "(.*)"$/s,
    (m) => {
      const v = { field: fieldName(m[1]!, m[2]!), value: m[4]! };
      if (m[3] === "true or false") return t("{field} must be yes or no, not “{value}”", v);
      if (m[3] === "a whole number") return t("{field} must be a whole number, not “{value}”", v);
      return t("{field} must be an amount in cents, without a decimal point, not “{value}”", v);
    },
  ],
  [
    /^(\w+)\.(\w+) is an image or file; upload it and attach it with create or update, a bulk write does not take those$/,
    (m) =>
      t("{field} is an image or a file, which an import cannot fill. Add it on the record.", {
        field: fieldName(m[1]!, m[2]!),
      }),
  ],
  [
    /^(\w+)\.(\w+) is computed and read-only$/,
    (m) => t("{field} is calculated and cannot be set", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^(\w+)\.(\w+) is a number the system assigns and cannot be set$/,
    (m) =>
      t("{field} is a number the system assigns and cannot be set", {
        field: fieldName(m[1]!, m[2]!),
      }),
  ],
  [
    /^(\w+)\.(\w+) cannot change from (\S+) to "([^"]*)"; from \S+ it can only go to: (.*)$/,
    (m) =>
      t("{field} cannot change from {from} to {to}; from {from} it can only go to: {allowed}", {
        field: fieldName(m[1]!, m[2]!),
        from: opt(m[3]!, named(m)),
        to: optionLabel(m[4]!, named(m)),
        allowed: values(m[5]!, named(m)),
      }),
  ],
  [
    /^(\w+)\.(\w+) cannot change from (\S+) to "([^"]*)": no transition leaves \S+$/,
    (m) =>
      t("{field} cannot change from {from} to {to}: no action leads away from {from}", {
        field: fieldName(m[1]!, m[2]!),
        from: opt(m[3]!, named(m)),
        to: optionLabel(m[4]!, named(m)),
      }),
  ],
];

/**
 * Guard refusals (D77, D95) that name a model and an id: a person needs the field and what to do,
 * never a model name or a uuid. Applied in English too.
 */
const GUARD_RULES: Rule[] = [
  // A frozen record (engine/frozen.rs): the sentence names the model and an id, and a person needs
  // the package's own words for the lock, or the state the record is in (U187).
  [
    /^(\w+) \S+ belongs to (\w+) \S+, which is locked(?: and |: )/,
    (m) =>
      lockWords(m[1]!) ??
      lockWords(m[2]!) ??
      t("This {parent} can no longer be changed, so nothing in it can be changed.", {
        parent: modelName(m[2]!),
      }),
  ],
  [
    /^(\w+) \S+ is dated in a locked period(?: and |: )/,
    () => t("This record is in a closed period and can no longer be changed."),
  ],
  [
    /^(\w+) \S+ is in a state that is final(?: and |: )/,
    (m) => lockWords(m[1]!) ?? t("This record can no longer be changed."),
  ],
  [
    /^(\w+) \S+ keeps what it was created with(?: and |: )/,
    (m) => lockWords(m[1]!) ?? t("Once saved, only some fields of this record can change."),
  ],
  [
    /^(\w+) \S+ is (.+?) and cannot be deleted$/,
    (m) =>
      t("This record is {state} and cannot be deleted.", {
        state: stateWords(m[1]!, m[2]!, "no_delete_when"),
      }),
  ],
  [
    /^(\w+) \S+ is (.+?)(?: and can no longer be changed: |: (?:only .+ can move it on|no action takes it back)$)/,
    (m) =>
      lockWords(m[1]!) ??
      t("This record is {state} and can no longer be changed.", {
        state: stateWords(m[1]!, m[2]!, "immutable_when"),
      }),
  ],
  [
    /^(\w+) \S+ cannot be changed: \w+ records are kept as they were written$/,
    (m) =>
      lockWords(m[1]!) ??
      t("Records of this kind are kept as written and can no longer be changed."),
  ],
  [
    /^(\w+)\.(\w+) falls in a locked period; choose a later date$/,
    (m) =>
      t("{field} is in a closed period. Choose a date in an open period, or reopen the period.", {
        field: fieldName(m[1]!, m[2]!),
      }),
  ],
  [
    /^(\w+) \S+ can no longer be changed, so no (\w+) can be (added to|moved to) it$/,
    (m) =>
      m[3] === "added to"
        ? t("This {parent} can no longer be changed, so nothing can be added to it.", {
            parent: modelName(m[1]!),
          })
        : t("This {parent} can no longer be changed, so nothing can be moved to it.", {
            parent: modelName(m[1]!),
          }),
  ],
  [
    /^(\w+)\.(\w+): the (\w+) \S+ cannot be picked here; it must satisfy .+$/,
    (m) =>
      t("This {model} cannot be picked for {field}. Pick another one.", {
        model: modelName(m[3]!),
        field: fieldName(m[1]!, m[2]!),
      }),
  ],
  // Paying an invoice that is not in the ledger (bank_matching.book): the server names a command a
  // person cannot run from a screen; the person needs to choose another account.
  [
    /^the invoice is not in the ledger yet \(it has no move\), so no receivable was booked for it and (\S+) cannot be credited with its payment;/,
    (m) =>
      t(
        "{account} is a receivable, and this invoice is not in the ledger yet, so it cannot take the payment. Choose another account, such as a revenue account. Nothing was booked.",
        { account: m[1]! },
      ),
  ],
  // An invoice or a booking journal in another currency than the books (invoice_posting).
  [
    /^the invoice is in ([A-Z]{3}) and the books are kept in ([A-Z]{3}); amounts are not converted/,
    (m) =>
      t(
        "The invoice is in {currency} and the books are kept in {home}. Amounts are not converted: book it by hand in {home}.",
        { currency: m[1]!, home: m[2]! },
      ),
  ],
  [
    /^the journal (.+) is in ([A-Z]{3}) and the books are kept in ([A-Z]{3}); choose a journal/,
    (m) =>
      t(
        "The journal {journal} is in {currency} and the books are kept in {home}. Choose a journal without a currency.",
        { journal: m[1]!, currency: m[2]!, home: m[3]! },
      ),
  ],
  // Entries that no longer stand, open items and payments (invoice_posting, invoice_credit,
  // bank_matching).
  [
    /^the invoice's entry was reversed and its opposite entry is not posted yet; post it, then book/,
    () =>
      t(
        "The invoice's entry was reversed, and the opposite entry is not posted yet. Post it, then book the invoice again.",
      ),
  ],
  [
    /^the invoice's entry was reversed and its opposite entry is not posted yet; post it before/,
    () =>
      t(
        "The invoice's entry was reversed, and the opposite entry is not posted yet. Post it before matching a payment.",
      ),
  ],
  [
    /^the move \S+ of the invoice was reversed; nothing to reverse/,
    () =>
      t(
        "The invoice's entry was reversed, so there is nothing to credit. Once the opposite entry is posted, book the invoice again and credit that.",
      ),
  ],
  [
    /^the payment of this invoice was booked to another account without a journal entry/,
    () =>
      t(
        "The payment of this invoice was booked without a journal entry for the invoice. Undo that booking first (Match transactions), or the sale counts twice.",
      ),
  ],
  [
    /^this invoice is already matched to a bank line/,
    () => t("This invoice is already matched to a bank transaction."),
  ],
  [
    /^the item to settle belongs to a cancelled or reversed entry/,
    () => t("The item to pay belongs to a cancelled or reversed entry."),
  ],
  [
    /^the (?:item to settle|invoice) is in ([A-Z]{3}) and this payment in ([A-Z]{3});/,
    (m) =>
      t(
        "What this pays is in {currency} and the payment in {home}. Amounts are not converted, so a payment is matched in one currency only.",
        { currency: m[1]!, home: m[2]! },
      ),
  ],
  [
    /^the account (.+) keeps no open items to pay:/,
    (m) =>
      t(
        "Account {account} keeps no open items. Only items on receivable, payable and reconciled accounts are paid.",
        { account: m[1]! },
      ),
  ],
  [
    /^this payment settles an item on account (.+), so it is booked to that account/,
    (m) =>
      t("This payment pays an item on account {account}, so book it to that account.", {
        account: m[1]!,
      }),
  ],
  [
    /^the bank journal (.+) is in ([A-Z]{3}) and the books are kept in ([A-Z]{3});/,
    (m) =>
      t(
        "The bank journal {journal} is in {currency} and the books are kept in {home}. Amounts are not converted: book this transaction by hand in {home}.",
        { journal: m[1]!, currency: m[2]!, home: m[3]! },
      ),
  ],
  [
    /^the entry of this booking is posted; reverse it/,
    () =>
      t(
        "The entry of this booking is posted. Reverse it, post the opposite entry, then undo the booking.",
      ),
  ],
  [
    /^the entry of this booking is reversed, but its opposite entry is not posted yet/,
    () =>
      t(
        "The entry of this booking is reversed, but the opposite entry is not posted yet. Post it, then undo the booking.",
      ),
  ],
  // A price is not carried into another currency, and priced lines keep their currency (D122).
  [
    /^\S+: the price to copy is in (\S+) and this record is in (\S+); give the price/,
    (m) =>
      t("The price to copy is in {from}, but this record is in {to}. Enter the price in {to}.", {
        from: m[1]!,
        to: m[2]!,
      }),
  ],
  [
    /^the currency of an order with lines cannot be changed/,
    () =>
      t(
        "The currency of an order with lines cannot be changed, since its prices are in it. Delete the lines first.",
      ),
  ],
  [
    /^the currency of an invoice with lines cannot be changed/,
    () =>
      t(
        "The currency of an invoice with lines cannot be changed, since its prices are in it. Delete the lines first.",
      ),
  ],
  // Moving a task with approved time that is not billed (time_billing).
  [
    /^this task has (\S+) h of approved time that is not billed;/,
    (m) =>
      t(
        "This task has {hours} h of approved time that is not billed yet. Only someone who may approve time can move it to another project.",
        { hours: m[1]! },
      ),
  ],
  // An order is billed once (invoicing).
  [
    /^the order is still billed by invoice (.+?); credit it before cancelling the order/,
    (m) =>
      t("The order is still billed by invoice {numbers}. Credit it before cancelling the order.", {
        numbers: m[1]!,
      }),
  ],
  [
    /^the order is still billed by invoice (.+?); credit it before confirming the order again/,
    (m) =>
      t(
        "The order is still billed by invoice {numbers}. Credit it before confirming the order again.",
        { numbers: m[1]! },
      ),
  ],
  [
    /^the order still has a draft invoice/,
    () => t("The order still has a draft invoice. Cancel it before confirming the order again."),
  ],
  [
    /^the order of this invoice is cancelled/,
    () => t("The order of this invoice is cancelled, so it is not posted. Cancel the invoice."),
  ],
  [
    /^cancelling this order cancels its draft invoice/,
    () =>
      t("Cancelling this order cancels its draft invoice too, so it needs access to Invoicing."),
  ],
  // Credit notes, their entries and the entries they take back (invoice_credit).
  [
    /^the lines of a credit note follow the invoice it credits/,
    () =>
      t(
        "The lines of a credit note follow the invoice it credits. To change them, cancel the note and credit the invoice again.",
      ),
  ],
  [
    /^a credit note keeps the customer, currency and order/,
    () => t("A credit note keeps the customer, currency and order of the invoice it credits."),
  ],
  [
    /^the credit note no longer matches invoice (\S+); cancel it/,
    (m) =>
      t(
        "The credit note no longer matches invoice {number}. Cancel it and credit the invoice again.",
        {
          number: m[1]!,
        },
      ),
  ],
  [
    /^the entry of this credit note was cancelled or is gone/,
    () =>
      t(
        "The entry of this credit note is cancelled or gone. Cancel the note and credit the invoice again.",
      ),
  ],
  [
    /^the entry of this credit note is posted; reverse it/,
    () =>
      t("The entry of this credit note is posted. Reverse it and post the opposite entry first."),
  ],
  [
    /^cancel the credit note instead/,
    () => t("Cancel the credit note instead of deleting it. That cancels its draft entry too."),
  ],
  [
    /^the time invoice (\S+) billed is billed again on invoice (\S+);/,
    (m) =>
      t(
        "The time that invoice {number} billed is billed again on invoice {other}. Cancel that invoice first.",
        { number: m[1]!, other: m[2]! },
      ),
  ],
  [
    /^this entry takes back invoice (\S+) for a credit note that is not posted/,
    (m) =>
      t("This entry takes back invoice {number}. Post the credit note first.", { number: m[1]! }),
  ],
  [
    /^the credit note of this entry was cancelled or is gone/,
    () => t("The credit note of this entry is cancelled or gone. Cancel this entry instead."),
  ],
  [
    /^credit note (\S+) does not match invoice (\S+), so its entry is not posted/,
    (m) =>
      t(
        "Credit note {note} does not match invoice {number}, so its entry is not posted. Correct the books with an entry of your own.",
        { note: m[1]!, number: m[2]! },
      ),
  ],
  [
    /^the sale of invoice (\S+) is not in the books any more/,
    (m) =>
      t("Invoice {number} is not in the books any more. Cancel this entry instead.", {
        number: m[1]!,
      }),
  ],
  [
    /^post the entry of invoice (\S+) first/,
    (m) => t("Post the entry of invoice {number} first.", { number: m[1]! }),
  ],
  [
    /^this entry does not take back the entry of invoice (\S+):/,
    (m) =>
      t(
        "This entry does not take back the entry of invoice {number}: its debit and credit totals differ.",
        { number: m[1]! },
      ),
  ],
  [
    /^credit note (\S+) takes this entry back already/,
    (m) =>
      t(
        "Credit note {number} takes this entry back already, so it is neither reversed nor cancelled.",
        {
          number: m[1]!,
        },
      ),
  ],
  [
    /^a draft credit note takes this entry back already/,
    () => t("A draft credit note takes this entry back already. Cancel the note first."),
  ],
  [
    /^this is the entry of credit note (\S+); it cannot be cancelled/,
    (m) =>
      t("This is the entry of credit note {number}. It stays while the note stands.", {
        number: m[1]!,
      }),
  ],
  // Bill time (time_billing.create_invoice) by a person without its groups: words, not group ids.
  [
    /^billing time needs the \S+ and \S+ groups/,
    () =>
      t(
        "Billing time needs the right to make invoices and to approve time entries. Ask an administrator.",
      ),
  ],
  [
    NOTHING_TO_BILL,
    (m) => {
      const [, note, from, to, billed] = m;
      return [
        t("There is no approved, billable time to bill in this period."),
        from &&
          (from === to
            ? t("There is unbilled time on {day}.", { day: formatDate(from) })
            : t("There is unbilled time from {from} to {to}.", {
                from: formatDate(from),
                to: formatDate(to!),
              })),
        billed && t("All approved, billable time is billed already."),
        // The note about time left out is the server's own sentence, in the server's words.
        note && `${note[0]!.toUpperCase()}${note.slice(1)}.`,
      ]
        .filter(Boolean)
        .join(" ");
    },
  ],
  [
    DRAFT_TIME,
    (m) => {
      const drafts = Number(m[1]);
      const waiting = Number(m[3] ?? 0);
      return [
        t(
          "{count, plural, one {# billable time entry in this period is not submitted yet{who}.} other {# billable time entries in this period are not submitted yet{who}.}}",
          { count: drafts, who: m[2] ? ` (${m[2]})` : "" },
        ),
        waiting > 0 &&
          t("{count, plural, one {# more waits for approval.} other {# more wait for approval.}}", {
            count: waiting,
          }),
        t(
          "{count, plural, one {Have it submitted and approved, or take Billable off it.} other {Have them submitted and approved, or take Billable off them.}}",
          { count: drafts + waiting },
        ),
      ]
        .filter(Boolean)
        .join(" ");
    },
  ],
  [
    WAITING_TIME,
    (m) =>
      `${t(
        "{count, plural, one {# billable time entry in this period waits for approval.} other {# billable time entries in this period wait for approval.}}",
        { count: Number(m[1]) },
      )} ${t(
        "{count, plural, one {Approve it or take Billable off it.} other {Approve them or take Billable off them.}}",
        { count: Number(m[1]) },
      )}`,
  ],
  [/^from is after to$/, () => t("The first day of the period is after the last day.")],
  // A proposal or approval of a VAT return whose ledger or configuration no longer computes (the
  // compute button lists the same reasons itself).
  [
    /^not computed: (.+)$/s,
    (m) =>
      m[1]!
        .split("; ")
        .map((x) => problemText(x))
        .join(" "),
  ],
  [
    /^the total is zero; nothing to bill$/,
    () => t("The total is zero, so there is nothing to bill."),
  ],
  [
    /^hourly_rate_minor must be greater than zero$/,
    () => t("The hourly rate must be greater than zero."),
  ],
  [
    /^time entry \S+ has no positive minutes;/,
    () =>
      t(
        "A time entry in this period has less than no time. Correct it or take Billable off it first.",
      ),
  ],
];

const RULES: Rule[] = [
  // The till (obop-finance `pos_cash.rs`).
  [
    /^This till already has an open session, opened on (.*)\. Close it before opening another one\.$/,
    (m) =>
      t(
        "This till already has an open session, opened on {date}. Close it before opening another one.",
        {
          date: formatDate(m[1]!),
        },
      ),
  ],
  [
    /^The session of this sale is closed, so the sale cannot be paid\. Cancel it and ring it up again in an open session\.$/,
    () =>
      t(
        "The session of this sale is closed, so the sale cannot be paid. Cancel it and ring it up again in an open session.",
      ),
  ],
  // The switch for mail, webhooks and connections (obop-outbound `switch.rs`, D117).
  [
    /^not in a free trial: mail, webhooks and connections to other services are switched off$/,
    () =>
      t("Not in a free trial: mail, webhooks and connections to other services are switched off"),
  ],
  [
    /^switched off on this server: mail, webhooks and connections to other services \(\w+\)$/,
    () => t("Mail, webhooks and connections to other services are switched off on this server"),
  ],
  // Mail (obop-mail): a message queued with no server to send it.
  [
    /^no mail server is set up: add one under Customize, Mail$/,
    () => t("No mail server is set up: add one under Customize, Mail"),
  ],
  [
    /^no mail server sends messages of the kind (\w+): list it on a server or mark one as the default$/,
    (m) =>
      t(
        "No mail server sends messages of the kind {kind}: list it on a server or mark one as the default",
        { kind: m[1]! },
      ),
  ],
  [
    /^unknown field (\w+)\.(\w+)$/,
    (m) => t("Unknown field: {field}", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^cannot delete (\w+) (\S+): still referenced by (.*)$/,
    (m) =>
      t("This {model} cannot be deleted: other records still refer to it ({details})", {
        model: modelName(m[1]!),
        details: m[3]!
          .split("; ")
          .map((part) => part.replace(/^(\w+) \(/, (_, n: string) => `${modelName(n)} (`))
          .join("; "),
      }),
  ],
  // Transport failures the app itself reports (net.ts).
  [
    /^Could not reach the server$/,
    () => t("Could not reach the server. Check your connection and try again."),
  ],
  [
    /^The server had a problem \(status (\d+)\)$/,
    (m) =>
      t("The server had a problem (status {status}). Try again in a moment.", { status: m[1]! }),
  ],
  // Governed fields (D48).
  [
    /^(\w+)\.(\w+) starts as "([^"]*)" when a record is created; it moves on through the model's actions$/,
    (m) =>
      t(
        "{field} starts as {value} when a record is created. Once it is created, the buttons under its title move it on.",
        {
          field: fieldName(m[1]!, m[2]!),
          value: opt(m[3]!, named(m)),
        },
      ),
  ],
  [
    /^(\w+)\.(\w+): moving from (.+) to "([^"]*)" is the (\w+) action, which needs the ([\w.]+) group$/,
    (m) =>
      t(
        "{field}: moving from {from} to {to} is the action {action}, which needs the group {group}",
        {
          field: fieldName(m[1]!, m[2]!),
          from: opt(m[3]!, named(m)),
          to: opt(m[4]!, named(m)),
          action: tx("action", label(m[5]!)),
          group: m[6]!,
        },
      ),
  ],
  [
    /^(\w+) must be (\S+) to do this, it is (.+)$/,
    (m) => {
      // The sentence names the field but not its model: take the title and the option words from
      // the metadata where every model that has such a field shows them alike, else the generic
      // table and the humanised name.
      const f = selectNamed(m[1]!, m[2]!, m[3]!);
      return t("{field} must be {from} to do this, it is {current}", {
        field: f.title ? fieldTitle(f.title) : tx("field", label(m[1]!)),
        from: opt(m[2]!, f.options),
        current: opt(m[3]!, f.options),
      });
    },
  ],
  // Server-side queries (D49) and summaries (D4).
  [/^unknown op "([^"]*)" \(use .*\)$/, (m) => t("Unknown filter operator {op}", { op: m[1]! })],
  [
    /^unknown option "([^"]*)" \(use .*\)$/,
    (m) => t("Unknown search option {option}", { option: m[1]! }),
  ],
  [
    /^at most (\d+) filter conditions$/,
    (m) => t("At most {max} filter conditions", { max: m[1]! }),
  ],
  [/^at most (\d+) order keys$/, (m) => t("At most {max} sort keys", { max: m[1]! })],
  [
    /^limit must be an integer from 1 to (\d+)$/,
    (m) => t("The page size must be a whole number from 1 to {max}", { max: m[1]! }),
  ],
  [/^offset must be zero or more$/, () => t("The offset must be zero or more")],
  [
    /^filter on (\w+)\.(\w+): contains only works on text fields$/,
    (m) => t("“Contains” only works on text fields ({field})", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^filter on (\w+)\.(\w+): value must be (.*)$/,
    (m) => t("The filter value for {field} is not valid", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^aggregate would produce more than (\d+) groups; narrow the filter or group by a coarser field$/,
    (m) =>
      t(
        "This summary would have more than {max} groups. Narrow the search or group by a coarser field.",
        {
          max: m[1]!,
        },
      ),
  ],
  [
    /^aggregate is only available on search$/,
    () => t("Summaries are only available through search"),
  ],
  // Installing and removing modules (D55).
  [
    /^(\w+) needs (\w+) (.+), which is not installed and not offered by the marketplace$/,
    (m) =>
      t(
        "{module} needs {dependency} {requirement}, which is not installed and not offered by the marketplace",
        {
          module: moduleName(m[1]!),
          dependency: moduleName(m[2]!),
          requirement: m[3]!,
        },
      ),
  ],
  [
    /^(\w+) needs (\w+) (.+), but the marketplace offers \2 (\S+)$/,
    (m) =>
      t("{module} needs {dependency} {requirement}, but the marketplace offers version {version}", {
        module: moduleName(m[1]!),
        dependency: moduleName(m[2]!),
        requirement: m[3]!,
        version: m[4]!,
      }),
  ],
  [
    /^(\w+) (\S+) needs core (.+), you run (\S+)$/,
    (m) =>
      t("{module} {version} needs core {requirement}, you run {core}", {
        module: moduleName(m[1]!),
        version: m[2]!,
        requirement: m[3]!,
        core: m[4]!,
      }),
  ],
  [/^dependency cycle: (.+)$/, (m) => t("Dependency cycle: {path}", { path: m[1]! })],
  [
    /^(\w+) (\S+) is already installed$/,
    (m) =>
      t("{module} {version} is already installed", { module: moduleName(m[1]!), version: m[2]! }),
  ],
  [
    /^(\w+) (\S+) is already installed; (\S+) would be a downgrade, which is refused$/,
    (m) =>
      t(
        "{module} {version} is already installed; version {other} would be a downgrade, which is refused",
        {
          module: moduleName(m[1]!),
          version: m[2]!,
          other: m[3]!,
        },
      ),
  ],
  [
    /^(\w+) is a built-in module( and is part of the core)?$/,
    (m) =>
      t("{module} is a built-in module and is part of the core", { module: moduleName(m[1]!) }),
  ],
  [
    /^model (\w+) already exists$/,
    (m) => t("Another module already has a model named {model}", { model: modelName(m[1]!) }),
  ],
  [
    /^(\w+) is required by (.+); uninstall those first$/,
    (m) =>
      t("{module} is required by {others}; uninstall those first", {
        module: moduleName(m[1]!),
        others: m[2]!,
      }),
  ],
  [
    /^upgrading (\w+) to (\S+) would break (\w+), which needs (\w+) (.+)$/,
    (m) =>
      t("Upgrading {module} to {version} would break {other}, which needs {need}", {
        module: moduleName(m[1]!),
        version: m[2]!,
        other: moduleName(m[3]!),
        need: `${moduleName(m[4]!)} ${m[5]!}`,
      }),
  ],
  // Module manifests (docs/MODULES.md section 3.5).
  [
    /^invalid obop\.toml: (.*)$/,
    (m) => t("This is not a valid module file: {detail}", { detail: m[1]! }),
  ],
  [/^manifest is larger than 256 KiB$/, () => t("The module file is larger than 256 KiB")],
  [
    /^module id "([^"]*)" must be lowercase letters, digits and _, starting with a letter$/,
    (m) =>
      t("The module id {id} must be lowercase letters, digits and _, starting with a letter", {
        id: m[1]!,
      }),
  ],
  [/^version must look like 1\.2\.3.*$/, () => t("The version must look like 1.2.3")],
  [
    /^summary must be one line of at most 140 characters$/,
    () => t("The summary must be one line of at most 140 characters"),
  ],
  [
    /^(homepage|repository|documentation|support) must be an https:\/\/ URL \(got "(.*)"\)$/,
    (m) => t("{key} must be an https:// address (got {value})", { key: m[1]!, value: m[2]! }),
  ],
  [/^module needs a name and a description$/, () => t("The module needs a name and a description")],
  [
    /^declarative packages run no code and may not declare network destinations$/,
    () => t("A module made of data runs no code and may not declare network destinations"),
  ],
  [/^package is too large/, () => t("The module is too large: at most 50 models or 200 fields")],
  [
    /^model "([^"]*)" must be "([^"]*)" or start with "([^"]*)_"$/,
    (m) =>
      t("The model {model} must be named {id} or start with {id}_", { model: m[1]!, id: m[2]! }),
  ],
  [
    /^permission group "([^"]*)" must look like module\.role$/,
    (m) => t("The permission group {group} must look like module.role", { group: m[1]! }),
  ],
  [
    /^(\w+)\.(\w+): a select needs options$/,
    (m) => t("{field}: a select needs options", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [
    /^(\w+)\.(\w+): a ref needs `to`, the target model$/,
    (m) => t("{field}: a ref needs `to`, the target model", { field: fieldName(m[1]!, m[2]!) }),
  ],
  [/^.*: field has no description$/, () => t("Every field needs a description")],
  [/^.*: command has no description$/, () => t("Every action needs a description")],
  [/^.*: model has no description$/, () => t("Every model needs a description")],
  [/^no (\w+) \S+$/, (m) => t("No such {model} record", { model: modelName(m[1]!) })],
  [/^invalid username or password$/, () => t("Invalid username or password")],
  [
    /^too many attempts, try again in a minute$/,
    () => t("Too many attempts. Try again in a minute."),
  ],
  [/^invalid token$/, () => t("The value is not valid for this field")],
  [/^not found$/, () => t("Not found")],
];

/**
 * The CSV reader and the header check of an import (obop-commands csv.rs, bulk.rs; J9). They are
 * worded in every language, English too: the server's text is lower case, names the model by its
 * code name and is written for agents.
 */
const IMPORT_RULES: Rule[] = [
  [
    /^the file is larger than (\d+) KiB; split it into smaller files$/,
    (m) => t("The file is larger than {size} KiB. Split it into smaller files.", { size: m[1]! }),
  ],
  [
    /^the file contains a NUL character; it is not a CSV text file$/,
    () => t("The file contains a NUL character, so it is not a CSV text file."),
  ],
  [
    /^the file is empty: the first line must name the fields$/,
    () => t("The file is empty. Its first line must name the fields."),
  ],
  [/^more than (\d+) columns$/, (m) => t("The file has more than {max} columns.", { max: m[1]! })],
  [
    /^more than (\d+) rows(?:; split the file .*)?$/,
    (m) =>
      t("The file has more than {max} rows. Split it into files of at most {max} rows.", {
        max: m[1]!,
      }),
  ],
  [
    /^line (\d+): column (\d+) has no name$/,
    (m) => t("Line {line}: column {column} has no name.", { line: m[1]!, column: m[2]! }),
  ],
  [
    /^line (\d+): the column "(.*)" appears twice$/,
    (m) => t("Line {line}: the column “{column}” appears twice.", { line: m[1]!, column: m[2]! }),
  ],
  [
    /^line (\d+): (\d+) column\(s\), but the header has (\d+)$/,
    (m) =>
      t("Line {line} has {count} columns, but the first line has {header}.", {
        line: m[1]!,
        count: m[2]!,
        header: m[3]!,
      }),
  ],
  [
    /^line (\d+): a cell is longer than (\d+) KiB$/,
    (m) => t("Line {line}: a cell is longer than {size} KiB.", { line: m[1]!, size: m[2]! }),
  ],
  [
    /^line (\d+): a quote is opened but never closed$/,
    (m) => t("Line {line}: a quote is opened but never closed.", { line: m[1]! }),
  ],
  [
    /^line (\d+): text after the closing quote of a cell$/,
    (m) => t("Line {line}: there is text after the closing quote of a cell.", { line: m[1]! }),
  ],
  [
    /^line (\d+): a quote inside an unquoted cell; wrap the cell in quotes and double the quote$/,
    (m) =>
      t(
        "Line {line}: a cell has a quote but is not in quotes. Put the cell in quotes and write the quote twice.",
        { line: m[1]! },
      ),
  ],
  [
    /^the column "id" cannot be imported: /,
    () =>
      t(
        "The column “id” cannot be imported: the system gives each record its id. A reference is written as the id of the record it points to.",
      ),
  ],
  [
    /^unknown column "(.*)": the columns must be field names of (\w+) \((.*)\)$/,
    (m) =>
      t(
        "The column “{column}” is not a field of {model}. The columns must be field names: {fields}",
        {
          column: m[1]!,
          model: modelName(m[2]!),
          fields: m[3]!,
        },
      ),
  ],
];

/** What a person can do about a package whose id or model name this version has taken (D121). */
const takenRemedy = () =>
  t(
    "So the package is not loaded; what it stored is kept. If you do not need it, uninstall it. To go on using it, go back to the version you came from, install it there under another id, copy its records, delete the old ones and uninstall it, then update again. The steps are in docs/DEPLOY.md, “When a new version takes a name of yours”.",
  );
const idTaken = (id: string) => t("This version has a built-in module with the id {id}.", { id });
const modelTaken = (model: string) =>
  t("This version keeps the model name {model} for its own records.", { model });

/**
 * Why an installed package is not loaded (`module.not_loaded`), in English too: the server's words
 * are the second half of a line in its log. Ids are shown as they are, because the title of such an
 * id is the built-in module's now and not the package's.
 */
const NOT_LOADED_RULES: Rule[] = [
  [
    /^its id `(\w+)` is the id of a built-in module of this version of /,
    (m) => `${idTaken(m[1]!)} ${takenRemedy()}`,
  ],
  [
    /^it declares a model named `(\w+)`, which this version of \w+ keeps for /,
    (m) => `${modelTaken(m[1]!)} ${takenRemedy()}`,
  ],
  [/^a built-in module of this version of \w+ has the id `(\w+)`$/, (m) => idTaken(m[1]!)],
  [/^this version of \w+ has taken the name of its model `(\w+)`$/, (m) => modelTaken(m[1]!)],
  [
    /^it needs the package (\w+), which is not loaded: (.+)$/s,
    (m) =>
      t("It needs the package {package}, which is not loaded either. {reason}", {
        package: m[1]!,
        reason: serverMessage(m[2]!),
      }),
  ],
  [
    /^it needs the module (\w+), which is compiled in and switched off; /,
    (m) =>
      t(
        "It needs the module {module}, which is switched off. Whoever runs the server can add {module} to the list of optional modules.",
        { module: m[1]! },
      ),
  ],
];

/**
 * The refusal of an assertion without the engine's suffix: the server writes
 * `<message> (assertion <expression> failed)` (B12), or `<message> (rule <key> failed)` for a
 * rule of the model (D88), and a person needs only the message. When several assertions of an
 * action fail, the server joins them with `; ` in declaration order (Q17): every one loses its
 * suffix and all of them are kept.
 */
export function withoutAssertion(raw: string): string {
  return raw.replace(/ \((?:assertion .+?|rule [a-z_]+) failed\)(?=; |$)/gs, "");
}

/**
 * The refusal of an all-or-nothing import (bulk_create, J9): "2 of 5 row(s) are invalid, so nothing
 * was created. row 1 (line 2): <error>; row 4: <code>: <error>; and 3 more (use dry_run ...)". Each
 * listed row keeps its number and line and gets its own message translated; the code a refusal
 * carries (D90) and the hint for agents are left out. `null` for any other message.
 */
function invalidRows(raw: string): string | null {
  const m = /^(\d+) of (\d+) row\(s\) are invalid, so nothing was created\. (.*)$/s.exec(raw);
  if (!m) return null;
  const head = t(
    "{failed, plural, one {# of {total} rows is not valid} other {# of {total} rows are not valid}}, so nothing was imported.",
    { failed: Number(m[1]), total: m[2]! },
  );
  const parts = m[3]!.split(/; (?=row \d+(?: \(line \d+\))?: |and \d+ more \(use dry_run)/);
  const listed = parts.map((part) => {
    const more = /^and (\d+) more \(use dry_run/.exec(part);
    if (more) return t("and {count} more", { count: more[1]! });
    const row = /^row (\d+)(?: \(line (\d+)\))?: (?:[a-z][a-z_]*: )?(.*)$/s.exec(part);
    if (!row) return part;
    const error = serverMessage(row[3]!);
    return row[2]
      ? t("Row {row} (line {line}): {error}", { row: row[1]!, line: row[2], error })
      : t("Row {row}: {error}", { row: row[1]!, error });
  });
  return `${head} ${listed.join("; ")}`;
}

/** Translate a server message when its pattern is known, else return it unchanged. */
export function serverMessage(raw: string | undefined | null): string {
  if (!raw) return "";
  // A refused database call is a code word (D74), a sentence in every language, English too.
  const fault = STORAGE_FAULTS[raw];
  if (fault) return fault();
  // A step of an action that failed says which step; the person needs what was wrong.
  const step = /^\w+\.\w+: effect \d+ \([\w ]+\) failed, nothing was changed: (.+)$/s.exec(raw);
  if (step) return serverMessage(step[1]);
  const rows = invalidRows(raw);
  if (rows) return rows;
  const text = withoutAssertion(raw);
  for (const [re, fn] of [...FIELD_RULES, ...GUARD_RULES, ...IMPORT_RULES, ...NOT_LOADED_RULES]) {
    const m = re.exec(text);
    if (m) return fn(m);
  }
  // The server's own words are English: in English the rest is shown as received.
  if (getLang() === "en") return text;
  for (const [re, fn] of RULES) {
    const m = re.exec(text);
    if (m) return fn(m);
  }
  return text;
}
