import { t, useWorded, type Wording } from "@obop/ui";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { FieldMeta, Row } from "../api.ts";
import { useData } from "../data.tsx";
import { fromEdit, sameAsStored, toEdit, type Edit } from "../edit.ts";
import { FieldInput } from "../fields.tsx";
import { FollowsValue } from "../inputs/common.ts";
import { focusQuietly } from "../inputs/form.ts";

/** Drawn as a select or a switch, a currency code too (`FieldInput`). */
const isSwitched = (f: FieldMeta) =>
  f.kind === "select" || f.kind === "bool" || (f.kind === "text" && f.name === "currency");
/** Chosen, not typed. */
const isChoice = (f: FieldMeta) => isSwitched(f) || f.kind === "ref";

/** Whether all the text of the box that has the focus in `el` is selected (an empty one: always). */
function allSelected(el: HTMLElement | null): boolean {
  const box = document.activeElement;
  if (!el?.contains(box)) return false;
  if (!(box instanceof HTMLInputElement || box instanceof HTMLTextAreaElement)) return false;
  // A number box does not tell where its selection is, only what is selected.
  if (box.selectionStart === null) return String(window.getSelection()) === box.value;
  return box.selectionStart === 0 && box.selectionEnd === box.value.length;
}

/**
 * A cell turned into an input: Enter saves, Escape cancels, a select or switch saves when changed.
 * Tab and Shift+Tab save and move to the next or previous editable cell of the row (`advance`), as
 * in a spreadsheet, also when pressed while the cell is being saved. Leaving the cell (a click
 * elsewhere) saves what was changed too (#87); only Escape cancels. A value the server refuses keeps
 * the cell open with the reason. The form of a new record, opened from the cell's picker, does not
 * leave the cell: the record made there is saved in it, and closing the form without one leaves the
 * cell as it was. A cell the person has not changed shows the value of its row, also when that changes
 * while the cell is open (its own earlier save lands, someone else's change), and never writes an
 * older one over it. Text that was put back as it was counts as not changed when the cell is saved or
 * left, not before: typing may pass through the old text. A choice made while an earlier one is saved
 * is saved after it.
 */
export function InlineEdit(props: {
  field: FieldMeta;
  row: Row;
  /** The currency of the field's amount (`currencyOf`): the record's, or its journal's or company's. */
  currency: string | undefined;
  /** The words of what went wrong, null when saved, "unsaved" when nothing was written. */
  update: (id: string, patch: Record<string, unknown>) => Promise<Wording | null | "unsaved">;
  done: () => void;
  /** Saved: go on to the next (1) or previous (-1) editable cell of the row. */
  advance?: (dir: 1 | -1) => void;
  optionState?: (option: string) => { disabled: boolean; title?: string };
}) {
  const { field: f, row, currency } = props;
  const stored = toEdit(f, row[f.name], currency);
  // What the person made of it, and the value they started from; null while they changed nothing.
  const [typed, setTyped] = useState<{ value: Edit; from: Edit } | null>(null);
  const value = typed ? typed.value : stored;
  // Text that is again as the person found it: no change, though the row may hold a newer one by now.
  const putBack = !!typed && !isChoice(f) && typed.value === typed.from;
  const [error, setError] = useWorded();
  const [busy, setBusy] = useState(false);
  const d = useData();
  // Set once the cell is done (saved, moved on): a blur that follows must not end the next cell.
  const finished = useRef(false);
  // A cell that is gone while its save runs is done too: its late answer must not end the next one.
  // The list itself ends the editing of a cell it does not draw any more.
  useEffect(() => {
    finished.current = false;
    return () => {
      finished.current = true;
    };
  }, []);
  // A key can come before `busy` is drawn; the ref already knows.
  const saving = useRef(false);
  // A choice made during the save, to be saved next.
  const later = useRef<Edit | null>(null);
  // Where to go once saved (`advance`), 0 for nowhere: the last Tab counts, before or during the save.
  const move = useRef<0 | 1 | -1>(0);
  // What was typed when the form of a new record opened over the cell, while that form is open.
  const before = useRef<{ typed: typeof typed } | null>(null);
  // That form has just closed without a record: true until the press that closed it is over.
  const back = useRef(false);
  // A new value of the row takes the place of the one in the box, and the selection with it: where
  // all of the old one was selected, all of the new one is, so that typing still replaces it.
  const root = useRef<HTMLDivElement>(null);
  const drawn = useRef(stored);
  const whole = !typed && stored !== drawn.current && allSelected(root.current);
  useLayoutEffect(() => {
    drawn.current = stored;
    if (whole) (document.activeElement as HTMLInputElement).select();
    // Only for a new value: `whole` is read while the old one is still in the box.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [stored]);

  /** Save `v`, where the server holds `held`, and go on in the direction `dir`. */
  async function commit(v: Edit, dir: 0 | 1 | -1 = 0, held: unknown = row[f.name]) {
    if (dir || !saving.current) move.current = dir;
    if (saving.current) return;
    // An unset switch shown as No is a change when saved: it writes an explicit false (#98).
    const same = putBack || sameAsStored(f, held, v, currency);
    const r = fromEdit(f, v, currency, same);
    if ("error" in r) return setError(() => r.error);
    const finish = () => {
      if (finished.current) return;
      finished.current = true;
      if (move.current && props.advance) props.advance(move.current);
      else props.done();
    };
    if (same) return finish();
    saving.current = true;
    setBusy(true);
    const err = await props.update(row.id, { [f.name]: r.value });
    saving.current = false;
    setBusy(false);
    // A changed cell answers, as the record panel does (U112).
    if (!err) d.notify(t("Saved"));
    const next = later.current;
    later.current = null;
    if (next !== null) return commit(next, move.current, err ? held : r.value);
    // "unsaved": nothing was written, and the cell closes without saying "Saved".
    if (err && err !== "unsaved") setError(err);
    else finish();
  }

  return (
    <div
      ref={root}
      className="inline-edit"
      onClick={(e) => e.stopPropagation()}
      // A middle click here, or in the form of a new record, is not one on the row.
      onAuxClick={(e) => e.stopPropagation()}
      onBlur={(e) => {
        if (finished.current) return;
        // The focus moving inside the form of a new record reaches the cell through React only.
        if (!e.currentTarget.contains(e.target as Node)) return;
        const next = e.relatedTarget as Node | null;
        if (e.currentTarget.contains(next)) return;
        if (saving.current) {
          // The person went elsewhere on the page (not to another window): no Tab moves them now.
          if (document.activeElement !== e.target) move.current = 0;
          return;
        }
        // That form, opened from the picker of this cell, keeps it. No other dialog does.
        if (next instanceof Element && next.closest(".rp-stack")) {
          before.current ??= { typed };
          return;
        }
        // A press beside that form closes it, gives the cell the focus back and then takes it again:
        // the press was for the form only.
        if (back.current && !next) {
          const input = e.target;
          setTimeout(() => focusQuietly(input));
          return;
        }
        // Only what was typed is saved on the way out: a look at an unset switch writes nothing.
        if (!typed) props.done();
        else void commit(value);
      }}
      onFocus={(e) => {
        if (before.current === null || !e.currentTarget.contains(e.target as Node)) return;
        // "Add a line" draws that form again, and the focus passes here on its way back into it.
        if (document.querySelector(".rp-stack")) return;
        // Back from that form: the record made there is saved.
        const changed = typed?.value !== before.current.typed?.value;
        before.current = null;
        if (changed) return void commit(value);
        back.current = true;
        setTimeout(() => (back.current = false));
      }}
    >
      <FollowsValue.Provider value={true}>
        <FieldInput
          field={f}
          value={value}
          autoFocus
          compact
          currency={currency}
          optionState={props.optionState}
          invalid={!!error}
          // These would lose the focus if read only, and a Tab with it; `onChange` holds them instead.
          readOnly={busy && !isSwitched(f) && f.kind !== "longtext"}
          unchanged={stored === value}
          describedBy={error ? `ie-${row.id}-${f.name}` : undefined}
          onChange={(v) => {
            if (saving.current) {
              // Not the next step of a workflow: what is offered depends on where this one ends.
              if (!isSwitched(f) || props.optionState) return;
              later.current = v;
            }
            setError(null);
            // Text is compared with what the person started from, a choice is meant as it is made.
            if (!isChoice(f)) setTyped({ value: v, from: typed ? typed.from : stored });
            else setTyped(v === stored && !saving.current ? null : { value: v, from: stored });
            if (f.kind === "select" || f.kind === "bool") void commit(v);
          }}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.stopPropagation();
              later.current = null;
              finished.current = true;
              props.done();
            } else if (e.key === "Tab" && props.advance) {
              e.preventDefault();
              e.stopPropagation();
              void commit(value, e.shiftKey ? -1 : 1);
            } else if (
              e.key === "Enter" &&
              !(e.target instanceof HTMLTextAreaElement && e.shiftKey)
            ) {
              e.preventDefault();
              e.stopPropagation();
              void commit(value);
            }
          }}
        />
      </FollowsValue.Provider>
      {error && (
        <span id={`ie-${row.id}-${f.name}`} role="alert" className="ie-error">
          {error}
        </span>
      )}
    </div>
  );
}
