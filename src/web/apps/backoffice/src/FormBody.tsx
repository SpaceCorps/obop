// The form of the record panel (lane L5, plan 2.6 items 4 and 5): the fields in sections (two
// columns where the panel is wide), values the person cannot write as formatted text, the sections
// an app registers (<SectionSlot>), the lines of a document (<LinesSlot>), the messages and the
// Save bar. Lane L7 owns what <LinesSlot> draws (LinesSection.tsx).
import { useEffect, useRef, useState } from "react";
import { rich, t } from "@obop/ui";
import type { FieldMeta, ModelMeta, Row } from "./api.ts";
import { RecordHistory } from "./RecordHistory.tsx";
import { FilePreview } from "./BlobFields.tsx";
import { useData } from "./data.tsx";
import { fromEdit, type Edit } from "./edit.ts";
import { recordExtensionOf, type RecordSectionProps } from "./extensions.ts";
import {
  Cell,
  FieldFormProvider,
  type FieldFormApi,
  notChosen,
  focusQuietly,
  FieldInput,
  formOrder,
  PREFIXED_KINDS,
  RefLabel,
} from "./fields.tsx";
import { companyDay, optionLabel, shownLabel } from "./format.ts";
import { shortcut } from "./keys.ts";
import { fieldTitle, fieldTitleByName } from "./labels.ts";
import type { CopySource } from "./linesCopy.ts";
import { isCovered } from "./inputs/form.ts";
import { LinesSection } from "./LinesSection.tsx";
import type { FormSection } from "./recordLayout.ts";
import { serverMessage } from "./serverMessage.ts";
import { Badge, Button, Icon, Kbd, Menu } from "./ui.tsx";
import { Due } from "./views/Due.tsx";
import { dueLevel } from "./views/listLayout.ts";
import { canMove, initialOption } from "./workflow.ts";

/** The sentence of a failed check, or nothing when the value is fine. */
const errorOf = (r: { value: unknown } | { error: string }): string | undefined =>
  "error" in r ? r.error : undefined;

/** What `<LinesSlot>` (and so LinesSection) gets. */
export type LinesSlotProps = {
  model: ModelMeta;
  /** The fields of the parent the person may read. */
  fields: FieldMeta[];
  /** The parent record; null while it is being made. */
  row: Row | null;
  creating: boolean;
  /** The person may write the parent (create for a new one, update otherwise). */
  canEdit: boolean;
  busy: boolean;
  /**
   * Save the parent form as Save does (a new parent is created first, as the first "Add a line"
   * needs); the id of the saved record, or null when it was not saved (a check failed, an approval
   * is pending, the server refused). `made` is told the id before the record's own form is drawn.
   */
  save: (made: (id: string) => void) => Promise<string | null>;
  /** Where each lines section says whether it holds unsaved lines and saves them on request. */
  lines?: LinesRegistry;
  /** The record a new one is a copy of: the lines that come with it are said (U195). */
  copyOf?: CopySource;
};

/**
 * The line sections of one form: each registers whether it holds a line edit that is not saved yet,
 * and how to save it, so leaving asks first and Save (Ctrl+S) also saves the lines.
 */
export type LinesRegistry = {
  dirty: Map<string, () => boolean>;
  flush: Map<string, () => Promise<boolean>>;
};

/** A new, empty registry. */
export const newLinesRegistry = (): LinesRegistry => ({ dirty: new Map(), flush: new Map() });

/** Whether any section of the registry holds an unsaved line. */
export const linesDirty = (r: LinesRegistry | undefined): boolean =>
  !!r && [...r.dirty.values()].some((f) => f());

/** Save every unsaved line; false when one could not be saved. */
export async function flushLines(r: LinesRegistry | undefined): Promise<boolean> {
  if (!r) return true;
  const out = await Promise.all([...r.flush.values()].map((f) => f()));
  return out.every(Boolean);
}

/** The groups that come after a document's lines. */
const AFTER_LINES = new Set(["notes", "private", "sensitive", "system", "later"]);

/** Where an app's sections go inside the form (extensions.ts `sections`); empty by default. */
export function SectionSlot(p: RecordSectionProps) {
  const { sections } = recordExtensionOf(p.model.name);
  return (
    <>
      {sections.map((S, i) => (
        <S key={i} {...p} />
      ))}
    </>
  );
}

/** Where the lines of a document go inside the form; LinesSection decides what (if anything). */
export function LinesSlot(p: LinesSlotProps) {
  return <LinesSection {...p} />;
}

export type FormBodyProps = {
  /** A field to bring into view and focus when the record opens (`&field=` of the address). */
  focusField?: string;
  /** The line sections' registry (unsaved lines), shared with the panel. */
  lines?: LinesRegistry;
  model: ModelMeta;
  fields: FieldMeta[];
  row: Row | null;
  /** The model's name for one record. */
  title: string;
  /** The person may write this model (create for a new record, update otherwise). */
  canEdit: boolean;
  phone: boolean;
  busy: boolean;
  dirty: boolean;
  statusField: FieldMeta | undefined;
  currency: string | undefined;
  withheld: string[];
  /** The record a new one is a copy of (Duplicate). */
  copyOf?: CopySource;
  /** The server's words for the whole form. */
  error: { raw: string } | null;
  /** By field, the record that already has the value refused there (U135). */
  clash?: Record<string, { href: string; label: string }>;
  /** Fields that failed the check at Save, and the server's words by field. */
  invalid: Record<string, true>;
  refused: Record<string, string>;
  /** Text typed into pickers that picks no record yet, by field (`FieldFormApi.hold`). */
  held?: Record<string, string>;
  onHold?: (name: string, text: string | null) => void;
  /** Counts refused saves that marked a field: each brings the first wrong one into view. */
  attempt?: number;
  value: (f: FieldMeta) => Edit;
  masked: (f: FieldMeta) => boolean;
  changed: (f: FieldMeta) => boolean;
  governed: (f: FieldMeta) => boolean;
  /** The groups of fields to draw (recordLayout.ts `sectionsOf`). */
  sections: FormSection[];
  /** A field the person cannot write here: shown as text (server-set, locked, read only). */
  fixed: (f: FieldMeta) => boolean;
  /** Some field can be written: the Save bar is drawn. */
  editable: boolean;
  /** The record is frozen (D77 guard): its banner says why, so no "read only for you" note. */
  locked?: boolean;
  /** A field was edited. */
  onEdit: (name: string, v: Edit) => void;
  /** The error of a field is cleared once it is edited again. */
  clearField: (name: string) => void;
  /** Move a governed field of the saved record. */
  onMove: (f: FieldMeta, to: string) => void;
  /** Save or create. */
  onSubmit: () => void;
  /** Discard the draft (a new record with nothing typed closes). */
  onDiscard: () => void;
  save: (made: (id: string) => void) => Promise<string | null>;
};

/** Bring a field (or the box around it) into view and give its input the focus. */
function bring(el: HTMLElement | null | undefined, quiet = false) {
  if (!el) return;
  el.scrollIntoView?.({ block: "center" });
  const input = el.matches("input, select, textarea, button, [tabindex]")
    ? el
    : el.querySelector<HTMLElement>("input, select, textarea, button, [tabindex]");
  if (input && quiet) focusQuietly(input);
  else input?.focus({ preventScroll: true });
}

/** Why a value is the server's, for the label's tooltip. */
function setBy(f: FieldMeta): string | undefined {
  if (f.computed) return t("Calculated by the server; it cannot be edited");
  if (f.sequence) return t("A number the server assigns; it cannot be edited");
  if (f.readonly) return t("Set by the server; it cannot be edited");
  return undefined;
}

export function FormBody(p: FormBodyProps) {
  const d = useData();
  const { model, fields, row, title, canEdit, busy, currency, value } = p;
  const creating = row === null;
  // The person's own choice of open and closed sections, by key; else the layout's.
  const [open, setOpen] = useState<Record<string, boolean>>({});
  const wrong = (f: FieldMeta) => !!p.invalid[f.name] || p.refused[f.name] !== undefined;
  // A link that names a field (`&field=`, Q19) opens its section and brings it into view, focused.
  const asked = (f: FieldMeta) => f.name === p.focusField;
  useEffect(() => {
    if (!p.focusField) return;
    // After the panel has taken the focus it takes on opening (its own effects run after these).
    const frame = requestAnimationFrame(() =>
      bring(document.getElementById(`f-${model.name}-${p.focusField}`)),
    );
    return () => cancelAnimationFrame(frame);
    // When the record opens, and again when a link names another field of it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [p.focusField]);
  const form = useRef<HTMLFormElement>(null);
  // A refused Save goes to the first wrong field, which may be far above the Save button (U150).
  useEffect(() => {
    if (!p.attempt) return;
    const frame = requestAnimationFrame(() => {
      if (!isCovered(form.current))
        bring(form.current?.querySelector<HTMLElement>('[aria-invalid="true"]'), true);
    });
    return () => cancelAnimationFrame(frame);
  }, [p.attempt]);
  // A record the person may not change at all reads as a description list.
  const asList = !p.editable;

  // In a section of the package's own, a file keeps its declared place; its preview, which is
  // tall, comes after the section's fields (U156).
  const previewed = (s: FormSection) =>
    s.declared
      ? s.fields.filter((f) => f.kind === "file" && !p.fixed(f) && !p.masked(f) && value(f))
      : [];
  const below = new Set(p.sections.flatMap(previewed).map((f) => f.name));
  const today = companyDay();

  const field = (f: FieldMeta) => {
    const isMasked_ = p.masked(f);
    const fid = `f-${model.name}-${f.name}`;
    const wide =
      f.kind === "longtext" || f.kind === "image" || f.kind === "file" || p.governed(f)
        ? " wide"
        : "";
    // A deadline that is past or near says so on the form, as the list and the board colour it
    // (U210). Of the saved value only: a date being changed says nothing until it is saved.
    const due = row && !isMasked_ && !p.changed(f) ? dueLevel(model, f, row, today) : null;
    if (p.fixed(f) && !isMasked_ && !p.governed(f)) {
      const v = row ? row[f.name] : undefined;
      const Label = asList ? "dt" : "span";
      const Value = asList ? "dd" : "div";
      return (
        <div key={f.name} className={`field ro${wide}`}>
          <Label className="flabel" id={`${fid}-label`} title={setBy(f)}>
            {fieldTitle(f)}
          </Label>
          <Value
            id={fid}
            className={`fvalue${f.kind === "longtext" ? " long" : ""}`}
            aria-labelledby={asList ? undefined : `${fid}-label`}
          >
            <Due level={due}>
              <Cell field={f} value={v} currency={currency} row={row ?? undefined} />
            </Due>
          </Value>
        </div>
      );
    }
    const held = p.held?.[f.name];
    const err = p.invalid[f.name]
      ? held !== undefined
        ? notChosen(held)
        : errorOf(fromEdit(f, value(f), currency, !creating && !p.changed(f)))
      : p.refused[f.name] !== undefined
        ? serverMessage(p.refused[f.name]!)
        : undefined;
    // A select, a date or a whole number shows its name inside the control, in front of the value;
    // the label above stays for the screen reader and is not drawn twice.
    const inBox = !isMasked_ && !p.governed(f) && PREFIXED_KINDS.has(f.kind);
    return (
      <div key={f.name} className={`field${f.kind === "bool" ? " inline" : ""}${wide}`}>
        <label className={inBox ? "flabel sr-only" : "flabel"} htmlFor={fid} title={setBy(f)}>
          {fieldTitle(f)}
          {f.required && (
            <span className="req" title={t("Required")} aria-hidden="true">
              *
            </span>
          )}
        </label>
        {isMasked_ ? (
          <div className="maskedfield">
            <span className="masked" id={fid}>
              {String(row?.[f.name])}
            </span>
            <span className="hint">{t("Masked for this session")}</span>
            {canEdit && (
              <button type="button" className="linkbtn" onClick={() => p.onEdit(f.name, "")}>
                {t("Replace")}
              </button>
            )}
          </div>
        ) : p.governed(f) ? (
          <GovernedValue
            model={model}
            field={f}
            row={row}
            title={title}
            id={fid}
            busy={busy}
            onMove={(to) => p.onMove(f, to)}
          />
        ) : (
          <FieldInput
            field={f}
            id={fid}
            prefix={
              inBox ? { text: fieldTitle(f), required: f.required, title: setBy(f) } : undefined
            }
            value={value(f)}
            readOnly={p.fixed(f)}
            shown={row ? shownLabel(f, row[f.name], row) : undefined}
            altHint={(() => {
              const alt = model.fields.find((x) => x.name === `${f.name}_alt`);
              return alt
                ? { title: fieldTitle(alt), empty: !String(value(alt)).trim() }
                : undefined;
            })()}
            currency={currency}
            invalid={!!err}
            describedBy={err ? `${fid}-err` : due ? `${fid}-due` : undefined}
            noPreview={below.has(f.name)}
            unchanged={!creating && !p.changed(f)}
            onChange={(v) => {
              p.onEdit(f.name, v);
              if (err) p.clearField(f.name);
            }}
          />
        )}
        {due && (
          <p id={`${fid}-due`} className={`hint due ${due}`}>
            {due === "past" ? t("overdue") : t("due soon")}
          </p>
        )}
        {f.kind === "ref" &&
          !isMasked_ &&
          String(value(f)) &&
          d.linkTo(f.to ?? "", { id: String(value(f)) }) && (
            <a className="reflink small" href={d.linkTo(f.to ?? "", { id: String(value(f)) })!}>
              {rich("Open {name}", {
                name: <RefLabel field={f} id={String(value(f))} link={false} />,
              })}
            </a>
          )}
        {err && (
          <p id={`${fid}-err`} role="alert" className="error">
            {err}
            {p.refused[f.name] !== undefined && p.clash?.[f.name] && (
              <>
                {" "}
                <a className="reflink" href={p.clash[f.name]!.href}>
                  {p.clash[f.name]!.label}
                </a>
              </>
            )}
          </p>
        )}
      </div>
    );
  };

  // The inputs see the rest of the record: fill_from, the slug, a document named after its file.
  const inputs: FieldFormApi = {
    model,
    record: row?.id ? String(row.id) : undefined,
    peek: (name) => {
      const f = fields.find((x) => x.name === name) ?? model.fields.find((x) => x.name === name);
      return f ? value(f) : undefined;
    },
    fill: (values) => {
      for (const [name, v] of Object.entries(values)) p.onEdit(name, v);
    },
    held: (name) => p.held?.[name],
    hold: p.onHold,
  };
  const sections = p.sections.map((s, si) => {
    const shown = s.fields.some(wrong) || (open[s.key] ?? (!s.collapsed || s.fields.some(asked)));
    // Personal data is marked once, by a shield at the head of the first section that holds some;
    // a form of one unnamed group has it beside the record's title (RecordPanel.tsx).
    const firstPersonal = p.sections.findIndex((x) => x.personal) === si;
    const shield = s.personal && firstPersonal && (
      <span className="shield" title={t("Contains personal data")}>
        <Icon name="shield" size={13} label={t("Contains personal data")} />
      </span>
    );
    const Grid = asList ? "dl" : "div";
    const body = (
      <>
        <Grid className="fgrid">{formOrder(s.fields, s.declared).map(field)}</Grid>
        {previewed(s).map((f) => (
          <FilePreview key={String(value(f))} id={String(value(f))} title={fieldTitle(f)} />
        ))}
      </>
    );
    if (!s.label)
      return (
        <section key={s.key} className="fsec plain">
          {body}
        </section>
      );
    const head = `fsec-${model.name}-${s.key}`;
    return (
      <section key={s.key} className="fsec" aria-labelledby={head} data-group={s.key}>
        <h3 className="fsec-head">
          <button
            type="button"
            id={head}
            aria-expanded={shown}
            onClick={() => setOpen({ ...open, [s.key]: !shown })}
          >
            <Icon name={shown ? "chevron-down" : "chevron-right"} size={16} />
            {s.label}
            {!shown && (
              <span className="hint fsec-count">
                {t("{count, plural, one {# field} other {# fields}}", {
                  count: s.fields.length,
                })}
              </span>
            )}
          </button>
          {shield}
        </h3>
        {shown && body}
      </section>
    );
  });
  // The lines of a document come before its notes and what the system set (U142).
  const after = p.sections.findIndex((s) => AFTER_LINES.has(s.key));
  const linesAt = after < 0 ? sections.length : after;

  return (
    <form
      ref={form}
      className={`fields${asList ? " readonly" : ""}`}
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        // A form drawn in a portal inside this one (a record made from a picker, a line's sheet)
        // reaches here through React: only this form's own submit saves this record.
        if (e.target !== e.currentTarget) return;
        if (p.dirty || creating) p.onSubmit();
      }}
    >
      <FieldFormProvider value={inputs}>{sections.slice(0, linesAt)}</FieldFormProvider>
      <LinesSlot
        model={model}
        fields={fields}
        row={row}
        creating={creating}
        canEdit={canEdit}
        busy={busy}
        save={p.save}
        lines={p.lines}
        copyOf={p.copyOf}
      />
      <FieldFormProvider value={inputs}>
        {sections.slice(linesAt)}
        {/* An app's sections see the record being edited too (useFieldForm: peek and fill). */}
        <SectionSlot
          model={model}
          fields={fields}
          row={row}
          creating={creating}
          canEdit={canEdit}
          busy={busy}
        />
      </FieldFormProvider>
      {row && model.can_history && (
        <RecordHistory key={model.name + ":" + row.id} model={model} row={row} />
      )}
      {p.withheld.length > 0 && (
        <p
          className="hint withheld"
          title={p.withheld.map((w) => fieldTitleByName(w.split(".")[1] ?? w, fields)).join(", ")}
        >
          <Icon name="shield" size={13} /> {t("Some private fields are hidden from you")}
        </p>
      )}
      {p.editable ? (
        <footer className={`formbar${!p.dirty && !creating ? " clean" : ""}`}>
          <Button type="submit" variant="primary" loading={busy} disabled={!p.dirty && !creating}>
            {creating ? t("Create") : t("Save")}
          </Button>
          <Button onClick={p.onDiscard} disabled={!p.dirty && !creating}>
            {t("Discard")}
          </Button>
          <span className="grow" />
          <span className="hint kbd-hint">
            {rich(
              "<kbd>{key}</kbd> save <kbd>Esc</kbd> close",
              { key: shortcut("S") },
              { kbd: (c) => <Kbd>{c}</Kbd> },
            )}
          </span>
        </footer>
      ) : (
        !creating &&
        !p.locked && (
          <p className="hint rec-readonly">
            <Icon name="lock" size={13} /> {t("Read only for you")}
          </p>
        )
      )}
    </form>
  );
}

/** A governed field on the form: its value as a badge, and the moves the person may make. */
function GovernedValue(p: {
  model: ModelMeta;
  field: FieldMeta;
  row: Row | null;
  title: string;
  id: string;
  busy: boolean;
  onMove: (to: string) => void;
}) {
  const { model, field: f, row } = p;
  const current = row ? String(row[f.name] ?? "") : initialOption(f);
  return (
    <div className="governed" id={p.id}>
      {current ? <Badge field={f} value={current} /> : <span className="dim">—</span>}
      {row ? (
        <Menu
          ariaLabel={t("Move {field}", { field: fieldTitle(f) })}
          triggerClassName="btn small"
          trigger={<>{t("Move to…")}</>}
          items={(f.options ?? [])
            .filter((o) => o !== current)
            .map((o) => {
              const mv = canMove(model, f, current, o, p.title, row ?? undefined);
              return {
                label: optionLabel(o, f),
                disabled: p.busy || !mv.allowed,
                description:
                  mv.reason ||
                  (mv.needsApproval
                    ? t("An AI agent needs a person's approval for this")
                    : undefined),
                onSelect: () => p.onMove(o),
              };
            })}
        />
      ) : (
        <span className="hint">
          {t(
            "Starts as {state}. Once the record is created, the buttons under its title move it on.",
            {
              state: optionLabel(initialOption(f), f),
            },
          )}
        </span>
      )}
    </div>
  );
}
