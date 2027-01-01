import { useEffect, useRef, type RefObject } from "react";

/** Close a popover on outside click or Escape. */
export function useDismiss(ref: RefObject<HTMLElement | null>, open: boolean, close: () => void) {
  useEffect(() => {
    if (!open) return;
    const down = (e: MouseEvent) => {
      // composedPath is taken at dispatch, so an item that unmounts itself on click still counts as inside
      if (ref.current && !e.composedPath().includes(ref.current)) close();
    };
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        close();
      }
    };
    // On the way down, not up: a dialog stops a press inside it from going up to the page (it would
    // close the dialog), and a menu or popover inside the dialog then never heard of it and stayed open.
    addEventListener("mousedown", down, true);
    addEventListener("keydown", key, true);
    return () => {
      removeEventListener("mousedown", down, true);
      removeEventListener("keydown", key, true);
    };
  }, [ref, open, close]);
}

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), details > summary:first-of-type, [contenteditable]:not([contenteditable="false"]), [tabindex]:not([tabindex="-1"])';

/** The elements of the active focus traps. */
const traps = new Set<HTMLElement>();

/**
 * The modal on top, which alone holds the keyboard: the one drawn last on the page. A dialog is
 * drawn (in `body`) after the side sheet or the dialog it lies over, and the form a picker opens in
 * a dialog lies inside that dialog.
 */
function topModal(): HTMLElement | undefined {
  let top: HTMLElement | undefined;
  for (const el of traps)
    if (
      el.isConnected &&
      (!top || top.compareDocumentPosition(el) & el.DOCUMENT_POSITION_FOLLOWING)
    )
      top = el;
  return top;
}

/**
 * Whether `el` can take focus: enabled, not inert and drawn. Read from styles and attributes, not
 * from the layout, so that it holds in jsdom too.
 */
function canFocus(el: Element) {
  const view = el.ownerDocument.defaultView!;
  if (el.matches(":disabled") || el.closest("[inert]")) return false;
  if (view.getComputedStyle(el).visibility === "hidden") return false;
  for (let e: Element | null = el; e; e = e.parentElement) {
    if (view.getComputedStyle(e).display === "none") return false;
    // Of a closed <details> only the summary is drawn.
    if (e.tagName !== "SUMMARY" && e.parentElement?.matches("details:not([open])")) return false;
  }
  return true;
}

const isRadio = (el: Element | null): el is HTMLInputElement =>
  !!el?.matches('input[type="radio"]');
const sameGroup = (radio: HTMLInputElement, other: Element | null) =>
  isRadio(other) && !!radio.name && other.name === radio.name && other.form === radio.form;

/**
 * What Tab may stop on inside `root` when focus is on `from`, in document order. Whether one is
 * drawn is left to `canFocus`, which reads styles: it is asked only as far as the first that passes.
 */
function tabStops(root: HTMLElement, from: Element | null) {
  // Tab closes a menu (`Menu`), so from one of its entries the others are not ahead.
  const menu = from?.closest('[role="menu"]');
  const all = [...root.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
    (el) => !(Number(el.getAttribute("tabindex")) < 0) && !menu?.contains(el),
  );
  // The radios of a group are one stop, the chosen one, and Tab from inside the group leaves it.
  return all.filter((el) => {
    if (!isRadio(el)) return true;
    if (el !== from && sameGroup(el, from)) return false;
    return (
      el.checked ||
      !all.some(
        (o) => sameGroup(el, o) && (o as HTMLInputElement).checked && !o.matches(":disabled"),
      )
    );
  });
}

/**
 * Where the person last was in a modal: the element, and what Tab stopped on before it, nearest
 * first. Kept as those controls, not as a number: a whole row can go with its button.
 */
interface Place {
  el: Element;
  before: HTMLElement[];
}

/**
 * Keep keyboard focus inside `ref` while `active` and no other trap lies over it, focus the element
 * marked `data-autofocus` (else the first control) on open and hand focus back to whatever had it
 * before on close.
 */
export function useFocusTrap(ref: RefObject<HTMLElement | null>, active: boolean) {
  const returnTo = useRef<Element | null>(null);
  // The opener is read while the dialog renders: by the time the effect runs, a field of the dialog
  // with `autoFocus` has already taken focus, and that field is not what focus goes back to (R16).
  const opener = useRef<Element | null>(null);
  const wasActive = useRef(false);
  if (active && !wasActive.current && typeof document !== "undefined")
    opener.current = document.activeElement;
  wasActive.current = active;
  useEffect(() => {
    if (!active) return;
    const root = ref.current;
    if (!root) return;
    traps.add(root);
    // Where the person last was. That control may go with the focus on it (a field's clear button, a
    // removed row) or turn disabled, and not every browser then starts Tab at its place.
    let last: Place | null = null;
    const remember = (el: Element | null | undefined) => {
      if (!el || el === root || topModal() !== root || !root.contains(el)) return;
      const before = tabStops(root, el).filter(
        (s) => el.compareDocumentPosition(s) & root.DOCUMENT_POSITION_PRECEDING,
      );
      last = { el, before: before.reverse() };
    };
    // Where the mouse last went down. In the modal, what takes no focus (plain text, and in Safari
    // also a button) leaves focus on what lies round it, and Tab goes on from the spot pressed.
    let pressed: Element | null = null;
    const enter = (e: FocusEvent) => {
      const el = e.target as Element;
      // Focus gone elsewhere since the press: the spot no longer says where the person is. The modal
      // itself is not elsewhere: focus comes back to it from a dialog over it, and what was pressed
      // there, gone by now, says that the person's place has to be found again.
      if (pressed && el !== root && !el.contains(pressed)) pressed = null;
      remember(el);
    };
    root.addEventListener("focusin", enter);
    // A side sheet can switch on under an open dialog (the window made narrow): the dialog keeps
    // the focus.
    const covered = !root.contains(topModal()!);
    const now = document.activeElement;
    const inside = !!now && root.contains(now);
    returnTo.current = covered ? null : inside ? opener.current : now;
    // A field that took focus itself keeps it.
    if (inside) remember(now);
    else if (!covered) {
      root.querySelector<HTMLElement>("[data-autofocus]")?.focus();
      // That one may be missing or disabled: then the first control, else the modal itself.
      if (!root.contains(document.activeElement))
        (tabStops(root, null).find(canFocus) ?? root).focus();
    }
    const press = (e: MouseEvent) => {
      pressed = e.target as Element;
      remember(pressed.closest?.(FOCUSABLE));
    };
    const key = (e: KeyboardEvent) => {
      if (topModal() !== root) return;
      const doc = root.ownerDocument;
      const at = doc.activeElement as HTMLElement | null;
      // Another key may take its control away: its place as it is now.
      if (e.key !== "Tab") return remember(at);
      const stops = tabStops(root, at);
      const back = e.shiftKey;
      const way = back ? root.DOCUMENT_POSITION_PRECEDING : root.DOCUMENT_POSITION_FOLLOWING;
      const inside = at && root.contains(at) ? at : null;
      const spot =
        pressed !== root && root.contains(pressed) && (!inside || inside.contains(pressed))
          ? pressed
          : null;
      const on = inside && stops.includes(inside) ? inside : null;
      // They are on no control, and the one they were on is gone, turned off or hidden.
      const lost = !on && !!last && (!root.contains(last.el) || !canFocus(last.el));
      // With what the person was on gone, focus on the modal itself does not say where to go on.
      const gone = lost || (!!pressed && !pressed.isConnected);
      pressed = null;
      const from = on ?? spot ?? (inside === root && gone ? null : inside);
      const order = back ? [...stops].reverse() : stops;
      // Only a few browsers know where a control that has gone was, so it is not left to them. One
      // still there says it. Of one that is not: Tab goes on from the control before it, not to what
      // followed it, so that what is now drawn in its place (the files of a folder just opened) is
      // not passed by, and Shift+Tab goes to that control.
      const alive = (el: HTMLElement) => stops.includes(el) && canFocus(el);
      const here = last && root.contains(last.el) ? last.el : null;
      const start = from ?? here ?? (back ? null : last?.before.find(alive));
      const next = start
        ? order.find((el) => start.compareDocumentPosition(el) & way && canFocus(el))
        : back
          ? last?.before.find(alive)
          : undefined;
      // From one stop to the next the browser moves by itself (the radios of a group, the parts of a
      // date). In every other case focus is moved here: from the last stop, and from what is no stop
      // (the modal itself, a toast, the page behind), from where a browser could lead out of the
      // modal. A move made here asks for the focus ring: after a click Safari draws none.
      if (next && stops.includes(at!)) {
        // Should the browser's move take focus out of the modal (Safari passes links by and, as it
        // comes, buttons), it comes back in.
        doc.defaultView!.setTimeout(() => {
          if (!e.defaultPrevented && topModal() === root && !root.contains(doc.activeElement))
            next.focus({ focusVisible: true });
        });
        return;
      }
      e.preventDefault();
      // Past an end it goes round. From a place that is lost it does not: with nothing that way it
      // starts at the first control, never at the last, which may well be Delete.
      (next ?? (from && !lost ? order : stops).find(canFocus) ?? root).focus({
        focusVisible: true,
      });
    };
    // On the window, not on the modal: focus can be outside it (a button that turns disabled leaves
    // it on the body), where the modal hears no key.
    addEventListener("keydown", key, true);
    addEventListener("mousedown", press, true);
    return () => {
      removeEventListener("keydown", key, true);
      removeEventListener("mousedown", press, true);
      root.removeEventListener("focusin", enter);
      traps.delete(root);
      giveFocusBack(returnTo.current as HTMLElement | null);
    };
  }, [ref, active]);
}

/**
 * Focus goes back to what opened a dialog. The opener may be disabled while the dialog's work runs,
 * or drawn again as a new element (R16): then it is tried again once the page has drawn, and an
 * element of the same kind with the same name stands in for one that is gone.
 */
export function giveFocusBack(opener: HTMLElement | null) {
  if (!opener) return;
  // The opener's own page. The tries again read its document, never the global `document`: a test
  // environment that is torn down deletes the global, and a try still due then threw "document is
  // not defined". They are set on its window: a frame that is removed closes that window and clears
  // them. (Under Vitest's jsdom the window is Node's global, so a teardown does not clear them; they
  // run against the closed document without an error.)
  const doc = opener.ownerDocument;
  const view = doc.defaultView;
  const name = (e: Element) => e.getAttribute("aria-label") ?? e.textContent?.trim() ?? "";
  const tag = opener.tagName;
  const label = name(opener);
  const back = () => {
    // Never to something behind a modal that is open.
    const top = topModal();
    const el = (
      opener.isConnected
        ? [opener]
        : [...doc.querySelectorAll<HTMLElement>(tag)].filter(
            (e) => name(e) === label && !e.closest("[hidden], [inert]"),
          )
    ).find((e) => !top || top.contains(e));
    el?.focus?.({ preventScroll: true });
    return !!el && doc.activeElement === el;
  };
  if (back() || !view) return;
  // Only when nothing else took the focus meanwhile (another dialog, a field the work opened).
  const later = () => {
    const a = doc.activeElement;
    if (!a || a === doc.body) back();
  };
  view.requestAnimationFrame(later);
  view.setTimeout(later, 300);
}

/** Arrow-key roving between the enabled buttons of a group (tabs, radio groups, menus). */
export function rovingKeys(
  e: React.KeyboardEvent<HTMLElement>,
  selector: string,
  orientation: "horizontal" | "vertical" = "horizontal",
  /** Selection follows focus (tabs, radios); menus only move focus. */
  activate = true,
) {
  const next = orientation === "horizontal" ? "ArrowRight" : "ArrowDown";
  const prev = orientation === "horizontal" ? "ArrowLeft" : "ArrowUp";
  if (![next, prev, "Home", "End"].includes(e.key)) return false;
  const items = [...e.currentTarget.querySelectorAll<HTMLElement>(selector)].filter(
    (i) => !i.hasAttribute("disabled"),
  );
  if (!items.length) return false;
  const at = items.indexOf(document.activeElement as HTMLElement);
  const rtl = getComputedStyle(e.currentTarget).direction === "rtl" && orientation === "horizontal";
  const step = e.key === next ? (rtl ? -1 : 1) : e.key === prev ? (rtl ? 1 : -1) : 0;
  const to =
    e.key === "Home"
      ? 0
      : e.key === "End"
        ? items.length - 1
        : (Math.max(at, 0) + step + items.length) % items.length;
  e.preventDefault();
  items[to]!.focus();
  if (activate) items[to]!.click();
  return true;
}
