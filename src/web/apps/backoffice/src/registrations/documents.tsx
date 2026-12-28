// The Documents app and the Google Drive connected to the instance (D60): a "Google Drive" page in
// the sidebar while a Drive is connected (or the way to connect one, for who may), and on the
// Documents list the button to import a file from it, which opens the new record form with its values.
// The list also takes files from the computer (U153): "Upload" or a drop; one file opens the new
// form with it, several are added together (apps/documents/UploadDocuments.tsx).
import { Suspense, lazy, useEffect, useRef, useState, type MutableRefObject } from "react";
import { Button, Skeleton, t, tx } from "@obop/ui";
import { FILE_ACCEPT, uploadBlob } from "../blobs.ts";
import { useData, useRows } from "../data.tsx";
import {
  DriveBrowser,
  DriveLibrary,
  setPendingDriveDefaults,
  takePendingDriveDefaults,
  useDriveStatus,
} from "../DriveBrowser.tsx";
import {
  registerAppPages,
  registerModelPage,
  registerRecordExtension,
  type AppPagesResult,
  type ModelPageProps,
} from "../extensions.ts";
import { ModelPage, type ModelPageApi } from "../ModelPage.tsx";
import { encodeState, type ViewState } from "../query.ts";
import { titleFromFileName } from "../inputs/display.ts";
import { href } from "../route.ts";
import type { App } from "../Chrome.tsx";
import { draggedFiles } from "../apps/fileDrops.ts";
import { ATTACHMENT, maxBytes, tooLarge, uploadProblem } from "../apps/documents/upload.ts";
import { FolderContents, FolderTree } from "../apps/documents/FolderTree.tsx";
import {
  childrenOf,
  chosenFolder,
  FOLDER,
  isFolderSearch,
  wholeFolder,
} from "../apps/documents/folders.ts";
import { EmptyState } from "../ui.tsx";
import "../apps/documents/documents.css";

const UploadDocuments = lazy(() => import("../apps/documents/UploadDocuments.tsx"));

/** The route name of the Google Drive page inside the Documents app. */
const DRIVE = "drive";
const DOCUMENT = "documents_document";
/** What a file brought in from the Drive starts as. */
const FROM_DRIVE = { kind: "contract", confidentiality: "internal" };

/** `documents_document.attachment` when the app's documents have that file field, else "". */
function driveFieldOf(app: App): string {
  return app.module.models.some(
    (m) =>
      m.name === DOCUMENT && m.fields.some((f) => f.name === "attachment" && f.kind === "file"),
  )
    ? `${DOCUMENT}.attachment`
    : "";
}

registerAppPages("documents", {
  use: (ctx) => {
    const driveField = ctx ? driveFieldOf(ctx.app) : "";
    const { may, canSetUp, known } = useDriveStatus(ctx?.token ?? "", !!driveField && !!ctx?.ready);
    if (!ctx) return {};
    // The folders in the sidebar, while documents can be filed in them (U155).
    const tree: AppPagesResult = ctx.app.module.models.some((m) => m.name === FOLDER)
      ? {
          navTree: <FolderTree app={ctx.app.id} route={ctx.route} />,
          treeCurrent: ctx.route.model === DOCUMENT && isFolderSearch(ctx.route.st),
        }
      : {};
    if (!driveField) return tree;
    // Until the answer is in, the Drive's address is neither its page nor a page that is missing.
    if (ctx.route.model === DRIVE && !known)
      return {
        ...tree,
        page: (
          <section className="main panel" aria-busy="true" aria-label={t("Loading")}>
            <Skeleton rows={8} cols={4} />
          </section>
        ),
      };
    // Connecting is done once: it stands where the Drive's page will, not in the daily toolbar.
    if (canSetUp) {
      const label = t("Connect Google Drive");
      const to = href({ app: "connectors", model: "google_drive" });
      return { ...tree, navMain: [{ key: "connect-drive", label, href: to, current: false }] };
    }
    if (!may) return tree;
    const onDrive = ctx.route.model === DRIVE;
    return {
      ...tree,
      navMain: [
        {
          key: DRIVE,
          label: t("Google Drive"),
          href: href({ app: ctx.app.id, model: DRIVE }),
          title: t("The files and folders of the Drive connected to this instance."),
          current: onDrive,
        },
      ],
      page: onDrive ? (
        <DriveLibrary
          token={ctx.token}
          field={driveField}
          onPicked={(v) => {
            setPendingDriveDefaults(v);
            ctx.go({ app: "documents", model: DOCUMENT, id: "new" });
          }}
        />
      ) : null,
    };
  },
});

/** Keeps the page's "new record" call for an upload that finishes after the render. */
function Bind({ api, into }: { api: ModelPageApi; into: MutableRefObject<ModelPageApi | null> }) {
  useEffect(() => {
    into.current = api;
  });
  return null;
}

/** Call `take` with files dropped on the page while `on`, unless a field or a dialog has them. */
function useDropZone(on: boolean, take: (files: File[]) => void): boolean {
  const [dragging, setDragging] = useState(false);
  const takes = useRef(take);
  useEffect(() => {
    takes.current = take;
  });
  useEffect(() => {
    if (!on) return;
    const mine = (e: DragEvent) =>
      !e.defaultPrevented && draggedFiles(e) && !document.querySelector('[role="dialog"]');
    const over = (e: DragEvent) => {
      if (!mine(e)) return;
      e.preventDefault();
      e.dataTransfer!.dropEffect = "copy";
      setDragging(true);
    };
    // No target to go to: the files left the window.
    const leave = (e: DragEvent) => {
      if (!e.relatedTarget) setDragging(false);
    };
    const drop = (e: DragEvent) => {
      setDragging(false);
      if (!mine(e)) return;
      e.preventDefault();
      takes.current([...e.dataTransfer!.files]);
    };
    document.addEventListener("dragover", over);
    document.addEventListener("dragleave", leave);
    document.addEventListener("drop", drop);
    return () => {
      document.removeEventListener("dragover", over);
      document.removeEventListener("dragleave", leave);
      document.removeEventListener("drop", drop);
      setDragging(false);
    };
  }, [on]);
  return dragging;
}

/** The Documents list, with the buttons that bring files in: from the computer or a Drive. */
function DocumentsPage(p: ModelPageProps) {
  const d = useData();
  const [drive, setDrive] = useState(false);
  const driveField = p.model.fields.some((f) => f.name === "attachment" && f.kind === "file")
    ? `${p.model.name}.attachment`
    : "";
  const { may } = useDriveStatus(d.token, !!driveField);
  const canUpload = !!driveField && p.model.can_create;
  const page = useRef<ModelPageApi | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const [batch, setBatch] = useState<File[] | null>(null);
  const [progress, setProgress] = useState<number | null>(null);
  const shown = useRef(true);
  useEffect(() => {
    shown.current = true;
    return () => {
      shown.current = false;
    };
  }, []);

  async function take(files: File[]) {
    if (!files.length) return;
    if (files.length > 1) return setBatch(files);
    const file = files[0]!;
    const max = maxBytes(p.model);
    if (file.size > max) return d.notify(tooLarge(max)(), "error");
    setProgress(0);
    const r = await uploadBlob(d.token, ATTACHMENT, file, setProgress).promise;
    if (!shown.current) return;
    setProgress(null);
    if ("ok" in r)
      page.current?.openNew({ attachment: r.ok.id, title: titleFromFileName(file.name) });
    else if (r.status !== -1) d.notify(uploadProblem(r, max)(), "error");
  }
  const dragging = useDropZone(canUpload && !p.route.id, (files) => void take(files));
  // The folder shown (the sidebar's tree): new and uploaded documents start in it (U155).
  const folders = useRows(FOLDER, !!d.models.get(FOLDER)).rows;
  const folder = chosenFolder(p.route.st, childrenOf(folders));
  // Only a search that is the folder and nothing else says that the folder is empty.
  const noMatch = (s: ViewState) =>
    wholeFolder(encodeState(s), childrenOf(folders)) ? (
      <EmptyState
        icon="documents"
        title={t("Nothing in {folder} or its sub-folders yet", {
          folder: d.refText(FOLDER, folder),
        })}
        action={
          p.model.can_create
            ? { label: t("Add document"), onClick: () => page.current?.openNew() }
            : undefined
        }
      />
    ) : null;

  return (
    <>
      <ModelPage
        {...p}
        // A file imported on the Drive page opens the new record form with its values.
        takeNewDefaults={() => {
          const v = takePendingDriveDefaults();
          const at = folder ? { folder_id: folder } : null;
          return v ? { ...at, ...v, ...FROM_DRIVE } : at;
        }}
        noMatch={noMatch}
        actions={
          canUpload
            ? [
                {
                  // The button, not the "uploaded" that "Upload" alone means elsewhere.
                  label: tx("button", "Upload"),
                  icon: "upload",
                  onSelect: () => input.current?.click(),
                },
              ]
            : undefined
        }
        extra={
          may &&
          driveField && (
            <Button icon="documents" onClick={() => setDrive(true)}>
              {t("From Google Drive")}
            </Button>
          )
        }
        after={(api) => (
          <>
            <Bind api={api} into={page} />
            {drive && (
              <DriveBrowser
                token={d.token}
                field={driveField}
                onClose={() => setDrive(false)}
                onPicked={(v) => {
                  setDrive(false);
                  api.openNew({ ...v, ...FROM_DRIVE });
                }}
              />
            )}
          </>
        )}
      />
      {canUpload && (
        <input
          ref={input}
          type="file"
          multiple
          hidden
          tabIndex={-1}
          accept={FILE_ACCEPT}
          onChange={(e) => {
            const files = [...(e.target.files ?? [])];
            e.target.value = "";
            void take(files);
          }}
        />
      )}
      {dragging && (
        <div className="drop-zone">
          <span className="panel">{t("Drop files to add documents")}</span>
        </div>
      )}
      {progress !== null && (
        <p className="upload-status" role="status">
          {t("Uploading… {percent}%", { percent: Math.round(progress * 100) })}
        </p>
      )}
      {batch && (
        <Suspense>
          <UploadDocuments
            files={batch}
            model={p.model}
            folder={folder}
            onClose={() => setBatch(null)}
          />
        </Suspense>
      )}
    </>
  );
}

registerModelPage(DOCUMENT, DocumentsPage);
registerRecordExtension(FOLDER, { panels: [FolderContents] });
