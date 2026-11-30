import { createHash } from "node:crypto";
import { expect, test } from "../support/fixtures.ts";

// D102 part 1: an administrator makes a service account, gives it a group, makes a key (shown
// once), rotates it, imports a key by its hash, sets a limit and retires the account, all from
// Customize > Security > Service accounts. The caller (the test) uses the keys on the REST route.
const SECURITY = "/customize/security?tab=security";
const sha = (text: string) => createHash("sha256").update(text).digest("hex");

test.describe("service accounts", () => {
  test("make an account and a key, rotate it, import one by its hash, limit it, retire it", async ({
    page,
    api,
    signIn,
    uid,
    allowHttpErrors,
  }) => {
    test.setTimeout(150_000);
    allowHttpErrors(400, 401, 403, 404, 429);
    const name = uid("svc")
      .toLowerCase()
      .replace(/[^a-z0-9._-]/g, "-");
    await signIn("root", SECURITY);
    const section = page.getByRole("region", { name: "Keys of " + name });
    const table = page.getByRole("table", { name: "Service accounts" });

    // Make the account, with one group.
    await page.getByRole("button", { name: "New service account" }).click();
    const dialog = page.getByRole("dialog", { name: "New service account" });
    await dialog.getByLabel("Name").fill(name);
    await dialog.getByLabel("What it is for").fill("an end to end test");
    await dialog.getByLabel("Filter groups").fill("sales.user");
    // The groups of the platform are not on offer to a machine.
    await expect(dialog.getByRole("checkbox", { name: /platform\.admin/ })).toHaveCount(0);
    await dialog.getByRole("checkbox", { name: "sales.user" }).check();
    await dialog.getByRole("button", { name: "Create service account" }).click();
    await expect(
      page.getByText(`Service account ${name} created. It has no key yet.`),
    ).toBeVisible();
    const row = table.getByRole("row").filter({ has: page.getByRole("cell", { name }) });
    await expect(row).toContainText("sales.user");
    await expect(row).toContainText("Active");

    // Its keys panel opened by itself. A key needs its days; one is made and shown once.
    await expect(section).toBeVisible();
    await expect(section).toContainText("No keys.");
    await section.getByLabel("Label").fill("first");
    await section.getByRole("button", { name: "Make a key" }).click();
    const shown = page.getByTestId("service-key");
    const first = await shown.inputValue();
    expect(first).toMatch(/^obop_svc_[0-9a-f]{64}$/);
    await page.getByRole("button", { name: "Done" }).click();
    await expect(page.getByTestId("service-key")).toHaveCount(0);
    expect(await page.content()).not.toContain(first);

    // The key calls a command as the account, with the account's group and no other.
    expect((await api.post("/api/sale_order/list", {}, first)).status).toBe(200);
    expect((await api.post("/api/lead/list", {}, first)).status).toBe(404);
    // It has no sign-in: the account routes say 403, the MCP endpoint 401.
    expect((await api.get("/api/auth/agent-tokens", first)).status).toBe(403);
    expect(
      (await api.post("/api/auth/agent-token", { scopes: ["sales.user"] }, first)).status,
    ).toBe(403);
    expect((await api.post("/mcp", {}, first)).status).toBe(401);
    expect((await api.post("/api/service_key/list", {}, first)).status).toBe(404);

    // Rotation: a second key, and then no third until one is revoked.
    await section.getByLabel("Label").fill("second");
    await section.getByRole("button", { name: "Make a key" }).click();
    const second = await page.getByTestId("service-key").inputValue();
    await page.getByRole("button", { name: "Done" }).click();
    await expect(section).toContainText("Two keys work already.");
    await expect(section.getByRole("button", { name: "Make a key" })).toBeDisabled();
    await section.getByRole("button", { name: "Revoke first" }).click();
    await expect(page.getByText("Key first revoked.")).toBeVisible();
    expect((await api.post("/api/sale_order/list", {}, first)).status).toBe(401);
    expect((await api.post("/api/sale_order/list", {}, second)).status).toBe(200);

    // Import a key that a caller already holds, by its hash: the instance never sees the key.
    const old = "legacy-Key_0123456789-AbCdEfGhIjKlMnOp-" + name;
    const head = `obop-key-hash-v1:${sha(old)}`;
    const line = `${head}:${sha(head).slice(0, 8)}`;
    await section.getByLabel("Contracts").fill("reports@1");
    await section.getByLabel("Hash of the key").fill(line);
    await section.getByRole("button", { name: "Import the key" }).click();
    await expect(page.getByText("Key imported.")).toBeVisible();
    await expect(section).toContainText("reports@1");
    await expect(section).toContainText("imported");
    // It is a contract key: refused on the command route, which is not its door.
    expect((await api.post("/api/sale_order/list", {}, old)).status).toBe(403);
    expect(await page.content()).not.toContain(old);

    // A limit of the account's own. The calls above count against it too, so the limit is set a
    // little above them and the test calls until the answer is 429 (told to wait).
    await section.getByRole("button", { name: "Close" }).click();
    await row.getByRole("button", { name: "Change" }).click();
    const edit = page.getByRole("dialog", { name: `Change ${name}` });
    await edit.getByLabel("Calls a minute", { exact: true }).fill("14");
    await edit.getByRole("button", { name: "Save" }).click();
    await expect(page.getByText(`${name} saved.`)).toBeVisible();
    let waits = 0;
    for (let i = 0; i < 45 && waits === 0; i++)
      if ((await api.post("/api/sale_order/list", {}, second)).status === 429) waits++;
    expect(waits).toBe(1);

    // Disable stops the key, enable brings it back; retire ends everything for good.
    await row.getByRole("button", { name: "Disable" }).click();
    await expect(row).toContainText("Disabled");
    await row.getByRole("button", { name: "Enable" }).click();
    await expect(row).toContainText("Active");
    await row.getByRole("button", { name: "Retire" }).click();
    const confirm = page.getByRole("alertdialog", { name: `Retire ${name}?` });
    await confirm.getByLabel("Note (optional)").fill("e2e done");
    await confirm.getByRole("button", { name: "Retire" }).click();
    await expect(
      page.getByText(`${name} is retired and its keys are revoked for good.`),
    ).toBeVisible();
    await expect(row).toContainText("Retired");

    // The log says who did what, and holds neither a key nor a hash.
    await page.reload();
    const log = page.getByRole("table", { name: "Security log" });
    for (const kind of [
      "Service account created",
      "Service key made",
      "Service key imported",
      "Service key revoked",
      "Service account retired",
    ])
      await expect(log).toContainText(kind);
    const text = (await log.textContent()) ?? "";
    for (const secret of [first, second, old, sha(first), sha(second), sha(old)])
      expect(text).not.toContain(secret);
  });
});
