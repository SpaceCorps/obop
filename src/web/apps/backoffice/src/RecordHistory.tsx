import { useEffect, useState } from "react";
import { t, useI18n } from "@obop/ui";
import { call, type FieldMeta, type ModelMeta, type Row } from "./api.ts";
import { useData } from "./data.tsx";
import { integer, optionLabel } from "./format.ts";
import { fieldTitle, fieldTitleByName } from "./labels.ts";
import { Button, Icon } from "./ui.tsx";

type Scalar = string | boolean | number | null;
type Entry = {
  seq: number;
  at: string;
  op: string;
  actor: string;
  agent: boolean;
  changed: string[];
  values?: Record<string, { before?: Scalar; after?: Scalar }>;
};

function valueText(field: FieldMeta, value: Scalar | undefined): string | undefined {
  if (field.kind === "select" && typeof value === "string") return optionLabel(value, field);
  if (field.kind === "bool" && typeof value === "boolean") return value ? t("Yes") : t("No");
  if (field.kind === "number" && Number.isSafeInteger(value)) return integer(value);
  return undefined;
}

function changedField(name: string, entry: Entry, fields: FieldMeta[]) {
  const field = fields.find((f) => f.name === name);
  if (!field) return fieldTitleByName(name);
  const title = fieldTitle(field);
  const pair = entry.values?.[name];
  if (!pair || field.personal_data || field.masked || field.class === "secret") return title;
  const before = valueText(field, pair.before);
  const after = valueText(field, pair.after);
  if (before === undefined && after === undefined) return title;
  return `${title} (${before ?? "—"} → ${after ?? "—"})`;
}

function change(op: string) {
  switch (op) {
    case "create":
      return t("Created");
    case "transition":
      return t("Status changed");
    case "import":
      return t("Imported");
    case "erase":
      return t("Personal data erased");
    case "delete":
      return t("Deleted");
    default:
      return t("Updated");
  }
}

const size = 20;
type Props = { model: ModelMeta; row: Row };

export function RecordHistory({ model, row }: Props) {
  const [open, setOpen] = useState(false);
  return (
    <section className="fsec">
      <h3 className="fsec-head">
        <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
          <Icon name={open ? "chevron-down" : "chevron-right"} size={16} />
          {t("Change history")}
        </button>
      </h3>
      {open && <Changes model={model} row={row} />}
    </section>
  );
}

function Changes({ model, row }: Props) {
  const { token } = useData();
  const { locale } = useI18n();
  const [entries, setEntries] = useState<Entry[]>([]);
  const [after, setAfter] = useState<number>();
  const [more, setMore] = useState(false);
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(true);
  const [attempt, retry] = useState(0);
  useEffect(() => {
    setAfter(undefined);
    setEntries([]);
  }, [row, token]);
  useEffect(() => {
    let cancelled = false;
    setBusy(true);
    setFailed(false);
    void call(token, model.name + ".history", { id: row.id, limit: size + 1, after }).then(
      (reply) => {
        if (cancelled) return;
        setBusy(false);
        if (reply.kind !== "ok" || !Array.isArray(reply.value)) {
          setFailed(true);
          return;
        }
        const page = reply.value as Entry[];
        setEntries((prev) => [...(after ? prev : []), ...page.slice(0, size)]);
        setMore(page.length > size);
      },
    );
    return () => {
      cancelled = true;
    };
  }, [row, token, model.name, after, attempt]);
  return (
    <div className="stack" aria-busy={busy}>
      {entries.map((entry) => (
        <div className="field ro" key={entry.seq}>
          <div className="flabel">
            <time dateTime={entry.at}>{new Date(entry.at).toLocaleString(locale)}</time>
            {" · "}
            {entry.actor}
            {entry.agent && t(" (agent)")}
          </div>
          <div className="fvalue">
            {change(entry.op)}
            {entry.changed.length > 0 &&
              " · " +
                entry.changed.map((name) => changedField(name, entry, model.fields)).join(", ")}
          </div>
        </div>
      ))}
      {busy ? (
        <p role="status">{t("Loading…")}</p>
      ) : failed ? (
        <p role="alert">
          {t("Could not load the change history.")}{" "}
          <Button type="button" onClick={() => retry(attempt + 1)}>
            {t("Try again")}
          </Button>
        </p>
      ) : more ? (
        <Button type="button" onClick={() => setAfter(entries.at(-1)?.seq)}>
          {t("Show older changes")}
        </Button>
      ) : (
        !entries.length && <p className="hint">{t("No changes recorded yet.")}</p>
      )}
    </div>
  );
}
