import { expect, test } from "../support/fixtures.ts";

// Read-only models (D103, P2) over the real server and the real back office: a model that its
// package marks `read_only = true` is written by the account that holds its write group by name
// (the publisher, `roy`, with the bulk upsert of P1) and by nobody by hand. The administrator holds
// every group and is refused all the same; the back office shows the records with a note that says
// why and with no New, Import, Edit or Delete.

test.describe("Read-only models", () => {
  test.setTimeout(120_000);

  test("the back office shows a read-only model as read-only and the publisher still writes it", async ({
    page,
    signIn,
    api,
    uid,
    scratchModule,
    allowHttpErrors,
  }) => {
    // The refused writes of the administrator are the 403 this test expects.
    allowHttpErrors(403);
    const model = await scratchModule({
      id: "ropub",
      title: uid("Feed"),
      readOnly: true,
      fields: [{ name: "code", required: true, unique: true }, { name: "title" }],
    });
    const root = await api.token("root");
    const roy = await api.token("roy");
    const code = uid("item").replace(/\s+/g, "-");
    const heading = uid("Published headline");

    // The publisher writes with the bulk upsert, twice: the second call changes nothing.
    const publish = (title: string) =>
      api.post(`/api/${model}/bulk_upsert`, { key: ["code"], rows: [{ code, title }] }, roy);
    const first = await publish(heading);
    expect(first.status, JSON.stringify(first.json)).toBe(200);
    expect(first.json.value.created).toBe(1);
    const again = await publish(heading);
    expect(again.json.value.unchanged).toBe(1);

    // The administrator is refused every write, with the code and the reason.
    for (const [command, body] of [
      ["create", { code: "x" }],
      ["bulk_upsert", { key: ["code"], rows: [{ code, title: "taken over" }] }],
      ["bulk_delete", { key: ["code"], rows: [{ code }] }],
    ] as const) {
      const r = await api.post(`/api/${model}/${command}`, body, root);
      expect(r.status, `${command}: ${JSON.stringify(r.json)}`).toBe(403);
      expect(r.json.code).toBe("denied");
      expect(r.json.error).toContain("is read-only");
    }
    const rows = await api.run("root", `${model}.list`);
    expect(rows).toHaveLength(1);
    expect(rows[0].title).toBe(heading);

    // The metadata says so to the administrator, who still reads the records.
    const meta = await api.get("/api/meta", root);
    const info = meta.json.modules.flatMap((m: any) => m.models).find((m: any) => m.name === model);
    expect(info.read_only).toBe(true);
    expect([
      info.can_create,
      info.can_bulk_create,
      info.can_bulk_upsert,
      info.can_bulk_delete,
      info.can_update,
      info.can_delete,
    ]).toEqual([false, false, false, false, false, false]);

    // The back office, as the administrator: the records and the note, nothing to write with.
    await signIn("root", `/${model}/${model}?view=list`);
    const note = page.getByTestId("read-only-note");
    await expect(note).toBeVisible();
    await expect(note).toContainText("Read-only");
    await expect(page.getByText(heading)).toBeVisible();
    await expect(page.getByRole("button", { name: "New", exact: true })).toHaveCount(0);
    await expect(page.getByRole("button", { name: /import/i })).toHaveCount(0);
    // A record opens for reading, and its fields cannot be changed.
    await page.getByText(heading).click();
    const panel = page.getByRole("complementary", { name: /record$/ });
    await expect(panel).toBeVisible();
    await expect(panel.getByRole("button", { name: "More actions" })).toHaveCount(0);
    // The form says so, shows the value as text and has no field to type in, and no Save.
    await expect(panel.locator(".rec-readonly")).toContainText("Read only for you");
    await expect(panel.getByText(heading)).toBeVisible();
    await expect(panel.getByRole("textbox")).toHaveCount(0);
    await expect(panel.getByRole("button", { name: /^save/i })).toHaveCount(0);
  });

  test("the publisher's own back office offers the writes the server allows it", async ({
    page,
    signIn,
    uid,
    scratchModule,
  }) => {
    await scratchModule({
      id: "ropub",
      title: uid("Feed"),
      readOnly: true,
      fields: [{ name: "code", required: true, unique: true }, { name: "title" }],
    });
    // The same model, signed in as the account that holds its write group by name: the note is
    // still there (it is the model's), and the button the administrator was not offered is.
    await signIn("roy", "/ropub/ropub?view=list");
    await expect(page.getByTestId("read-only-note")).toBeVisible();
    await expect(page.getByRole("button", { name: "New", exact: true })).toBeVisible();
  });
});
