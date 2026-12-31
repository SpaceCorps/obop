// Stories for the chat composer, in Component Story Format 3 with no dependency on Storybook; the
// web Storybook picks them up through its story glob over `web/packages/*/src`.
import { useState } from "react";
import "./styles.css";
import { Composer, type ComposerFile } from "./composer.tsx";
import { Icon } from "./icons.tsx";

export default { title: "Chat/Composer" };

type Story = { render: () => React.ReactNode };

function Demo({
  text = "",
  files = [],
  busy = false,
  disabled = false,
}: {
  text?: string;
  files?: ComposerFile[];
  busy?: boolean;
  disabled?: boolean;
}) {
  const [value, setValue] = useState(text);
  const [held, setHeld] = useState(files);
  return (
    <div style={{ width: "40rem", maxWidth: "100%", padding: "var(--space-6)" }}>
      <Composer
        onSubmit={(e) => {
          e.preventDefault();
          setValue("");
          setHeld([]);
        }}
        attach={{
          label: "Attach files",
          removeLabel: (name) => `Remove ${name}`,
          disabled,
          onAdd: (added) =>
            setHeld((h) => [
              ...h,
              ...added.map((f, i) => ({
                id: `${h.length + i}-${f.name}`,
                name: f.name,
                state: "ready" as const,
              })),
            ]),
          onRemove: (id) => setHeld((h) => h.filter((f) => f.id !== id)),
        }}
        files={held}
        actions={
          <>
            <button type="button" className="composer-mode" disabled={disabled}>
              Assistant <Icon name="chevron-down" size={14} />
            </button>
            <button type="button" className="composer-round" aria-label="Voice input">
              <Icon name="mic" size={18} />
            </button>
            <button
              type={busy ? "button" : "submit"}
              className="composer-round composer-send"
              aria-label={busy ? "Stop" : "Send"}
              disabled={disabled || (!busy && !value.trim())}
            >
              <Icon name={busy ? "stop" : "arrow-up"} size={18} />
            </button>
          </>
        }
      >
        <textarea
          rows={1}
          value={value}
          disabled={disabled}
          aria-label="Message the assistant"
          placeholder="Message the assistant"
          onChange={(e) => setValue(e.target.value)}
        />
      </Composer>
    </div>
  );
}

export const Empty: Story = { render: () => <Demo /> };
export const Typing: Story = { render: () => <Demo text="File this invoice under Suppliers" /> };
export const WithFiles: Story = {
  render: () => (
    <Demo
      text="File these"
      files={[
        { id: "1", name: "invoice-2026-114.pdf", state: "ready" },
        {
          id: "2",
          name: "a-very-long-photograph-name-from-a-phone-camera.jpg",
          state: "uploading",
        },
        { id: "3", name: "movie.mov", state: "failed", note: "This type is not allowed" },
      ]}
    />
  ),
};
export const Answering: Story = { render: () => <Demo busy /> };
export const Disabled: Story = { render: () => <Demo disabled /> };
