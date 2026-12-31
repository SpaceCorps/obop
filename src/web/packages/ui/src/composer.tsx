// The message box of a chat: one rounded card with the text on top and a row of controls under it.
// A round "+" on the left adds files (also by dropping or pasting them onto the card); what the
// caller puts in `actions` (a mode, the microphone, the send button) sits on the right.
//
// The card draws and collects; it uploads nothing. The caller says what each file's state is.
import { useRef, useState, type ComponentPropsWithRef, type ReactNode } from "react";
import { Icon } from "./icons.tsx";

export type ComposerFile = {
  id: string;
  name: string;
  state: "uploading" | "ready" | "failed";
  /** Said under the pointer and to a screen reader: why it failed, or that it is on its way. */
  note?: string;
};

export type ComposerProps = Omit<ComponentPropsWithRef<"form">, "children"> & {
  /** The text field. */
  children: ReactNode;
  /** Controls at the right end of the bottom row. */
  actions: ReactNode;
  files?: readonly ComposerFile[];
  /** Without it there is no "+" and nothing can be dropped. */
  attach?: {
    label: string;
    removeLabel: (name: string) => string;
    disabled?: boolean;
    onAdd: (files: File[]) => void;
    onRemove: (id: string) => void;
  };
};

export function Composer({
  children,
  actions,
  files = [],
  attach,
  className,
  ...form
}: ComposerProps) {
  const input = useRef<HTMLInputElement>(null);
  const [over, setOver] = useState(false);
  const open = attach && !attach.disabled;
  const add = (list: FileList | null | undefined) => {
    const found = list ? Array.from(list) : [];
    if (!open || !found.length) return false;
    attach.onAdd(found);
    return true;
  };
  return (
    <form
      {...form}
      className={className ? `composer ${className}` : "composer"}
      data-over={over || undefined}
      onDragOver={(e) => {
        if (!open || !e.dataTransfer.types.includes("Files")) return;
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(false);
      }}
      onDrop={(e) => {
        setOver(false);
        if (add(e.dataTransfer.files)) e.preventDefault();
      }}
      onPaste={(e) => {
        if (add(e.clipboardData.files)) e.preventDefault();
      }}
    >
      <div className="composer-card">
        {attach && files.length > 0 && (
          <ul className="composer-files">
            {files.map((f) => (
              <li key={f.id} className="composer-file" data-state={f.state} title={f.note}>
                <Icon
                  name={
                    f.state === "uploading"
                      ? "upload"
                      : f.state === "failed"
                        ? "warning"
                        : "documents"
                  }
                  size={16}
                />
                <span className="composer-file-name">{f.name}</span>
                {f.note && <span className="composer-file-note">{f.note}</span>}
                <button
                  type="button"
                  aria-label={attach.removeLabel(f.name)}
                  onClick={() => attach.onRemove(f.id)}
                >
                  <Icon name="close" size={14} />
                </button>
              </li>
            ))}
          </ul>
        )}
        {children}
        <div className="composer-bar">
          {attach && (
            <>
              <button
                type="button"
                className="composer-round composer-add"
                aria-label={attach.label}
                title={attach.label}
                disabled={attach.disabled}
                onClick={() => input.current?.click()}
              >
                <Icon name="plus" size={18} />
              </button>
              <input
                ref={input}
                type="file"
                multiple
                hidden
                onChange={(e) => {
                  add(e.target.files);
                  e.target.value = "";
                }}
              />
            </>
          )}
          <span className="composer-acts">{actions}</span>
        </div>
      </div>
    </form>
  );
}
