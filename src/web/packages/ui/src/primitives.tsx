import {
  cloneElement,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ButtonHTMLAttributes,
  type CSSProperties,
  type HTMLAttributes,
  type InputHTMLAttributes,
  type ReactElement,
  type ReactNode,
  type Ref,
  type SelectHTMLAttributes,
  type TextareaHTMLAttributes,
} from "react";
import { createPortal } from "react-dom";
import { CodeDigits } from "./digits.tsx";
import { rovingKeys, useDismiss, useFocusTrap } from "./hooks.ts";
import { Icon } from "./icons.tsx";
import type { IconName } from "./icon-data.ts";
import { t } from "./i18n/store.ts";

const cx = (...parts: (string | false | null | undefined)[]) => parts.filter(Boolean).join(" ");

/* ================= Buttons ================= */

export type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "md" | "lg";
  /** Shows a spinner, keeps the label and blocks clicks. */
  loading?: boolean;
  icon?: IconName;
  iconEnd?: IconName;
};

export function Button({
  variant = "secondary",
  size = "md",
  loading,
  icon,
  iconEnd,
  className,
  children,
  disabled,
  type = "button",
  ...rest
}: ButtonProps) {
  return (
    <button
      type={type}
      className={cx(
        "btn",
        variant !== "secondary" && variant,
        size !== "md" && (size === "sm" ? "small" : "large"),
        loading && "is-loading",
        className,
      )}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
      {...rest}
    >
      {loading ? (
        <Spinner size={14} />
      ) : (
        icon && <Icon name={icon} size={size === "lg" ? 18 : 16} />
      )}
      {children}
      {iconEnd && <Icon name={iconEnd} size={size === "lg" ? 18 : 16} />}
    </button>
  );
}

export type IconButtonProps = Omit<ButtonHTMLAttributes<HTMLButtonElement>, "aria-label"> & {
  icon: IconName;
  /** Required: an icon alone has no name. Also shown as the tooltip. */
  label: string;
  size?: "sm" | "md";
  iconSize?: number;
  tooltip?: boolean;
};

export function IconButton({
  icon,
  label,
  size = "md",
  iconSize,
  tooltip = true,
  className,
  type = "button",
  ...rest
}: IconButtonProps) {
  const btn = (
    <button
      type={type}
      className={cx("icon-btn", size === "sm" && "small", className)}
      aria-label={label}
      {...rest}
    >
      <Icon name={icon} size={iconSize ?? (size === "sm" ? 16 : 18)} />
    </button>
  );
  return tooltip && !rest.disabled ? <Tooltip label={label}>{btn}</Tooltip> : btn;
}

/* ================= Form controls ================= */

type FieldProps = {
  label?: ReactNode;
  hint?: ReactNode;
  error?: ReactNode;
  required?: boolean;
  /**
   * Shows the label inside the control, in front of the value ("Language | English"), so a value
   * is never read without the name of what it is the value of. The label element stays (visually
   * hidden) and is still the control's accessible name; the copy inside the control is aria-hidden,
   * so a screen reader does not say it twice. Default: on for a select and for the date, time and
   * number inputs, whose value alone is ambiguous; off for a text input or textarea, whose typed
   * text is its own label. `false` keeps the label above the control only.
   */
  prefixLabel?: boolean;
};

/** Input types whose bare value does not say what it is (a date, a time, an amount). */
const PREFIXED_INPUT_TYPES = new Set(["date", "datetime-local", "month", "week", "time", "number"]);

/** The label as text for the prefix, or null when it is not a plain string or number (an element
 *  such as a label with an icon stays above the control). */
function prefixText(label: ReactNode, wanted: boolean): string | null {
  if (!wanted) return null;
  if (typeof label === "string") return label.trim() || null;
  if (typeof label === "number") return String(label);
  return null;
}

function useFieldIds(id: string | undefined, hint: ReactNode, error: ReactNode) {
  const auto = useId();
  const base = id ?? auto;
  const describedBy = [hint ? `${base}-hint` : "", error ? `${base}-err` : ""]
    .filter(Boolean)
    .join(" ");
  return { base, describedBy: describedBy || undefined };
}

function FieldShell({
  base,
  label,
  hint,
  error,
  required,
  className,
  inline,
  children,
}: FieldProps & { base: string; className?: string; inline?: boolean; children: ReactNode }) {
  return (
    <div className={cx("field", !!error && "has-error", className)}>
      {label && (
        <label className={cx("flabel", inline && "sr-only")} htmlFor={base}>
          {label}
          {required && (
            <span className="req" aria-hidden="true">
              *
            </span>
          )}
        </label>
      )}
      {children}
      {hint && (
        <p className="hint" id={`${base}-hint`}>
          {hint}
        </p>
      )}
      {error && (
        <p className="error" id={`${base}-err`}>
          <Icon name="warning" size={14} /> {error}
        </p>
      )}
    </div>
  );
}

/** Recovery codes use a free-form field. Only authenticator codes have six digits. */
export function FactorInput({
  label,
  recovery,
  autoFocus,
  hint,
  error,
  onEdit,
}: {
  label: string;
  recovery?: boolean;
  autoFocus?: boolean;
  hint?: string;
  error?: string;
  onEdit?: () => void;
}) {
  const { base, describedBy } = useFieldIds(undefined, hint, error);
  const message = error && <span role="alert">{error}</span>;
  if (recovery) {
    return (
      <Input
        label={label}
        name="code"
        autoComplete="off"
        autoCapitalize="characters"
        spellCheck={false}
        required
        autoFocus={autoFocus}
        error={message}
        onChange={onEdit}
      />
    );
  }
  return (
    <FieldShell base={base} label={label} hint={hint} required error={message}>
      <CodeDigits
        id={base}
        describedBy={describedBy}
        invalid={!!error}
        autoFocus={autoFocus}
        onEdit={onEdit}
      />
    </FieldShell>
  );
}

export type InputProps = InputHTMLAttributes<HTMLInputElement> &
  FieldProps & { ref?: Ref<HTMLInputElement> };

export function Input({
  label,
  hint,
  error,
  id,
  required,
  className,
  prefixLabel,
  ...rest
}: InputProps) {
  const { base, describedBy } = useFieldIds(id, hint, error);
  const prefix = prefixText(label, prefixLabel ?? PREFIXED_INPUT_TYPES.has(rest.type ?? "text"));
  const control = (
    <input
      id={base}
      required={required}
      aria-invalid={error ? true : undefined}
      aria-describedby={describedBy}
      {...rest}
    />
  );
  return (
    <FieldShell {...{ base, label, hint, error, required, className }} inline={prefix !== null}>
      {prefix === null ? (
        control
      ) : (
        <span className="control-wrap has-prefix">
          <FieldPrefix text={prefix} required={required} />
          {control}
        </span>
      )}
    </FieldShell>
  );
}

/** The label inside the control. aria-hidden: the label element is the accessible name. */
function FieldPrefix({
  text,
  required,
  title,
}: {
  text: string;
  required?: boolean;
  title?: string;
}) {
  return (
    <span className="field-prefix" aria-hidden="true" title={title ?? text}>
      <span className="field-prefix-text">{text}</span>
      {required && <span className="req">*</span>}
    </span>
  );
}

/**
 * The same box for a control that is not drawn by `Input` or `Select` (a bare `<select>` or
 * `<input>` of a filter, a record form, a table toolbar). The control inside keeps its own
 * accessible name (a `<label>`, `aria-label` or `aria-labelledby`): the prefix is aria-hidden and
 * only shows it. Give the control no border of its own; the box has it.
 */
export function PrefixBox({
  text,
  required,
  title,
  className,
  children,
}: {
  text: string;
  required?: boolean;
  /** A tooltip for the prefix (default: the text, which also shows a label that was truncated). */
  title?: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <span className={cx("control-wrap has-prefix", className)}>
      <FieldPrefix text={text} required={required} title={title} />
      {children}
    </span>
  );
}

export type SelectProps = SelectHTMLAttributes<HTMLSelectElement> & FieldProps;

export function Select({
  label,
  hint,
  error,
  id,
  required,
  className,
  prefixLabel,
  children,
  ...rest
}: SelectProps) {
  const { base, describedBy } = useFieldIds(id, hint, error);
  const prefix = prefixText(label, prefixLabel ?? true);
  return (
    <FieldShell {...{ base, label, hint, error, required, className }} inline={prefix !== null}>
      <span className={cx("select-wrap", prefix !== null && "has-prefix")}>
        {prefix !== null && <FieldPrefix text={prefix} required={required} />}
        <select
          id={base}
          required={required}
          aria-invalid={error ? true : undefined}
          aria-describedby={describedBy}
          {...rest}
        >
          {children}
        </select>
        <Icon name="chevron-down" size={16} className="select-caret" />
      </span>
    </FieldShell>
  );
}

export type TextareaProps = TextareaHTMLAttributes<HTMLTextAreaElement> &
  FieldProps & { ref?: Ref<HTMLTextAreaElement> };

export function Textarea({ label, hint, error, id, required, className, ...rest }: TextareaProps) {
  const { base, describedBy } = useFieldIds(id, hint, error);
  return (
    <FieldShell {...{ base, label, hint, error, required, className }}>
      <textarea
        id={base}
        required={required}
        aria-invalid={error ? true : undefined}
        aria-describedby={describedBy}
        {...rest}
      />
    </FieldShell>
  );
}

export type CheckboxProps = Omit<InputHTMLAttributes<HTMLInputElement>, "type"> & {
  label: ReactNode;
  indeterminate?: boolean;
  hint?: ReactNode;
};

export function Checkbox({ label, indeterminate, hint, className, ...rest }: CheckboxProps) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = !!indeterminate;
  }, [indeterminate]);
  return (
    <label className={cx("check-row", className)}>
      <input ref={ref} type="checkbox" className="checkbox" {...rest} />
      <span>
        {label}
        {hint && <span className="hint block">{hint}</span>}
      </span>
    </label>
  );
}

export type SwitchProps = Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "role"> & {
  label: ReactNode;
};

export function Switch({ label, className, ...rest }: SwitchProps) {
  return (
    <label className={cx("switch", className)}>
      <input type="checkbox" role="switch" {...rest} />
      <span className="track" aria-hidden="true" />
      <span>{label}</span>
    </label>
  );
}

/* ================= Status and labels ================= */

export type Tone = "neutral" | "accent" | "success" | "warning" | "danger" | "info";
const TONE_CLASS: Record<Tone, string> = {
  neutral: "t-neutral",
  accent: "t-accent",
  success: "t-ok",
  warning: "t-warn",
  danger: "t-bad",
  info: "t-info",
};

export function Badge({
  tone = "neutral",
  dot = true,
  className,
  children,
  ...rest
}: HTMLAttributes<HTMLSpanElement> & { tone?: Tone | `t-${string}`; dot?: boolean }) {
  const t = tone.startsWith("t-") ? tone : TONE_CLASS[tone as Tone];
  return (
    <span className={cx("badge", t, className)} {...rest}>
      {dot && <i className="badge-dot" aria-hidden="true" />}
      {children}
    </span>
  );
}

export function Chip({
  children,
  onRemove,
  removeLabel,
  tone,
  className,
  ...rest
}: HTMLAttributes<HTMLSpanElement> & {
  onRemove?: () => void;
  removeLabel?: string;
  tone?: "accent" | "neutral";
}) {
  return (
    <span className={cx("chip", tone === "accent" && "accent", className)} {...rest}>
      <span className="chip-text">{children}</span>
      {onRemove && (
        <button
          type="button"
          className="chip-x"
          onClick={onRemove}
          aria-label={removeLabel ?? t("Remove")}
        >
          <Icon name="close" size={12} />
        </button>
      )}
    </span>
  );
}

export function Kbd({ children }: { children: ReactNode }) {
  return <kbd className="kbd">{children}</kbd>;
}

export function Avatar({ name, src, size = 32 }: { name: string; src?: string; size?: number }) {
  const initials =
    name
      .split(/[\s@._-]+/)
      .filter(Boolean)
      .slice(0, 2)
      .map((w) => w[0]!.toUpperCase())
      .join("") || "?";
  return (
    <span
      className="avatar"
      style={{ width: size, height: size, fontSize: size * 0.4 }}
      aria-hidden="true"
    >
      {src ? <img src={src} alt="" /> : initials}
    </span>
  );
}

export function Spinner({ size = 18, label }: { size?: number; label?: string }) {
  return (
    <span
      className="spinner"
      style={{ width: size, height: size }}
      role={label ? "status" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
    />
  );
}

export function Notice({
  tone = "info",
  title,
  children,
  action,
}: {
  tone?: "info" | "success" | "warning" | "danger";
  title?: ReactNode;
  children?: ReactNode;
  action?: ReactNode;
}) {
  const icon: IconName = tone === "success" ? "check-circle" : tone === "info" ? "info" : "warning";
  return (
    <div className={cx("notice", tone)} role={tone === "danger" ? "alert" : "status"}>
      <Icon name={icon} size={18} />
      <div className="notice-body">
        {title && <strong>{title}</strong>}
        {children && <p>{children}</p>}
      </div>
      {action}
    </div>
  );
}

/* ================= Surfaces ================= */

export function Panel({
  as: As = "div",
  className,
  ...rest
}: HTMLAttributes<HTMLElement> & {
  as?: "div" | "section" | "aside" | "article" | "header" | "nav";
}) {
  return <As className={cx("panel", className)} {...rest} />;
}

export function Card({
  as: As = "div",
  interactive,
  className,
  ...rest
}: HTMLAttributes<HTMLElement> & {
  as?: "div" | "section" | "article" | "li";
  interactive?: boolean;
}) {
  return <As className={cx("ui-card", interactive && "interactive", className)} {...rest} />;
}

export function Table({
  caption,
  dense,
  stack,
  className,
  children,
  ...rest
}: HTMLAttributes<HTMLTableElement> & {
  caption?: string;
  dense?: boolean;
  /** On a phone each row becomes a block, its cells under their `data-label` (components.css). */
  stack?: boolean;
}) {
  const ref = useRef<HTMLTableElement>(null);
  // Safari stops reading a table as a table once CSS changes its display, as a stacked table does on
  // a phone. Explicit roles keep it one; the rows come from the caller, so they are marked whenever
  // they change.
  useEffect(() => {
    const table = ref.current;
    if (!stack || !table || typeof MutationObserver !== "function") return;
    const mark = () => {
      for (const el of table.querySelectorAll<HTMLElement>(
        ":scope > :is(thead, tbody, tfoot), :scope > * > tr, :scope > * > tr > :is(td, th)",
      )) {
        if (!el.hasAttribute("role")) el.setAttribute("role", tableRole(el));
      }
    };
    mark();
    const watch = new MutationObserver(mark);
    watch.observe(table, { childList: true, subtree: true });
    return () => watch.disconnect();
  }, [stack]);
  return (
    <div className="table-wrap">
      <table
        ref={ref}
        role={stack ? "table" : undefined}
        className={cx("table", dense && "dense", stack && "stack-sm", className)}
        {...rest}
      >
        {caption && <caption className="sr-only">{caption}</caption>}
        {children}
      </table>
    </div>
  );
}

/** The role a part of a table has by itself, written out for a table whose display CSS changes. */
function tableRole(el: HTMLElement): string {
  switch (el.localName) {
    case "tr":
      return "row";
    case "td":
      return "cell";
    case "th": {
      const scope = el.getAttribute("scope");
      if (scope === "row") return "rowheader";
      if (scope === "col") return "columnheader";
      return el.parentElement?.parentElement?.localName === "thead" ? "columnheader" : "rowheader";
    }
    default:
      return "rowgroup";
  }
}

export function Skeleton({ rows = 6, cols = 5 }: { rows?: number; cols?: number }) {
  return (
    <div className="skeleton" role="status" aria-label={t("Loading")}>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className="sk-row">
          {Array.from({ length: cols }, (_, j) => (
            <span key={j} style={{ width: `${40 + ((i * 7 + j * 13) % 45)}%` }} />
          ))}
        </div>
      ))}
    </div>
  );
}

export function EmptyState(props: {
  title: string;
  hint?: string;
  icon?: IconName;
  action?: { label: string; onClick: () => void };
  secondary?: { label: string; onClick: () => void };
  /** A third, quiet choice beside the other two. */
  other?: { label: string; onClick: () => void };
}) {
  return (
    <div className="empty">
      <div className="empty-art" aria-hidden="true">
        <Icon name={props.icon ?? "list"} size={28} />
      </div>
      <h3>{props.title}</h3>
      {props.hint && <p className="hint">{props.hint}</p>}
      {(props.action || props.secondary || props.other) && (
        <div className="actionrow center">
          {props.action && (
            <Button variant="primary" onClick={props.action.onClick}>
              {props.action.label}
            </Button>
          )}
          {props.secondary && (
            <Button onClick={props.secondary.onClick}>{props.secondary.label}</Button>
          )}
          {props.other && <Button onClick={props.other.onClick}>{props.other.label}</Button>}
        </div>
      )}
    </div>
  );
}

/* ================= Tabs and segmented controls ================= */

export type TabItem<T extends string = string> = {
  id: T;
  label: string;
  icon?: IconName;
  count?: number;
};

export const tabId = (prefix: string, id: string) => `${prefix}-tab-${id}`;
export const panelId = (prefix: string) => `${prefix}-panel`;

/** An underlined tab list. The caller renders the panel with `panelId(prefix)`, role="tabpanel". */
export function Tabs<T extends string>({
  label,
  tabs,
  value,
  onChange,
  idPrefix,
}: {
  label: string;
  tabs: TabItem<T>[];
  value: T;
  onChange: (v: T) => void;
  idPrefix: string;
}) {
  const strip = useRef<HTMLDivElement>(null);
  // A strip that does not fit scrolls a selected tab that is not in full view to its middle; one in
  // full view stays, so the first tabs are not pushed off a wide screen. It moves by the distance
  // between the rectangles, which works in both reading directions, and it scrolls only the strip:
  // scrollIntoView would also scroll the page sideways.
  useLayoutEffect(() => {
    const s = strip.current;
    const on = s?.querySelector<HTMLElement>('[aria-selected="true"]');
    if (!s || !on || s.scrollWidth <= s.clientWidth) return;
    const sr = s.getBoundingClientRect();
    const br = on.getBoundingClientRect();
    // Under the faded end (2rem, components.css) is not in full view.
    if (br.left >= sr.left + 32 && br.right <= sr.right - 32) return;
    s.scrollLeft += br.left - sr.left - (sr.width - br.width) / 2;
  }, [value]);
  // A mouse wheel scrolls up and down only: over a strip that hides tabs it moves the strip.
  useEffect(() => {
    const s = strip.current;
    if (!s) return;
    const wheel = (e: WheelEvent) => {
      if (e.ctrlKey || Math.abs(e.deltaX) >= Math.abs(e.deltaY)) return;
      if (s.scrollWidth <= s.clientWidth) return;
      const before = s.scrollLeft;
      const by = e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY;
      s.scrollLeft += getComputedStyle(s).direction === "rtl" ? -by : by;
      // At either end the wheel goes on to scroll the page.
      if (s.scrollLeft !== before) e.preventDefault();
    };
    s.addEventListener("wheel", wheel, { passive: false });
    return () => s.removeEventListener("wheel", wheel);
  }, []);
  // Each end that hides tabs is marked (data-more), and components.css fades it, so a tab off the
  // screen is not a secret. scrollLeft is negative in right-to-left, hence Math.abs.
  const ids = tabs.map((tab) => tab.id).join(" ");
  useEffect(() => {
    const s = strip.current;
    if (!s) return;
    const mark = () => {
      const max = s.scrollWidth - s.clientWidth;
      const from = Math.abs(s.scrollLeft);
      const more = [from > 1 && "start", from < max - 1 && "end"].filter(Boolean).join(" ");
      if (more) s.dataset.more = more;
      else delete s.dataset.more;
    };
    mark();
    s.addEventListener("scroll", mark, { passive: true });
    // The strip and its tabs: a new language changes the tabs' widths and not the strip's. jsdom has
    // no ResizeObserver.
    const ro = typeof ResizeObserver === "function" ? new ResizeObserver(mark) : undefined;
    for (const el of [s, ...s.children]) ro?.observe(el);
    return () => {
      s.removeEventListener("scroll", mark);
      ro?.disconnect();
    };
  }, [ids]);
  return (
    <div
      ref={strip}
      className="tabs"
      role="tablist"
      aria-label={label}
      onKeyDown={(e) => rovingKeys(e, '[role="tab"]')}
    >
      {tabs.map((t) => (
        <button
          key={t.id}
          id={tabId(idPrefix, t.id)}
          type="button"
          role="tab"
          aria-selected={value === t.id}
          aria-controls={panelId(idPrefix)}
          tabIndex={value === t.id ? 0 : -1}
          onClick={() => onChange(t.id)}
        >
          {t.icon && <Icon name={t.icon} size={16} />}
          {t.label}
          {t.count !== undefined && <span className="tab-count">{t.count}</span>}
        </button>
      ))}
    </div>
  );
}

export type SegmentedOption<T extends string = string> = {
  value: T;
  label: string;
  icon?: IconName;
};

/**
 * A pill group. `radio` (default) is one choice out of several (role radiogroup); `toggle` is a
 * set of pressed buttons, used for the view switcher.
 */
export function Segmented<T extends string>({
  label,
  options,
  value,
  onChange,
  mode = "radio",
  iconOnlyNarrow,
}: {
  label: string;
  options: SegmentedOption<T>[];
  value: T;
  onChange: (v: T) => void;
  mode?: "radio" | "toggle";
  /** Hide the text labels on narrow screens (the icon and the aria-label remain). */
  iconOnlyNarrow?: boolean;
}) {
  const radio = mode === "radio";
  // A radio group with nothing chosen (a state the caller cannot describe by a choice) still has
  // one stop on the Tab key: its first choice.
  const chosen = options.some((o) => o.value === value);
  const group = useRef<HTMLDivElement>(null);
  // Keep the fill in the group's coordinate space, including in RTL. Labels
  // can change width after a locale switch, a font load or a density change.
  useLayoutEffect(() => {
    const row = group.current;
    if (!row) return;
    const active = row.querySelector<HTMLElement>('[aria-checked="true"], [aria-pressed="true"]');
    if (!active) {
      row.removeAttribute("data-indicator");
      return;
    }
    function place() {
      if (!row || !active) return;
      row.style.setProperty("--choice-x", `${active.offsetLeft}px`);
      row.style.setProperty("--choice-width", `${active.offsetWidth}px`);
      row.toggleAttribute("data-indicator", active.offsetWidth > 0);
    }
    place();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(place);
    observer.observe(row);
    for (const button of row.children) observer.observe(button);
    return () => observer.disconnect();
  }, [value, options, iconOnlyNarrow]);
  return (
    <div
      ref={group}
      className="switcher"
      role={radio ? "radiogroup" : "group"}
      aria-label={label}
      onKeyDown={radio ? (e) => rovingKeys(e, '[role="radio"]') : undefined}
    >
      {options.map((o, i) => (
        <button
          key={o.value}
          type="button"
          role={radio ? "radio" : undefined}
          aria-checked={radio ? value === o.value : undefined}
          aria-pressed={radio ? undefined : value === o.value}
          aria-label={iconOnlyNarrow ? o.label : undefined}
          tabIndex={radio ? (value === o.value || (!chosen && i === 0) ? 0 : -1) : undefined}
          title={iconOnlyNarrow ? o.label : undefined}
          onClick={() => onChange(o.value)}
        >
          {o.icon && <Icon name={o.icon} size={15} />}
          <span className={iconOnlyNarrow ? "vlabel" : undefined}>{o.label}</span>
        </button>
      ))}
    </div>
  );
}

/* ================= Popover, Menu, Tooltip ================= */

/** A button that opens a floating panel under it. */
export function Popover(props: {
  label: ReactNode;
  ariaLabel?: string;
  className?: string;
  align?: "start" | "end";
  children: (close: () => void) => ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const close = () => {
    setOpen(false);
    btn.current?.focus();
  };
  // Escape, or a press elsewhere, takes away what held the focus: it goes to the button, so that a
  // person at the keyboard goes on from there (a press elsewhere then moves it to where it landed).
  useDismiss(ref, open, () => {
    if (ref.current?.contains(document.activeElement)) btn.current?.focus();
    setOpen(false);
  });
  return (
    <div className="dropdown" ref={ref}>
      <button
        ref={btn}
        type="button"
        className={props.className ?? "btn"}
        aria-haspopup="true"
        aria-expanded={open}
        aria-label={props.ariaLabel}
        onClick={() => setOpen(!open)}
      >
        {props.label}
      </button>
      {open && (
        <div className={cx("dd-panel panel", props.align === "end" && "end")}>
          {props.children(close)}
        </div>
      )}
    </div>
  );
}

export type MenuItem =
  | "separator"
  | { heading: string }
  | {
      label: string;
      onSelect: () => void;
      icon?: IconName;
      danger?: boolean;
      disabled?: boolean;
      hint?: string;
      /** A second line under the label, for example why the item is disabled. Also the tooltip. */
      description?: string;
      /** One choice of a set: the entry is a radio item, and the chosen one carries a tick. */
      checked?: boolean;
    }
  | {
      /** An entry that opens a list of its own in the same menu, with a Back entry on top. */
      label: string;
      items: MenuItem[];
      icon?: IconName;
      /** The current choice, shown at the end of the entry ("English"). */
      value?: string;
    };

/** The entries of a menu that the arrow keys move between. */
const MENU_ITEMS = '[role="menuitem"], [role="menuitemradio"]';

/** An action menu: arrow keys move, Enter or Space picks, Escape closes and returns focus. */
export function Menu({
  onOpen,
  trigger,
  ariaLabel,
  items,
  align = "start",
  triggerClassName,
  fixed = false,
  disabled = false,
}: {
  trigger: ReactNode;
  ariaLabel?: string;
  items: MenuItem[];
  /** Refresh dynamic items when the trigger opens the menu. */
  onOpen?: () => void;
  align?: "start" | "end";
  triggerClassName?: string;
  /**
   * Place the list against the window instead of inside its parent, for a menu in a box that
   * clips (a table that scrolls): it opens above the button when there is no room below.
   */
  fixed?: boolean;
  /** The trigger cannot be pressed, and an open list closes. */
  disabled?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [spot, setSpot] = useState<CSSProperties | null>(null);
  // The entry whose own list is shown (a submenu), by its label; null: the top list.
  const [sub, setSub] = useState<string | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const btn = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const id = useId();
  const close = useCallback((refocus = true) => {
    setOpen(false);
    setSub(null);
    if (refocus) btn.current?.focus();
  }, []);
  useDismiss(ref, open, () => close(true));
  useLayoutEffect(() => {
    if (!fixed || !open) return;
    const place = () => {
      const b = btn.current?.getBoundingClientRect();
      if (!b) return;
      const high = list.current?.offsetHeight ?? 0;
      const room = window.innerHeight - b.bottom - 8;
      const up = high > room && b.top > room;
      const wide = document.documentElement.clientWidth;
      setSpot({
        position: "fixed",
        insetBlockStart: up ? "auto" : b.bottom + 6,
        insetBlockEnd: up ? window.innerHeight - b.top + 6 : "auto",
        insetInlineStart: align === "end" ? "auto" : Math.max(8, b.left),
        insetInlineEnd: align === "end" ? Math.max(8, wide - b.right) : "auto",
        maxBlockSize: Math.max(120, (up ? b.top : window.innerHeight - b.bottom) - 14),
      });
    };
    place();
    window.addEventListener("scroll", place, true);
    window.addEventListener("resize", place);
    return () => {
      window.removeEventListener("scroll", place, true);
      window.removeEventListener("resize", place);
    };
  }, [fixed, open, sub, align]);
  useEffect(() => {
    if (!open) return;
    // The chosen one of a set, else the first entry.
    const enabled = [...(list.current?.querySelectorAll<HTMLElement>(MENU_ITEMS) ?? [])].filter(
      (e) => !e.hasAttribute("disabled"),
    );
    (enabled.find((e) => e.getAttribute("aria-checked") === "true") ?? enabled[0])?.focus();
  }, [open, sub]);
  useEffect(() => {
    if (disabled) {
      setOpen(false);
      setSub(null);
    }
  }, [disabled]);
  const parent = sub
    ? items.find(
        (it): it is Extract<MenuItem, { items: MenuItem[] }> =>
          typeof it === "object" && "items" in it && it.label === sub,
      )
    : undefined;
  const shown: MenuItem[] = parent ? parent.items : items;
  return (
    <div className="dropdown" ref={ref}>
      <button
        ref={btn}
        type="button"
        className={triggerClassName ?? "btn"}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-controls={open ? id : undefined}
        aria-label={ariaLabel}
        disabled={disabled}
        onClick={() => {
          if (!open) onOpen?.();
          setOpen(!open);
        }}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" && !open) {
            e.preventDefault();
            onOpen?.();
            setOpen(true);
          }
        }}
      >
        {trigger}
      </button>
      {open && !disabled && (
        <div
          id={id}
          ref={list}
          role="menu"
          aria-label={ariaLabel}
          className={cx("dd-panel panel menu-list", align === "end" && "end")}
          style={fixed ? (spot ?? { position: "fixed" }) : undefined}
          onKeyDown={(e) => {
            rovingKeys(e, MENU_ITEMS, "vertical", false);
            if (e.key === "Tab") close(false);
          }}
        >
          {parent && (
            <button
              type="button"
              role="menuitem"
              className="menu-item menu-back"
              onClick={() => setSub(null)}
              onKeyDown={(e) => {
                if (e.key === "ArrowLeft") setSub(null);
              }}
            >
              <Icon name="chevron-left" size={16} />
              <span>{parent.label}</span>
            </button>
          )}
          {shown.map((it, i) =>
            it === "separator" ? (
              <hr key={i} className="menu-sep" />
            ) : "heading" in it ? (
              <div key={`h${i}`} className="menu-head" role="presentation">
                {it.heading}
              </div>
            ) : "items" in it ? (
              <button
                key={it.label}
                type="button"
                role="menuitem"
                aria-haspopup="menu"
                className="menu-item menu-sub"
                onClick={() => setSub(it.label)}
                onKeyDown={(e) => {
                  if (e.key === "ArrowRight") setSub(it.label);
                }}
              >
                {it.icon && <Icon name={it.icon} size={16} />}
                <span>{it.label}</span>
                {it.value && <small className="menu-value">{it.value}</small>}
                <Icon name="chevron-right" size={14} className="menu-chev" />
              </button>
            ) : (
              <button
                key={it.label}
                type="button"
                role={it.checked === undefined ? "menuitem" : "menuitemradio"}
                aria-checked={it.checked}
                disabled={it.disabled}
                title={it.description}
                className={cx("menu-item", it.danger && "danger", it.description && "described")}
                onClick={() => {
                  close();
                  it.onSelect();
                }}
              >
                {it.icon && <Icon name={it.icon} size={16} />}
                <span>
                  {it.label}
                  {it.description && <small className="menu-why">{it.description}</small>}
                </span>
                {it.hint && <Kbd>{it.hint}</Kbd>}
                {it.checked !== undefined && <Icon name="check" size={16} className="menu-tick" />}
              </button>
            ),
          )}
        </div>
      )}
    </div>
  );
}

/** A short label for an icon or truncated control. Shown on hover and keyboard focus, Escape hides it. */
export function Tooltip({
  label,
  children,
  side = "bottom",
  align = "center",
}: {
  label: string;
  children: ReactElement<{ "aria-describedby"?: string }>;
  side?: "top" | "bottom";
  /** `start` or `end` lines the tip up with that edge of its target, for controls near an edge. */
  align?: "center" | "start" | "end";
}) {
  const [show, setShow] = useState(false);
  const id = useId();
  const timer = useRef<number | undefined>(undefined);
  const wrap = useRef<HTMLSpanElement>(null);
  // A control that has opened its menu or popover (aria-expanded) needs no tip on top of it.
  const expanded = (children.props as { "aria-expanded"?: unknown })["aria-expanded"];
  const isExpanded = expanded === true || expanded === "true";
  const on = (delay = 350) => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setShow(true), delay);
  };
  const off = () => {
    window.clearTimeout(timer.current);
    setShow(false);
  };
  useEffect(() => () => window.clearTimeout(timer.current), []);
  // Any press anywhere else closes a shown tip: on a touch screen nothing else would (B16).
  useEffect(() => {
    if (!show) return;
    const down = (e: PointerEvent) => {
      if (e.pointerType !== "mouse" || !wrap.current?.contains(e.target as Node)) off();
    };
    addEventListener("pointerdown", down, true);
    return () => removeEventListener("pointerdown", down, true);
  }, [show]);
  const body = useRef<HTMLSpanElement>(null);
  // Where the tip has to go to stay readable: the other side when it would leave the visible area
  // above or below, and a sideways shift when it would leave it at a side (a button in a corner).
  const [fit, setFit] = useState<{ side: "top" | "bottom"; dx: number } | null>(null);
  useLayoutEffect(() => {
    if (!show) {
      setFit(null);
      return;
    }
    const el = body.current;
    if (!el) return;
    setFit(fitInside(el, side));
  }, [show, side, label]);
  const shown = fit?.side ?? side;
  return (
    <span
      ref={wrap}
      className="tip"
      // Only a mouse hovers. A finger's tap sends mouse events as well, and the tip it left behind
      // stayed over the menu the tap had opened (B16).
      onPointerEnter={(e) => e.pointerType === "mouse" && on()}
      onPointerLeave={(e) => e.pointerType === "mouse" && off()}
      // A press closes the tip, except on a control that is greyed out: there it says why.
      onPointerDown={(e) => {
        if (e.pointerType !== "mouse") return;
        if ((e.target as Element).closest('[aria-disabled="true"]')) on(0);
        else off();
      }}
      // On a touch screen a tap shows the tip only on a control that is greyed out, where it says
      // why (a status step that cannot be chosen); it goes again after a moment.
      onPointerUp={(e) => {
        if (e.pointerType === "mouse") return;
        if ((e.target as Element).closest('[aria-disabled="true"]')) {
          on(0);
          window.setTimeout(off, 2500);
        }
      }}
      // Focus from the keyboard opens the tip, focus a script moves (a dialog's first control, the
      // opener a closed dialog returns to) or a tap gives does not: on a phone nothing would close
      // it again.
      onFocus={(e) => {
        if ((e.target as Element).matches(":focus-visible")) setShow(true);
      }}
      onBlur={off}
      onKeyDown={(e) => e.key === "Escape" && off()}
    >
      {cloneElement(children, show && !isExpanded ? { "aria-describedby": id } : {})}
      {show && !isExpanded && (
        <span
          ref={body}
          role="tooltip"
          id={id}
          className={cx("tip-body", shown, align !== "center" && align)}
          style={fit?.dx ? ({ "--tip-dx": `${fit.dx}px` } as CSSProperties) : undefined}
        >
          {label}
        </span>
      )}
    </span>
  );
}

/** Space kept between a tip and the edge of what can be seen. */
const TIP_MARGIN = 8;

/**
 * The part of the screen a tip can be seen in: the window, cut down by every ancestor that clips
 * what overflows it (a scrolling panel, a dialog).
 */
function visibleArea(el: HTMLElement): {
  top: number;
  right: number;
  bottom: number;
  left: number;
} {
  const root = document.documentElement;
  const area = { top: 0, left: 0, right: root.clientWidth, bottom: root.clientHeight };
  for (let p = el.parentElement; p && p !== document.body; p = p.parentElement) {
    const s = getComputedStyle(p);
    if (s.overflowX === "visible" && s.overflowY === "visible") continue;
    // What it shows is its client box: inside its borders and its scrollbars (`clientLeft` counts a
    // scrollbar on the left, as in a right-to-left page). The border box would let a tip end under
    // the scrollbar of a scrolling panel.
    const r = p.getBoundingClientRect();
    if (s.overflowX !== "visible") {
      const left = r.left + p.clientLeft;
      area.left = Math.max(area.left, left);
      area.right = Math.min(area.right, left + p.clientWidth);
    }
    if (s.overflowY !== "visible") {
      const top = r.top + p.clientTop;
      area.top = Math.max(area.top, top);
      area.bottom = Math.min(area.bottom, top + p.clientHeight);
    }
  }
  return area;
}

/**
 * Where a shown tip fits: the side it asked for unless that side has no room and the other one
 * does, and how far to move it sideways so that it stays inside the visible area. Measured once
 * when it opens, so it never moves under the pointer.
 */
function fitInside(
  el: HTMLElement,
  side: "top" | "bottom",
): { side: "top" | "bottom"; dx: number } {
  const area = visibleArea(el);
  // Measure where the tip is without a shift it was given before (a new label while it is shown).
  const was = parseFloat(el.style.getPropertyValue("--tip-dx")) || 0;
  const r = el.getBoundingClientRect();
  if (!r.width && !r.height) return { side, dx: 0 };
  const tip = {
    top: r.top,
    bottom: r.bottom,
    height: r.height,
    width: r.width,
    left: r.left - was,
    right: r.right - was,
  };
  const target = (el.parentElement ?? el).getBoundingClientRect();
  const gap = tip.top >= target.bottom ? tip.top - target.bottom : target.top - tip.bottom;
  const roomBelow = area.bottom - target.bottom - gap - TIP_MARGIN;
  const roomAbove = target.top - area.top - gap - TIP_MARGIN;
  let to = side;
  if (side === "bottom" && tip.height > roomBelow && roomAbove > roomBelow) to = "top";
  if (side === "top" && tip.height > roomAbove && roomBelow > roomAbove) to = "bottom";
  let dx = 0;
  const min = area.left + TIP_MARGIN;
  const max = area.right - TIP_MARGIN;
  if (tip.width > max - min) dx = min - tip.left;
  else if (tip.left < min) dx = min - tip.left;
  else if (tip.right > max) dx = max - tip.right;
  return { side: to, dx: Math.round(dx) };
}

/* ================= Dialog, Sheet, Toast ================= */

export type DialogProps = {
  open?: boolean;
  onClose: () => void;
  title: string;
  /** Visually hide the heading but keep it as the accessible name. */
  hideTitle?: boolean;
  children?: ReactNode;
  footer?: ReactNode;
  size?: "sm" | "md" | "lg";
  /** `alertdialog` for a question that needs an answer (confirm, discard). */
  role?: "dialog" | "alertdialog";
  /** `sheet` slides in from the end edge (the bottom on phones). */
  variant?: "dialog" | "sheet";
  /** No header or close button: the title stays as the accessible name (launcher, command palette). */
  bare?: boolean;
  /** Where the dialog sits: centred (default) or near the top, like a command palette. */
  placement?: "center" | "top";
  className?: string;
  describedBy?: string;
};

/**
 * The dialogs that are open, in the order they are drawn on the page: the last one is on top. Several
 * can be open at once: the shell asks a question above whatever is open (leaving with unsaved work),
 * and the command palette and the app launcher open above anything. Escape belongs to the last one
 * only; every dialog listens on the window, so without this one keypress would answer the question
 * and also reach the dialog underneath. A dialog is added when it opens, in the same commit order
 * that puts its element on the page, so the two orders agree: also for a dialog written inside
 * another dialog's children and open with it, which React commits first, before its parent (it is
 * then underneath its parent on the page and in the stack; dialogStack.test.tsx pins this).
 */
const openDialogs: object[] = [];
/**
 * An open list or calendar of a control inside a dialog, or a control that says it takes Escape for
 * itself for now (`data-owns-escape`, a microphone that is listening): Escape is its own first.
 */
const POPUP_OPEN =
  '[role="combobox"][aria-expanded="true"], [aria-haspopup][aria-expanded="true"], [data-owns-escape]';
/** The Escape presses a dialog has taken, so a second dialog's listener cannot take the same one. */
const takenEscapes = new WeakSet<Event>();

/** A modal: focus trap, Escape and backdrop close, focus returns to the opener. */
export function Dialog({
  open = true,
  onClose,
  title,
  hideTitle,
  children,
  footer,
  size = "md",
  role = "dialog",
  variant = "dialog",
  bare,
  placement = "center",
  className,
  describedBy,
}: DialogProps) {
  const ref = useRef<HTMLDivElement>(null);
  const titleId = useId();
  useFocusTrap(ref, open);
  // Its place in the stack is the moment it opened. This effect does not depend on `onClose`, which
  // is usually a fresh function on every render: the place must not move when the dialog re-renders.
  const place = useRef<object>({});
  useEffect(() => {
    if (!open) return;
    const mine = place.current;
    openDialogs.push(mine);
    return () => {
      const at = openDialogs.indexOf(mine);
      if (at >= 0) openDialogs.splice(at, 1);
    };
  }, [open]);
  // Escape is listened for once per opening, so this listener stays before the ones of the menus and
  // popovers opened inside, also when the dialog re-renders: one of them that ran first would be
  // closed and redrawn before this one looked for it, and the dialog would close with it.
  const closing = useRef(onClose);
  closing.current = onClose;
  useEffect(() => {
    if (!open) return;
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || takenEscapes.has(e)) return;
      if (openDialogs[openDialogs.length - 1] !== place.current) return;
      // A picker's list or a date's calendar open inside the dialog closes first, on its own.
      const target = e.target instanceof Node ? e.target : null;
      if (target && ref.current?.contains(target) && ref.current.querySelector(POPUP_OPEN)) return;
      takenEscapes.add(e);
      e.stopPropagation();
      closing.current();
    };
    addEventListener("keydown", key, true);
    return () => removeEventListener("keydown", key, true);
  }, [open]);
  if (!open) return null;
  return createPortal(
    <div
      className={cx(
        "overlay",
        variant === "sheet" && "sheet-overlay",
        placement === "top" && "top",
      )}
      onMouseDown={onClose}
    >
      <div
        ref={ref}
        className={cx("dialog panel", `size-${size}`, variant === "sheet" && "sheet", className)}
        role={role}
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={describedBy}
        tabIndex={-1}
        onMouseDown={(e) => e.stopPropagation()}
      >
        {bare ? (
          <h2 id={titleId} className="sr-only">
            {title}
          </h2>
        ) : (
          <header className="dialog-head">
            <h2 id={titleId} className={hideTitle ? "sr-only" : undefined}>
              {title}
            </h2>
            {/* No tip: the focus trap often lands here first, and the tip would cover the text. */}
            <IconButton
              icon="close"
              label={t("Close")}
              size="sm"
              tooltip={false}
              onClick={onClose}
            />
          </header>
        )}
        <div className="dialog-body">{children}</div>
        {footer && <footer className="dialog-foot">{footer}</footer>}
      </div>
    </div>,
    document.body,
  );
}

export type ToastTone = "ok" | "error" | "info";
/** A link or a button at the end of a toast ("Open" the record an action made). */
export type ToastAction = { label: string; href?: string; onClick?: () => void };
export type ToastItem = { id: number; text: string; tone: ToastTone; action?: ToastAction };

/** One polite live region, so screen readers hear every toast. */
export function ToastRegion({
  items,
  onDismiss,
}: {
  items: ToastItem[];
  onDismiss: (id: number) => void;
}) {
  return (
    <div className="toasts" role="status" aria-live="polite" aria-atomic="false">
      {items.map((t) => (
        <Toast key={t.id} tone={t.tone} action={t.action} onDismiss={() => onDismiss(t.id)}>
          {t.text}
        </Toast>
      ))}
    </div>
  );
}

export function Toast({
  tone = "ok",
  children,
  action,
  onDismiss,
}: {
  tone?: ToastTone;
  children: ReactNode;
  action?: ToastAction;
  onDismiss?: () => void;
}) {
  const icon: IconName = tone === "ok" ? "check-circle" : tone === "error" ? "warning" : "info";
  return (
    <div className={cx("toast panel", tone)}>
      <Icon name={icon} size={18} className="toast-icon" />
      <span className="toast-text">{children}</span>
      {action &&
        (action.href ? (
          <a className="toast-action" href={action.href} onClick={() => onDismiss?.()}>
            {action.label}
          </a>
        ) : (
          <button
            type="button"
            className="toast-action"
            onClick={() => {
              action.onClick?.();
              onDismiss?.();
            }}
          >
            {action.label}
          </button>
        ))}
      {onDismiss && (
        <button
          type="button"
          className="icon-btn small"
          onClick={onDismiss}
          aria-label={t("Dismiss")}
        >
          <Icon name="close" size={14} />
        </button>
      )}
    </div>
  );
}
