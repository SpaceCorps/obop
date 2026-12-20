import type { Locator, Page } from "@playwright/test";
import { aiUrl, appUrl, fakeModelBinary } from "../support/env.ts";
import { expect, test } from "../support/fixtures.ts";

// The AI assistant's panel (D110, docs/spec/hosted-ai.md section 5) in the real built app, against the
// real server and a scripted model. The `ai` instance (support/serve.ts) is given a model: the
// `fake_anthropic` example of obop-agent, which answers the Messages shape with a fixed script and
// calls no real model. What it does with what a person types:
//   "create"                       asks for the tool lead__create (a lead titled "Created by the fake agent")
//   "list" or "leads"              asks for lead__list
//   "budget"                       answers the proxy's budget error (the allowance is used)
//   after a tool's answer          says what the tool answered
//   anything else                  "Hello from the fake model."
// so the words typed below keep clear of those four. The other instances have no model.

const FAKE_ANSWER = "Hello from the fake model.";
const FAKE_LEAD = "Created by the fake agent";

test.skip(
  !fakeModelBinary() && !process.env.CI,
  "build it first: cargo build -p obop-agent --example fake_anthropic",
);
test.describe.configure({ mode: "serial" });

const aiButton = (page: Page) => page.getByRole("button", { name: "AI assistant", exact: true });
const sheet = (page: Page) => page.getByRole("dialog", { name: "AI assistant" });
const composer = (scope: Page | Locator) =>
  scope.getByRole("textbox", { name: "Message the assistant" });
const history = (scope: Page | Locator) =>
  scope.getByRole("complementary", { name: "Chat history" });
const thread = (scope: Page | Locator) => scope.getByRole("log");

/** Say something in the open panel and wait until the assistant has answered it (`answer` is a text of the reply). */
async function say(scope: Page | Locator, text: string, answer: string | RegExp) {
  await composer(scope).fill(text);
  await composer(scope).press("Enter");
  await expect(thread(scope)).toContainText(answer);
  await expect(composer(scope)).toBeEnabled();
}

test.describe("the assistant on an instance that has a model", () => {
  test.use({ baseURL: aiUrl() });

  test("a button beside the account menu opens the panel, Ctrl+J too; a first question is answered and named", async ({
    page,
    api,
    signIn,
  }) => {
    await signIn("sam");
    const button = aiButton(page);
    await expect(button).toBeVisible();
    // In the top bar, the last control before the account menu, on the same row.
    const before = await button.evaluate((el) => {
      let own: Element = el; // the button may sit in a wrapper (its tooltip)
      while (own.parentElement && !own.parentElement.classList.contains("topbar"))
        own = own.parentElement;
      return {
        inTopbar: !!own.parentElement,
        next: own.nextElementSibling?.className ?? "",
      };
    });
    expect(before).toEqual({ inTopbar: true, next: "systray" });
    const account = page.getByRole("button", { name: "Account", exact: true });
    const [a, m] = [await button.boundingBox(), await account.boundingBox()];
    expect(a!.x + a!.width, "the AI button is left of the account menu").toBeLessThanOrEqual(m!.x);
    expect(Math.abs(a!.y + a!.height / 2 - (m!.y + m!.height / 2))).toBeLessThan(a!.height);
    await expect(button).toHaveAttribute("aria-expanded", "false");

    // The button opens the panel, a sheet with its welcome and the composer; Escape closes it.
    await button.click();
    await expect(sheet(page)).toBeVisible();
    await expect(button).toHaveAttribute("aria-expanded", "true");
    await expect(sheet(page).getByRole("heading", { name: "How can I help?" })).toBeVisible();
    await expect(composer(sheet(page))).toBeEnabled();
    await page.keyboard.press("Escape");
    await expect(sheet(page)).toHaveCount(0);
    await expect(button).toHaveAttribute("aria-expanded", "false");

    // Ctrl+J (Cmd+J on a Mac) toggles it from anywhere.
    await page.keyboard.press("ControlOrMeta+j");
    await expect(sheet(page)).toBeVisible();
    await page.keyboard.press("ControlOrMeta+j");
    await expect(sheet(page)).toHaveCount(0);
    await page.keyboard.press("ControlOrMeta+j");
    await expect(sheet(page)).toBeVisible();

    // The first question: the person's words and the scripted answer show, and the chat takes its
    // name from the question, not "New chat".
    const question = "What is the status of the Kestrel project?";
    await say(sheet(page), question, FAKE_ANSWER);
    await expect(thread(sheet(page))).toContainText(question);

    // The history lists it under a day heading.
    await sheet(page).getByRole("button", { name: "Chat history" }).click();
    const list = history(sheet(page));
    await expect(list.getByRole("heading", { name: "Today", level: 3 })).toBeVisible();
    const row = list.getByRole("button", { name: question, exact: true });
    await expect(row).toHaveCount(1);
    await expect(list.getByText("New chat")).toHaveCount(0);

    // After a reload the chat and both of its messages are still there.
    await page.reload();
    await expect(button).toBeVisible();
    await button.click();
    await sheet(page).getByRole("button", { name: "Chat history" }).click();
    await expect(row).toHaveCount(1);
    await row.click();
    await expect(thread(sheet(page))).toContainText(question);
    await expect(thread(sheet(page))).toContainText(FAKE_ANSWER);
    // What the server holds agrees: one chat, titled by the question, two messages.
    const chats = (await api.run("sam", "ai_session.list")).filter(
      (c: any) => c.title === question,
    );
    expect(chats).toHaveLength(1);
    expect(chats[0].message_count).toBe(2);
  });

  test("a change the assistant proposes waits in the approvals inbox, and the record exists only once the person approves", async ({
    page,
    api,
    signIn,
  }) => {
    // At the default level (Assistant) every change is a proposal. Leads with the scripted title, now.
    const leads = async () =>
      (
        await api.run("sam", "lead.list", {
          filter: [{ field: "title", op: "eq", value: FAKE_LEAD }],
        })
      ).length as number;
    const before = await leads();
    await signIn("sam");
    await aiButton(page).click();
    await say(sheet(page), "Please create a new lead for me", "The tool answered");

    // The assistant used a tool, and says so in a folded step; its change is a card that waits.
    const steps = sheet(page).locator("details.ai-steps");
    await expect(steps.locator("summary").first()).toHaveText("Used 1 tool");
    const card = sheet(page).getByRole("link", { name: /Waiting for your approval/ });
    await expect(card).toHaveCount(1);
    await expect(card).toContainText("The assistant proposed a change");
    // Nothing was created by asking.
    expect(await leads()).toBe(before);

    // The card leads to the approvals inbox, on that very plan, and the sheet is out of the way.
    const target = (await card.getAttribute("href")) ?? "";
    expect(target).toMatch(/^#\/approvals\?id=[0-9a-zA-Z-]+$/);
    await card.click();
    await expect(page).toHaveURL(new RegExp(`${target.replace("?", "\\?")}$`));
    await expect(sheet(page)).toHaveCount(0);
    const panel = page.locator("aside[data-plan-panel]");
    await expect(panel).toBeVisible();
    await expect(panel.getByRole("heading", { level: 2 })).toContainText("An agent asks to");
    expect(await leads()).toBe(before);

    // The person approves; only then is the lead made.
    await panel.getByRole("button", { name: "Approve and create" }).click();
    await expect(page.locator(".toast").filter({ hasText: "Approved." })).toBeVisible();
    expect(await leads()).toBe(before + 1);
  });
});

test.describe("the assistant on an instance with no model", () => {
  test.use({ baseURL: appUrl() });

  test("is there and says that AI is not set up, and sends nothing", async ({ page, signIn }) => {
    await signIn("sam");
    await aiButton(page).click();
    await expect(sheet(page)).toBeVisible();
    await expect(sheet(page).getByText("AI is not set up")).toBeVisible();
    await expect(composer(sheet(page))).toBeDisabled();
  });
});
