import { useState } from "react";
import { Button, CopyButton, Dialog, Input, Notice, Select, Textarea, t } from "@obop/ui";
import type { Source } from "./model.ts";
import { useData } from "../data.tsx";
import { call } from "../api.ts";

export function Connect({
  sources,
  close,
  refresh,
}: {
  sources: Source[];
  close: () => void;
  refresh: () => void;
}) {
  const d = useData();
  const [id, choose] = useState(sources[0]?.id ?? "");
  const [title, name] = useState("");
  const [origin, site] = useState("");
  const [secret, show] = useState("");
  const [error, fail] = useState("");
  const [action, confirm] = useState("");
  const [busy, working] = useState(false);
  const [sample, update] = useState('{"kind":"event","name":"page_view"}');
  const src = sources.find((s) => s.id === id);
  const url = location.origin + "/hooks/observe/" + id;
  const select = (key: string) => {
    choose(key);
    show("");
    fail("");
    confirm("");
  };
  async function send(op: string) {
    working(true);
    fail("");
    try {
      let result;
      if (op === "create") {
        const host = origin.trim() ? new URL(origin.trim()) : null;
        if (
          host &&
          (!["http:", "https:"].includes(host.protocol) ||
            host.pathname !== "/" ||
            host.search ||
            host.hash ||
            host.username ||
            host.password)
        )
          throw new Error(t("Enter an origin without a path."));
        result = await d.run("observation_source.create", {
          title: title.trim(),
          origin: host?.origin ?? "",
        });
      } else if (op === "pause") {
        result = await d.run("observation_source.update", { id, paused: !src?.paused });
      } else {
        result = await call(
          d.token,
          "observation." + op,
          op === "ingest" ? { source: id, sample: JSON.parse(sample) as unknown } : { source: id },
        );
      }
      if (result.kind !== "ok") {
        fail(result.kind === "error" ? result.message : t("Sent for approval."));
        return;
      }
      const body = result.value as { id: string; write_key: string };
      if (op === "create") {
        select(body.id);
        name("");
        site("");
      }
      if (op === "rotate" || op === "revoke") {
        show(body.write_key ?? "");
        confirm("");
      }
      if (op === "ingest") d.notify(t("Sample received."));
      refresh();
    } catch (e) {
      fail(String(e));
    } finally {
      working(false);
    }
  }
  return (
    <Dialog
      size="lg"
      title={t("Connect a source")}
      onClose={close}
      footer={<Button onClick={close}>{t("Done")}</Button>}
    >
      <div className="obs-stack">
        <Select label={t("Project")} value={id} onChange={(e) => select(e.target.value)}>
          <option value="">{t("New source")}</option>
          {sources.map((s) => (
            <option key={s.id} value={s.id}>
              {s.title}
            </option>
          ))}
        </Select>
        {!src ? (
          <>
            <Input label={t("Project name")} value={title} onChange={(e) => name(e.target.value)} />
            <Input
              label={t("Website origin (optional)")}
              placeholder="https://example.com"
              value={origin}
              onChange={(e) => site(e.target.value)}
            />
            <p className="hint">
              {t(
                "Leave blank for server-only data. Browser submissions are public and marked as web.",
              )}
            </p>
            <Button
              variant="primary"
              disabled={!title.trim()}
              loading={busy}
              onClick={() => void send("create")}
            >
              {t("Create source")}
            </Button>
          </>
        ) : (
          <>
            <div className="obs-row">
              <strong>{src.origin || t("Server only")}</strong>
              <Button disabled={busy} onClick={() => void send("pause")}>
                {src.paused ? t("Resume collection") : t("Pause collection")}
              </Button>
            </div>
            {src.origin && (
              <>
                <Textarea
                  readOnly
                  label={t("Website snippet")}
                  rows={3}
                  value={
                    '<script defer referrerpolicy="no-referrer" src="' +
                    location.origin +
                    '/hooks/observe.js" data-source="' +
                    id +
                    '"></script>'
                  }
                />
                <p className="hint">
                  {t("Records page_view on load. Send custom events after the script loads.")}
                </p>
                <code>obopObserve.event("signup_completed")</code>
              </>
            )}
            <Input label={t("Server endpoint · POST")} readOnly value={url} />
            <p className="hint">
              {t("Send JSON with a bearer write key. Keep it on your server.")}
            </p>
            <div className="obs-row">
              {action ? (
                <>
                  <strong>{t("The current key will stop working.")}</strong>
                  <Button onClick={() => confirm("")}>{t("Cancel")}</Button>
                  <Button loading={busy} onClick={() => void send(action)}>
                    {t("Confirm")}
                  </Button>
                </>
              ) : (
                <>
                  <Button onClick={() => confirm("rotate")}>{t("Issue new key")}</Button>
                  <Button onClick={() => confirm("revoke")}>{t("Revoke key")}</Button>
                </>
              )}
            </div>
            {secret && (
              <div className="obs-row">
                <Input
                  className="grow"
                  readOnly
                  label={t("Write key · shown once")}
                  value={secret}
                />
                <CopyButton text={secret} label={t("Copy key")} />
              </div>
            )}
            <Textarea
              label={t("Record a sample (JSON)")}
              value={sample}
              onChange={(e) => update(e.target.value)}
              rows={3}
            />
            <Button disabled={busy || src.paused} onClick={() => void send("ingest")}>
              {t("Record sample")}
            </Button>
          </>
        )}
        {error && <Notice tone="danger">{error}</Notice>}
      </div>
    </Dialog>
  );
}
