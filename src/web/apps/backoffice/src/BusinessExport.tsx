import { useEffect, useId, useRef, useState } from "react";
import { Button, Notice, t, useWorded } from "@obop/ui";
import { call } from "./api.ts";

type Job = {
  id: string;
  state: "running" | "ready" | "failed";
  bytes: number;
  chunks: number;
  sha256: string;
  expires_at: string;
  data?: string;
};

class ExportFailure extends Error {
  constructor(readonly wording: () => string) {
    super();
  }
}

export function BusinessExport({ token }: { token: string }) {
  const title = useId();
  const [available, setAvailable] = useState(false);
  const [status, setStatus] = useWorded();
  const [error, setError] = useWorded();
  const [busy, setBusy] = useState(false);
  const [jobId, setJobId] = useState("");
  const current = useRef(0);

  useEffect(() => {
    const run = ++current.current;
    void call(token, "business.status").then((r) => {
      if (current.current === run) {
        setAvailable(r.kind === "ok" && (r.value as Job | null)?.id === "export_owner");
      }
    });
    return () => {
      current.current++;
    };
  }, [token]);

  async function download() {
    const run = ++current.current;
    setBusy(true);
    setError("");
    setStatus(() => t("Preparing the archive…"));
    const request = async (command: string, input: object): Promise<Job> => {
      if (run !== current.current) throw new Error();
      const reply = await call(token, command, input);
      if (run !== current.current) throw new Error();
      if (reply.kind === "error" && reply.message.includes("step_up_required"))
        throw new ExportFailure(() => t("Sign in again and start the export within five minutes."));
      if (reply.kind !== "ok") throw new Error();
      return reply.value as Job;
    };
    try {
      let job = jobId
        ? await request("business.status", { id: jobId })
        : await request("business.export", {});
      setJobId(job.id);
      while (job.state === "running") {
        await new Promise((resolve) => setTimeout(resolve, 1500));
        job = await request("business.status", { id: job.id });
      }
      if (job.state !== "ready") {
        setJobId("");
        throw new ExportFailure(() =>
          t(
            "The archive could not be prepared. Check the installed apps and file storage, then try again.",
          ),
        );
      }
      const parts: BlobPart[] = [];
      for (let part = 0; part < job.chunks; part++) {
        const progress = { part: part + 1, total: job.chunks };
        setStatus(() => t("Downloading part {part} of {total}…", progress));
        const result = await request("business.download", { id: job.id, part });
        if (!result.data) throw new Error();
        parts.push(Uint8Array.from(atob(result.data), (c) => c.charCodeAt(0)));
      }
      const file = new Blob(parts, { type: "application/x-tar" });
      if (file.size !== job.bytes) throw new Error();
      const link = document.createElement("a");
      link.href = URL.createObjectURL(file);
      link.download = `business-${job.id}.tar`;
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 60000);
      const digest = job.sha256;
      setStatus(() => t("Download started. Archive SHA-256 {digest}", { digest }));
      setJobId("");
    } catch (e) {
      if (run === current.current) {
        setStatus("");
        setError(
          e instanceof ExportFailure
            ? e.wording
            : () => t("Could not download the archive. Try again."),
        );
      }
    } finally {
      if (run === current.current) setBusy(false);
    }
  }

  if (!available) return null;
  return (
    <section className="stack" aria-labelledby={title}>
      <h3 id={title} className="overline">
        {t("Business export")}
      </h3>
      <p className="hint">
        {t(
          "Download records, attached files, activity logs and app definitions. The TAR archive includes private information and is unencrypted. Store it somewhere safe.",
        )}
      </p>
      <p className="hint">
        {t(
          "Start within five minutes of signing in. The download stays available in this session for two hours.",
        )}
      </p>
      <div className="row">
        <Button disabled={busy} onClick={() => void download()}>
          {jobId ? t("Retry download") : t("Export business")}
        </Button>
        {jobId && !busy && (
          <Button
            variant="ghost"
            onClick={() => {
              setJobId("");
              setError("");
            }}
          >
            {t("Start over")}
          </Button>
        )}
      </div>
      <p className="hint" role="status" style={{ overflowWrap: "anywhere" }}>
        {status}
      </p>
      {error && (
        <Notice tone="warning" title={t("Export interrupted")}>
          {error}
        </Notice>
      )}
    </section>
  );
}
