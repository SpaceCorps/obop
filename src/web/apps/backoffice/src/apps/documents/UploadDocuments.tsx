// Several files at once into Documents (U153): the files, one question for what they share (kind,
// folder, confidentiality), then an upload and a document per file, named after it. A file that is
// refused stays with its reason and "Try again"; what was added stays added. The same commands an
// agent calls (`POST /api/blobs`, `documents_document.create`).
import { useEffect, useRef, useState } from "react";
import { t, tx } from "@obop/ui";
import type { FieldMeta, ModelMeta } from "../../api.ts";
import { formatBytes, uploadBlob, type Upload } from "../../blobs.ts";
import { useData } from "../../data.tsx";
import { fromEdit, toEdit, type Edit } from "../../edit.ts";
import { FieldInput } from "../../fields.tsx";
import { titleFromFileName } from "../../inputs/display.ts";
import { fieldTitle } from "../../labels.ts";
import { serverMessage } from "../../serverMessage.ts";
import { Button, Dialog } from "../../ui.tsx";
import { ATTACHMENT, DOCUMENT, maxBytes, tooLarge, uploadProblem } from "./upload.ts";
import "./documents.css";

/** What is asked once for all the files, in the order asked. Kind has no preset. */
const ASKED = ["kind", "folder_id", "confidentiality"];

type State = {
  is: "waiting" | "busy" | "done" | "failed";
  progress?: number;
  why?: () => string;
};

export default function UploadDocuments(p: {
  files: File[];
  model: ModelMeta;
  /** The folder the list is filtered by, or "". */
  folder: string;
  onClose: () => void;
}) {
  const d = useData();
  const fields = ASKED.map((n) => p.model.fields.find((f) => f.name === n)).filter(
    (f): f is FieldMeta => !!f,
  );
  const preset: Record<string, string> = { folder_id: p.folder, confidentiality: "internal" };
  const [values, setValues] = useState<Record<string, Edit>>({});
  const value = (f: FieldMeta): Edit =>
    f.name in values ? values[f.name]! : toEdit(f, preset[f.name] || undefined);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [states, setStates] = useState<State[]>(() => p.files.map(() => ({ is: "waiting" })));
  const [running, setRunning] = useState(false);
  // The stored files, so that a second try of a document does not upload its file again.
  const stored = useRef(new Map<number, string>());
  const job = useRef<Upload | null>(null);
  const closed = useRef(false);
  useEffect(() => {
    // Set here too: React's strict mode unmounts and mounts once more in development.
    closed.current = false;
    return () => {
      closed.current = true;
      job.current?.abort();
    };
  }, []);
  const put = (i: number, s: State) => setStates((all) => all.map((x, j) => (j === i ? s : x)));
  const max = maxBytes(p.model);

  /** What the person chose for all, or null when something asked for is missing. */
  function shared(): Record<string, unknown> | null {
    const body: Record<string, unknown> = {};
    const errs: Record<string, string> = {};
    for (const f of fields) {
      const r = fromEdit({ ...f, required: f.name !== "folder_id" }, value(f));
      if ("error" in r) errs[f.name] = r.error;
      else if (r.value !== null && r.value !== "") body[f.name] = r.value;
    }
    setErrors(errs);
    return Object.keys(errs).length ? null : body;
  }

  async function add(i: number, common: Record<string, unknown>) {
    const file = p.files[i]!;
    let id = stored.current.get(i);
    if (!id) {
      if (file.size > max) return put(i, { is: "failed", why: tooLarge(max) });
      put(i, { is: "busy", progress: 0 });
      job.current = uploadBlob(d.token, ATTACHMENT, file, (progress) =>
        put(i, { is: "busy", progress }),
      );
      const r = await job.current.promise;
      job.current = null;
      if (!("ok" in r)) return put(i, { is: "failed", why: uploadProblem(r, max) });
      id = r.ok.id;
      stored.current.set(i, id);
    }
    if (closed.current) return;
    put(i, { is: "busy", progress: 1 });
    const made = await d.run(`${DOCUMENT}.create`, {
      ...common,
      title: titleFromFileName(file.name),
      attachment: id,
    });
    if (made.kind === "error")
      return put(i, { is: "failed", why: () => serverMessage(made.message) });
    put(i, { is: "done" });
  }

  async function send(which: number[]) {
    const common = shared();
    if (!common) return;
    setRunning(true);
    for (const i of which) {
      if (closed.current) return;
      await add(i, common);
    }
    setRunning(false);
  }

  const waiting = states.flatMap((s, i) => (s.is === "waiting" ? [i] : []));
  return (
    <Dialog
      title={t("Upload documents")}
      onClose={p.onClose}
      footer={
        <>
          <Button onClick={p.onClose}>{waiting.length ? t("Cancel") : t("Close")}</Button>
          {waiting.length > 0 && (
            <Button variant="primary" loading={running} onClick={() => void send(waiting)}>
              {tx("button", "Upload")}
            </Button>
          )}
        </>
      }
    >
      <form className="upload-form" noValidate onSubmit={(e) => e.preventDefault()}>
        {fields.map((f, i) => {
          const id = `up-${f.name}`;
          return (
            <div key={f.name} className="field">
              <label className="flabel" htmlFor={id}>
                {fieldTitle(f)}
                {f.name === "folder_id" && <span className="hint"> · {t("optional")}</span>}
              </label>
              <FieldInput
                field={f}
                id={id}
                autoFocus={i === 0}
                value={value(f)}
                invalid={!!errors[f.name]}
                describedBy={errors[f.name] ? `${id}-err` : undefined}
                onChange={(v) => setValues((x) => ({ ...x, [f.name]: v }))}
              />
              {errors[f.name] && (
                <p id={`${id}-err`} role="alert" className="error">
                  {errors[f.name]}
                </p>
              )}
            </div>
          );
        })}
        <ul className="upload-files">
          {p.files.map((file, i) => {
            const s = states[i]!;
            return (
              <li key={i}>
                <span className="upload-name">{file.name}</span>
                <span className="hint">{formatBytes(file.size)}</span>
                <span className="upload-state" role="status">
                  {s.is === "busy" &&
                    t("Uploading… {percent}%", {
                      percent: Math.round((s.progress ?? 0) * 100),
                    })}
                  {s.is === "done" && t("Added")}
                </span>
                {s.is === "failed" && (
                  <>
                    <span role="alert" className="error upload-why">
                      {s.why?.()}
                    </span>
                    <Button size="sm" disabled={running} onClick={() => void send([i])}>
                      {t("Try again")}
                    </Button>
                  </>
                )}
              </li>
            );
          })}
        </ul>
      </form>
    </Dialog>
  );
}
