import { useEffect, useId, useRef, useState } from "react";
import { Button, Notice, t } from "@obop/ui";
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

export function BusinessExport({ token }: { token: string }) {
  const title = useId();
  const [available, setAvailable] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");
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
    setStatus(t("Preparing the archive…"));
    const request = async (command: string, input: object): Promise<Job> => {
      if (run !== current.current) throw new Error();
      const reply = await call(token, command, input);
      if (run !== current.current) throw new Error();
      if (reply.kind === "error" && reply.message.includes("step_up_required"))
        throw new Error(t("Sign in again and start the export within five minutes."));
      if (reply.kind !== "ok") throw new Error(t("Could not download the archive. Try again."));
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
        throw new Error(
          t(
            "The archive could not be prepared. Check the installed apps and file storage, then try again.",
          ),
        );
      }
      const parts: BlobPart[] = [];
      for (let part = 0; part < job.chunks; part++) {
        setStatus(t("Downloading part {part} of {total}…", { part: part + 1, total: job.chunks }));
        const result = await request("business.download", { id: job.id, part });
        if (!result.data) throw new Error(t("Could not download the archive. Try again."));
        parts.push(Uint8Array.from(atob(result.data), (c) => c.charCodeAt(0)));
      }
      const file = new Blob(parts, { type: "application/x-tar" });
      if (file.size !== job.bytes) throw new Error(t("Could not download the archive. Try again."));
      const link = document.createElement("a");
      link.href = URL.createObjectURL(file);
      link.download = `obop-business-${job.id}.tar`;
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 60000);
      setStatus(t("Download started. Archive SHA-256 {digest}", { digest: job.sha256 }));
      setJobId("");
    } catch (e) {
      if (run === current.current) {
        setStatus("");
        setError(e instanceof Error ? e.message : t("Could not download the archive. Try again."));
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
      <p className="hint" role="status">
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
