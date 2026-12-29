import { useEffect, useRef, useState } from "react";

/** One native editing surface. Its six decorative cells follow the real selection, so
 * keyboard navigation, deletion, cut, undo and assistive technology all use one value. */
export function CodeDigits({
  id,
  describedBy,
  invalid,
  autoFocus,
  onEdit,
}: {
  id: string;
  describedBy?: string;
  invalid: boolean;
  autoFocus?: boolean;
  onEdit?: () => void;
}) {
  const field = useRef<HTMLInputElement>(null);
  const [digits, setDigits] = useState("");
  const [[start, end], setSelection] = useState<[number, number]>([0, 0]);

  function sync(input: HTMLInputElement) {
    setSelection([input.selectionStart ?? 0, input.selectionEnd ?? 0]);
  }

  useEffect(() => {
    const input = field.current!;
    // React's onSelect can miss a programmatic selection after a failed submit.
    const update = () => sync(input);
    input.addEventListener("selectionchange", update);
    return () => input.removeEventListener("selectionchange", update);
  }, []);

  function cellClass(i: number) {
    if (start !== end) return i >= start && i < end ? "selected" : undefined;
    if (start === 6 && i === 5) return "current complete";
    return i === start ? "current" : undefined;
  }

  return (
    <div className="tf-digits" dir="ltr">
      <input
        ref={field}
        id={id}
        name="code"
        type="text"
        inputMode="numeric"
        autoComplete="one-time-code"
        enterKeyHint="done"
        pattern="[0-9]{6}"
        required
        autoFocus={autoFocus}
        aria-invalid={invalid || undefined}
        aria-describedby={describedBy}
        onFocus={(e) => sync(e.currentTarget)}
        onBeforeInput={(e) => {
          if (e.data?.length !== 1) return;
          const input = e.currentTarget;
          if (!/[0-9]/.test(e.data)) e.preventDefault();
          else if (digits.length === 6 && input.selectionStart === input.selectionEnd) {
            const pos = input.selectionStart ?? 6;
            if (pos === 6) e.preventDefault();
            else input.setSelectionRange(pos, pos + 1);
          }
        }}
        onClick={(e) => {
          const input = e.currentTarget;
          if (e.detail !== 1 || input.selectionStart !== input.selectionEnd) return;
          const { left, width } = input.getBoundingClientRect();
          const index = Math.floor(((e.clientX - left) / width) * 6);
          input.setSelectionRange(index, index + 1);
          sync(input);
        }}
        onPaste={(e) => {
          // A complete code replaces even a stale or partially typed one. Leave the
          // insertion to the browser so paste is undoable.
          const code = e.clipboardData.getData("text").replace(/[\s-]/g, "");
          if (!/^[0-9]{1,6}$/.test(code)) e.preventDefault();
          else if (code.length === 6) e.currentTarget.select();
        }}
        onInput={(e) => {
          const input = e.currentTarget;
          const caret = input.selectionStart ?? 0;
          const clean = input.value.replace(/\D/g, "");
          if (clean.length > 6) {
            input.value = digits;
            input.setSelectionRange(start, end);
          } else if (clean !== input.value) {
            const pos = input.value.slice(0, caret).replace(/\D/g, "").length;
            input.value = clean;
            input.setSelectionRange(pos, pos);
          }
          if (input.value !== digits) onEdit?.();
          setDigits(input.value);
          sync(input);
        }}
      />
      <div className="tf-cells" aria-hidden="true">
        {[0, 1, 2, 3, 4, 5].map((i) => (
          <span key={i} className={cellClass(i)}>
            {digits[i]}
          </span>
        ))}
      </div>
    </div>
  );
}
