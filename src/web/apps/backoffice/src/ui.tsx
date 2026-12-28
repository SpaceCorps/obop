import type { FieldMeta } from "./api.ts";
import { optionLabel } from "./format.ts";
import { toneClassOf } from "./presentation.ts";
import { Badge as UiBadge, Button, Dialog, t } from "@obop/ui";

// The primitives live in @obop/ui; this file holds the few pieces that know about obop metadata.
export {
  Avatar,
  Button,
  Card,
  Checkbox,
  Chip,
  CodeBlock,
  Dialog,
  EmptyState,
  Icon,
  IconButton,
  Input,
  Kbd,
  Logo,
  Menu,
  Notice,
  Pager,
  Panel,
  Popover,
  Segmented,
  Select,
  Skeleton,
  Spinner,
  Stat,
  Switch,
  Tabs,
  Textarea,
  Toast,
  ToastRegion,
  Tooltip,
  useDismiss,
} from "@obop/ui";
import type { ToastItem } from "@obop/ui";
export type { ToastItem };

/** A toast on screen; `untilOk`: a note that a later success takes back (U202). */
export type ShownToast = ToastItem & { untilOk?: boolean };

/** The toasts after one more: one success at a time, at most three. */
export function withToast(list: ShownToast[], next: ShownToast): ShownToast[] {
  const kept = list.filter((x) => next.tone !== "ok" || (x.tone !== "ok" && !x.untilOk));
  return [...kept.slice(-2), next];
}

/**
 * The badge class of a select value: the colour that means something for a status (governed, or
 * named state, stage or status) and for priority words, a neutral palette tint for anything else,
 * so a category never looks like an alarm. One rule for every view: presentation.ts `toneClassOf`.
 */
export function toneClass(f: FieldMeta | undefined, value: string): string {
  return toneClassOf(f, value);
}

export function Badge({ field, value }: { field?: FieldMeta; value: string }) {
  const text = optionLabel(value, field);
  // A narrow cell ends the words in dots (list.css); the title keeps them all (U073).
  return (
    <UiBadge tone={toneClass(field, value) as `t-${string}`} title={text}>
      <span className="badge-text">{text}</span>
    </UiBadge>
  );
}

export type ConfirmRequest = {
  message: string;
  /** The buttons; left out, they say Discard and Keep editing, worded when drawn (D8). */
  confirmLabel?: string;
  cancelLabel?: string;
  /** A way to keep the changes and go on (U106): its button, the primary one. */
  save?: { label: string; run: () => void };
  resolve: (ok: boolean) => void;
};

export function ConfirmDialog({ req }: { req: ConfirmRequest }) {
  return (
    <Dialog
      role="alertdialog"
      size="sm"
      title={req.save ? t("Save your changes?") : t("Confirm")}
      bare
      className="confirm"
      describedBy="confirm-msg"
      onClose={() => req.resolve(false)}
      footer={
        <>
          <Button data-autofocus={!req.save || undefined} onClick={() => req.resolve(false)}>
            {req.cancelLabel ?? t("Keep editing")}
          </Button>
          <Button variant="danger" onClick={() => req.resolve(true)}>
            {req.confirmLabel ?? t("Discard")}
          </Button>
          {req.save && (
            <Button variant="primary" data-autofocus onClick={req.save.run}>
              {req.save.label}
            </Button>
          )}
        </>
      }
    >
      <p id="confirm-msg" className="confirm-msg">
        {req.message}
      </p>
    </Dialog>
  );
}
