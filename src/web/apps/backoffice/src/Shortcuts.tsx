// The Keyboard shortcuts dialog (U114): from the account menu, the palette and the ? key. The ? key
// is a single character, so it can be turned off (WCAG 2.1.4, docs/spec/ux.md 4.6).
import { useEffect, useState, useSyncExternalStore } from "react";
import { Dialog, msgx, Switch, t, Table, tx } from "@obop/ui";
import { keyLabel, SHORTCUTS } from "./shortcuts.ts";
import { Kbd } from "./ui.tsx";

const KEYS = msgx("key", "Keys");

/** Set when the person turned the ? key off. */
const OFF = "obop-shortcut-help-off";

const questionMarkOn = (): boolean => {
  try {
    return localStorage.getItem(OFF) !== "1";
  } catch {
    return true;
  }
};

let shown = false;
const listeners = new Set<() => void>();
const show = (open: boolean) => {
  shown = open;
  for (const heard of listeners) heard();
};
const subscribe = (f: () => void) => {
  listeners.add(f);
  return () => void listeners.delete(f);
};

export const openShortcuts = (): void => show(true);

/** A place that takes characters: a ? typed there is the person's text. */
const typing = (el: EventTarget | null): boolean =>
  el instanceof HTMLElement &&
  (el.isContentEditable || !!el.closest("input, textarea, select, [contenteditable]"));

/** The dialog and its ? key, for the signed-in app. */
export function ShortcutsHost() {
  const open = useSyncExternalStore(subscribe, () => shown);
  useEffect(() => {
    const on = (e: KeyboardEvent) => {
      if (e.key !== "?" || e.ctrlKey || e.metaKey || e.altKey || e.isComposing) return;
      if (e.defaultPrevented || !questionMarkOn() || typing(e.target)) return;
      // A dialog or a menu that is open keeps the keys.
      if (document.querySelector(".overlay")) return;
      e.preventDefault();
      show(true);
    };
    addEventListener("keydown", on);
    return () => {
      removeEventListener("keydown", on);
      show(false);
    };
  }, []);
  return open ? <ShortcutsDialog onClose={() => show(false)} /> : null;
}

function ShortcutsDialog({ onClose }: { onClose: () => void }) {
  const [on, setOn] = useState(questionMarkOn);
  return (
    <Dialog title={t("Keyboard shortcuts")} size="lg" onClose={onClose}>
      <div className="stack">
        {/* Stacked on a phone: three columns there leave the sentence a few words wide. */}
        <Table stack className="shortcuts-table">
          <thead>
            <tr>
              <th scope="col">{t("Where")}</th>
              <th scope="col">{tx("key", KEYS)}</th>
              <th scope="col">{t("Does")}</th>
            </tr>
          </thead>
          <tbody>
            {SHORTCUTS.map((s, i) => (
              <tr key={i}>
                <th scope="row">{t(s.where)}</th>
                <td>
                  <span className="keys">
                    {s.keys.map((k) => (
                      <Kbd key={k}>{keyLabel(k)}</Kbd>
                    ))}
                  </span>
                </td>
                <td className="cell-wide">{t(s.does)}</td>
              </tr>
            ))}
          </tbody>
        </Table>
        <Switch
          label={t("Open this list with the ? key")}
          checked={on}
          onChange={(e) => {
            setOn(e.target.checked);
            try {
              if (e.target.checked) localStorage.removeItem(OFF);
              else localStorage.setItem(OFF, "1");
            } catch {
              // Without storage the choice lasts as long as the dialog.
            }
          }}
        />
      </div>
    </Dialog>
  );
}
