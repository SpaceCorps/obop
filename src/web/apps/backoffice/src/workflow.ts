import { inSentence, t } from "@obop/ui";
import { sentText } from "./approvals/sent.ts";
import type { Command, FieldMeta, ModelMeta, Reply } from "./api.ts";
import { companyDay, formatDate, instantText, isEmpty, optionLabel } from "./format.ts";
import { actionConfirm, actionTitle } from "./labels.ts";
import { serverMessage } from "./serverMessage.ts";
import { JOB, needsSignature } from "./apps/field_service/job.ts";

/**
 * Governed workflows (D48). A `select` field is governed when some action moves it. The server
 * only lets such a field change as an implicit or explicit run of a declared action, so the UI
 * offers exactly the moves the server would accept, and explains the rest.
 *
 * `/api/meta` lists only the actions the signed-in principal may run, so "no action listed" means
 * "this person cannot move it there", whatever the reason.
 */

/** The actions that move `field`, with the state they lead to. */
export function actionsOn(model: ModelMeta, field: string): Command[] {
  return model.actions.filter((a) => a.field === field && !!a.to);
}

export function isGoverned(model: ModelMeta, field: FieldMeta): boolean {
  return (
    field.kind === "select" && (field.governed === true || actionsOn(model, field.name).length > 0)
  );
}

/**
 * A field that is governed for someone who cannot run any of its actions still is governed: the
 * server decides. The meta lists only runnable actions, so a select named like a status that has
 * no listed action may or may not be governed; the UI treats it as free and lets the server say.
 */
export const governedNames = (model: ModelMeta): Set<string> =>
  new Set(model.actions.filter((a) => a.field && a.to).map((a) => a.field!));

/** The state a record starts in: the first option. */
export const initialOption = (f: FieldMeta): string => f.options?.[0] ?? "";

export type Move = {
  /** Whether the person can move the record from `from` to `to` right now. */
  allowed: boolean;
  /** The action to run, when allowed. */
  action?: Command;
  /** Why not, in a sentence (empty when allowed or when it is the current state). */
  reason: string;
  /** Running it needs a human's approval when an agent does it. */
  needsApproval: boolean;
  /** `to` equals the current state: nothing to do. */
  current: boolean;
};

/**
 * Two actions of one model may lead along the same move and be told apart only by the record. A
 * sign request is sent by `send` when it is made from a template and by `send_document` when it is
 * about a Document in Documents (D92): the server refuses `send` for a request with a document and
 * no template, so the status bar and the kanban must run `send_document` for it. No registry flag
 * says which action is for which record, so the back office names the pair.
 */
const SEND_FOR_DOCUMENT = "sign_request.send_document";
const SEND_FOR_TEMPLATE = "sign_request.send";
/** Marks a request signed by hand. The server refuses it for a request about a Document (D92). */
const SIGN_BY_HAND = "sign_request.sign";

const hasDocument = (row: Record<string, unknown>) => !isEmpty(row.document_id);

/**
 * Whether a sign request is about a Document, so that only the signer can sign it, through the
 * signing link. That is a request that points at a document, or one that holds a document's hash
 * (the server takes it when the request is sent) and was not made from a template: a request that
 * had its document cleared still has the hash. A request from a template may carry a hash typed by
 * hand under sign 0.2.0; staff still close that one by hand, so the hash alone does not decide.
 * The server decides in the end; this only keeps the back office from offering what it refuses.
 */
export const isDocumentRequest = (row: Record<string, unknown>): boolean =>
  hasDocument(row) || (!isEmpty(row.document_hash) && isEmpty(row.template_id));

/** The action to run among those that lead along the same move, for this record. */
function forRecord(model: ModelMeta, candidates: Command[], row: Record<string, unknown>) {
  if (model.name !== "sign_request") return undefined;
  const want = hasDocument(row) ? SEND_FOR_DOCUMENT : SEND_FOR_TEMPLATE;
  return candidates.find((a) => a.id === want);
}

/**
 * Pick the action for a move: an exact `from` wins over an open one (D48). When several actions
 * match exactly, the record may decide which one (`forRecord`); without a record the first one
 * wins, as before.
 */
export function pickAction(
  model: ModelMeta,
  field: string,
  from: string | null,
  to: string,
  row?: Record<string, unknown>,
): Command | undefined {
  const leading = actionsOn(model, field).filter((a) => a.to === to);
  const exact = leading.filter((a) => a.from === from);
  if (exact.length > 1 && row) {
    const chosen = forRecord(model, exact, row);
    if (chosen) return chosen;
  }
  return exact[0] ?? leading.find((a) => isEmpty(a.from));
}

/**
 * Pause and resume of the Jobs app go by the record's `paused`: a schedule or a queue that is paused
 * has nothing to pause, and one that runs has nothing to resume.
 */
function changesNothing(model: ModelMeta, action: Command, row: Record<string, unknown>): boolean {
  if (model.name !== "schedule" && model.name !== "queue") return false;
  return (
    (action.id === `${model.name}.pause` && row.paused === true) ||
    (action.id === `${model.name}.resume` && row.paused === false)
  );
}

/**
 * An action that is not offered at all for this record. Marking a request signed by hand when it is
 * about a Document: the signer signs it through the link and the server refuses the manual step.
 * Its button is left out of the panel; the step in the status bar and the kanban are greyed out with
 * `notForRecord`. Pause or resume, whichever would change nothing. A command of the model as a whole
 * (`whole_model`, U66) is never one of a record: the list offers it (ModelActions.tsx).
 */
export function hiddenForRecord(
  model: ModelMeta,
  action: Command,
  row: Record<string, unknown>,
): boolean {
  if (action.whole_model || changesNothing(model, action, row)) return true;
  return model.name === "sign_request" && action.id === SIGN_BY_HAND && isDocumentRequest(row);
}

/**
 * Why the parent of a child record (the field its guard names in `children_of`) keeps the child
 * from changing, or an empty string. The data layer registers the lookup (data.tsx), since the
 * parent is another record that has to be loaded.
 */
type ParentLock = (model: ModelMeta, row: Record<string, unknown>) => string;
let parentLock: ParentLock = () => "";
export function registerParentLock(fn: ParentLock): void {
  parentLock = fn;
}

/**
 * The reason a locked parent gives for this action, or an empty string. The server freezes a
 * child with its parent; only the child's own exit edges and a move of a field that may still
 * change go through.
 */
function lockedByParent(model: ModelMeta, action: Command, row: Record<string, unknown>): string {
  const guard = model.guard;
  if (!guard?.children_of) return "";
  if (guard.exit_to?.some((x) => `${model.name}.${x.action}` === action.id)) return "";
  if (action.field && guard.mutable_fields?.includes(action.field)) return "";
  return parentLock(model, row);
}

/**
 * The field that holds the day from which a step is possible, by command. Its package refuses the
 * step before (an assertion with `now()`), so the button waits for the day instead of failing.
 */
const NOT_BEFORE: Readonly<Record<string, string>> = {
  "events_event.mark_done": "starts_at",
  "appointments_appointment.complete": "day",
  "appointments_appointment.mark_no_show": "day",
};

/** "Possible from 19 Jan 2027" while the day of a step has not come, else an empty string. */
function notYet(model: ModelMeta, action: Command, row: Record<string, unknown>): string {
  const field = model.fields.find((f) => f.name === NOT_BEFORE[action.id]);
  const value = field ? row[field.name] : undefined;
  if (!field || typeof value !== "string" || !value) return "";
  const at = field.kind === "datetime" ? Date.parse(value) : undefined;
  if (at === undefined ? value <= companyDay() : !(at > Date.now())) return "";
  return t("Possible from {date}.", {
    date: at === undefined ? formatDate(value) : instantText(value),
  });
}

/**
 * Why an action that is listed must not be run on this record although its state fits, or an empty
 * string. A child of a locked record (a guest of a finished event) has no action, and a step whose
 * day has not come waits for it. `send` is for a request made from a template and `send_document`
 * for a request about a document; the other one is greyed out with the reason instead of failing
 * when it is pressed. The same for marking a request signed by hand when it is about a document.
 */
export function notForRecord(
  model: ModelMeta,
  action: Command,
  row: Record<string, unknown>,
): string {
  // A job that needs the customer's signature is completed after the sign-off: the job page shows
  // only "Customer signs" until then, and the kanban card offers no Complete job (S4).
  if (model.name === JOB && action.id === `${JOB}.complete` && needsSignature(row))
    return t("The customer has to sign off this job first.");
  const wait = lockedByParent(model, action, row) || notYet(model, action, row);
  if (wait) return wait;
  if (model.name !== "sign_request") return "";
  if (hiddenForRecord(model, action, row))
    return t(
      "A request about a document is signed by the signer through the signing link. It cannot be marked signed by hand.",
    );
  const doc = hasDocument(row);
  if (action.id === SEND_FOR_TEMPLATE && doc && isEmpty(row.template_id))
    return t("This request is about a document. Use Send document.");
  if (action.id === SEND_FOR_DOCUMENT && !doc)
    return t("Send document needs a document. Choose one first.");
  return "";
}

export function canMove(
  model: ModelMeta,
  field: FieldMeta,
  from: string | null | undefined,
  to: string,
  noun: string,
  /** The record, when there is one: it may decide between two actions that lead the same way. */
  row?: Record<string, unknown>,
): Move {
  const cur = isEmpty(from) ? null : String(from);
  if (cur === to) return { allowed: false, reason: "", needsApproval: false, current: true };
  const action = pickAction(model, field.name, cur, to, row);
  // An action that the server would refuse for this very record is not a move the person can make.
  const why = action && row ? notForRecord(model, action, row) : "";
  if (action && why)
    return { allowed: false, action, reason: why, needsApproval: false, current: false };
  if (action)
    return {
      allowed: true,
      action,
      reason: "",
      needsApproval: action.needs_approval,
      current: false,
    };
  return {
    allowed: false,
    reason: t("No action moves a {noun} from {from} to {to}", {
      noun: inSentence(noun),
      from: cur ? optionLabel(cur, field) : t("no state"),
      to: optionLabel(to, field),
    }),
    needsApproval: false,
    current: false,
  };
}

/**
 * A step with no way back (#102): no action moves the field on from the state it leads to. The
 * server decides it over every action of the model (`one_way` in `/api/meta`), also the ones this
 * person may not run, so a leave request that a manager approves or refuses afterwards is not one.
 * Without that flag (an older server) only the actions listed here are looked at.
 */
export function oneWay(model: ModelMeta, a: Command): boolean {
  if (!a.field || !a.to) return false;
  if (typeof a.one_way === "boolean") return a.one_way;
  return !model.actions.some(
    (b) =>
      b.id !== a.id &&
      b.field === a.field &&
      !!b.to &&
      b.to !== a.to &&
      (isEmpty(b.from) || b.from === a.to),
  );
}

/**
 * The question asked before an action runs, by its button, "Move to…", the status bar, the kanban
 * and a list cell alike (#102, #104): the package's `confirm`, else one for a step with no way back,
 * else none.
 */
export function questionOf(model: ModelMeta, a: Command): string | undefined {
  const asked = actionConfirm(a);
  if (asked) return asked;
  if (!oneWay(model, a)) return undefined;
  const f = model.fields.find((x) => x.name === a.field);
  return t("{action}? There is no way back: afterwards no action moves it out of {state}.", {
    action: actionTitle(a),
    state: optionLabel(a.to!, f),
  });
}

/**
 * The question of a danger action in a record's panel, which names the record: the package's
 * `confirm`, else "Mark spam “Johanna Becker”?", with the sentence of a step with no way back
 * when it is one (as the kanban asks it).
 */
export function namedQuestionOf(model: ModelMeta, a: Command, action: string, name: string) {
  const asked = actionConfirm(a);
  if (asked) return asked;
  if (!oneWay(model, a)) return t("{action} “{name}”?", { action, name });
  const f = model.fields.find((x) => x.name === a.field);
  return t(
    "{action} “{name}”? There is no way back: afterwards no action moves it out of {state}.",
    { action, name, state: optionLabel(a.to!, f) },
  );
}

/** The label of an action button: "Mark won". */
export const actionLabel = (a: Command) => actionTitle(a);

export type MoveOutcome =
  | { kind: "ok"; row: unknown }
  | { kind: "approval"; planId: string; message: string }
  | { kind: "error"; message: string; raw: string };

/**
 * Move a record along a governed field. Prefers the action command, so the action's own handler
 * runs; falls back to `update` when only an implicit move exists (an older server).
 */
export async function moveRecord(
  run: (id: string, body?: object) => Promise<Reply>,
  model: ModelMeta,
  field: FieldMeta,
  row: { id: string } & Record<string, unknown>,
  to: string,
  noun: string,
): Promise<MoveOutcome> {
  const m = canMove(model, field, row[field.name] as string | undefined, to, noun, row);
  if (m.current) return { kind: "ok", row };
  // An action is known but not for this record (see `notForRecord`): say why, send nothing.
  if (m.action && !m.allowed) return { kind: "error", message: m.reason, raw: m.reason };
  const r = m.action
    ? await run(m.action.id, { id: row.id })
    : await run(`${model.name}.update`, { id: row.id, [field.name]: to });
  if (r.kind === "ok") return { kind: "ok", row: r.value };
  if (r.kind === "approval") {
    return {
      kind: "approval",
      planId: r.planId,
      message: sentText(),
    };
  }
  // `raw` is the server's own sentence, for a caller that keeps it and words it when it is shown.
  return { kind: "error", message: serverMessage(r.message), raw: r.message };
}
