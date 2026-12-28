import { useCallback, useEffect, useId, useRef, useState } from "react";
import {
  Badge,
  Button,
  Checkbox,
  ConfirmDialog,
  Dialog,
  Input,
  Notice,
  Table,
  t,
  useI18n,
  useWorded,
} from "@obop/ui";
import { SERVICE_NAME, suggestName } from "./accountNames.ts";
import { call } from "./api.ts";
import { GroupPicker } from "./People.tsx";
import { account, type Notify } from "./SecurityAccount.tsx";
import { copyText } from "./signLinks.ts";
import { momentText } from "./format.ts";

/* D102: the service accounts of the instance, for administrators. A service account is a machine
   caller: it has permission groups and keys that end, and no password, no session and no sign-in.
   Everything goes through the commands `service_account.*` and `service_key.*`, so the screen can
   do nothing that the command line, the REST API and MCP cannot.

   A new key is a secret that the server shows once. It is held in the state of this section while
   it is on the screen and nowhere else: not in storage, the address, the console or a notification. */

const LABEL_MAX = 80;
const DAYS_MAX = 180;
const DAYS_DEFAULT = 90;

type Account = {
  id: string;
  description: string;
  groups: string;
  disabled: boolean;
  retired: boolean;
  per_minute: number;
  bulk_per_minute: number;
  uploads_per_10_minutes: number;
  live_keys: number;
  last_used_at: number | null;
};

type KeyRow = {
  id: string;
  account: string;
  label: string;
  contracts: string;
  imported: boolean;
  expires_at: number;
  days_left: number;
  status: "live" | "ended" | "revoked";
  expiring_soon: boolean;
  last_used_at: number | null;
};

type Outcome = { ok: true; value: unknown } | { ok: false; message: string };

/** One command, as a result the screen can show: the text of a refusal, never a stack. */
async function run(token: string, id: string, body: object): Promise<Outcome> {
  const r = await call(token, id, body);
  if (r.kind === "ok") return { ok: true, value: r.value };
  if (r.kind === "approval") return { ok: false, message: t("Needs approval") };
  if (r.status === 429)
    return { ok: false, message: t("Too many attempts. Wait a minute and try again.") };
  return { ok: false, message: r.message || t("Could not save") };
}

const groupsOf = (a: { groups: string }) =>
  a.groups
    .split(",")
    .map((g) => g.trim())
    .filter(Boolean);

function useGroups(token: string) {
  const [groups, setGroups] = useState<string[]>([]);
  useEffect(() => {
    void account<{ groups: string[] }>(token, "GET", "/groups").then((r) => {
      // A service never holds the groups of the platform or one named admin: not offered.
      if (r.ok)
        setGroups(
          r.value.groups.filter(
            (g) => !g.startsWith("platform.") && !g.endsWith(".admin") && !g.endsWith("_admin"),
          ),
        );
    });
  }, [token]);
  return groups;
}

function Failure({ text }: { text: string | null }) {
  return text ? (
    <div className="confirm-error" role="alert">
      {text}
    </div>
  ) : null;
}

function NewAccountDialog({
  token,
  taken,
  onClose,
  onDone,
}: {
  token: string;
  /** The names of the service accounts there are. */
  taken: string[];
  onClose: () => void;
  onDone: (name: string) => void;
}) {
  const groups = useGroups(token);
  const [name, setName] = useState("");
  // Why the name will not do, said at its field (U034), and one that would.
  const [nameError, setNameError] = useWorded();
  const [suggestion, setSuggestion] = useState("");
  const nameInput = useRef<HTMLInputElement>(null);
  const { lang } = useI18n();
  const [description, setDescription] = useState("");
  const [picked, setPicked] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const rename = (next: string) => {
    setName(next);
    setNameError(null);
    setSuggestion("");
  };

  /** Whether the name will do; when not, its field says why and takes the focus. */
  function checkName(): boolean {
    const typed = name.trim().toLowerCase();
    const fits = SERVICE_NAME.test(typed);
    if (fits && !taken.includes(typed)) return true;
    setNameError(() =>
      fits
        ? t("There is already a service account with this name.")
        : t(
            "Use up to 48 lower case letters, digits and . _ -, and start with a letter or a digit.",
          ),
    );
    const better = fits ? "" : suggestName(typed, lang, "-", 48);
    setSuggestion(taken.includes(better) ? "" : better);
    nameInput.current?.focus();
    return false;
  }

  async function submit() {
    if (!checkName()) return;
    setBusy(true);
    setError(null);
    const r = await run(token, "service_account.add", {
      id: name.trim(),
      description: description.trim(),
      groups: picked.join(","),
    });
    setBusy(false);
    if (!r.ok) return setError(r.message);
    onDone(name.trim().toLowerCase());
    onClose();
  }
  return (
    <Dialog
      title={t("New service account")}
      size="md"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            {t("Cancel")}
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={!name.trim()}
            onClick={() => void submit()}
          >
            {t("Create service account")}
          </Button>
        </>
      }
    >
      <form
        className="stack"
        onSubmit={(e) => {
          e.preventDefault();
          if (name.trim()) void submit();
        }}
      >
        <Input
          ref={nameInput}
          label={t("Name")}
          hint={t("Lower case letters, digits and . _ -")}
          value={name}
          onChange={(e) => rename(e.target.value)}
          error={nameError ?? undefined}
          autoComplete="off"
          autoCapitalize="none"
          spellCheck={false}
          required
        />
        {suggestion && (
          <div className="actionrow">
            <Button
              size="sm"
              onClick={() => {
                rename(suggestion);
                nameInput.current?.focus();
              }}
            >
              {t("Use “{name}”", { name: suggestion })}
            </Button>
          </div>
        )}
        <Input
          label={t("What it is for")}
          value={description}
          maxLength={200}
          onChange={(e) => setDescription(e.target.value)}
          autoComplete="off"
        />
        <GroupPicker groups={groups} value={picked} onChange={setPicked} filterAbove={12} />
        <Failure text={error} />
      </form>
    </Dialog>
  );
}

function EditDialog({
  token,
  row,
  onClose,
  onDone,
}: {
  token: string;
  row: Account;
  onClose: () => void;
  onDone: () => void;
}) {
  const known = useGroups(token);
  const [picked, setPicked] = useState<string[]>(groupsOf(row));
  const [calls, setCalls] = useState(String(row.per_minute));
  const [bulk, setBulk] = useState(String(row.bulk_per_minute));
  const [uploads, setUploads] = useState(String(row.uploads_per_10_minutes));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const before = groupsOf(row);
  const sameGroups = picked.length === before.length && picked.every((g) => before.includes(g));
  const sameLimits =
    calls === String(row.per_minute) &&
    bulk === String(row.bulk_per_minute) &&
    uploads === String(row.uploads_per_10_minutes);
  async function save() {
    setBusy(true);
    setError(null);
    if (!sameGroups) {
      const r = await run(token, "service_account.set_groups", {
        id: row.id,
        groups: picked.join(","),
      });
      if (!r.ok) {
        setBusy(false);
        return setError(r.message);
      }
    }
    if (!sameLimits) {
      const r = await run(token, "service_account.set_limits", {
        id: row.id,
        per_minute: calls,
        bulk_per_minute: bulk,
        uploads_per_10_minutes: uploads,
      });
      if (!r.ok) {
        setBusy(false);
        return setError(r.message);
      }
    }
    setBusy(false);
    onDone();
    onClose();
  }
  return (
    <Dialog
      title={t("Change {name}", { name: row.id })}
      size="md"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            {t("Cancel")}
          </Button>
          <Button
            variant="primary"
            loading={busy}
            disabled={sameGroups && sameLimits}
            onClick={() => void save()}
          >
            {t("Save")}
          </Button>
        </>
      }
    >
      <div className="stack">
        <p className="hint">{t("Takes effect on its next call. Recorded in the security log.")}</p>
        <GroupPicker groups={known} value={picked} onChange={setPicked} filterAbove={12} />
        <Input
          label={t("Calls a minute")}
          type="number"
          min={1}
          max={100000}
          value={calls}
          onChange={(e) => setCalls(e.target.value)}
        />
        <Input
          label={t("Bulk calls a minute (0: none)")}
          prefixLabel={false}
          type="number"
          min={0}
          max={1000}
          value={bulk}
          onChange={(e) => setBulk(e.target.value)}
        />
        <Input
          label={t("Uploads in ten minutes (0: none)")}
          prefixLabel={false}
          type="number"
          min={0}
          max={10000}
          value={uploads}
          onChange={(e) => setUploads(e.target.value)}
        />
        <Failure text={error} />
      </div>
    </Dialog>
  );
}

const when = (secs: number | null) => (secs ? momentText(secs * 1000) : t("Never"));

/** The keys of one account, with a way to make one, to import one by its hash and to revoke. */
function KeysPanel({
  token,
  row,
  notify,
  onChanged,
  onClose,
}: {
  token: string;
  row: Account;
  notify: Notify;
  onChanged: () => void;
  onClose: () => void;
}) {
  const [keys, setKeys] = useState<KeyRow[] | null>(null);
  const [label, setLabel] = useState("");
  const [days, setDays] = useState(String(DAYS_DEFAULT));
  const [contracts, setContracts] = useState("");
  const [hash, setHash] = useState("");
  const [unchecked, setUnchecked] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [secret, setSecret] = useState<string | null>(null);
  const shown = useRef<HTMLDivElement>(null);
  const load = useCallback(async () => {
    const r = await run(token, "service_key.list", { account: row.id });
    setKeys(r.ok ? (r.value as KeyRow[]) : []);
  }, [token, row.id]);
  useEffect(() => void load(), [load]);
  const form = { account: row.id, label: label.trim(), days, contracts };
  async function issue() {
    setBusy("issue");
    setError(null);
    const r = await run(token, "service_key.issue", form);
    setBusy(null);
    if (!r.ok) return setError(r.message);
    const key = (r.value as { key?: string }).key;
    if (typeof key === "string" && key) setSecret(key);
    setLabel("");
    void load();
    onChanged();
  }
  async function importHash() {
    setBusy("import");
    setError(null);
    const r = await run(token, "service_key.import", { ...form, hash: hash.trim(), unchecked });
    setBusy(null);
    if (!r.ok) return setError(r.message);
    notify(t("Key imported. It works for the caller that already holds it."));
    setHash("");
    setUnchecked(false);
    void load();
    onChanged();
  }
  async function revoke(k: KeyRow) {
    setBusy(k.id);
    const r = await run(token, "service_key.revoke", { account: row.id, id: k.id });
    setBusy(null);
    if (r.ok) notify(t("Key {name} revoked.", { name: k.label || k.id }));
    else notify(r.message, "error");
    void load();
    onChanged();
  }
  async function copy() {
    if (secret === null) return;
    const field = shown.current?.querySelector<HTMLInputElement>("input") ?? null;
    if (await copyText(secret, field)) notify(t("Copied"));
    else notify(t("Could not copy. Select the key and copy it yourself."), "error");
  }
  const live = (keys ?? []).filter((k) => k.status === "live").length;
  return (
    <div className="stack" role="region" aria-label={t("Keys of {name}", { name: row.id })}>
      <div className="people-head">
        <h4 className="overline">{t("Keys of {name}", { name: row.id })}</h4>
        <Button size="sm" variant="ghost" onClick={onClose}>
          {t("Close")}
        </Button>
      </div>
      <p className="hint">
        {t(
          "A key ends on a date, at most {n} days from now, and an account has at most two that work, so that a key can be replaced without a gap: make the new one, move the caller, revoke the old one.",
          { n: DAYS_MAX },
        )}
      </p>
      {keys !== null && keys.length === 0 && <p className="hint">{t("No keys.")}</p>}
      {keys !== null && keys.length > 0 && (
        <Table caption={t("Keys of {name}", { name: row.id })} dense stack>
          <thead>
            <tr>
              <th scope="col">{t("Label")}</th>
              <th scope="col">{t("Contracts")}</th>
              <th scope="col">{t("Ends")}</th>
              <th scope="col">{t("Last used")}</th>
              <th scope="col">{t("Status")}</th>
              <th scope="col">
                <span className="sr-only">{t("Actions")}</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {keys.map((k) => (
              <tr key={k.id} data-key={k.id}>
                <td className="cell-main">
                  <strong>{k.label || k.id}</strong>
                  {k.imported && <span className="hint"> {t("imported")}</span>}
                </td>
                <td data-label={t("Contracts")}>{k.contracts || t("None (a core key)")}</td>
                <td data-label={t("Ends")}>{momentText(k.expires_at * 1000)}</td>
                <td data-label={t("Last used")}>{when(k.last_used_at)}</td>
                <td>
                  {k.status === "revoked" ? (
                    <Badge tone="danger">{t("Revoked")}</Badge>
                  ) : k.status === "ended" ? (
                    <Badge tone="danger">{t("Ended")}</Badge>
                  ) : k.expiring_soon ? (
                    <Badge tone="warning">{t("Ends in {n} days", { n: k.days_left })}</Badge>
                  ) : (
                    <Badge tone="success">{t("Works")}</Badge>
                  )}
                </td>
                <td className="cell-actions">
                  {k.status === "live" && (
                    <Button
                      size="sm"
                      variant="danger"
                      loading={busy === k.id}
                      aria-label={t("Revoke {name}", { name: k.label || k.id })}
                      onClick={() => void revoke(k)}
                    >
                      {t("Revoke")}
                    </Button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </Table>
      )}
      {secret !== null && (
        // Outside every form, so that no browser keeps the value among its form entries.
        <div className="stack" ref={shown}>
          <Notice tone="warning" title={t("Shown once")}>
            {t("This is the only time the key is shown. Store it like a password.")}
          </Notice>
          <Input
            label={t("Service key")}
            value={secret}
            readOnly
            spellCheck={false}
            autoComplete="off"
            data-testid="service-key"
            onFocus={(e) => e.currentTarget.select()}
          />
          <div className="actionrow">
            <Button onClick={() => void copy()}>{t("Copy")}</Button>
            <Button variant="primary" onClick={() => setSecret(null)}>
              {t("Done")}
            </Button>
          </div>
        </div>
      )}
      {secret === null && (
        <form
          className="stack"
          aria-label={t("Make a key")}
          onSubmit={(e) => {
            e.preventDefault();
            void issue();
          }}
        >
          <Input
            label={t("Label")}
            hint={t("What the key is for. Up to {n} characters, no secrets.", { n: LABEL_MAX })}
            value={label}
            maxLength={LABEL_MAX}
            onChange={(e) => setLabel(e.target.value)}
            autoComplete="off"
          />
          <Input
            label={t("Days it works")}
            hint={t("From 1 to {n}.", { n: DAYS_MAX })}
            type="number"
            min={1}
            max={DAYS_MAX}
            value={days}
            onChange={(e) => setDays(e.target.value)}
            required
          />
          <Input
            label={t("Contracts")}
            hint={t(
              "Empty for a key that calls commands. Otherwise names like reports@1, separated by commas: the key then works only on the routes of those contracts.",
            )}
            value={contracts}
            onChange={(e) => setContracts(e.target.value)}
            autoComplete="off"
          />
          <Failure text={error} />
          <div className="actionrow">
            <Button
              type="submit"
              variant="primary"
              loading={busy === "issue"}
              disabled={!days || live >= 2}
            >
              {t("Make a key")}
            </Button>
          </div>
          {live >= 2 && (
            <p className="hint">
              {t("Two keys work already. Revoke one to make or import another.")}
            </p>
          )}
          <h5 className="overline">{t("Import a key by its hash")}</h5>
          <Input
            label={t("Hash of the key")}
            hint={t(
              "The line that the key-hash command prints for the key the caller already holds. The key itself is never given to this instance.",
            )}
            value={hash}
            onChange={(e) => setHash(e.target.value)}
            autoComplete="off"
            spellCheck={false}
          />
          <Checkbox
            label={t(
              "It is a bare SHA-256 that I vouch for (nobody checked the key is long enough)",
            )}
            checked={unchecked}
            onChange={(e) => setUnchecked(e.target.checked)}
          />
          <div className="actionrow">
            <Button
              loading={busy === "import"}
              disabled={!hash.trim() || !days || live >= 2}
              onClick={() => void importHash()}
            >
              {t("Import the key")}
            </Button>
          </div>
        </form>
      )}
    </div>
  );
}

/** Administrators: the service accounts of the instance. */
export function ServiceAccountsSection({ token, notify }: { token: string; notify: Notify }) {
  const id = useId();
  const [rows, setRows] = useState<Account[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<Account | null>(null);
  const [keysOf, setKeysOf] = useState<string | null>(null);
  const [retiring, setRetiring] = useState<Account | null>(null);
  const [note, setNote] = useState("");
  const [retireError, setRetireError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(async () => {
    const r = await run(token, "service_account.list", {});
    if (r.ok) {
      setRows(r.value as Account[]);
      setProblem(null);
    } else setProblem(r.message);
  }, [token]);
  useEffect(() => void load(), [load]);
  async function toggle(a: Account) {
    setBusy(true);
    const r = await run(token, a.disabled ? "service_account.enable" : "service_account.disable", {
      id: a.id,
    });
    setBusy(false);
    if (r.ok)
      notify(
        a.disabled
          ? t("{name} works again.", { name: a.id })
          : t("{name} is disabled: its keys do not work.", { name: a.id }),
      );
    else notify(r.message, "error");
    void load();
  }
  async function retire(a: Account) {
    setBusy(true);
    setRetireError(null);
    const r = await run(token, "service_account.retire", { id: a.id, note });
    setBusy(false);
    if (!r.ok) return setRetireError(r.message);
    notify(t("{name} is retired and its keys are revoked for good.", { name: a.id }));
    setRetiring(null);
    setNote("");
    setKeysOf(null);
    void load();
  }
  const open = rows?.find((r) => r.id === keysOf) ?? null;
  return (
    <section className="stack" aria-labelledby={`${id}-h`}>
      <div className="people-head">
        <h3 id={`${id}-h`} className="overline">
          {t("Service accounts")}
        </h3>
        <Button size="sm" onClick={() => setCreating(true)}>
          {t("New service account")}
        </Button>
      </div>
      <p className="hint">
        {t(
          "A service account is a machine caller. It has permission groups and keys that end, and no password, no session and no sign-in.",
        )}
      </p>
      {problem !== null && (
        <Notice tone="warning" title={t("Service accounts")}>
          {problem}{" "}
          <Button size="sm" onClick={() => void load()}>
            {t("Try again")}
          </Button>
        </Notice>
      )}
      {rows !== null && rows.length === 0 && <p className="hint">{t("No service accounts.")}</p>}
      {rows !== null && rows.length > 0 && (
        <Table caption={t("Service accounts")} dense stack className="people-table">
          <thead>
            <tr>
              <th scope="col">{t("Name")}</th>
              <th scope="col">{t("Groups")}</th>
              <th scope="col">{t("Keys that work")}</th>
              <th scope="col">{t("Last used")}</th>
              <th scope="col">{t("Status")}</th>
              <th scope="col">
                <span className="sr-only">{t("Actions")}</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.map((a) => (
              <tr key={a.id} data-service={a.id}>
                <td className="cell-main">
                  <strong>{a.id}</strong>
                  {a.description && <div className="hint">{a.description}</div>}
                </td>
                <td className="group-cell" title={a.groups}>
                  {a.groups || <span className="hint">{t("None")}</span>}
                </td>
                <td data-label={t("Keys that work")}>{a.live_keys}</td>
                <td data-label={t("Last used")}>{when(a.last_used_at)}</td>
                <td>
                  {a.retired ? (
                    <Badge tone="danger">{t("Retired")}</Badge>
                  ) : a.disabled ? (
                    <Badge tone="danger">{t("Disabled")}</Badge>
                  ) : (
                    <Badge tone="success">{t("Active")}</Badge>
                  )}
                </td>
                <td className="cell-actions">
                  {!a.retired && (
                    <div className="actionrow">
                      <Button size="sm" onClick={() => setKeysOf(keysOf === a.id ? null : a.id)}>
                        {t("Keys")}
                      </Button>
                      <Button size="sm" variant="ghost" onClick={() => setEditing(a)}>
                        {t("Change")}
                      </Button>
                      <Button size="sm" disabled={busy} onClick={() => void toggle(a)}>
                        {a.disabled ? t("Enable") : t("Disable")}
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        className="danger-text"
                        onClick={() => {
                          setRetiring(a);
                          setNote("");
                          setRetireError(null);
                        }}
                      >
                        {t("Retire")}
                      </Button>
                    </div>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </Table>
      )}
      {open && !open.retired && (
        <KeysPanel
          key={open.id}
          token={token}
          row={open}
          notify={notify}
          onChanged={() => void load()}
          onClose={() => setKeysOf(null)}
        />
      )}
      {creating && (
        <NewAccountDialog
          token={token}
          taken={(rows ?? []).map((a) => a.id)}
          onClose={() => setCreating(false)}
          onDone={(name) => {
            notify(t("Service account {name} created. It has no key yet.", { name }));
            setKeysOf(name);
            void load();
          }}
        />
      )}
      {editing && (
        <EditDialog
          token={token}
          row={editing}
          onClose={() => setEditing(null)}
          onDone={() => {
            notify(t("{name} saved.", { name: editing.id }));
            void load();
          }}
        />
      )}
      {retiring && (
        <ConfirmDialog
          title={t("Retire {name}?", { name: retiring.id })}
          confirmLabel={t("Retire")}
          busy={busy}
          error={retireError}
          onConfirm={() => void retire(retiring)}
          onClose={() => setRetiring(null)}
        >
          <div className="stack">
            <p>
              {t(
                "This disables the account and revokes every key it has, for good. It cannot be enabled again. The record stays, so the security log has a name to point at.",
              )}
            </p>
            <Input
              label={t("Note (optional)")}
              hint={t("A short reason for the security log. No passwords or secrets.")}
              value={note}
              maxLength={200}
              onChange={(e) => setNote(e.target.value)}
              autoComplete="off"
            />
          </div>
        </ConfirmDialog>
      )}
    </section>
  );
}
