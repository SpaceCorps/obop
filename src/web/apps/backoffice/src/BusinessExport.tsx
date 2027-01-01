import { useEffect, useId, useRef, useState } from "react";
import { Button, Notice } from "@obop/ui";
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
    setStatus("Preparing the archive…");
    const request = async (command: string, input: object): Promise<Job> => {
      if (run !== current.current) throw new Error();
      const reply = await call(token, command, { ...input, session: token });
      if (run !== current.current) throw new Error();
      if (reply.kind === "error") throw new Error(reply.message);
      if (reply.kind !== "ok") throw new Error("Could not start the export.");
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
          "The archive could not be prepared. Check the installed apps and file storage, then try again.",
        );
      }
      const parts: BlobPart[] = [];
      for (let part = 0; part < job.chunks; part++) {
        setStatus(`Downloading part ${part + 1} of ${job.chunks}…`);
        const result = await request("business.download", { id: job.id, part });
        if (!result.data)
          throw new Error("A part of the archive is missing. Try downloading it again.");
        parts.push(Uint8Array.from(atob(result.data), (c) => c.charCodeAt(0)));
      }
      const file = new Blob(parts, { type: "application/x-tar" });
      if (file.size !== job.bytes) throw new Error("Incomplete download. Please retry.");
      const link = document.createElement("a");
      link.href = URL.createObjectURL(file);
      link.download = `obop-business-${job.id}.tar`;
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 60000);
      setStatus(`Download started. Archive SHA-256 ${job.sha256}`);
      setJobId("");
    } catch (e) {
      if (run === current.current) {
        setStatus("");
        setError(e instanceof Error ? e.message : "Could not download the archive.");
      }
    } finally {
      if (run === current.current) setBusy(false);
    }
  }

  if (!available) return null;
  return (
    <section className="stack" lang="en" aria-labelledby={title}>
      <h3 id={title} className="overline">
        Business export
      </h3>
      <p className="hint">
        Download records, attached files, activity logs and app definitions. The TAR archive
        includes private information and is unencrypted. Store it somewhere safe.
      </p>
      <p className="hint">
        Start within five minutes of signing in. The download stays available in this session for
        two hours.
      </p>
      <div className="row">
        <Button disabled={busy} onClick={() => void download()}>
          {jobId ? "Retry download" : "Export business"}
        </Button>
        {jobId && !busy && (
          <Button
            variant="ghost"
            onClick={() => {
              setJobId("");
              setError("");
            }}
          >
            Start over
          </Button>
        )}
      </div>
      <p className="hint" role="status">
        {status}
      </p>
      {error && (
        <Notice tone="warning" title="Export interrupted">
          {error}
        </Notice>
      )}
    </section>
  );
}
