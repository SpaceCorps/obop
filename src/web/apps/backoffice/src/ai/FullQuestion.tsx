// The question before the assistant is set to Full (audit Z33). It is the one level at which records
// change without anybody having looked, and it holds for the whole instance, so it is asked about
// wherever it is chosen: in the chip of the composer, in Customize, AI and in the first-run step.
import { ConfirmDialog, t } from "@obop/ui";

export function FullQuestion({
  busy,
  failed,
  onConfirm,
  onClose,
}: {
  busy: boolean;
  /** The level could not be saved: said in the dialog, which stays open. */
  failed: boolean;
  onConfirm: () => void;
  onClose: () => void;
}) {
  return (
    <ConfirmDialog
      title={t("Set the assistant to Full for everyone?")}
      confirmLabel={t("Set to Full")}
      danger={false}
      busy={busy}
      error={failed ? t("The choice could not be saved. Try again.") : undefined}
      onConfirm={onConfirm}
      onClose={onClose}
    >
      <p>
        {t(
          "It then creates and edits records at once, for everyone who uses this instance, without asking first. Posting, sending, paying, deleting and moving a status still wait for a person.",
        )}
      </p>
    </ConfirmDialog>
  );
}
