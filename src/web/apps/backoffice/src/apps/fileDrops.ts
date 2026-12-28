// A file dropped where nothing takes it is opened by the browser in place of the page, and what was
// typed is lost (U153). The back office refuses such a drop: a field or a drop zone that takes one
// has called preventDefault first, and is left alone.
import { useEffect } from "react";

export const draggedFiles = (e: DragEvent): boolean => !!e.dataTransfer?.types.includes("Files");

function refuse(e: DragEvent) {
  if (e.defaultPrevented || !draggedFiles(e)) return;
  // A native file input takes a drop on its own.
  if (e.target instanceof HTMLInputElement && e.target.type === "file") return;
  e.preventDefault();
  if (e.type === "dragover") e.dataTransfer!.dropEffect = "none";
}

export function useFileDropGuard(): void {
  useEffect(() => {
    window.addEventListener("dragover", refuse);
    window.addEventListener("drop", refuse);
    return () => {
      window.removeEventListener("dragover", refuse);
      window.removeEventListener("drop", refuse);
    };
  }, []);
}
