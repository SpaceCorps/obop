import { useState } from "react";
import { parseAddress, startAddress } from "@obop/host-bridge/address";
import { Button, Dialog, Input, t } from "@obop/ui";

const KEY = "obop-self-hosted-v1";

// Apply the same rules to pasted addresses and untrusted browser storage. Never
// route these through the control plane's instance API or its signed launch form.
export function destination(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const parsed = parseAddress(value, { cleartext: false });
  if (!parsed.ok) return null;
  const href = startAddress(parsed);
  return URL.canParse(href) && new URL(href).href === href ? href : null;
}

function readAddresses(): string[] {
  try {
    const data: unknown = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    if (Array.isArray(data)) {
      return [...new Set(data.map(destination).filter((url) => url !== null))];
    }
  } catch {
    // Opening an address also works with storage disabled.
  }
  return [];
}

function InstanceLink({ href }: { href: string }) {
  return (
    <a href={href} target="_blank" rel="noopener noreferrer" dir="ltr">
      {href}
    </a>
  );
}

function AddressBook({ close }: { close: () => void }) {
  const [saved, setSaved] = useState(readAddresses);
  const [failed, setFailed] = useState(false);
  const [text, setText] = useState("");
  const [checked, setChecked] = useState(false);
  const url = destination(text);
  function update(addresses: string[]) {
    try {
      if (addresses.length) localStorage.setItem(KEY, JSON.stringify(addresses));
      else localStorage.removeItem(KEY);
      setSaved(addresses);
      setText("");
      setChecked(false);
      setFailed(false);
    } catch {
      setFailed(true);
    }
  }
  return (
    <Dialog title={t("Self-hosted instances")} onClose={close}>
      <div className="self-hosted">
        <p>
          {t(
            "Open a trusted address in a new tab and sign in there. No obop hosting account is needed.",
          )}
        </p>
        <form
          onSubmit={(event) => {
            // The dialog is a portal, but React still bubbles submits to the account form.
            event.preventDefault();
            event.stopPropagation();
            setChecked(true);
          }}
        >
          <Input
            label={t("Instance address")}
            placeholder="https://company.example/admin/"
            autoComplete="off"
            autoCapitalize="none"
            spellCheck={false}
            inputMode="url"
            dir="ltr"
            value={text}
            onChange={(event) => {
              setText(event.target.value);
              setChecked(false);
            }}
            error={
              checked && !url
                ? t(
                    "Enter an HTTPS address with an optional admin path, without credentials, a query or a fragment.",
                  )
                : undefined
            }
          />
          {!checked || !url ? (
            <Button type="submit" variant="primary">
              {t("Review address")}
            </Button>
          ) : (
            <div className="instance-link">
              <InstanceLink href={url} />
              {!saved.includes(url) && (
                <Button
                  onClick={() => {
                    update([url, ...saved]);
                  }}
                >
                  {t("Save in this browser")}
                </Button>
              )}
            </div>
          )}
        </form>
        {failed && <p role="alert">{t("This browser could not update saved addresses.")}</p>}
        {saved.length > 0 && (
          <>
            <h3>{t("Saved in this browser profile")}</h3>
            <ul>
              {saved.map((href) => (
                <li key={href} className="instance-link">
                  <InstanceLink href={href} />
                  <Button
                    size="sm"
                    aria-label={t("Forget {address}", { address: href })}
                    onClick={() => update(saved.filter((item) => item !== href))}
                  >
                    {t("Forget")}
                  </Button>
                </li>
              ))}
            </ul>
          </>
        )}
      </div>
    </Dialog>
  );
}

export function SelfHosted() {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button icon="website" aria-haspopup="dialog" onClick={() => setOpen(true)}>
        {t("Self-hosted instances")}
      </Button>
      {open && <AddressBook close={() => setOpen(false)} />}
    </>
  );
}
