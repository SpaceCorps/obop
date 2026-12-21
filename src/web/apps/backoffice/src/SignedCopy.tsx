import { useEffect, useRef, useState } from "react";
import { Badge, Button, t } from "@obop/ui";
import { search, type Row } from "./api.ts";
import { useData } from "./data.tsx";
import { instantShort } from "./format.ts";
import { useLeaveHold } from "./leaveGuard.ts";
import { serverMessage } from "./serverMessage.ts";
import { SignLinkDialog } from "./SignLinks.tsx";
import {
  COPY_CREATE,
  COPY_MODEL,
  COPY_UPDATE,
  copyStatus,
  madeCopyLink,
  revokeBody,
  type CopyStatus,
  type MadeLink,
} from "./signLinks.ts";
import { isDocumentRequest } from "./workflow.ts";

/* The signed copy of a Document (docs/SIGN.md "The signed copy"): on a signed request about a
   Document, a person with the right to make the links (`sign.manager`, read from `via_action` as for
   signing links) presses "Link to signed copy". The server makes the link only when every request
   about the Document is signed (it says why not otherwise), keeps a hash of it and returns it once;
   the dialog of the signing link shows it, worded for the copy. The links of the Document are listed
   under the request with a Revoke button. */

/** The button of the record panel of a signed request about a Document. */
export function SignedCopyAction({ row, disabled }: { row: Row; disabled?: boolean }) {
  const d = useData();
  const model = d.models.get(COPY_MODEL)?.model;
  const [busy, setBusy] = useState(false);
  const [made, setMade] = useState<MadeLink | null>(null);
  useLeaveHold(
    busy
      ? {
          message: t(
            "The link to the signed copy is still being made. If you leave now, you will not see it and will have to make another one. Leave anyway?",
          ),
          leave: t("Leave anyway"),
          stay: t("Stay"),
          whenUnsaved: t(
            "You have unsaved changes, and the link to the signed copy is still being made. If you leave now, the changes are discarded and you will not see the link. Leave anyway?",
          ),
        }
      : null,
  );
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  if (!model?.via_action) return null;
  if (!isDocumentRequest(row) || String(row.state ?? "") !== "signed") return null;

  async function create() {
    if (busy || disabled) return;
    setBusy(true);
    const r = await d.run(COPY_CREATE, { document_id: row.document_id });
    if (!alive.current) {
      if (r.kind === "ok")
        d.notify(
          t(
            "A link to the signed copy was made, but you left before it was shown. It cannot be shown again. Revoke it and make another one.",
          ),
          "error",
        );
      return;
    }
    setBusy(false);
    if (r.kind === "ok") {
      const m = madeCopyLink(r.value, location.origin);
      if (m) setMade(m);
      else
        d.notify(
          t(
            "A link to the signed copy was made, but the server's answer was not a link this page can show, so nobody has it. Revoke it and make another one.",
          ),
          "error",
        );
    } else if (r.kind === "error") d.notify(serverMessage(r.message), "error");
  }

  return (
    <>
      <Button
        key="signed-copy"
        title={t(
          "Makes a link to the signed document with a certificate page that lists the signatures. It is shown once.",
        )}
        aria-disabled={busy || disabled ? true : undefined}
        loading={busy}
        onClick={() => void create()}
      >
        {t("Link to signed copy")}
      </Button>
      {made && <SignLinkDialog kind="copy" made={made} signer="" onClose={() => setMade(null)} />}
    </>
  );
}

const TONE = { active: "success", revoked: "neutral", expired: "warning" } as const;

function statusText(s: CopyStatus): string {
  return s === "active" ? t("Active") : s === "revoked" ? t("Revoked") : t("Expired");
}

/** The links to the signed copy of a request's Document, with Revoke. */
export function SignedCopyLinks({ request }: { request: Row }) {
  const d = useData();
  const model = d.models.get(COPY_MODEL)?.model;
  const doc = String(request.document_id ?? "");
  const [rows, setRows] = useState<Row[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  useEffect(() => {
    if (!model || !doc) return;
    let live = true;
    void search(d.token, COPY_MODEL, {
      filter: [{ field: "document_id", op: "eq", value: doc }],
      order: [{ field: "expires_at", dir: "desc" }],
      limit: 50,
    }).then((r) => {
      if (live) setRows("error" in r ? [] : r.rows);
    });
    return () => {
      live = false;
    };
  }, [d.token, doc, d.mutations, !!model]);
  if (!model || !rows || rows.length === 0) return null;

  async function revoke(row: Row) {
    const ok = await d.confirm(
      t("Revoke this link to the signed copy? Whoever holds it can no longer open the copy."),
      t("Revoke"),
      t("Keep it"),
    );
    if (!ok) return;
    setBusy(row.id);
    const r = await d.run(COPY_UPDATE, revokeBody(row.id, new Date()));
    setBusy(null);
    if (r.kind === "ok") d.notify(t("The link to the signed copy was revoked"));
    else if (r.kind === "error") d.notify(serverMessage(r.message), "error");
  }

  const now = Date.now();
  return (
    <section className="sign-links" aria-label={t("Links to the signed copy")}>
      <h3 className="overline">{t("Links to the signed copy")}</h3>
      <ul className="sign-link-list">
        {rows.map((r) => {
          const st = copyStatus(r, now);
          const ends = r.expires_at ? instantShort(r.expires_at) : null;
          return (
            <li key={r.id} className="sign-link-item">
              <div className="sign-link-head">
                <Badge tone={TONE[st]}>{statusText(st)}</Badge>
                <code className="hint">{r.id.slice(0, 8)}</code>
                {st !== "revoked" && model.can_update && (
                  <Button
                    size="sm"
                    variant="ghost"
                    className="danger-text"
                    disabled={busy !== null}
                    loading={busy === r.id}
                    aria-label={t("Revoke link to the signed copy {id}", { id: r.id.slice(0, 8) })}
                    onClick={() => void revoke(r)}
                  >
                    {t("Revoke")}
                  </Button>
                )}
              </div>
              {ends && (
                <dl className="sign-link-times">
                  <div>
                    <dt>{t("Expires")}</dt>
                    <dd>
                      <time dateTime={String(r.expires_at)} title={ends.full}>
                        {ends.text}
                      </time>
                    </dd>
                  </div>
                </dl>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
