// The folders of Documents in the sidebar (U155): each under its parent, with the number of
// documents in it and below; a click lists those documents. A folder's own page names its
// sub-folders. Folders are still edited under Configuration.
import { useEffect, useMemo, useState } from "react";
import { fmt, t } from "@obop/ui";
import { aggregate } from "../../api.ts";
import { useData, useRows } from "../../data.tsx";
import type { RecordExtProps } from "../../extensions.ts";
import { href, type Route } from "../../route.ts";
import { childrenOf, FOLDER, folderState, subtree, type Folders } from "./folders.ts";
import { DOCUMENT } from "./upload.ts";
import "./documents.css";

/** The documents filed directly in each folder, counted again after a write. */
function useCounts(): ReadonlyMap<string, number> {
  const d = useData();
  const [counts, setCounts] = useState<ReadonlyMap<string, number>>(new Map());
  useEffect(() => {
    let live = true;
    void aggregate(d.token, DOCUMENT, { group_by: [{ field: "folder_id" }] }).then((r) => {
      if (!live || "error" in r) return;
      setCounts(new Map(r.groups.map((g) => [String(g.key.folder_id ?? ""), g.count])));
    });
    return () => {
      live = false;
    };
  }, [d.token, d.mutations]);
  return counts;
}

export function FolderTree({ app, route }: { app: string; route: Route }) {
  const { locale } = useData();
  const { rows } = useRows(FOLDER);
  // Folders are in the order of the language's names.
  const children = useMemo(() => childrenOf(rows), [rows, locale]);
  const counts = useCounts();
  if (!rows.length) return null;
  const current = route.model === DOCUMENT ? route.st : "";
  return (
    <>
      <span className="overline side-label" aria-hidden="true">
        {t("Folders")}
      </span>
      <FolderList
        label={t("Folders")}
        parent=""
        app={app}
        children_={children}
        counts={counts}
        current={current}
        seen={new Set()}
      />
    </>
  );
}

function FolderList(p: {
  label?: string;
  parent: string;
  app: string;
  children_: Folders;
  counts: ReadonlyMap<string, number>;
  current: string;
  /** The folders above, so a loop of parents is drawn once. */
  seen: ReadonlySet<string>;
}) {
  const list = (p.children_.get(p.parent) ?? []).filter((r) => !p.seen.has(r.id));
  if (!list.length) return null;
  return (
    <ul className="folder-tree" aria-label={p.label}>
      {list.map((r) => {
        const ids = subtree(r.id, p.children_);
        const st = folderState(ids);
        const count = ids.reduce((n, id) => n + (p.counts.get(id) ?? 0), 0);
        return (
          <li key={r.id}>
            <a
              href={href({ app: p.app, model: DOCUMENT, st })}
              aria-current={p.current === st ? "page" : undefined}
            >
              <span className="folder-name">{String(r.name ?? "")}</span>
              {count > 0 && <span className="folder-count">{fmt.integer(count)}</span>}
            </a>
            <FolderList {...p} label={undefined} parent={r.id} seen={new Set([...p.seen, r.id])} />
          </li>
        );
      })}
    </ul>
  );
}

/** On a folder's page: its sub-folders, and the documents of the whole of it. */
export function FolderContents({ row }: RecordExtProps) {
  const d = useData();
  const { rows } = useRows(FOLDER);
  const children = useMemo(() => childrenOf(rows), [rows, d.locale]);
  const subs = children.get(row.id) ?? [];
  if (!subs.length) return null;
  const all = d.linkTo(DOCUMENT, { st: folderState(subtree(row.id, children)) });
  return (
    <div className="folder-contents">
      <p>
        {t("Sub-folders:")}{" "}
        {subs.map((s, i) => {
          const to = d.linkTo(FOLDER, { id: s.id });
          const label = String(s.name ?? "");
          return (
            <span key={s.id}>
              {i > 0 && ", "}
              {to ? <a href={to}>{label}</a> : label}
            </span>
          );
        })}
      </p>
      {all && <a href={all}>{t("Documents in this folder and below")}</a>}
    </div>
  );
}
