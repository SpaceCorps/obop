import type { Locator, Page } from "@playwright/test";
import { expect, test, type Api } from "../support/fixtures.ts";

// "Create and edit…" of a picker (inputs/RefPicker.tsx) opens a form above the record. The form is
// drawn elsewhere on the page but belongs to the picker, so what happens in it (its button turns
// busy, its submit) must not count as leaving, or saving, the line the picker is in
// (LinesSection.tsx). When it closes, the picker's list stays closed until the person asks for it.

const panelOf = (page: Page, sheet = false) =>
  page.getByRole(sheet ? "dialog" : "complementary", { name: "Quotation / Order record" });
const linesOf = (panel: Locator) => panel.getByRole("region", { name: "Order lines" });
const openLists = (page: Page) => page.locator('[role="combobox"][aria-expanded="true"]');

/** Type a name in the focused picker and open the full form with it. */
async function createAndEdit(page: Page, name: string, model: string) {
  // A click in a field that has the focus puts the caret in its text: replace all of it.
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.type(name);
  await page.getByRole("option", { name: "Create and edit…" }).click();
  const dialog = page.getByRole("dialog", { name: `New ${model}` });
  await expect(dialog.getByRole("textbox", { name: "Name" }).first()).toHaveValue(name);
  return dialog;
}

async function newOrder(api: Api, uid: (s: string) => string) {
  const customer = await api.create("root", "party", { name: uid("Picker customer") });
  const order = await api.create("root", "sale_order", { party_id: customer.id });
  const lines = async () =>
    (await api.list("root", "sale_order_line")).filter((l) => l.order_id === order.id);
  const products = async (name: string) =>
    (await api.list("root", "product")).filter((p) => p.name === name);
  return { id: order.id, customer: customer.name as string, lines, products };
}

/** The writes of one command that the page sends from now on. */
function writes(page: Page, command: string) {
  const sent: string[] = [];
  page.on("request", (r) => {
    if (new URL(r.url()).pathname === `/api/${command}`) sent.push(r.postData() ?? "");
  });
  return sent;
}

for (const { width, height, sheet } of [
  { width: 1440, height: 900, sheet: false },
  { width: 1024, height: 768, sheet: true },
])
  test.describe(`a line of a table, at ${width} px`, () => {
    test.use({ viewport: { width, height } });

    test("Create puts the new product in the new line, which is saved once", async ({
      page,
      signIn,
      api,
      uid,
    }) => {
      const order = await newOrder(api, uid);
      const name = uid("Made for a line");
      await signIn("root", `/sales/sale_order?id=${order.id}&full=1`);
      const lines = linesOf(panelOf(page, sheet));
      const created = writes(page, "sale_order_line/create");
      await lines.getByRole("button", { name: "Add a line" }).click();
      const product = lines.getByLabel("Product, line 1");
      await expect(product).toBeFocused();
      const dialog = await createAndEdit(page, name, "product");
      await dialog.getByLabel("Sales price").fill("24.90");
      await dialog.getByRole("button", { name: "Create", exact: true }).click();

      await expect(dialog).toHaveCount(0);
      await expect(product).toHaveValue(name);
      // As after any pick of a product: the cursor is in the quantity, its text selected, and
      // nothing is open.
      await expect(lines.getByLabel("Quantity, line 1")).toBeFocused();
      await expect(openLists(page)).toHaveCount(0);
      expect(created).toHaveLength(0);
      await page.keyboard.type("3");
      await lines.getByRole("heading", { name: "Order lines" }).click();

      await expect(lines.locator("tfoot")).toContainText("€74.70");
      const [made, ...more] = await order.products(name);
      expect(more).toHaveLength(0);
      expect(
        (await order.lines()).map((l) => [l.product_id, l.quantity, l.unit_price_minor]),
      ).toEqual([[made.id, 3, 2490]]);
      expect(created).toHaveLength(1);
    });

    for (const way of ["Discard", "Escape"])
      test(`${way} leaves the new line as it was, and the list closed`, async ({
        page,
        signIn,
        api,
        uid,
      }) => {
        const order = await newOrder(api, uid);
        const name = uid("Never made");
        await signIn("root", `/sales/sale_order?id=${order.id}&full=1`);
        const lines = linesOf(panelOf(page, sheet));
        await lines.getByRole("button", { name: "Add a line" }).click();
        const product = lines.getByLabel("Product, line 1");
        await expect(product).toBeFocused();
        const leave = async () => {
          const dialog = await createAndEdit(page, name, "product");
          if (way === "Escape") await page.keyboard.press("Escape");
          else await dialog.getByRole("button", { name: "Discard" }).click();
          await expect(dialog).toHaveCount(0);
          await expect(product).toBeFocused();
          await expect(openLists(page)).toHaveCount(0);
        };
        await leave();
        // The arrow keys, a click and typing open the list; so does Tab into the field.
        await page.keyboard.press("ArrowDown");
        await expect(openLists(page)).toHaveCount(1);
        await page.keyboard.press("Escape");
        await expect(openLists(page)).toHaveCount(0);
        await product.click();
        await expect(openLists(page)).toHaveCount(1);
        await page.keyboard.press("Tab");
        await page.keyboard.press("Shift+Tab");
        await expect(product).toBeFocused();
        await expect(openLists(page)).toHaveCount(1);

        // What was typed in the line before is still there.
        await lines.getByLabel("Quantity, line 1").fill("3");
        await product.click();
        await leave();
        await expect(lines.getByLabel("Quantity, line 1")).toHaveValue("3");
        expect(await order.products(name)).toHaveLength(0);
        expect(await order.lines()).toHaveLength(0);
      });

    test("an empty new line still goes away when it is left after the form", async ({
      page,
      signIn,
      api,
      uid,
    }) => {
      const order = await newOrder(api, uid);
      await signIn("root", `/sales/sale_order?id=${order.id}&full=1`);
      const lines = linesOf(panelOf(page, sheet));
      await lines.getByRole("button", { name: "Add a line" }).click();
      await expect(lines.getByLabel("Product, line 1")).toBeFocused();
      const dialog = await createAndEdit(page, uid("Never made"), "product");
      await page.keyboard.press("Escape");
      await expect(dialog).toHaveCount(0);
      await expect(lines.locator("tbody tr")).toHaveCount(1);
      await lines.getByRole("heading", { name: "Order lines" }).click();
      await expect(lines.locator("tbody tr")).toHaveCount(0);
      expect(await order.lines()).toHaveLength(0);
    });

    test("Create in a saved line changes that line once", async ({ page, signIn, api, uid }) => {
      const order = await newOrder(api, uid);
      const line = await api.create("root", "sale_order_line", {
        order_id: order.id,
        description: uid("Kept text"),
        quantity: 2,
        unit_price_minor: 1000,
      });
      const name = uid("Made for a saved line");
      await signIn("root", `/sales/sale_order?id=${order.id}&full=1`);
      const lines = linesOf(panelOf(page, sheet));
      const updated = writes(page, "sale_order_line/update");
      await lines.getByLabel("Product, line 1").click();
      const dialog = await createAndEdit(page, name, "product");
      await dialog.getByRole("button", { name: "Create", exact: true }).click();
      await expect(dialog).toHaveCount(0);
      await expect(lines.getByLabel("Product, line 1")).toHaveValue(name);
      await expect(lines.getByLabel("Quantity, line 1")).toBeFocused();
      await expect(openLists(page)).toHaveCount(0);
      expect(updated).toHaveLength(0);
      await lines.getByRole("heading", { name: "Order lines" }).click();
      const [made, ...more] = await order.products(name);
      expect(more).toHaveLength(0);
      await expect
        .poll(async () =>
          (await order.lines()).map((l) => [l.product_id, l.description, l.quantity]),
        )
        .toEqual([[made.id, line.description, 2]]);
      expect(updated).toHaveLength(1);
    });
  });

test.describe("a line in the sheet of a phone", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("Create fills the new line, and only Add saves it", async ({ page, signIn, api, uid }) => {
    const order = await newOrder(api, uid);
    const name = uid("Made on a phone");
    await signIn("root", `/sales/sale_order?id=${order.id}&full=1`);
    const created = writes(page, "sale_order_line/create");
    await page.getByRole("button", { name: "Add a line" }).click();
    const sheet = page.getByRole("dialog", { name: "New line" });
    const product = sheet.getByRole("combobox", { name: "Product" });
    await expect(product).toBeFocused();
    const form = await createAndEdit(page, name, "product");
    await form.getByLabel("Sales price").fill("24.90");
    await form.getByRole("button", { name: "Create", exact: true }).click();
    await expect(page.locator(".toast").filter({ hasText: "Product created" })).toBeVisible();
    // The product's form is not the line's: the line was not checked. Counted now, without waiting:
    // a toast goes away by itself.
    expect(await page.locator(".toast.error").allInnerTexts()).toEqual([]);
    await expect(form).toHaveCount(0);
    await expect(product).toHaveValue(name);
    await expect(sheet.getByLabel("Quantity")).toBeFocused();
    await expect(openLists(page)).toHaveCount(0);
    expect(created).toHaveLength(0);
    await sheet.getByLabel("Quantity").fill("3");
    await sheet.getByRole("button", { name: "Add", exact: true }).click();
    await expect(sheet).toHaveCount(0);
    const [made, ...more] = await order.products(name);
    expect(more).toHaveLength(0);
    expect((await order.lines()).map((l) => [l.product_id, l.quantity])).toEqual([[made.id, 3]]);
    expect(created).toHaveLength(1);
  });

  test("the sheet of a saved line stays open after Create, Discard and Escape", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    const order = await newOrder(api, uid);
    const line = await api.create("root", "sale_order_line", {
      order_id: order.id,
      description: uid("Kept text"),
      quantity: 2,
      unit_price_minor: 1000,
    });
    const name = uid("Made on a phone");
    await signIn("root", `/sales/sale_order?id=${order.id}&full=1`);
    const updated = writes(page, "sale_order_line/update");
    await page.getByRole("button", { name: "Edit line 1" }).click();
    const sheet = page.getByRole("dialog", { name: line.description });
    const product = sheet.getByRole("combobox", { name: "Product" });
    for (const way of ["Create", "Discard", "Escape"]) {
      await product.click();
      const form = await createAndEdit(page, name, "product");
      if (way === "Escape") await page.keyboard.press("Escape");
      else await form.getByRole("button", { name: way, exact: true }).click();
      await expect(form).toHaveCount(0);
      await expect(sheet).toBeVisible();
      await expect(openLists(page)).toHaveCount(0);
      await expect(product).toHaveValue(name);
      expect(await order.products(name)).toHaveLength(1);
    }
    expect(updated).toHaveLength(0);
    await sheet.getByRole("button", { name: "Save" }).click();
    await expect(sheet).toHaveCount(0);
    const [made] = await order.products(name);
    expect((await order.lines()).map((l) => [l.product_id, l.description])).toEqual([
      [made.id, line.description],
    ]);
    expect(updated).toHaveLength(1);
  });
});

test("the list of a picker outside the lines stays closed after the form too", async ({
  page,
  signIn,
  api,
  uid,
}) => {
  const order = await newOrder(api, uid);
  const name = uid("Made as a customer");
  await signIn("root", `/sales/sale_order?id=${order.id}&full=1`);
  const customer = panelOf(page).getByRole("combobox", { name: "Customer" });
  await expect(customer).toHaveValue(order.customer);
  for (const way of ["Discard", "Escape", "Create"]) {
    await customer.click();
    const form = await createAndEdit(page, name, "contact");
    if (way === "Escape") await page.keyboard.press("Escape");
    else await form.getByRole("button", { name: way, exact: true }).click();
    await expect(form).toHaveCount(0);
    await expect(customer).toHaveValue(way === "Create" ? name : order.customer);
    await expect(customer).toBeFocused();
    // No other list either: the field after Customer is a picker too.
    await expect(openLists(page)).toHaveCount(0);
  }
  expect((await api.list("root", "party")).filter((p) => p.name === name)).toHaveLength(1);
});

test("the quick Create makes one product and keeps the new line", async ({
  page,
  signIn,
  api,
  uid,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const order = await newOrder(api, uid);
  const name = uid("Quickly made");
  await signIn("root", `/sales/sale_order?id=${order.id}&full=1`);
  const lines = linesOf(panelOf(page));
  const created = writes(page, "sale_order_line/create");
  await lines.getByRole("button", { name: "Add a line" }).click();
  await expect(lines.getByLabel("Product, line 1")).toBeFocused();
  await page.keyboard.type(name);
  await page.getByRole("option", { name: `Create “${name}”` }).click();
  await expect(lines.getByLabel("Product, line 1")).toHaveValue(name);
  await expect(openLists(page)).toHaveCount(0);
  // The quantity, as after any pick of a product; the price that is still missing comes next.
  await expect(lines.getByLabel("Quantity, line 1")).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(lines.getByLabel("Unit price, line 1")).toBeFocused();
  await page.keyboard.type("10");
  await page.keyboard.press("Enter");
  await expect(lines.locator("tfoot")).toContainText("€10.00");
  const [made, ...more] = await order.products(name);
  expect(more).toHaveLength(0);
  expect((await order.lines()).map((l) => l.product_id)).toEqual([made.id]);
  expect(created).toHaveLength(1);
});
