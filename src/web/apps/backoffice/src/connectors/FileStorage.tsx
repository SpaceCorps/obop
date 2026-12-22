import { useState } from "react";
import { Badge, t } from "@obop/ui";
import { sentText } from "../approvals/sent.ts";
import type { Reply } from "../api.ts";
import { useData, useRows } from "../data.tsx";
import { serverMessage } from "../serverMessage.ts";
import { Button, Notice, Skeleton } from "../ui.tsx";

/* The File storage page (D113): an administrator picks which connected place keeps the pictures and
   files people upload. The places and the choice are the model `file_place` of the module `files`;
   this page only calls its commands (check, use, move_files). */

type Place = {
  id: string;
  name: string;
  kind: "obop" | "google_drive" | "microsoft" | "s3";
  state: "ready" | "not_connected" | "error";
  detail: string;
  in_use: boolean;
  older_files: boolean;
};

const kindText = (k: Place["kind"]) =>
  k === "obop"
    ? t(
        "The server’s own storage. Only people with the right permission in obop can open the files.",
      )
    : k === "google_drive"
      ? t(
          "The workspace drive of the connected Google account. Files keep their names, in the folder “obop files”.",
        )
      : k === "microsoft"
        ? t(
            "A SharePoint site or a OneDrive of your Microsoft 365. Files keep their names, in the folder “obop files”.",
          )
        : t("An S3 bucket. obop encrypts every file before it goes there.");

const stateText = (s: Place["state"]) =>
  s === "ready" ? t("Ready") : s === "error" ? t("Problem") : t("Not connected");

/** The page: one card per place, with the one in use marked. */
export function FileStorage({
  goDrive,
  onConnectS3,
  onConnectMicrosoft,
}: {
  goDrive: () => void;
  onConnectS3: () => void;
  onConnectMicrosoft: () => void;
}) {
  const d = useData();
  const { rows, loaded, error, reload } = useRows("file_place");
  const [busy, setBusy] = useState("");
  const [left, setLeft] = useState<number | null>(null);
  const [message, setMessage] = useState<{
    tone: "success" | "danger" | "info";
    text: () => string; // how to word it, called each time it is drawn (D9)
  } | null>(null);

  if (error) return <Notice tone="danger">{serverMessage(error)}</Notice>;
  if (!loaded) return <Skeleton rows={4} cols={2} />;
  const places = rows as unknown as Place[];
  const older = places.filter((p) => p.older_files);

  /** Say what went wrong or that a person has to approve; false when the command ran. */
  const stopped = (r: Reply): boolean => {
    if (r.kind === "ok") return false;
    setMessage(
      r.kind === "approval"
        ? { tone: "info", text: sentText }
        : { tone: "danger", text: () => serverMessage(r.message) },
    );
    return true;
  };

  async function check(p: Place) {
    setBusy(`check ${p.id}`);
    setMessage(null);
    const r = await d.run("file_place.check", { id: p.id });
    setBusy("");
    if (stopped(r)) return;
    setMessage({
      tone: "success",
      text: () =>
        t("{place} works: a test file was stored, read back and deleted.", { place: p.name }),
    });
  }

  async function choose(p: Place) {
    const text =
      p.kind === "google_drive"
        ? t(
            "Keep new files in Google Drive? Everybody who can open that drive can read every file uploaded to obop, contracts and staff documents too, whatever their permissions in obop. A file changed in Drive no longer opens in obop. Older files stay where they are until you move them.",
          )
        : p.kind === "microsoft"
          ? t(
              "Keep new files in Microsoft 365? Everybody who can open that site can read every file uploaded to obop, contracts and staff documents too, whatever their permissions in obop. A file changed there may no longer open in obop. Older files stay where they are until you move them.",
            )
          : t(
              "Keep new files in {place}? Older files stay where they are and still open, until you move them.",
              { place: p.name },
            );
    if (!(await d.confirm(text, t("Keep files here"), t("Cancel")))) return;
    setBusy(`use ${p.id}`);
    setMessage(null);
    const r = await d.run("file_place.use", { id: p.id });
    setBusy("");
    if (stopped(r)) return;
    await reload();
    setMessage({
      tone: "success",
      text: () => t("New files are now kept in {place}.", { place: p.name }),
    });
  }

  async function move(p: Place) {
    setBusy(`move ${p.id}`);
    setMessage(null);
    let moved = 0;
    // Each call works for some seconds; what is moved stays moved when one fails.
    for (;;) {
      const r = await d.run("file_place.move_files", { id: p.id });
      if (stopped(r)) break;
      const v = (r.kind === "ok" ? r.value : {}) as { moved?: number; left?: number };
      moved += v.moved ?? 0;
      setLeft(v.left ?? 0);
      if (!v.left || !v.moved) {
        const total = moved;
        setMessage({
          tone: "success",
          text: () => t("Files moved: {count}.", { count: total }),
        });
        break;
      }
    }
    setLeft(null);
    setBusy("");
    await reload();
  }

  return (
    <div className="cx-page">
      <div className="cx-head">
        <h2>{t("Where uploaded files are kept")}</h2>
        <div className="actionrow">
          <Button onClick={onConnectMicrosoft}>{t("Connect Microsoft 365")}</Button>
          <Button onClick={onConnectS3}>{t("Connect an S3 bucket")}</Button>
        </div>
      </div>
      <p className="hint">
        {t(
          "Pictures and files from every app go to the place you choose here. Small previews of pictures always stay in obop.",
        )}
      </p>
      {message && <Notice tone={message.tone}>{message.text()}</Notice>}
      <ul className="cx-cards">
        {places.map((p) => (
          <li key={p.id} className="cx-card">
            <header>
              <h3>{p.name}</h3>
              <span className="cx-badges">
                {p.in_use && <Badge tone="info">{t("In use")}</Badge>}
                <Badge
                  tone={
                    p.state === "ready" ? "success" : p.state === "error" ? "danger" : "neutral"
                  }
                >
                  {stateText(p.state)}
                </Badge>
              </span>
            </header>
            <p>{kindText(p.kind)}</p>
            {p.detail && <p className="hint">{p.detail}</p>}
            {p.older_files && <p className="hint">{t("Older files may still be here.")}</p>}
            {p.in_use && p.state !== "ready" && (
              <p className="cx-err">
                {t("Uploads fail and files here do not open until this place is connected again.")}
              </p>
            )}
            <footer className="actionrow">
              {p.kind === "google_drive" && p.state !== "ready" && (
                <Button variant="primary" onClick={goDrive}>
                  {t("Set up")}
                </Button>
              )}
              {!p.in_use && p.state === "ready" && (
                <Button
                  variant="primary"
                  loading={busy === `use ${p.id}`}
                  disabled={!!busy}
                  onClick={() => void choose(p)}
                >
                  {t("Keep files here")}
                </Button>
              )}
              {p.in_use && p.state === "ready" && (p.kind !== "obop" || older.length > 0) && (
                <Button
                  loading={busy === `move ${p.id}`}
                  disabled={!!busy}
                  onClick={() => void move(p)}
                >
                  {t("Move older files here")}
                </Button>
              )}
              {p.kind !== "obop" && p.state === "ready" && (
                <Button
                  loading={busy === `check ${p.id}`}
                  disabled={!!busy}
                  onClick={() => void check(p)}
                >
                  {t("Check")}
                </Button>
              )}
            </footer>
            {busy === `move ${p.id}` && (
              <p className="hint" role="status">
                {left === null
                  ? t("Moving files. Keep this page open.")
                  : t("Moving files. Keep this page open. Still to move: {count}.", {
                      count: left,
                    })}
              </p>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}
