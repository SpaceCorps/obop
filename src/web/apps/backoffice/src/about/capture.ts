import { snapdom } from "@zumer/snapdom";
import { project } from "./releases.ts";

export function issueLink(comment: string, version: string) {
  const url = new URL(project + "/issues/new");
  const text = comment.trim();
  url.searchParams.set("title", "[Bug] " + Array.from(text.split("\n")[0]).slice(0, 100).join(""));
  url.searchParams.set("body", text + (version ? "\n\nCore version: " + version : ""));
  return url.href;
}

export async function capture() {
  const page = document.documentElement;
  const width = page.clientWidth;
  const height = Math.min(page.scrollHeight, Math.max(6400, innerHeight));
  const result = await snapdom(page, {
    clip:
      height > innerHeight
        ? { x: 0, y: Math.min(scrollY, page.scrollHeight - height), width, height }
        : "viewport",
    exclude:
      "input, textarea, select, [contenteditable], [data-private], [role=tooltip], iframe, video",
    dpr: Math.min(
      devicePixelRatio || 1,
      2,
      2560 / width,
      6400 / height,
      Math.sqrt(9_000_000 / (width * height)),
    ),
    backgroundColor: getComputedStyle(document.body).backgroundColor,
  });
  const canvas = await result.toCanvas();
  // Refuse an unreadable or empty canvas before the reporter starts annotating.
  if (!canvas.width || !canvas.height) throw new Error("empty capture");
  canvas.getContext("2d")!.getImageData(0, 0, 1, 1);
  return canvas;
}

export type Point = { x: number; y: number };
export type Mark = { tool: "draw" | "select" | "redact"; points: Point[] };

export function paint(target: HTMLCanvasElement, original: HTMLCanvasElement, marks: Mark[]) {
  const ctx = target.getContext("2d")!;
  ctx.drawImage(original, 0, 0);
  ctx.strokeStyle = getComputedStyle(target).getPropertyValue("--danger-ink").trim();
  ctx.lineWidth = Math.max(3, original.width / 380);
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  for (const { tool, points } of marks) {
    const a = points[0],
      b = points[points.length - 1];
    if (tool === "draw") {
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      for (const point of points) ctx.lineTo(point.x, point.y);
      ctx.stroke();
    } else if (tool === "select") {
      ctx.strokeRect(a.x, a.y, b.x - a.x, b.y - a.y);
    } else {
      // Opaque, pixel-aligned overpaint, never a CSS mask or a reversible overlay.
      ctx.fillStyle = "black";
      const x = Math.floor(Math.min(a.x, b.x)),
        y = Math.floor(Math.min(a.y, b.y));
      ctx.fillRect(x, y, Math.ceil(Math.max(a.x, b.x)) - x, Math.ceil(Math.max(a.y, b.y)) - y);
    }
  }
}

export function copyPicture(canvas: HTMLCanvasElement) {
  const png = new Promise<Blob>((resolve, reject) =>
    canvas.toBlob(
      (blob) => (blob ? resolve(blob) : reject(new Error("PNG export failed"))),
      "image/png",
    ),
  );
  return navigator.clipboard.write([new ClipboardItem({ "image/png": png })]);
}
