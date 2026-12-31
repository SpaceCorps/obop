// Files attached to a message of the assistant. Each is uploaded and filed in Documents at once, by
// the person (the same `POST /api/blobs` and `documents_document.create` as Upload on the list), so
// the assistant is given a record to work with and never the bytes of the file.
import { useEffect, useRef, useState } from "react";
import { t, type ComposerFile } from "@obop/ui";
import {
  DOCUMENT,
  ATTACHMENT,
  maxBytes,
  uploadProblem,
  tooLarge,
} from "../apps/documents/upload.ts";
import { uploadBlob, type Upload } from "../blobs.ts";
import type { useDataIfAny } from "../data.tsx";
import { titleFromFileName } from "../inputs/display.ts";
import { serverMessage } from "../serverMessage.ts";

/** How many files one message may carry. */
const MOST = 10;

type Held = ComposerFile & { record?: string };

export function useAttachments(token: string, data: ReturnType<typeof useDataIfAny>) {
  const [held, setHeld] = useState<Held[]>([]);
  const jobs = useRef(new Map<string, Upload>());
  const next = useRef(0);
  const documents = data?.models.get(DOCUMENT)?.model;
  useEffect(() => () => jobs.current.forEach((j) => j.abort()), []);
  const put = (id: string, change: Partial<Held>) =>
    setHeld((all) => all.map((f) => (f.id === id ? { ...f, ...change } : f)));

  async function file(id: string, f: File) {
    const max = maxBytes(documents!);
    if (f.size > max) return put(id, { state: "failed", note: tooLarge(max)() });
    const job = uploadBlob(token, ATTACHMENT, f, () => {});
    jobs.current.set(id, job);
    const r = await job.promise;
    // Taken off the message while it was on its way.
    if (!jobs.current.delete(id)) return;
    if (!("ok" in r)) return put(id, { state: "failed", note: uploadProblem(r, max)() });
    const made = await data!.run(`${DOCUMENT}.create`, {
      title: titleFromFileName(f.name),
      // Documents asks for a kind; nobody has said one yet, and the assistant can set the right one.
      kind: "other",
      attachment: r.ok.id,
    });
    const record = made.kind === "ok" ? (made.value as { id?: unknown } | null)?.id : undefined;
    if (typeof record === "string") return put(id, { state: "ready", record, note: undefined });
    put(id, {
      state: "failed",
      note: made.kind === "error" ? serverMessage(made.message) : t("The upload was refused."),
    });
  }

  return {
    files: held,
    /** The instance has Documents, where the files go. */
    available: !!documents,
    busy: held.some((f) => f.state === "uploading"),
    add(files: File[]) {
      for (const f of files.slice(0, MOST - held.length)) {
        const id = `file-${next.current++}`;
        setHeld((all) => [...all, { id, name: f.name, state: "uploading" }]);
        void file(id, f);
      }
    },
    remove(id: string) {
      jobs.current.get(id)?.abort();
      jobs.current.delete(id);
      setHeld((all) => all.filter((f) => f.id !== id));
    },
    clear: () => setHeld((all) => all.filter((f) => f.state !== "ready")),
    /** What the message says about the files that made it, or "" when there are none. */
    said(): string {
      const lines = held
        .filter((f) => f.record)
        .map((f) => `- ${f.name} (${DOCUMENT} ${f.record})`);
      return lines.length ? `${t("Attached files, saved in Documents:")}\n${lines.join("\n")}` : "";
    },
  };
}
