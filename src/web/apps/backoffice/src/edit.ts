import { fmt, t } from "@obop/ui";
import { getTime, type FieldMeta } from "./api.ts";
import { canonicalDecimal, decimalInput } from "./decimals.ts";
import {
  decimalToMinor,
  isEmpty,
  majorString,
  optionLabel,
  parseMoney,
  plainMajor,
  validDate,
} from "./format.ts";
import { fromZonedInput, toZonedInput } from "./instants.ts";
import { fieldTitle } from "./labels.ts";
import { rangeError, textLimitError } from "./limits.ts";
import { parseRegionDate, regionDate } from "./inputs/display.ts";
import { displayOf } from "./presentation.ts";

/** What a form control holds: text for everything, a boolean for checkboxes. */
export type Edit = string | boolean;

export function toEdit(f: FieldMeta, v: unknown, currency?: string): Edit {
  if (f.kind === "bool") return v === true;
  if (isEmpty(v)) return "";
  if (f.kind === "money") return majorString(v, currency);
  if (f.kind === "decimal") return decimalInput(v, fmt.separators().decimal);
  if (f.kind === "datetime") return toZonedInput(v, getTime().zone);
  // A json value and a list of texts are edited as the JSON text they are (D104 Decision 2).
  if (f.kind === "json" || f.kind === "text_list") return JSON.stringify(v);
  return String(v);
}

/**
 * Whether an edit leaves the stored value as it is. A switch that was never set shows No, but No is
 * still a change from "not set": saving it writes an explicit false.
 */
export function sameAsStored(f: FieldMeta, stored: unknown, e: Edit, currency?: string): boolean {
  if (f.kind === "bool") return stored === e;
  return toEdit(f, stored, currency) === e;
}

/**
 * A stored amount as a box of another currency shows it: the same number of major units with that
 * currency's decimals, so 50.00 kronor is 50 yen. One that cannot be written there (50.50 in yen)
 * keeps its digits and names its own currency, so that the check of the form refuses it instead of
 * reading other digits out of it.
 */
export function amountAs(
  f: FieldMeta,
  stored: unknown,
  from: string | undefined,
  to: string | undefined,
): Edit {
  const text = toEdit(f, stored, from);
  if (f.kind !== "money" || from === to || text === "") return text;
  const same = decimalToMinor(plainMajor(stored, from), fmt.exponent(to));
  return same === null ? `${String(text)} ${from}` : toEdit(f, same, to);
}

/**
 * A number typed under one language's separators, written again with another's (D11): `1,234.5`
 * typed in English reads `1.234,5` once the form is in German, so Save reads what was meant. Only
 * text made of digits, signs, spaces and the two old marks is rewritten; anything else is left as
 * typed for the check at Save to name.
 */
export function relocaleNumber(
  text: string,
  from: { decimal: string; group: string },
  to: { decimal: string; group: string },
): string {
  if (from.decimal === to.decimal && from.group === to.group) return text;
  const marks = new Set([from.decimal, from.group]);
  if (![...text].every((c) => /[\d\s+\-−  ]/.test(c) || marks.has(c))) return text;
  const at = text.lastIndexOf(from.decimal);
  const whole = at >= 0 ? text.slice(0, at) : text;
  const frac = at >= 0 ? text.slice(at + 1) : null;
  const ints = whole.split(from.group).join(to.group);
  return frac === null ? ints : `${ints}${to.decimal}${frac}`;
}

/**
 * Turn what was typed into the wire value, or say why it cannot be one. `null` means empty. A value
 * the person did not change (`unchanged`) is not held to the length and range limits of the field,
 * as on the server (D90): a record stored above a limit that was lowered later can still be saved.
 */
export function fromEdit(
  f: FieldMeta,
  e: Edit,
  currency?: string,
  unchanged = false,
): { value: unknown } | { error: string } {
  const field = fieldTitle(f);
  if (f.kind === "bool") return { value: e === true };
  const s = String(e).trim();
  if (s === "") {
    return f.required ? { error: t("{field} is required", { field }) } : { value: null };
  }
  switch (f.kind) {
    case "number": {
      if (!/^-?\d+$/.test(s))
        return {
          error:
            displayOf(f) === "time_of_day"
              ? t("{field} must be a time like 14:30", { field })
              : displayOf(f) === "duration_minutes"
                ? t("{field} must be a duration such as 4 h, 1 h 30 or 90 min", { field })
                : t("{field} must be a whole number", { field }),
        };
      const n = parseInt(s, 10);
      const out = unchanged ? null : rangeError(field, f, n);
      return out ? { error: out } : { value: n };
    }
    case "money": {
      const m = parseMoney(s, currency);
      if (m === null)
        return {
          error: t("{field} must be an amount like {example}", {
            field,
            example: fmt.moneyInput(1250, currency),
          }),
        };
      const out = unchanged ? null : rangeError(field, f, m, currency);
      return out ? { error: out } : { value: m };
    }
    case "date":
      return validDate(s) ? { value: s } : { error: t("{field} must be a valid date", { field }) };
    case "decimal": {
      const scale = f.scale ?? 0;
      const digits = (f.precision ?? 38) - scale;
      const p = fmt.parseNumber(s, scale);
      const tooManyDigits = {
        error:
          scale === 0
            ? t("{field} must be a whole number", { field })
            : t("{field} must be a number with at most {scale} digits after the point", {
                field,
                scale,
              }),
      };
      if (!p) return tooManyDigits;
      // "1.234" in a field of two decimals could be 1,234 or a mistake: never guess for an exact
      // value. But a lone mark that is this locale's own decimal separator is a decimal point
      // with too many digits, and is told so, not offered a thousands reading it does not have.
      if (p.ambiguous && s.replace(/[\d\s+\-\u2212]/g, "") === fmt.separators().decimal)
        return tooManyDigits;
      if (p.ambiguous)
        return {
          error: t(
            "{field}: {text} could be read two ways; write it without thousands separators",
            {
              field,
              text: s,
            },
          ),
        };
      if (p.int !== "0" && p.int.length > digits)
        return {
          error: t("{field} has too many digits: at most {digits} before the point", {
            field,
            digits,
          }),
        };
      const dec = canonicalDecimal(p.negative, p.int, p.frac, scale);
      const out = unchanged ? null : rangeError(field, f, dec);
      return out ? { error: out } : { value: dec };
    }
    case "datetime": {
      const { zone } = getTime();
      const r = fromZonedInput(s, zone);
      if ("value" in r) return { value: r.value };
      // The examples are written as the person writes a date; a day without its time says so.
      const example = (day: string) => `${regionDate(day)} 14:30`;
      const day = parseRegionDate(s) ?? (validDate(s) ? s : null);
      if (r.error === "format" && day)
        return {
          error: t("{field} needs a time, for example {example}", {
            field,
            example: example(day),
          }),
        };
      return {
        error:
          r.error === "gap"
            ? t(
                "{field}: that time does not exist in {zone} (the clocks go forward); add an offset such as +01:00",
                { field, zone },
              )
            : r.error === "range"
              ? t("{field} must be between the years 0001 and 9999", { field })
              : r.error === "zone"
                ? t("{field}: this browser does not know the time zone {zone}", { field, zone })
                : t("{field} must be a date and time like {example}, in {zone}", {
                    field,
                    example: example("2026-03-29"),
                    zone,
                  }),
      };
    }
    case "json":
    case "text_list": {
      let parsed: unknown;
      try {
        parsed = JSON.parse(s);
      } catch {
        // Not through `t`: the catalogues have no key for it yet (a follow-up of Q174).
        return { error: `${field} must be valid JSON` };
      }
      if (
        f.kind === "text_list" &&
        !(Array.isArray(parsed) && parsed.every((x) => x === null || typeof x === "string"))
      )
        return { error: `${field} must be a list of texts, each of which may be null` };
      return { value: parsed };
    }
    case "select":
      return f.options?.includes(s)
        ? { value: s }
        : {
            error: t("{field} must be one of: {options}", {
              field,
              options: (f.options ?? []).map((o) => optionLabel(o, f)).join(", "),
            }),
          };
    default: {
      // The server counts what is sent, untrimmed (D90).
      const out = unchanged ? null : textLimitError(field, f, String(e));
      return out ? { error: out } : { value: e as string };
    }
  }
}

/**
 * Validate a whole draft; returns errors by field name. `unchanged` says which fields hold the
 * stored value, which are not held to the limits of their field (see `fromEdit`).
 */
export function validate(
  fields: FieldMeta[],
  values: (f: FieldMeta) => Edit,
  only?: (f: FieldMeta) => boolean,
  currency?: string,
  unchanged?: (f: FieldMeta) => boolean,
): Record<string, string> {
  const errors: Record<string, string> = {};
  for (const f of fields) {
    if (only && !only(f)) continue;
    const r = fromEdit(f, values(f), currency, unchanged?.(f) ?? false);
    if ("error" in r) errors[f.name] = r.error;
  }
  return errors;
}
