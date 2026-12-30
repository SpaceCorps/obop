import { useMemo, useRef, useState } from "react";
import {
  Button,
  Dialog,
  Input,
  Notice,
  Select,
  Textarea,
  fmt,
  inSentence,
  msg,
  t,
  useWorded,
} from "@obop/ui";
import type { FieldMeta, ModelMeta } from "../api.ts";
import { useData, useRows } from "../data.tsx";
import { readPref, writePref } from "../favorites.ts";
import { optionLabel } from "../format.ts";
import { fieldTitle, modelTitle } from "../labels.ts";
import { stateFieldOf, summable, type MetaIndex } from "../presentation.ts";
import { useReportIndex } from "../views/PivotView.tsx";
import {
  BUCKETS,
  bucketName,
  currenciesOf,
  defaultRows,
  dimensionsOf,
  formatMeasure,
  isDated,
  type Bucket,
  type MeasureSel,
} from "../reports.ts";
import { useReportRows } from "../useAggregate.ts";
import {
  FILTER_HELP,
  OP_NAME,
  conditionsText,
  formatFilter,
  parseFilter,
  toServerFilter,
  type Condition,
  type WidgetOp,
} from "./filter.ts";
import { ModelPicker } from "./ModelPicker.tsx";
import { KINDS, type Widget, type WidgetKind } from "./widget.ts";

const KIND_NAME: Record<WidgetKind, string> = {
  kpi: msg("Number (KPI)"),
  bar: msg("Bar chart"),
  line: msg("Line chart"),
  pie: msg("Pie chart"),
  table: msg("Table"),
};

const OPS_BY_KIND: Record<FieldMeta["kind"], WidgetOp[]> = {
  text: ["eq", "ne", "contains", "in", "empty", "set"],
  longtext: ["contains", "empty", "set"],
  number: ["eq", "ne", "gt", "gte", "lt", "lte", "empty", "set"],
  money: ["eq", "ne", "gt", "gte", "lt", "lte", "empty", "set"],
  date: ["eq", "ne", "gt", "gte", "lt", "lte", "empty", "set"],
  // A widget compares numbers and dates in the browser; an exact decimal or an instant is only
  // tested for being set until the dashboards learn them (D72).
  datetime: ["empty", "set"],
  decimal: ["empty", "set"],
  bool: ["eq"],
  select: ["eq", "ne", "in", "empty", "set"],
  ref: ["eq", "ne", "empty", "set"],
  image: ["empty", "set"],
  file: ["empty", "set"],
  // An unconstrained numeric is only tested for being set, like a decimal. A json value and a list
  // of texts have no sort key (D104): the server refuses every filter on them, "is set" included,
  // so a condition never offers them (`filterable`).
  numeric: ["empty", "set"],
  json: [],
  text_list: [],
};

/** Whether a condition may name the field: the server refuses a filter on a kind with no sort key. */
export const filterable = (f: FieldMeta) => OPS_BY_KIND[f.kind].length > 0;

type Draft = {
  title: string;
  kind: WidgetKind;
  model_name: string;
  aggregate: "count" | "sum";
  measure_field: string;
  group_by: string;
  /** The period of a dated split; empty is month. */
  period: Bucket | "";
  conds: Condition[];
  raw: string | null;
};

export type WidgetValues = Omit<Widget, "id" | "dashboard_id" | "position">;

const RECENT = "dashboards.recent-models";
const isChart = (k: WidgetKind) => k === "bar" || k === "line" || k === "pie";

/** The money a tile adds up first, and the field it splits by first, for a model. */
function presets(
  model: ModelMeta,
  fields: FieldMeta[],
  ix?: { index: MetaIndex; setup: (model: string) => boolean },
) {
  const money = fields.find((f) => f.kind === "money" && summable(f, model));
  const dims = dimensionsOf(fields);
  const state = stateFieldOf(model);
  const split =
    (state && dims.find((f) => f.name === state.name)) ??
    defaultRows(model, dims, ix?.index, ix?.setup)?.field;
  const dates = dims.filter(isDated);
  const date = dates.find((f) => f.required) ?? dates[0];
  const rows = defaultRows(model, dims, ix?.index, ix?.setup);
  const ref = rows && rows.field.kind === "ref" ? rows.field : undefined;
  return { money, split, date, ref, state: state && dims.find((f) => f.name === state.name) };
}

/**
 * The templates a model suggests: one click sets what to show, add up, split by and per which
 * period. Each sets the whole tile, so "Per month of" also puts a chosen period back to month (K1).
 */
export function suggestionsOf(
  model: ModelMeta,
  fields: FieldMeta[],
  ix?: { index: MetaIndex; setup: (model: string) => boolean },
): { label: string; values: Partial<Draft> }[] {
  const pre = presets(model, fields, ix);
  const sum = pre.money
    ? { aggregate: "sum" as const, measure_field: pre.money.name }
    : { aggregate: "count" as const, measure_field: "" };
  const out: { label: string; values: Partial<Draft> }[] = [
    {
      label: t("Number of records"),
      values: { kind: "kpi", aggregate: "count", measure_field: "", group_by: "", period: "" },
    },
  ];
  if (pre.money)
    out.push({
      label: t("Total {field}", { field: inSentence(fieldTitle(pre.money)) }),
      values: { kind: "kpi", ...sum, group_by: "", period: "" },
    });
  if (pre.state)
    out.push({
      label: t("By {field}", { field: inSentence(fieldTitle(pre.state)) }),
      values: { kind: "bar", ...sum, group_by: pre.state.name, period: "" },
    });
  if (pre.date)
    out.push({
      label: t("Per month of {field}", { field: inSentence(fieldTitle(pre.date)) }),
      values: { kind: "line", ...sum, group_by: pre.date.name, period: "" },
    });
  if (pre.ref)
    out.push({
      label: t("Top {field}", { field: inSentence(fieldTitle(pre.ref)) }),
      values: { kind: "bar", ...sum, group_by: pre.ref.name, period: "" },
    });
  return out;
}

/** A title from what the tile shows, until the person writes their own. */
function autoTitle(draft: Draft, model: ModelMeta | undefined, moduleId: string): string {
  if (!model) return "";
  const name = modelTitle(model, moduleId);
  const measure = model.fields.find((f) => f.name === draft.measure_field);
  const by = model.fields.find((f) => f.name === draft.group_by);
  const what =
    draft.aggregate === "sum" && measure
      ? t("{field} of {model}", { field: fieldTitle(measure), model: inSentence(name) })
      : name;
  if (draft.kind === "kpi" || !by) return what;
  return draft.aggregate === "sum" && measure
    ? t("{measure} by {field}", { measure: fieldTitle(measure), field: inSentence(fieldTitle(by)) })
    : t("{model} by {field}", { model: name, field: inSentence(fieldTitle(by)) });
}

export function WidgetForm(p: {
  initial?: Widget;
  onSave: (values: WidgetValues) => Promise<string | null>;
  onClose: () => void;
}) {
  const d = useData();
  const w = p.initial;
  const parsed = parseFilter(w?.filter ?? "");
  const [draft, setDraft] = useState<Draft>(() => ({
    title: w?.title ?? "",
    kind: w?.kind ?? "kpi",
    model_name: w?.model_name ?? "",
    aggregate: w?.aggregate ?? "count",
    measure_field: w?.measure_field ?? "",
    group_by: w?.group_by ?? "",
    period: w?.period ?? "",
    conds: "conds" in parsed ? parsed.conds : [],
    raw: "error" in parsed ? (w?.filter ?? "") : null,
  }));
  const [titled, setTitled] = useState(!!w);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [error, setError] = useWorded();
  const [busy, setBusy] = useState(false);
  // Enter is not locked by the button's `busy`, and a second press can come before a draw.
  const inflight = useRef(false);
  const tiles = useRows("dashboards_widget");
  const ix = useReportIndex();
  const recent = useMemo(() => {
    const mine = readPref<string[]>(RECENT, []);
    const used = (tiles.rows as unknown as Widget[]).map((x) => x.model_name);
    return [...new Set([...mine, ...used])];
  }, [tiles.rows]);

  const info = d.models.get(draft.model_name);
  const model = info?.model;
  const moduleId = info?.module.id ?? "";
  // A widget saved for a model this person cannot see can still be edited, but its fields are unknown.
  const fields = useMemo(() => model?.fields.filter((f) => f.class !== "secret") ?? [], [model]);
  const measures = fields.filter(
    (f) =>
      (f.kind === "money" || f.kind === "decimal" || f.kind === "number") &&
      (summable(f, model) ||
        f.name === model?.ui?.report?.measure ||
        f.name === draft.measure_field),
  );
  const dims = dimensionsOf(fields);
  const chart = isChart(draft.kind);
  // A date or date-and-time split counts per a period (K1): day, week, ISO week, month or year.
  const splitField = dims.find((f) => f.name === draft.group_by);
  const dated = !!splitField && isDated(splitField);
  const text = draft.raw ?? formatFilter(draft.conds);
  const title = titled ? draft.title : autoTitle(draft, model, moduleId);

  const set = (patch: Partial<Draft>) => setDraft((x) => ({ ...x, ...patch }));

  function changeModel(name: string) {
    const m = d.models.get(name)?.model;
    writePref(
      RECENT,
      [name, ...readPref<string[]>(RECENT, []).filter((x) => x !== name)].slice(0, 8),
    );
    if (!m) return set({ model_name: name, measure_field: "", group_by: "", conds: [], raw: null });
    const pre = presets(
      m,
      m.fields.filter((f) => f.class !== "secret"),
      ix,
    );
    set({
      model_name: name,
      aggregate: pre.money ? "sum" : "count",
      measure_field: pre.money?.name ?? "",
      group_by: isChart(draft.kind) || draft.kind === "table" ? (pre.split?.name ?? "") : "",
      conds: [],
      raw: null,
    });
  }

  function changeKind(kind: WidgetKind) {
    const pre = model ? presets(model, fields, ix) : undefined;
    set({
      kind,
      group_by:
        kind === "kpi"
          ? ""
          : draft.group_by ||
            (isChart(kind)
              ? (((kind === "line" ? pre?.date : undefined) ?? pre?.split)?.name ?? "")
              : ""),
    });
  }

  // The templates a model suggests: one click sets what to show, add up and split by.
  const templates = useMemo(
    () => (model ? suggestionsOf(model, fields, ix) : []),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [model, fields, d.lang],
  );

  // The live sentence: what the tile will show, with the numbers of today.
  const checked = useMemo(() => {
    if (!model) return null;
    const re = parseFilter(text);
    if ("error" in re) return null;
    const sf = toServerFilter(re.conds, model);
    return "filter" in sf ? { conds: re.conds, filter: sf.filter } : null;
  }, [model, text, d.lang]);
  const measureF = fields.find((f) => f.name === draft.measure_field);
  const measure: MeasureSel =
    draft.aggregate === "sum" && measureF ? { field: measureF, op: "sum" } : null;
  const live = useReportRows({
    server: true,
    enabled: !!model && !!checked && (draft.aggregate === "count" || !!measureF),
    model: model ?? ({ name: "", fields: [] } as unknown as ModelMeta),
    filter: checked?.filter ?? [],
    dims: [],
    measure,
  });

  async function save() {
    if (inflight.current) return;
    const errs: Record<string, string> = {};
    if (!title.trim()) errs.title = t("Give the tile a title");
    if (!model) errs.model = t("Pick what the tile reads");
    if (draft.aggregate === "sum" && !draft.measure_field)
      errs.measure = t("Pick a field to add up");
    if (chart && !draft.group_by) errs.group = t("A chart needs a field to split by");
    let filterError: string | null = null;
    if (model) {
      const re = parseFilter(text);
      if ("error" in re) filterError = re.error;
      else {
        const sf = toServerFilter(re.conds, model);
        if ("error" in sf) filterError = sf.error;
        else if ("noAccess" in sf)
          filterError = t("{field} is not a field of this model", { field: sf.noAccess });
      }
    }
    if (filterError) errs.filter = filterError;
    setErrors(errs);
    if (Object.keys(errs).length) return;
    inflight.current = true;
    setBusy(true);
    setError(null);
    const err = await p.onSave({
      title: title.trim(),
      kind: draft.kind,
      model_name: draft.model_name,
      aggregate: draft.aggregate,
      measure_field: draft.aggregate === "sum" ? draft.measure_field : null,
      group_by: draft.group_by || null,
      period: dated ? draft.period || null : null,
      filter: text.trim() || null,
    });
    inflight.current = false;
    setBusy(false);
    if (err) setError(() => err);
  }

  return (
    <Dialog
      title={w ? t("Edit tile") : t("Add a tile")}
      size="lg"
      onClose={p.onClose}
      footer={
        <>
          <Button onClick={p.onClose}>{t("Cancel")}</Button>
          <Button variant="primary" loading={busy} onClick={() => void save()}>
            {w ? t("Save tile") : t("Add tile")}
          </Button>
        </>
      }
    >
      <form
        className="wform"
        noValidate
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <ModelPicker
          label={t("Records of")}
          value={draft.model_name}
          recent={recent}
          error={errors.model}
          onChange={changeModel}
        />
        {!model && draft.model_name && (
          <Notice tone="warning" title={t("No access")}>
            {t("You cannot see the data this tile reads.")}
          </Notice>
        )}
        {templates.length > 0 && (
          <div className="wtemplates" role="group" aria-label={t("Suggestions")}>
            <span className="wtemplates-label">{t("Suggestions")}</span>
            {templates.map((x) => (
              <button
                key={x.label}
                type="button"
                className="chip wtemplate"
                onClick={() => {
                  set(x.values);
                  if (!titled) set({ title: "" });
                }}
              >
                {x.label}
              </button>
            ))}
          </div>
        )}
        <div className="wform-row">
          <Select
            label={t("Shows")}
            value={draft.kind}
            onChange={(e) => changeKind(e.target.value as WidgetKind)}
          >
            {KINDS.map((k) => (
              <option key={k} value={k}>
                {t(KIND_NAME[k])}
              </option>
            ))}
          </Select>
          <Select
            label={t("Combine by")}
            value={draft.aggregate}
            onChange={(e) => {
              const aggregate = e.target.value as "count" | "sum";
              const money = model && presets(model, fields, ix).money;
              set({
                aggregate,
                measure_field:
                  aggregate === "sum" ? draft.measure_field || (money?.name ?? "") : "",
              });
            }}
          >
            <option value="count">{t("Count of records")}</option>
            <option value="sum" disabled={measures.length === 0}>
              {t("Sum of a field")}
            </option>
          </Select>
          {draft.aggregate === "sum" && (
            <Select
              label={t("Field to add up")}
              value={draft.measure_field}
              error={errors.measure}
              onChange={(e) => set({ measure_field: e.target.value })}
            >
              <option value="">{t("Choose a field")}</option>
              {measures.map((f) => (
                <option key={f.name} value={f.name}>
                  {f.kind === "money"
                    ? t("{field} (money)", { field: fieldTitle(f) })
                    : fieldTitle(f)}
                </option>
              ))}
            </Select>
          )}
        </div>
        {draft.kind !== "kpi" && (
          <Select
            label={chart ? t("Split by") : t("Split by (optional)")}
            value={draft.group_by}
            error={errors.group}
            hint={
              draft.kind === "table"
                ? t("Empty shows the first records instead of totals.")
                : undefined
            }
            onChange={(e) => set({ group_by: e.target.value })}
          >
            <option value="">{chart ? t("Choose a field") : t("Nothing")}</option>
            {dims.map((f) => (
              <option key={f.name} value={f.name}>
                {fieldTitle(f)}
              </option>
            ))}
          </Select>
        )}
        {draft.kind !== "kpi" && dated && (
          <Select
            label={t("Period")}
            value={draft.period || "month"}
            onChange={(e) =>
              set({ period: e.target.value === "month" ? "" : (e.target.value as Bucket) })
            }
          >
            {BUCKETS.map((b) => (
              <option key={b} value={b}>
                {bucketName(b)}
              </option>
            ))}
          </Select>
        )}

        <fieldset className="wfilter">
          <legend>{t("Only records where")}</legend>
          {draft.raw !== null ? (
            <Textarea
              label={t("Filter")}
              value={draft.raw}
              error={errors.filter}
              hint={t(FILTER_HELP)}
              onChange={(e) => set({ raw: e.target.value })}
            />
          ) : (
            <>
              {draft.conds.map((c, i) => (
                <ConditionRow
                  key={i}
                  fields={fields.filter(filterable)}
                  cond={c}
                  onChange={(next) =>
                    set({ conds: draft.conds.map((x, j) => (j === i ? next : x)) })
                  }
                  onRemove={() => set({ conds: draft.conds.filter((_, j) => j !== i) })}
                />
              ))}
              {draft.conds.length === 0 && <p className="hint">{t("All records.")}</p>}
              <div>
                <Button
                  size="sm"
                  icon="plus"
                  disabled={!model}
                  onClick={() =>
                    set({
                      conds: [
                        ...draft.conds,
                        { field: fields[0]?.name ?? "", op: "eq", value: "" },
                      ],
                    })
                  }
                >
                  {t("Add a condition")}
                </Button>
              </div>
              {errors.filter && (
                <p className="error" role="alert">
                  {errors.filter}
                </p>
              )}
            </>
          )}
        </fieldset>

        {model && (
          <Sentence
            draft={draft}
            model={model}
            moduleId={moduleId}
            conds={checked?.conds ?? null}
            count={live.loaded && !live.error ? live.total : null}
            total={live.loaded && !live.error ? live.rows : null}
            measure={measure}
            text={text}
          />
        )}

        <Input
          label={t("Title")}
          value={title}
          error={errors.title}
          required
          hint={!titled && title ? t("Made from your choices; type to change it.") : undefined}
          onChange={(e) => {
            setTitled(true);
            set({ title: e.target.value });
          }}
        />
        {error && (
          <Notice tone="danger" title={t("Could not save the tile")}>
            {error}
          </Notice>
        )}
        <button type="submit" hidden />
      </form>
    </Dialog>
  );
}

/** "Counts 2 deal records where Stage is Won. Split by Stage." — what the tile will show. */
function Sentence(p: {
  draft: Draft;
  model: ModelMeta;
  moduleId: string;
  conds: Condition[] | null;
  count: number | null;
  total: ReturnType<typeof useReportRows>["rows"] | null;
  measure: MeasureSel;
  text: string;
}) {
  const d = useData();
  const { draft, model } = p;
  const name = inSentence(modelTitle(model, p.moduleId));
  const by = model.fields.find((f) => f.name === draft.group_by);
  if (p.conds === null)
    return (
      <p className="wsentence" role="status">
        {t("Fix the conditions to see what this tile shows.")}
      </p>
    );
  if (draft.aggregate === "sum" && !p.measure)
    return (
      <p className="wsentence" role="status">
        {t("Pick a field to add up.")}
      </p>
    );
  const conditions = p.conds.length ? conditionsText(p.conds, model, d.refText) : "";
  const count = p.count ?? 0;
  const rows = p.total ?? [];
  const amount = fmt.list(
    (rows.length ? currenciesOf(rows) : [undefined]).map((cur) =>
      formatMeasure(
        p.measure,
        rows.filter((r) => r.currency === cur).reduce((n, r) => n + r.value, 0),
        cur,
      ),
    ),
    "conjunction",
  );
  const field = p.measure ? inSentence(fieldTitle(p.measure.field)) : "";
  const main =
    p.count === null
      ? t("Counting…")
      : !p.measure
        ? conditions
          ? t(
              "{count, plural, one {Counts # {model} record where {conditions}.} other {Counts # {model} records where {conditions}.}}",
              { count, model: name, conditions },
            )
          : t("{count, plural, one {Counts # {model} record.} other {Counts # {model} records.}}", {
              count,
              model: name,
            })
        : conditions
          ? t(
              "{count, plural, one {Adds up {field} over # {model} record where {conditions}: {amount}.} other {Adds up {field} over # {model} records where {conditions}: {amount}.}}",
              { count, model: name, conditions, field, amount },
            )
          : t(
              "{count, plural, one {Adds up {field} over # {model} record: {amount}.} other {Adds up {field} over # {model} records: {amount}.}}",
              { count, model: name, field, amount },
            );
  const split =
    draft.kind === "kpi" || !by
      ? ""
      : isDated(by)
        ? t("One value per {period} of {field}.", {
            period: inSentence(bucketName(draft.period || "month")),
            field: inSentence(fieldTitle(by)),
          })
        : t("One value per {field}.", { field: inSentence(fieldTitle(by)) });
  return (
    <div className="wsentence" role="status" aria-live="polite">
      <p>
        {main} {split}
      </p>
      {p.text && (
        <details className="wraw">
          <summary>{t("Filter as text")}</summary>
          <code>{p.text}</code>
        </details>
      )}
    </div>
  );
}

function ConditionRow(p: {
  fields: FieldMeta[];
  cond: Condition;
  onChange: (c: Condition) => void;
  onRemove: () => void;
}) {
  const f = p.fields.find((x) => x.name === p.cond.field);
  const ops = f ? OPS_BY_KIND[f.kind] : (["eq"] as WidgetOp[]);
  const needsValue = p.cond.op !== "empty" && p.cond.op !== "set";
  const name = f ? fieldTitle(f) : p.cond.field;
  return (
    <div className="wcond">
      <Select
        label={t("Field")}
        value={p.cond.field}
        onChange={(e) => {
          const nf = p.fields.find((x) => x.name === e.target.value);
          const allowed = nf ? OPS_BY_KIND[nf.kind] : ["eq" as WidgetOp];
          p.onChange({
            field: e.target.value,
            op: allowed.includes(p.cond.op) ? p.cond.op : allowed[0]!,
            value: "",
          });
        }}
      >
        {p.fields.map((x) => (
          <option key={x.name} value={x.name}>
            {fieldTitle(x)}
          </option>
        ))}
      </Select>
      <Select
        label={t("Condition")}
        value={p.cond.op}
        onChange={(e) => p.onChange({ ...p.cond, op: e.target.value as WidgetOp })}
      >
        {ops.map((o) => (
          <option key={o} value={o}>
            {t(OP_NAME[o])}
          </option>
        ))}
      </Select>
      {needsValue &&
        (f?.kind === "select" && p.cond.op !== "in" ? (
          <Select
            label={t("Value")}
            prefixLabel={false}
            value={p.cond.value}
            onChange={(e) => p.onChange({ ...p.cond, value: e.target.value })}
          >
            <option value="">{t("Choose")}</option>
            {f.options?.map((o) => (
              <option key={o} value={o}>
                {optionLabel(o, f)}
              </option>
            ))}
          </Select>
        ) : f?.kind === "bool" ? (
          <Select
            label={t("Value")}
            prefixLabel={false}
            value={p.cond.value}
            onChange={(e) => p.onChange({ ...p.cond, value: e.target.value })}
          >
            <option value="">{t("Choose")}</option>
            <option value="true">{t("Yes")}</option>
            <option value="false">{t("No")}</option>
          </Select>
        ) : (
          <Input
            label={t("Value")}
            prefixLabel={false}
            value={p.cond.value}
            placeholder={
              p.cond.op === "in"
                ? "a|b|c"
                : f?.kind === "money"
                  ? t("Minor units, 1250 = 12.50")
                  : f?.kind === "date"
                    ? "2026-01-31"
                    : ""
            }
            onChange={(e) => p.onChange({ ...p.cond, value: e.target.value })}
          />
        ))}
      <Button
        variant="ghost"
        size="sm"
        icon="close"
        aria-label={t("Remove condition on {field}", { field: name })}
        onClick={p.onRemove}
      />
    </div>
  );
}
