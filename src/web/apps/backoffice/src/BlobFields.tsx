import { useEffect, useId, useRef, useState, type DragEvent } from "react";
import { t, useWorded } from "@obop/ui";
import type { FieldMeta } from "./api.ts";
import {
  FILE_ACCEPT,
  IMAGE_ACCEPT,
  IMAGE_TYPES,
  blobUrl,
  formatBytes,
  saveBlob,
  thumbWidth,
  uploadBlob,
  type Upload,
} from "./blobs.ts";
import { useData } from "./data.tsx";
import { loadPreview, type Preview } from "./filePreview.ts";
import { useFieldForm } from "./inputs/form.ts";
import { fieldTitle } from "./labels.ts";
import { Icon } from "./ui.tsx";

/** True once the element has come near the viewport, so a long list fetches only what it shows. */
function useVisible<T extends Element>() {
  const ref = useRef<T>(null);
  const [seen, setSeen] = useState(typeof IntersectionObserver === "undefined");
  useEffect(() => {
    const el = ref.current;
    if (seen || !el) return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setSeen(true);
          io.disconnect();
        }
      },
      { rootMargin: "200px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [seen]);
  return [ref, seen] as const;
}

/** A stored picture, fetched with the session token. `size` is the box in CSS pixels. */
export function BlobThumb({
  id,
  alt,
  size = 40,
  className = "",
}: {
  id: string;
  alt: string;
  size?: number;
  className?: string;
}) {
  const d = useData();
  const [ref, seen] = useVisible<HTMLSpanElement>();
  const [src, setSrc] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!seen) return;
    let live = true;
    setFailed(false);
    void blobUrl(d.token, id, thumbWidth(size)).then((u) => {
      if (!live) return;
      if (u) setSrc(u);
      else setFailed(true);
    });
    return () => {
      live = false;
    };
  }, [seen, d.token, id, size]);
  return (
    <span
      ref={ref}
      className={`blobthumb ${className}`}
      style={{ inlineSize: size, blockSize: size }}
      data-state={src ? "ready" : failed ? "failed" : "loading"}
    >
      {src ? (
        <img src={src} alt={alt} loading="lazy" decoding="async" />
      ) : (
        <span
          className="blobthumb-ph"
          role={failed ? "img" : undefined}
          aria-label={failed ? alt : undefined}
        >
          <Icon name={failed ? "warning" : "eye"} size={Math.max(12, size / 3)} />
        </span>
      )}
    </span>
  );
}

/**
 * A file in a list or a card: a button that downloads it. `record` is the id of the record that
 * holds it, when known: the download is then named as that record holds the file (K55).
 */
export function FileChip({ id, field, record }: { id: string; field: FieldMeta; record?: string }) {
  const d = useData();
  const from =
    record && field.model ? { model: field.model, record, field: field.name } : undefined;
  const [state, setState] = useState<"idle" | "busy" | "failed">("idle");
  return (
    <button
      type="button"
      className="filechip"
      disabled={state === "busy"}
      title={t("Download {field}", { field: fieldTitle(field) })}
      onClick={async (e) => {
        e.stopPropagation();
        setState("busy");
        const ok = await saveBlob(d.token, id, fieldTitle(field), from);
        setState(ok ? "idle" : "failed");
        if (!ok) d.notify(t("Could not download the file."), "error");
      }}
    >
      <Icon name="download" size={14} /> {state === "failed" ? t("Try again") : t("Download")}
    </button>
  );
}

type PreviewState =
  | { s: "idle" | "loading" | "failed" | "none" }
  | { s: "large"; size: number }
  | { s: "ready"; preview: Preview };

/**
 * A look at a PDF or a PNG or JPEG picture that a record holds (filePreview.ts): shown in the page
 * from a typed Blob of the bytes the download would give, opened full size in a new tab on a click,
 * with the Download chip beside it unchanged. Other types show nothing here. A file over 8 MiB waits
 * for a click, and the object URL is revoked when the person leaves the record.
 */
export function FilePreview({ id, title }: { id: string; title: string }) {
  const d = useData();
  const [ref, seen] = useVisible<HTMLDivElement>();
  const [state, setState] = useState<PreviewState>({ s: "idle" });
  const [force, setForce] = useState(false);
  useEffect(() => {
    if (!seen) return;
    const ctl = new AbortController();
    let url: string | null = null;
    setState({ s: "loading" });
    void loadPreview(d.token, id, { force, signal: ctl.signal }).then((r) => {
      if ("ok" in r) {
        if (ctl.signal.aborted) return URL.revokeObjectURL(r.ok.url);
        url = r.ok.url;
        setState({ s: "ready", preview: r.ok });
      } else if (ctl.signal.aborted) {
        // the person moved on
      } else if ("large" in r) setState({ s: "large", size: r.large });
      else setState({ s: "none" in r ? "none" : "failed" });
    });
    return () => {
      ctl.abort();
      if (url) URL.revokeObjectURL(url);
    };
  }, [seen, d.token, id, force]);
  return (
    <div ref={ref} className="filepreview" data-state={state.s}>
      {state.s === "loading" && <small className="hint">{t("Loading the preview…")}</small>}
      {state.s === "failed" && <small className="hint">{t("Could not load the preview.")}</small>}
      {state.s === "large" && (
        <button type="button" className="btn small" onClick={() => setForce(true)}>
          <Icon name="eye" size={14} />{" "}
          {t("Show preview ({size})", { size: formatBytes(state.size) })}
        </button>
      )}
      {state.s === "ready" && (
        <>
          {state.preview.kind === "pdf" ? (
            // No toolbar or side panel: the browser's viewer names a blob URL by its random id.
            // "Open full size" has the whole viewer.
            <object
              className="filepreview-pdf"
              data={`${state.preview.url}#toolbar=0&navpanes=0`}
              type="application/pdf"
              aria-label={t("Preview of {field}", { field: title })}
            >
              <small className="hint">
                {t("This browser cannot show the PDF here. Use Open full size or Download.")}
              </small>
            </object>
          ) : (
            <a href={state.preview.url} target="_blank" rel="noopener noreferrer" tabIndex={-1}>
              <img
                className="filepreview-img"
                src={state.preview.url}
                alt={t("Preview of {field}", { field: title })}
              />
            </a>
          )}
          <a
            className="btn small filepreview-open"
            href={state.preview.url}
            target="_blank"
            rel="noopener noreferrer"
          >
            <Icon name="eye" size={14} /> {t("Open full size")}
          </a>
        </>
      )}
    </div>
  );
}

type BlobInputProps = {
  field: FieldMeta;
  value: string;
  onChange: (v: string) => void;
  readOnly?: boolean;
  id?: string;
  invalid?: boolean;
  describedBy?: string;
  /** When the model has a `<name>_alt` field: its title, and whether it is still empty. */
  altHint?: { title: string; empty: boolean };
  /** Told about the file once it is stored (to name an untitled record after it). */
  onUploaded?: (file: File) => void;
  /** A cell of a table: the control alone, no hint. */
  compact?: boolean;
  /** The preview is drawn by the form, after the section's fields (U156). */
  noPreview?: boolean;
};

/**
 * Upload control for an `image` or `file` field: choose or drop, progress, errors, remove. An
 * image is a small avatar that is itself the button (and the drop target); a file shows its chip
 * and, for a PDF or a picture, a preview under it.
 */
export function BlobInput(p: BlobInputProps) {
  const { field: f, value, onChange, readOnly } = p;
  const d = useData();
  const form = useFieldForm();
  // The saved record this input edits, when it holds this field: it names a download (K55).
  const record = form && form.model.name === f.model ? form.record : undefined;
  const isImage = f.kind === "image";
  const max = f.max_bytes ?? (isImage ? 5 * 1024 * 1024 : 25 * 1024 * 1024);
  const input = useRef<HTMLInputElement>(null);
  const job = useRef<Upload | null>(null);
  const [progress, setProgress] = useState<number | null>(null);
  const [errorWorded, setError] = useWorded();
  const error = errorWorded ?? "";
  const [over, setOver] = useState(false);
  const hintId = useId();

  useEffect(() => () => job.current?.abort(), []);

  async function send(file: File | undefined, several = false) {
    if (!file || readOnly) return;
    setError("");
    if (isImage && !IMAGE_TYPES.includes(file.type)) {
      return setError(() => t("Use a PNG, JPEG, WebP or GIF image. SVG files are not accepted."));
    }
    if (file.size > max) {
      return setError(() => t("This file is larger than {size}.", { size: formatBytes(max) }));
    }
    if (!f.model) return setError(() => t("This field cannot take uploads."));
    setProgress(0);
    const up = uploadBlob(d.token, `${f.model}.${f.name}`, file, setProgress);
    job.current = up;
    const r = await up.promise;
    job.current = null;
    setProgress(null);
    if ("ok" in r) {
      onChange(r.ok.id);
      p.onUploaded?.(file);
      if (input.current) input.current.value = "";
      if (several) setError(() => t("Only one file fits here, so the first was added."));
    } else if (r.status === -1) {
      // cancelled
    } else if (r.status === 413) {
      setError(() => t("This file is larger than {size}.", { size: formatBytes(max) }));
    } else if (r.status === 429) {
      setError(() => t("Too many uploads. Please wait a few minutes."));
    } else if (r.status === 0) {
      setError(() => t("The upload did not go through. Check your connection and try again."));
    } else {
      setError(() => r.error || t("The upload was refused."));
    }
  }

  const busy = progress !== null;
  const pct = Math.round((progress ?? 0) * 100);
  const title = fieldTitle(f);
  const choose = () => input.current?.click();
  const drop = {
    onDragOver: (e: DragEvent) => {
      if (readOnly || busy) return;
      e.preventDefault();
      setOver(true);
    },
    onDragLeave: () => setOver(false),
    onDrop: (e: DragEvent) => {
      e.preventDefault();
      setOver(false);
      void send(e.dataTransfer.files[0], e.dataTransfer.files.length > 1);
    },
  };
  const fileInput = (
    <input
      ref={input}
      type="file"
      hidden
      tabIndex={-1}
      accept={isImage ? IMAGE_ACCEPT : FILE_ACCEPT}
      onChange={(e) => void send(e.target.files?.[0])}
    />
  );
  const progressBar = busy && (
    <div
      className="blobprogress"
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={pct}
      aria-label={t("Uploading… {percent}%", { percent: pct })}
    >
      <span style={{ inlineSize: `${pct}%` }} />
    </div>
  );
  const errorLine = error && (
    <p role="alert" className="error">
      {error}
    </p>
  );
  const describedBy =
    [readOnly ? "" : hintId, p.describedBy].filter(Boolean).join(" ") || undefined;

  if (isImage) {
    const size = p.compact ? 40 : 64;
    const thumb = value ? (
      <BlobThumb id={value} alt={title} size={size} className="preview" />
    ) : (
      <span className="blobthumb preview vacant" style={{ inlineSize: size, blockSize: size }}>
        <span className="blobthumb-ph">
          <Icon name="upload" size={p.compact ? 14 : 18} />
        </span>
      </span>
    );
    return (
      <div className="avatarfield" data-over={over || undefined} {...drop}>
        {readOnly ? (
          <span id={p.id}>{thumb}</span>
        ) : (
          <button
            type="button"
            className="avatarbtn"
            id={p.id}
            disabled={busy}
            title={value ? t("Replace image…") : t("Choose image…")}
            aria-describedby={describedBy}
            aria-invalid={p.invalid || undefined}
            onClick={choose}
          >
            {thumb}
            <span className="avatar-badge" aria-hidden="true">
              <Icon name={value ? "edit" : "plus"} size={12} />
            </span>
          </button>
        )}
        {!p.compact && (
          <div className="avatarside">
            {!readOnly && (
              <div className="blobactions">
                <button type="button" className="linkbtn" disabled={busy} onClick={choose}>
                  {value ? t("Replace image…") : t("Choose image…")}
                </button>
                {value && !busy && (
                  <button type="button" className="linkbtn" onClick={() => onChange("")}>
                    {t("Remove")}
                  </button>
                )}
                {busy && (
                  <button type="button" className="linkbtn" onClick={() => job.current?.abort()}>
                    {t("Cancel")}
                  </button>
                )}
              </div>
            )}
            {!readOnly && (
              <small className="hint" id={hintId}>
                {t("PNG, JPEG, WebP or GIF, up to {size}. You can also drop one here.", {
                  size: formatBytes(max),
                })}
                {p.altHint?.empty && value
                  ? " " +
                    t("Describe the picture in “{field}” for people who cannot see it.", {
                      field: p.altHint.title,
                    })
                  : ""}
              </small>
            )}
            {progressBar}
            {errorLine}
          </div>
        )}
        {fileInput}
      </div>
    );
  }

  return (
    <div className="blobfield" data-over={over || undefined} {...drop}>
      <div className="blobrow">
        {value ? (
          <FileChip id={value} field={f} record={record} />
        ) : (
          <span className="dim">{t("No file")}</span>
        )}
        {!readOnly && (
          <div className="blobactions">
            <button
              type="button"
              className="btn small"
              id={p.id}
              disabled={busy}
              aria-describedby={describedBy}
              aria-invalid={p.invalid || undefined}
              onClick={choose}
            >
              <Icon name="upload" size={14} /> {value ? t("Replace file…") : t("Choose file…")}
            </button>
            {value && !busy && (
              <button type="button" className="btn small" onClick={() => onChange("")}>
                {t("Remove")}
              </button>
            )}
            {busy && (
              <button type="button" className="btn small" onClick={() => job.current?.abort()}>
                {t("Cancel")}
              </button>
            )}
          </div>
        )}
      </div>
      {!p.compact && !p.noPreview && !isImage && value && (
        <FilePreview key={value} id={value} title={title} />
      )}
      {fileInput}
      {progressBar}
      {!readOnly && !p.compact && (
        <small className="hint" id={hintId}>
          {t("Drop a file here or choose one. Up to {size}.", { size: formatBytes(max) })}
        </small>
      )}
      {errorLine}
    </div>
  );
}
