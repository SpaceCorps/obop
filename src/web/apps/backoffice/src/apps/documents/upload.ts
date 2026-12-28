// What Upload on the Documents list needs (U153): the file field, its size limit, and why a file
// was refused, in the words of the file field (BlobFields.tsx).
import { t } from "@obop/ui";
import type { ModelMeta } from "../../api.ts";
import { formatBytes } from "../../blobs.ts";

export const DOCUMENT = "documents_document";
export const ATTACHMENT = `${DOCUMENT}.attachment`;

export const maxBytes = (model: ModelMeta): number =>
  model.fields.find((f) => f.name === "attachment")?.max_bytes ?? 25 * 1024 * 1024;

export const tooLarge = (max: number) => () =>
  t("This file is larger than {size}.", { size: formatBytes(max) });

/** Why an upload failed, worded when shown (in the language of that moment). */
export function uploadProblem(r: { error: string; status: number }, max: number): () => string {
  if (r.status === 413) return tooLarge(max);
  if (r.status === 429) return () => t("Too many uploads. Please wait a few minutes.");
  if (r.status === 0)
    return () => t("The upload did not go through. Check your connection and try again.");
  return () => r.error || t("The upload was refused.");
}
