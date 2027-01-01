import { useEffect, useRef, useState, type PointerEvent } from "react";
import { Button, Dialog, Textarea, t } from "@obop/ui";
import { getCoreVersion } from "../api.ts";
import { repository } from "./releases.ts";
import { capture, copyPicture, issueLink, paint, type Mark } from "./capture.ts";
import "./report.css";

export default function Report({ onClose }: { onClose: () => void }) {
  const [image, setImage] = useState<HTMLCanvasElement | null>();
  const [zoom, setZoom] = useState(false);
  const [removed, setRemoved] = useState(false);
  const [comment, setComment] = useState("");
  const [tool, setTool] = useState<Mark["tool"]>("select");
  const [marks, setMarks] = useState<Mark[]>([]);
  const [copy, setCopy] = useState<"idle" | "copied" | "failed">("idle");
  const canvas = useRef<HTMLCanvasElement>(null);
  const active = useRef<Mark | null>(null);
  useEffect(() => {
    let live = true;
    const finish = (picture: HTMLCanvasElement | null) => {
      if (live) setImage(picture);
      live = false;
      clearTimeout(timer);
    };
    const timer = setTimeout(() => finish(null), 10000);
    void capture().then(finish, () => finish(null));
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, []);
  useEffect(() => {
    if (canvas.current && image) paint(canvas.current, image, marks);
  }, [image, marks]);
  function point(e: PointerEvent<HTMLCanvasElement>) {
    const c = e.currentTarget,
      r = c.getBoundingClientRect();
    return {
      x: ((e.clientX - r.left) * c.width) / r.width,
      y: ((e.clientY - r.top) * c.height) / r.height,
    };
  }
  function move(e: PointerEvent<HTMLCanvasElement>) {
    const mark = active.current;
    if (!mark || !image || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
    if (mark.tool === "draw") mark.points.push(point(e));
    else mark.points[1] = point(e);
    paint(e.currentTarget, image, [...marks, mark]);
  }
  async function copyImage() {
    if (!canvas.current) return;
    try {
      await copyPicture(canvas.current);
      setCopy("copied");
    } catch {
      setCopy("failed");
    }
  }
  function download() {
    const link = document.createElement("a");
    link.href = canvas.current!.toDataURL("image/png");
    link.download = "screenshot.png";
    link.click();
  }
  // Capture before the dialog or its backdrop can appear in the screenshot.
  if (image === undefined) return null;
  const url = issueLink(comment, getCoreVersion());
  const long = url.length > 8000;
  return (
    <Dialog
      size="lg"
      className="bug-report"
      title={t("Report a bug")}
      onClose={onClose}
      footer={
        <>
          <p className="bug-warning" id="public-report">
            {t(
              "Issues published on {repo} are public. Sharing cannot be undone. Remove or hide sensitive information first.",
              { repo: repository },
            )}
          </p>
          <Button onClick={onClose}>{t("Close")}</Button>
          <Button
            aria-describedby="public-report"
            variant="primary"
            disabled={!comment.trim() || long}
            onClick={() => {
              if (image) void copyImage();
              window.open(url, "_blank", "noopener,noreferrer");
            }}
          >
            {image ? t("Copy screenshot and open GitHub") : t("Open GitHub")}
          </Button>
        </>
      }
    >
      <div className="stack gap-md">
        {image ? (
          <>
            <div className="bug-tools">
              {(["select", "draw", "redact"] as const).map((mode) => (
                <Button
                  key={mode}
                  size="sm"
                  aria-pressed={tool === mode}
                  variant={tool === mode ? "primary" : "secondary"}
                  onClick={() => setTool(mode)}
                >
                  {mode === "select" ? t("Select area") : mode === "draw" ? t("Draw") : t("Redact")}
                </Button>
              ))}
              <Button
                size="sm"
                icon="undo"
                disabled={!marks.length}
                onClick={() => {
                  setMarks(marks.slice(0, -1));
                  setCopy("idle");
                }}
              >
                {t("Undo")}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                onClick={() => {
                  setImage(null);
                  setRemoved(true);
                  setMarks([]);
                }}
              >
                {t("Remove screenshot")}
              </Button>
            </div>
            <div className={zoom ? "bug-preview zoom" : "bug-preview"}>
              <canvas
                width={image.width}
                height={image.height}
                ref={canvas}
                aria-label={t("Screenshot preview")}
                onPointerDown={(e) => {
                  if (e.button !== 0 || active.current) return;
                  setCopy("idle");
                  e.currentTarget.setPointerCapture(e.pointerId);
                  active.current = { tool, points: [point(e)] };
                }}
                onPointerMove={move}
                onPointerUp={(e) => {
                  if (!active.current || !e.currentTarget.hasPointerCapture(e.pointerId)) return;
                  move(e);
                  setMarks([...marks, active.current]);
                  active.current = null;
                }}
                onLostPointerCapture={(e) => {
                  active.current = null;
                  paint(e.currentTarget, image, marks);
                }}
              />
            </div>
            <div className="bug-tools">
              <p className="hint" role="status">
                {copy === "failed"
                  ? t("Copy failed. Download the image and attach it on GitHub.")
                  : copy === "copied"
                    ? t("Copied. Paste the screenshot into the GitHub issue.")
                    : t("Paste the copied screenshot into the issue on GitHub.")}
              </p>
              <Button size="sm" variant="ghost" aria-pressed={zoom} onClick={() => setZoom(!zoom)}>
                {zoom ? t("Fit screenshot") : t("Zoom in")}
              </Button>
              <Button size="sm" variant="ghost" onClick={() => void copyImage()}>
                {t("Copy image")}
              </Button>
              <Button size="sm" variant="ghost" onClick={download}>
                {t("Download")}
              </Button>
            </div>
          </>
        ) : (
          <p className="hint">
            {removed
              ? t("Screenshot removed.")
              : t("Could not capture the page. You can still send a text report.")}
          </p>
        )}
        <Textarea
          label={t("What went wrong?")}
          rows={3}
          value={comment}
          required
          onChange={(e) => setComment(e.target.value)}
        />
        {long && <p role="alert">{t("Shorten the comment to open it on GitHub.")}</p>}
      </div>
    </Dialog>
  );
}
