import { createServer } from "node:http";
import { test, expect } from "../support/fixtures.ts";

test("website beacon, trusted metrics, saved tile and logs share the command surface", async ({
  page,
  api,
  signIn,
  uid,
}, info) => {
  await signIn("root", "/observability/overview");
  const host = new URL(page.url()).origin;
  const project = uid("shop");
  let snippet = "";
  const site = createServer((_req, res) => {
    res.setHeader("Content-Type", "text/html");
    res.end(snippet);
  });
  await new Promise<void>((resolve) => site.listen(0, "127.0.0.1", resolve));
  const address = site.address();
  if (!address || typeof address === "string") throw new Error("Missing test site address");
  const origin = "http://127.0.0.1:" + address.port;
  const source = await api.create("root", "observation_source", {
    title: project,
    origin,
  });
  const sourceId = String(source.id);
  const path = "/hooks/observe/" + sourceId;
  const server = await api.run("root", "observation.rotate", { source: sourceId });
  const board = uid("report");
  try {
    const visitor = await page.context().newPage();
    snippet =
      '<script defer referrerpolicy="no-referrer" src="' +
      host +
      '/hooks/observe.js" data-source="' +
      sourceId +
      '"></script>';
    const beacon = visitor.waitForResponse((r) => r.url() === host + path);
    await visitor.goto(origin + "/private?secret=hidden");
    const received = await beacon;
    expect(received.status()).toBe(204);
    expect(received.request().postDataJSON()).toEqual({
      kind: "event",
      name: "page_view",
      tags: {},
    });
    expect(received.request().headers()["referer"] ?? "").toBe("");
    await visitor.close();
    const send = (data: object) =>
      page.request.post(path, {
        data,
        headers: { authorization: "Bearer " + String(server.write_key) },
      });
    for (const region of ["north", "north", "south"])
      expect(
        (await send({ kind: "counter", name: "orders", value: 5, tags: { region } })).status(),
      ).toBe(204);
    expect(
      (
        await send({ kind: "log", name: "worker", level: "warn", message: "Delivery delayed" })
      ).status(),
    ).toBe(204);
    await page.reload();
    await page.getByLabel("Project", { exact: true }).selectOption(sourceId);
    await expect(
      page.getByRole("article", { name: "All signals" }).locator(".obs-stat strong"),
    ).toHaveText("5");
    await page.getByRole("button", { name: "New dashboard" }).click();
    const form = page.getByRole("dialog");
    await form.getByLabel("Title").fill(board);
    await form.getByRole("button", { name: "Save", exact: true }).click();
    await expect(page.getByRole("heading", { name: board })).toBeVisible();
    await page.getByRole("button", { name: "Add a tile" }).click();
    await form.getByLabel("Title").fill("Orders by region");
    await form.getByLabel("Signal", { exact: true }).selectOption("counter:orders");
    await form.getByLabel("Visualization").selectOption("Table");
    await form.getByLabel("Group by").selectOption("tag:region");
    await form.getByRole("button", { name: "Save tile" }).click();
    const orders = page.getByRole("article", { name: "Orders by region" });
    await expect(orders).toContainText("north");
    await expect(orders).toContainText("10");
    await info.attach("Observability", { body: await page.screenshot(), contentType: "image/png" });
    await page.reload();
    await page.getByLabel("Dashboard", { exact: true }).selectOption({ label: board });
    await expect(orders).toContainText("south");
    await page.getByRole("button", { name: "Edit dashboard", exact: true }).click();
    await orders.getByRole("button", { name: "Move earlier" }).click();
    await expect(page.locator(".obs-tile").nth(4)).toHaveAccessibleName("Orders by region");
    await page.getByRole("button", { name: "Logs", exact: true }).click();
    await page.getByLabel("Project", { exact: true }).selectOption(sourceId);
    await page.getByLabel("Search logs").fill("delayed");
    await expect(page.locator(".obs-log")).toHaveCount(1);
    await expect(page.locator(".obs-log")).toContainText("Delivery delayed");
    await page.getByLabel("Severity").selectOption("error");
    await expect(page.getByText("No matching logs")).toBeVisible();
    await api.run("root", "observation.revoke", { source: sourceId });
    expect((await send({ kind: "event", name: "sent" })).status()).toBe(401);
  } finally {
    site.close();
    for (const b of await api.list("root", "observation_board"))
      if (b.title === board) await api.run("root", "observation_board.delete", { id: b.id });
    await api.run("root", "observation_source.delete", { id: sourceId });
  }
});
