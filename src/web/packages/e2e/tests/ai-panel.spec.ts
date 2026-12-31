import type { Locator, Page } from "@playwright/test";
import { tr } from "../support/catalogue.ts";
import { aiUrl, appUrl, fakeModelBinary } from "../support/env.ts";
import { expect, test, type Api } from "../support/fixtures.ts";
import { layoutProblems } from "../support/layout.ts";
import { audit, TOUCH } from "../support/touch.ts";

// The AI assistant's panel (D110, docs/spec/hosted-ai.md section 5) in the real built app, against the
// real server and a scripted model. The `ai` instance (support/serve.ts) is given a model: the
// `fake_anthropic` example of obop-agent, which answers the Messages shape with a fixed script and
// calls no real model. What it does with what a person types:
//   "create"                       asks for the tool lead__create (a lead titled "Created by the fake agent")
//   "list" or "leads"              asks for lead__list
//   "budget"                       answers the proxy's budget error (the allowance is used)
//   "unknown model"                answers that it does not know the model
//   "wait 5 seconds"               takes that long for its first answer
//   "then wait 5 seconds"          takes that long after a tool has answered
//   "as a table", "very long"      answers with a wide Markdown table, or with forty paragraphs
//   "ask me"                       asks two questions with options (`ask_user`); the message that
//                                  answers them gets "Thanks, noted." and the answers back
//   "which model"                  says the model the request asked for
//   after a tool's answer          says what the tool answered
//   anything else                  "Hello from the fake model."
// so the words typed below keep clear of these where they do not mean them. The other instances have
// no model. The `ai` instance may use three models, so the panel's header offers a choice.
//
// Every question ends in a number made from the clock, so a chat found by its title or its words is
// this test's own, whatever the earlier tests (or an earlier run of this one) left in the history.

const FAKE_ANSWER = "Hello from the fake model.";
const FAKE_LEAD = "Created by the fake agent";

test.skip(
  !fakeModelBinary() && !process.env.CI,
  "build it first: cargo build -p obop-agent --example fake_anthropic",
);

let counter = 0;
const tag = () => `${Date.now().toString().slice(-9)}${++counter}`;

/** The top-bar button; its name also says when a turn runs or an answer is unread. */
const aiButton = (page: Page) =>
  page.getByRole("button", {
    name: /^AI assistant( \((working|new answer|working, new answer)\))?$/,
  });
const sheet = (page: Page) => page.getByRole("dialog", { name: "AI assistant" });
const composer = (scope: Page | Locator) =>
  scope.getByRole("textbox", { name: "Message the assistant" });
const history = (scope: Page | Locator) =>
  scope.getByRole("complementary", { name: "Chat history" });
const thread = (scope: Page | Locator) => scope.getByRole("log");
/** The line under a turn that is running. */
const working = (scope: Page | Locator) => thread(scope).locator(".ai-working");
/** What the server wrote for the turns that ended without an answer. */
const notes = (scope: Page | Locator) => thread(scope).locator(".ai-note");
const search = (page: Page) => page.getByRole("searchbox", { name: "Search your chats" });
/** The chip beside the composer; its name says the level it is at. */
const chip = (page: Page, level: string) =>
  page.getByRole("button", { name: `Autonomy: ${level}. Change` });

/** Say something in the open panel and wait until its turn has ended (`answer` is a text of the reply). */
async function say(scope: Page | Locator, text: string, answer: string | RegExp) {
  await composer(scope).fill(text);
  await composer(scope).press("Enter");
  await expect(thread(scope)).toContainText(answer);
  await expect(working(scope)).toHaveCount(0);
}

/** A chat made through the API as `who` (the panel's own flows are tried elsewhere); returns its id. */
async function chat(api: Api, who: "sam" | "dana" | "root", text: string): Promise<string> {
  const said = await api.run(who, "ai.send", { text });
  expect(said.status, JSON.stringify(said)).toBe("ok");
  return said.session;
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
    // In the tray at the end of the top bar, before the account menu, on the same row.
    expect(await button.evaluate((el) => !!el.closest(".topbar > .systray"))).toBe(true);
    const account = page.getByRole("button", { name: "Account", exact: true });
    const [a, m] = [await button.boundingBox(), await account.boundingBox()];
    expect(a!.x + a!.width, "the AI button is left of the account menu").toBeLessThanOrEqual(m!.x);
    expect(Math.abs(a!.y + a!.height / 2 - (m!.y + m!.height / 2))).toBeLessThan(a!.height);
    await expect(button).toHaveAttribute("aria-expanded", "false");

    // The button opens the panel, a sheet with its welcome and the composer; Escape closes it.
    await button.click();
    await expect(sheet(page)).toBeVisible();
    await expect(button).toHaveAttribute("aria-expanded", "true");
    // The panel fills the sheet. No child may paint over its rounded corners.
    await expect(sheet(page)).toHaveCSS("overflow", "clip");
    await expect(sheet(page)).not.toHaveCSS("border-top-left-radius", "0px");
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
    const question = `What is the status of the Kestrel project ${tag()}?`;
    await say(sheet(page), question, FAKE_ANSWER);
    await expect(thread(sheet(page))).toContainText(question);

    // The history lists it under a day heading.
    await sheet(page).getByRole("button", { name: "Chats" }).click();
    const list = history(sheet(page));
    await expect(list.getByRole("heading", { name: "Today", level: 3 })).toBeVisible();
    const row = list.getByRole("button", { name: question, exact: true });
    await expect(row).toHaveCount(1);
    await expect(list.getByText("New chat")).toHaveCount(0);

    // After a reload the chat and both of its messages are still there.
    await page.reload();
    await expect(button).toBeVisible();
    await button.click();
    await sheet(page).getByRole("button", { name: "Chats" }).click();
    await expect(row).toHaveCount(1);
    await row.click();
    await expect(thread(sheet(page))).toContainText(question);
    await expect(thread(sheet(page))).toContainText(FAKE_ANSWER);
    // The level is the instance's and `ai.autonomy_set` is for administrators: sam reads which level it
    // is, what it means and who sets it, and has nothing to change it with (audit UI9, Z33). The text
    // of the open popover is the proof that the page has settled and that the chip is the one that is
    // only read; counting buttons that are not there could pass before the chip was drawn (Z52).
    await sheet(page)
      .getByRole("button", { name: "Autonomy: Assistant. What it means", exact: true })
      .click();
    await expect(
      sheet(page).getByText("An administrator sets this for everyone who uses this instance."),
    ).toBeVisible();
    await expect(sheet(page).getByText(/^Assistant\. Proposes changes\./)).toBeVisible();
    await expect(page.getByRole("slider")).toHaveCount(0);
    await expect(page.getByRole("button", { name: "Set for everyone" })).toHaveCount(0);
    await expect(chip(page, "Assistant")).toHaveCount(0);
    await page.keyboard.press("Escape");
    // The server answers a command a person may not run exactly as it answers one that does not exist,
    // 404 with {"error":"not found"}, never 403 (see permissions.spec.ts). The administrator's test is
    // the control that the command is there.
    const refused = await api.post("/api/ai/autonomy_set", { level: 3 }, await api.token("sam"));
    expect(refused.status).toBe(404);
    expect(refused.json).toMatchObject({ error: "not found" });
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
    await say(sheet(page), `Please create a new lead for me ${tag()}`, "The tool answered");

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
    // It is there for the person to see, as a card on the leads board.
    await page.goto("/#/crm/lead");
    await expect(page.getByRole("article", { name: FAKE_LEAD, exact: true })).toHaveCount(
      before + 1,
    );

    // The turn is in the security log: who, the level, the model, the tool call and the proposal.
    const log = (await api.run("root", "security_event.list", { limit: 1000 })) as any[];
    expect(
      log.some(
        (e) =>
          e.kind === "ai_turn" &&
          e.user === "sam" &&
          /level 2, model [^,]+, 2 steps, 1 tool calls, 1 proposals, status ok$/.test(e.detail),
      ),
    ).toBe(true);
  });

  test("an administrator changes how much the assistant may do with the chip, once per choice, and it stays after a reload", async ({
    page,
    api,
    signIn,
  }) => {
    await signIn("root");
    await aiButton(page).click();
    try {
      await expect(chip(page, "Assistant")).toBeVisible();
      await chip(page, "Assistant").click();
      const slider = page.getByRole("slider", { name: "How much the agent does" });
      await expect(slider).toHaveAttribute("aria-valuenow", "2");
      // The popover opens on the slider and says whom the level is for.
      await expect(slider).toBeFocused();
      await expect(
        sheet(page).getByText("This applies to everyone who uses this instance."),
      ).toBeVisible();
      // A key press only moves the slider (audit UI9): nothing is stored until the choice is made.
      await page.keyboard.press("ArrowRight");
      await expect(slider).toHaveAttribute("aria-valuenow", "3");
      await expect(slider).toHaveAttribute(
        "aria-valuetext",
        /^Full\. Creates and edits records at once/,
      );
      // A press anywhere else drops it (Z33): it used to widen the whole instance to Full.
      await thread(sheet(page)).click({ position: { x: 8, y: 8 } });
      await expect(slider).toHaveCount(0);
      await expect(chip(page, "Assistant")).toBeVisible();
      expect(await api.run("root", "ai.autonomy_get")).toMatchObject({ level: 2 });

      // Full is asked about first, with the focus on the way back.
      await chip(page, "Assistant").click();
      await page.keyboard.press("End");
      await page.keyboard.press("Enter");
      const question = page.getByRole("alertdialog", {
        name: "Set the assistant to Full for everyone?",
      });
      await expect(question.getByRole("button", { name: "Cancel" })).toBeFocused();
      expect(await api.run("root", "ai.autonomy_get")).toMatchObject({ level: 2 });
      await question.getByRole("button", { name: "Set to Full" }).click();
      await expect(question).toHaveCount(0);
      await expect(chip(page, "Full")).toBeVisible();
      expect(await api.run("root", "ai.autonomy_get")).toMatchObject({ level: 3, stored: true });

      // The choice is the instance's, not the page's: it is there after a reload.
      await page.reload();
      await aiButton(page).click();
      await expect(chip(page, "Full")).toBeVisible();

      // And back, by the keyboard alone: one write, no question, and the focus is on the chip again.
      await chip(page, "Full").focus();
      await page.keyboard.press("Enter");
      await expect(slider).toBeFocused();
      await page.keyboard.press("ArrowLeft");
      await page.keyboard.press("Enter");
      await expect(chip(page, "Assistant")).toBeVisible();
      await expect(chip(page, "Assistant")).toBeFocused();
      expect(await api.run("root", "ai.autonomy_get")).toMatchObject({ level: 2, stored: true });

      // Both changes are in the security log, by the administrator.
      const log = (await api.run("root", "security_event.list", { limit: 1000 })) as any[];
      const changes = log.filter((e) => e.kind === "ai_autonomy_set" && e.actor === "root");
      expect(changes.map((e) => e.detail)).toEqual(
        expect.arrayContaining(["from 2 to 3", "from 3 to 2"]),
      );
    } finally {
      // Leave the level the way the other tests expect it.
      if ((await api.run("root", "ai.autonomy_get")).level !== 2)
        await api.run("root", "ai.autonomy_set", { level: 2 });
    }
  });

  test("the history is searched in full, a chat is renamed, archived and restored, and deleting one deletes its messages for good", async ({
    page,
    api,
    signIn,
  }) => {
    const n = tag();
    // Three chats. The title of the second is cut at 60 characters, so what it is found by, the word
    // at its end, is in its messages only.
    const [orchid, falcon] = [
      `Remind me about the Orchid delivery ${n}`,
      `Who sent the Falcon parcel ${n}`,
    ];
    const heron = `Summarise the latest notes about the Heron account, and mention the word zebrafish${n}`;
    const heronTitle = `${heron.slice(0, 60)}...`;
    await chat(api, "sam", orchid);
    const heronId = await chat(api, "sam", heron);
    await chat(api, "sam", falcon);

    await signIn("sam", "/ai");
    const list = history(page);
    const row = (title: string) => list.getByRole("button", { name: title, exact: true });
    for (const title of [orchid, heronTitle, falcon]) await expect(row(title)).toBeVisible();
    await expect(list.getByRole("heading", { name: "Today", level: 3 })).toBeVisible();

    // Search looks at the titles and at every message, after the typing pauses.
    await search(page).fill(`orchid delivery ${n}`);
    await expect(row(orchid)).toBeVisible();
    await expect(row(falcon)).toHaveCount(0);
    await expect(row(heronTitle)).toHaveCount(0);
    await search(page).fill(`zebrafish${n}`);
    await expect(row(heronTitle)).toBeVisible();
    await expect(row(orchid)).toHaveCount(0);
    await search(page).fill(`nothing says this ${n}`);
    await expect(list.getByText("No chat matches.")).toBeVisible();
    await search(page).fill("");
    for (const title of [orchid, heronTitle, falcon]) await expect(row(title)).toBeVisible();

    // Archive one: it leaves the list, a search still finds it marked Archived, and Restore brings it back.
    const actions = (title: string) => list.getByRole("button", { name: `Chat actions: ${title}` });
    await actions(falcon).click();
    await page.getByRole("menuitem", { name: "Archive" }).click();
    await expect(row(falcon)).toHaveCount(0);
    await expect(row(orchid)).toBeVisible();
    await search(page).fill(`falcon parcel ${n}`);
    const archived = list.locator(".ai-session", { hasText: falcon });
    await expect(archived).toContainText("Archived");
    await actions(falcon).click();
    await page.getByRole("menuitem", { name: "Restore" }).click();
    await expect(archived).not.toContainText("Archived");
    await search(page).fill("");
    await expect(row(falcon)).toBeVisible();

    // Open the Heron chat, then delete it: the question first, then it is gone with its messages.
    await row(heronTitle).click();
    await expect(thread(page)).toContainText(`zebrafish${n}`);
    await expect(thread(page)).toContainText(FAKE_ANSWER);
    await actions(heronTitle).click();
    await page.getByRole("menuitem", { name: "Delete" }).click();
    const ask = page.getByRole("alertdialog", { name: "Delete this chat?" });
    await expect(ask).toContainText(
      `“${heronTitle}” and all its messages are deleted for good. This cannot be undone.`,
    );
    await ask.getByRole("button", { name: "Cancel" }).click();
    await expect(row(heronTitle)).toBeVisible();
    await actions(heronTitle).click();
    await page.getByRole("menuitem", { name: "Delete" }).click();
    await ask.getByRole("button", { name: "Delete", exact: true }).click();
    await expect(row(heronTitle)).toHaveCount(0);
    // The chat that was open is closed with it.
    await expect(page.getByRole("heading", { name: "How can I help?" })).toBeVisible();
    await expect(row(orchid)).toBeVisible();
    await expect(row(falcon)).toBeVisible();

    // The server really let go of it: no chat, no message, and it stays gone after a reload.
    const gone = await api.post("/api/ai_session/get", { id: heronId }, await api.token("sam"));
    expect(gone.status).toBe(400);
    expect(gone.json.code).toBe("record_not_found");
    const messages = await api.run("sam", "ai_message.list", {
      filter: [{ field: "session", op: "eq", value: heronId }],
    });
    expect(messages).toEqual([]);
    await page.reload();
    await expect(row(orchid)).toBeVisible();
    await expect(row(heronTitle)).toHaveCount(0);

    // A chat is renamed where it stands, and keeps its new name.
    const renamed = `Orchid plan ${n}`;
    await actions(orchid).click();
    await page.getByRole("menuitem", { name: "Rename" }).click();
    const field = page.getByRole("textbox", { name: "Name of the chat" });
    await field.fill(renamed);
    await field.press("Enter");
    await expect(row(renamed)).toBeVisible();
    await expect(row(orchid)).toHaveCount(0);
    await page.reload();
    await expect(row(renamed)).toBeVisible();
  });

  test("a chat is private to the person who had it, an administrator included", async ({
    page,
    api,
    signIn,
  }) => {
    const n = tag();
    const secret = `Tell me about the Kingfisher ${n}`;
    const id = await chat(api, "sam", secret);
    expect((await api.run("sam", "ai_session.list")).map((c: any) => c.title)).toContain(secret);

    // Another person opens the panel: she has no chats, and a search for sam's words finds nothing.
    await signIn("dana", "/ai");
    await expect(history(page).getByText("No chats yet.")).toBeVisible();
    await expect(history(page).getByText(secret)).toHaveCount(0);
    await search(page).fill(`kingfisher ${n}`);
    await expect(history(page).getByText("No chat matches.")).toBeVisible();

    // Nor can she, or the administrator, reach it by any command: it reads as a chat that is not there.
    for (const who of ["dana", "root"] as const) {
      const token = await api.token(who);
      const mine = await api.run(who, "ai_session.list");
      expect(mine.map((c: any) => c.title)).not.toContain(secret);
      const found = await api.run(who, "ai_session.search", { q: `kingfisher ${n}` });
      expect(found.total, `${who} searching`).toBe(0);
      const messages = await api.run(who, "ai_message.list", {
        filter: [{ field: "session", op: "eq", value: id }],
      });
      expect(messages, `${who} reading its messages`).toEqual([]);
      for (const [command, body] of [
        ["ai_session/get", { id }],
        ["ai_session/update", { id, title: "mine now" }],
        ["ai_session/delete", { id }],
        ["ai/send", { session: id, text: "may I continue this?" }],
      ] as const) {
        const r = await api.post(`/api/${command}`, body, token);
        expect(r.status, `${who} ${command}`).toBe(400);
        expect(r.json.code, `${who} ${command}`).toBe("record_not_found");
      }
    }
    // And it is still sam's, whole.
    const kept = await api.run("sam", "ai_message.list", {
      filter: [{ field: "session", op: "eq", value: id }],
    });
    expect(kept.map((m: any) => m.role)).toEqual(["user", "assistant"]);
  });

  test("a spent allowance is told in plain words; the question the server stored is in the chat, not back in the composer", async ({
    page,
    signIn,
  }) => {
    await signIn("sam");
    await aiButton(page).click();
    // The scripted model answers a question about the budget with the proxy's budget error.
    const words = `What is left of the budget this month ${tag()}?`;
    await composer(sheet(page)).fill(words);
    await composer(sheet(page)).press("Enter");
    // The panel's own notice (its title is exactly this) and, in the thread, the sentence the server
    // wrote into the chat for the turn that stopped (it says more, so it is not an exact match).
    const notice = sheet(page).getByText("This month's AI allowance is used", { exact: true });
    await expect(notice).toBeVisible();
    await expect(
      sheet(page).getByText("You can read your chats. The assistant answers again when"),
    ).toBeVisible();
    // The server stores the question before it asks the model, so the chat has it once: it is read
    // back into the thread, and the composer is empty (the words would otherwise be sent twice) and
    // waits, because the allowance is used (audit ABU7, UI3).
    await expect(thread(sheet(page)).locator(".ai-msg.mine")).toHaveCount(1);
    await expect(thread(sheet(page))).toContainText(words);
    await expect(composer(sheet(page))).toHaveValue("");
    await expect(composer(sheet(page))).toBeDisabled();
    await expect(sheet(page).getByRole("button", { name: "Send", exact: true })).toBeDisabled();
    // The model did not answer and no answer is made up for it: the one assistant message is the
    // note the server wrote for a turn that stopped, which says what happened and that nothing changed.
    await expect(thread(sheet(page)).locator(".ai-msg:not(.mine)")).toHaveCount(1);
    await expect(notes(sheet(page))).toContainText("This month's AI allowance is used");
    await expect(notes(sheet(page))).toContainText("Nothing was changed.");
  });

  test("the administrator can switch the assistant off for everybody in Customize, and on again", async ({
    page,
    api,
    signIn,
  }) => {
    const switchOf = page.getByRole("switch", { name: "Turn the AI assistant on" });
    await signIn("root", "/customize/ai?tab=ai");
    await expect(switchOf).toBeChecked();
    await expect(aiButton(page)).toBeVisible();
    try {
      // The box is controlled: it changes when the setting is saved, so it is clicked, then waited for.
      await switchOf.click();
      await expect(switchOf).not.toBeChecked();
      // The button is gone at once, and stays gone after a reload.
      await expect(aiButton(page)).toHaveCount(0);
      await page.reload();
      await expect(switchOf).not.toBeChecked();
      await expect(aiButton(page)).toHaveCount(0);
      // For everybody: sam's status says off, and what he sends is answered "disabled", not asked of a model.
      expect(await api.run("sam", "ai.status")).toMatchObject({ enabled: false });
      const sent = await api.run("sam", "ai.send", { text: "Anybody there?" });
      expect(sent).toMatchObject({ status: "disabled", messages: [], plan_ids: [] });

      await switchOf.click();
      await expect(switchOf).toBeChecked();
      await expect(aiButton(page)).toBeVisible();
      expect(await api.run("sam", "ai.status")).toMatchObject({ enabled: true });
    } finally {
      // The setting is the instance's: put it back whatever happened above.
      await api.run("root", "ai.configure", { enabled: true });
    }
  });

  // The instance settings are one object that the theme, the apps and the sign-in policy share, and
  // the AI switches were in it too: the page keeps a copy, and "Set for everyone" on the Theme tab put
  // back an assistant that had just been switched off, and the level somebody else had chosen
  // meanwhile (audit API1, UI10). They have a row of their own now (D118), which no other screen and
  // no client with an old copy of the object can write over.
  test("'Set for everyone' on the Theme tab keeps what was changed in the AI settings, here or elsewhere", async ({
    page,
    api,
    signIn,
  }) => {
    const switchOf = page.getByRole("switch", { name: "Turn the AI assistant on" });
    const before = (await api.run("root", "setting.get", { id: "instance" })).value as string;
    try {
      await signIn("root", "/customize/ai?tab=ai");
      await expect(switchOf).toBeChecked();
      await switchOf.click();
      await expect(switchOf).not.toBeChecked();
      // Another administrator chooses a level while this page is open: the page's copy has not seen it.
      await api.run("root", "ai.autonomy_set", { level: 1 });

      // To another screen of the same page, with no reload, and save the theme for everyone.
      await page.getByRole("tab", { name: "Theme" }).click();
      await page.getByRole("button", { name: "Rose" }).click();
      await page.getByRole("button", { name: "Set for everyone" }).click();
      await expect(
        page.locator(".toast").filter({ hasText: "Set as the default for everyone" }),
      ).toBeVisible();

      // The theme is saved, and the assistant is still off, at the level that was chosen meanwhile.
      const now = JSON.parse((await api.run("root", "setting.get", { id: "instance" })).value);
      expect(now.theme).toMatchObject({ accent: "#d6336c" });
      const off = { enabled: false, switched_on: false, level: 1 };
      expect(await api.run("sam", "ai.status")).toMatchObject(off);
      // Nor does a client that saves the object as it was before any of this.
      await api.run("root", "setting.update", { id: "instance", value: before });
      expect(await api.run("sam", "ai.status")).toMatchObject(off);
      const log = (await api.run("root", "security_event.list", { limit: 1000 })) as any[];
      expect(log.filter((e) => e.kind === "ai_configured").map((e) => e.detail)).toContain(
        "enabled from true to false",
      );
    } finally {
      await api.run("root", "setting.update", { id: "instance", value: before });
      await api.run("root", "ai.configure", { enabled: true });
      await api.run("root", "ai.autonomy_set", { level: 2 });
    }
  });

  // A turn may take two minutes. The panel used to say one line for all of it, with no way out, and a
  // turn that ended without an answer left nothing to press (audit UI17, Z51).
  test("a slow answer shows what it has done so far, is stopped with one press, and can be asked again", async ({
    page,
    api,
    signIn,
  }) => {
    test.setTimeout(60_000);
    await signIn("sam");
    await aiButton(page).click();
    // The list is read at once; the scripted model then takes its time over the answer.
    const question = `Please list the leads, then wait 40 seconds ${tag()}`;
    await composer(sheet(page)).fill(question);
    await composer(sheet(page)).press("Enter");
    await expect(working(sheet(page))).toContainText("The assistant is working…");
    // The step that is done is there while the turn still runs, and so is the time it has taken.
    await expect(thread(sheet(page)).getByText("Look up leads", { exact: true })).toBeVisible();
    await expect(working(sheet(page)).locator(".ai-elapsed")).toHaveText(/^\d+s$/);
    // The field stays free, so the next question can be written meanwhile.
    await composer(sheet(page)).fill("Half a thought");

    await sheet(page).getByRole("button", { name: "Stop", exact: true }).click();
    await expect(working(sheet(page))).toHaveCount(0);
    await expect(notes(sheet(page))).toHaveCount(1);
    await expect(notes(sheet(page))).toContainText("You stopped this answer.");
    await expect(notes(sheet(page))).toContainText("Nothing was changed.");
    // The button that was pressed is "Send" again, and the keyboard goes on in the field.
    await expect(composer(sheet(page))).toBeFocused();
    await expect(composer(sheet(page))).toHaveValue("Half a thought");
    await expect(sheet(page).getByRole("button", { name: "Send", exact: true })).toBeEnabled();
    // The server stopped it too, long before the forty seconds: the chat says so to every reader.
    const [c] = (await api.run("sam", "ai_session.list")).filter((x: any) => x.title === question);
    const rows = (await api.run("sam", "ai_message.list", {
      filter: [{ field: "session", op: "eq", value: c.id }],
    })) as any[];
    expect(rows.filter((m) => m.note).map((m) => m.note)).toEqual(["stopped"]);

    // The same question again, with one press; what is typed stays where it is.
    await notes(sheet(page)).getByRole("button", { name: "Try again" }).click();
    await expect(working(sheet(page))).toBeVisible();
    await expect(thread(sheet(page)).locator(".ai-msg.mine")).toHaveText([
      new RegExp(question),
      new RegExp(question),
    ]);
    await expect(composer(sheet(page))).toHaveValue("Half a thought");
    await sheet(page).getByRole("button", { name: "Stop", exact: true }).click();
    await expect(working(sheet(page))).toHaveCount(0);
    await expect(notes(sheet(page))).toHaveCount(2);
  });

  test("the sheet can be closed while an answer is on its way, and the answer is there when it opens again", async ({
    page,
    signIn,
  }) => {
    await signIn("sam");
    await aiButton(page).click();
    await composer(sheet(page)).fill(`Please wait 5 seconds ${tag()}`);
    await composer(sheet(page)).press("Enter");
    await expect(working(sheet(page))).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(sheet(page)).toHaveCount(0);
    // The page underneath is free meanwhile; the panel says that the turn still runs, then its answer.
    await aiButton(page).click();
    await expect(working(sheet(page))).toBeVisible();
    await expect(thread(sheet(page))).toContainText(FAKE_ANSWER);
    await expect(working(sheet(page))).toHaveCount(0);
  });

  test("a turn that fails says why, and is asked again with one press", async ({
    page,
    signIn,
  }) => {
    await signIn("sam");
    await aiButton(page).click();
    await say(sheet(page), `Which unknown model is this ${tag()}?`, "does not know the model");
    // The sentence is said once, in the thread, where it stays; no second one lies over the composer.
    await expect(notes(sheet(page))).toHaveCount(1);
    await expect(notes(sheet(page))).toContainText("An administrator must set it.");
    await expect(sheet(page).locator(".ai-problem")).toHaveCount(0);
    await notes(sheet(page)).getByRole("button", { name: "Try again" }).click();
    await expect(notes(sheet(page))).toHaveCount(2);
    await expect(thread(sheet(page)).locator(".ai-msg.mine")).toHaveCount(2);
    // Only the newest one can be asked again.
    await expect(thread(sheet(page)).getByRole("button", { name: "Try again" })).toHaveCount(1);
  });

  // On a wide screen the sheet grew with what was in it, and on a narrow one the page did, so a long
  // conversation pushed the message field off the screen.
  test("a very long answer is read from its question, with the message field in reach in the sheet and on the page, at every width", async ({
    page,
    signIn,
  }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    await signIn("sam");
    await aiButton(page).click();
    await say(sheet(page), `Tell me something short ${tag()}`, FAKE_ANSWER);
    const question = `Tell me something very long ${tag()}`;
    await say(sheet(page), question, "Paragraph 40.");
    const asked = thread(sheet(page)).locator(".ai-msg.mine", { hasText: question });
    const below = (await asked.boundingBox())!.y - (await thread(sheet(page)).boundingBox())!.y;
    expect(below, "the question is at the top of the thread").toBeGreaterThanOrEqual(0);
    expect(below).toBeLessThan(40);
    await expect(thread(sheet(page)).getByText(/^Paragraph 1\./)).toBeInViewport();

    const inReach = async (scope: Page | Locator, where: string) => {
      const send = scope.getByRole("button", { name: "Send", exact: true });
      await expect(composer(scope), where).toBeInViewport({ ratio: 1 });
      await expect(send, where).toBeInViewport({ ratio: 1 });
      // The end of the answer is reached in the thread's own box.
      await thread(scope).evaluate((el) => (el.scrollTop = el.scrollHeight));
      await expect(thread(scope).getByText(/^Paragraph 40\./), where).toBeInViewport();
      await expect(composer(scope), where).toBeInViewport({ ratio: 1 });
    };
    const widths = [1280, 768, 375];
    for (const width of widths) {
      await page.setViewportSize({ width, height: 800 });
      await inReach(sheet(page), `the sheet at ${width} px`);
    }
    // The same chat on the page, which takes the place of the sheet.
    await page.goto("/#/ai");
    await expect(sheet(page)).toHaveCount(0);
    for (const width of widths) {
      await page.setViewportSize({ width, height: 800 });
      await inReach(page, `the page at ${width} px`);
      expect(
        await page.evaluate(() => document.documentElement.scrollHeight - innerHeight),
        `the page itself does not scroll at ${width} px`,
      ).toBeLessThanOrEqual(0);
    }
  });

  for (const user of ["root", "sam"] as const) {
    test(`Account Settings opens the Customize tabs available to ${user}`, async ({
      page,
      signIn,
    }) => {
      await signIn(user);
      await page.getByRole("button", { name: "Account", exact: true }).click();
      await page.getByRole("menuitem", { name: "Settings", exact: true }).click();
      await expect(page.getByRole("tab", { name: "Theme", selected: true })).toBeVisible();
      await expect(page.getByRole("tab", { name: "Security" })).toBeVisible();
      await expect(page.getByRole("tab", { name: "AI agents" })).toHaveCount(
        user === "root" ? 1 : 0,
      );
    });
  }

  test("Chats opens beyond the first three and confirms deletion without closing the sheet", async ({
    page,
    api,
    signIn,
  }) => {
    const titles = ["Atlas", "Birch", "Cedar", "Dahlia", "Elm"].map((name) => name + " " + tag());
    for (const title of titles) await api.run("root", "ai_session.create", { title });
    await signIn("root");
    await aiButton(page).click();
    const panel = sheet(page);
    const chats = panel.getByRole("button", { name: "Chats", exact: true });
    await chats.click();
    await expect(search(page)).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(chats).toBeFocused();
    await expect(history(panel)).toBeHidden();
    await chats.click();
    await composer(panel).click();
    await expect(history(panel)).toBeHidden();
    await chats.click();
    const list = history(panel);
    for (const name of titles)
      await expect(list.getByRole("button", { name, exact: true })).toBeVisible();
    const oldest = titles[0]!;
    await list.getByRole("button", { name: oldest, exact: true }).click();
    await expect(list).toBeHidden();
    await chats.click();
    const remove = list.getByRole("button", { name: "Delete " + oldest, exact: true });
    await remove.click();
    const ask = page.getByRole("alertdialog", { name: "Delete this chat?" });
    await expect(ask).toContainText(oldest);
    await ask.getByRole("button", { name: "Cancel" }).click();
    await expect(remove).toBeVisible();
    await remove.click();
    await ask.getByRole("button", { name: "Delete", exact: true }).click();
    await expect(remove).toHaveCount(0);
    await expect(list.getByRole("button", { name: titles[1]!, exact: true })).toBeVisible();
  });

  test("the keyboard is in the message field when the panel opens and back where it was when it closes", async ({
    page,
    signIn,
  }) => {
    await signIn("sam");
    // From the button.
    await aiButton(page).focus();
    await page.keyboard.press("Enter");
    await expect(composer(sheet(page))).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(sheet(page)).toHaveCount(0);
    await expect(aiButton(page)).toBeFocused();
    // From wherever the person is, with the shortcut.
    const account = page.getByRole("button", { name: "Account", exact: true });
    await account.focus();
    await page.keyboard.press("ControlOrMeta+j");
    await expect(composer(sheet(page))).toBeFocused();
    await page.keyboard.press("ControlOrMeta+j");
    await expect(sheet(page)).toHaveCount(0);
    await expect(account).toBeFocused();
    // A new chat and an opened one go on in the field too, with no mouse.
    await page.keyboard.press("ControlOrMeta+j");
    const question = `What does the Avocet file say ${tag()}?`;
    await say(sheet(page), question, FAKE_ANSWER);
    await sheet(page).getByRole("button", { name: "New chat", exact: true }).press("Enter");
    await expect(sheet(page).getByRole("heading", { name: "How can I help?" })).toBeVisible();
    await expect(composer(sheet(page))).toBeFocused();
    await sheet(page).getByRole("button", { name: "Chats" }).press("Enter");
    await history(sheet(page)).getByRole("button", { name: question, exact: true }).press("Enter");
    await expect(thread(sheet(page))).toContainText(question);
    await expect(composer(sheet(page))).toBeFocused();
  });
});

// What a person chooses and hears from the assistant: the model at the top, options to click where it
// asks, which chats are busy or have news, and voice input (a stand-in for the browser's recogniser:
// no microphone and no speech service take part).
test.describe("the assistant's model, questions, status and voice", () => {
  test.use({ baseURL: aiUrl() });
  // Dana asks here: sam's sends above come to the limit of 20 a minute by now.

  test("a model is chosen at the top of the panel, used for the chat and offered again", async ({
    page,
    signIn,
  }) => {
    await signIn("dana");
    await aiButton(page).click();
    const picker = sheet(page).getByRole("button", { name: /^AI model: / });
    await expect(picker).toHaveAccessibleName("AI model: e2e-scripted-model");
    const first = `Which model answers this ${tag()}?`;
    await say(sheet(page), first, "You are talking to e2e-scripted-model.");

    await picker.click();
    await page.getByRole("menuitemradio", { name: /Claude Opus 5\.6/ }).click();
    await expect(picker).toHaveAccessibleName("AI model: Claude Opus 5.6");
    await say(
      sheet(page),
      `Which model is it now ${tag()}?`,
      "You are talking to claude-opus-5-6.",
    );

    // After a reload the chat still has it, and a new chat begins with it as the last pick.
    await page.reload();
    await aiButton(page).click();
    await sheet(page).getByRole("button", { name: "Chats" }).click();
    await history(sheet(page)).getByRole("button", { name: first, exact: true }).click();
    await expect(picker).toHaveAccessibleName("AI model: Claude Opus 5.6");
    await sheet(page).getByRole("button", { name: "New chat", exact: true }).click();
    await expect(picker).toHaveAccessibleName("AI model: Claude Opus 5.6");
  });

  test("the assistant's questions are answered by clicking the options", async ({
    page,
    signIn,
  }) => {
    await signIn("dana");
    await aiButton(page).click();
    await say(sheet(page), `Please ask me about the sign ${tag()}`, "Which colour should");
    const card = thread(sheet(page)).getByRole("group", { name: "Questions from the assistant" });
    const send = card.getByRole("button", { name: "Send answers" });
    await expect(send).toBeDisabled();
    await expect(thread(sheet(page)).locator("details.ai-steps")).toHaveCount(0);
    await card.getByRole("radio", { name: "Green" }).click();
    await expect(send).toBeDisabled();
    await card.getByRole("checkbox", { name: "A frame" }).click();
    await card.getByRole("textbox", { name: "Other" }).nth(1).fill("A hook");
    await send.click();
    await expect(thread(sheet(page))).toContainText("Thanks, noted.");
    await expect(thread(sheet(page)).locator(".ai-msg.mine").last()).toContainText("Colour: Green");
    await expect(thread(sheet(page)).locator(".ai-msg.mine").last()).toContainText(
      "Extras: A frame, A hook",
    );
    // Answered: the questions are still read, and nothing in them can be pressed.
    await expect(card).toContainText("What should come with the sign?");
    await expect(card.getByRole("radio")).toHaveCount(0);
    await expect(card.getByRole("button")).toHaveCount(0);
  });

  test("switch between two active chats without mixing drafts or answers", async ({
    page,
    signIn,
  }) => {
    await signIn("dana");
    await aiButton(page).click();
    const panel = sheet(page);
    const first = `Please wait 5 seconds ${tag()}`;
    const second = `Another question ${tag()}`;
    await composer(panel).fill(first);
    await composer(panel).press("Enter");
    await expect(working(panel)).toBeVisible();
    await panel.getByRole("button", { name: "New chat", exact: true }).click();
    const chats = panel.getByRole("button", { name: "Chats", exact: true });
    await expect(chats.locator(".spinner")).toBeVisible();
    await say(panel, second, FAKE_ANSWER);
    await composer(panel).fill("Leave this draft here");
    await expect(chats).toContainText("New answer", { timeout: 15000 });
    await chats.click();
    await history(panel).locator(".ai-session", { hasText: first }).click();
    await expect(thread(panel)).toContainText(first);
    await expect(thread(panel)).not.toContainText(second);
    await expect(composer(panel)).toHaveValue("");
    await chats.click();
    await history(panel).locator(".ai-session", { hasText: second }).click();
    await expect(composer(panel)).toHaveValue("Leave this draft here");
    await expect(thread(panel)).toContainText(second);
  });

  test("the history and the button say which chat is answering and which has an answer", async ({
    page,
    signIn,
  }) => {
    await signIn("dana");
    const entry = page.locator("button.ai-entry");
    await aiButton(page).click();
    const question = `Please wait 5 seconds ${tag()}`;
    await composer(sheet(page)).fill(question);
    await composer(sheet(page)).press("Enter");
    await expect(working(sheet(page))).toBeVisible();
    await sheet(page).getByRole("button", { name: "Chats" }).click();
    const row = history(sheet(page)).locator(".ai-session", { hasText: question });
    await expect(row.locator(".spinner")).toBeVisible();
    // Escape dismisses the picker first, then the sheet. The answer arrives off screen.
    await page.keyboard.press("Escape");
    await expect(history(sheet(page))).toBeHidden();
    await page.keyboard.press("Escape");
    await expect(sheet(page)).toHaveCount(0);
    await expect(entry).toHaveAttribute("aria-label", "AI assistant (working)");
    await expect(entry).toHaveAttribute("aria-label", "AI assistant (new answer)", {
      timeout: 15_000,
    });
    await entry.click();
    await expect(thread(sheet(page))).toContainText(FAKE_ANSWER);
    await expect(entry).toHaveAttribute("aria-label", "AI assistant");
  });

  test("a chat answered elsewhere shows a spinner, then that it has an answer", async ({
    page,
    api,
    signIn,
  }) => {
    const question = `Please wait 8 seconds ${tag()}`;
    const elsewhere = chat(api, "dana", question);
    await expect
      .poll(async () => (await api.run("dana", "ai.status")).running.length)
      .toBeGreaterThan(0);
    await signIn("dana");
    await aiButton(page).click();
    await sheet(page).getByRole("button", { name: "Chats" }).click();
    const row = history(sheet(page)).locator(".ai-session", { hasText: question });
    await expect(row.locator(".spinner")).toBeVisible();
    await elsewhere;
    await expect(row).toContainText("New answer", { timeout: 15_000 });
    await expect(row.locator(".spinner")).toHaveCount(0);
  });

  test("voice input writes what is heard into the field and never sends it", async ({
    page,
    signIn,
  }) => {
    // The browser's recogniser is replaced: the test says what it "heard".
    await page.addInitScript(() => {
      class Heard {
        lang = "";
        continuous = false;
        interimResults = false;
        onresult: ((e: unknown) => void) | null = null;
        onerror: ((e: unknown) => void) | null = null;
        onend: (() => void) | null = null;
        start() {
          Object.assign(globalThis, { heard: this });
        }
        stop() {
          this.onend?.();
        }
        abort() {
          this.onend?.();
        }
      }
      for (const name of ["SpeechRecognition", "webkitSpeechRecognition"])
        Object.defineProperty(window, name, { configurable: true, value: Heard });
    });
    await signIn("dana");
    await aiButton(page).click();
    const mic = sheet(page).getByRole("button", { name: "Voice input" });
    await mic.click();
    await expect(mic).toHaveAttribute("aria-pressed", "true");
    await expect(sheet(page).getByText(/^Listening\. Your browser turns speech/)).toBeVisible();
    await page.evaluate(() =>
      (globalThis as any).heard.onresult({
        results: [Object.assign([{ transcript: "which model is this" }], { isFinal: true })],
      }),
    );
    await expect(composer(sheet(page))).toHaveValue("which model is this");
    // Escape stops listening and leaves the sheet open; nothing was sent.
    await page.keyboard.press("Escape");
    await expect(mic).toHaveAttribute("aria-pressed", "false");
    await expect(sheet(page)).toBeVisible();
    await expect(thread(sheet(page)).locator(".ai-msg")).toHaveCount(0);
    await composer(sheet(page)).press("Enter");
    await expect(thread(sheet(page))).toContainText("You are talking to");
  });
});

// The panel in a hand: what a first look offers, an answer with a table wider than the screen, what can
// be done with an answer, and the history. `isMobile` and `hasTouch` make the browser a phone's.
test.describe("the assistant on a phone", () => {
  test.use({
    baseURL: aiUrl(),
    viewport: { width: 375, height: 812 },
    hasTouch: true,
    isMobile: true,
  });

  test("an empty chat offers questions about the person's own apps; an answer's table scrolls in its own box, and the answer is copied and followed to its records", async ({
    page,
    signIn,
  }) => {
    // What is copied is recorded, not put on the clipboard of the machine that runs the test.
    await page.addInitScript(() => {
      const copied: string[] = [];
      Object.assign(globalThis, { copied });
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: { writeText: async (text: string) => void copied.push(text) },
      });
    });
    await signIn("sam");
    await aiButton(page).tap();
    // Sam sells: he is asked about leads and quotes, and not about the invoices he may not see.
    const ideas = sheet(page).getByRole("list", { name: "Ideas to start with" });
    await expect(ideas.getByRole("button")).toHaveText([
      "Show my open leads as a table",
      "Which quotes are still waiting for an answer?",
      "What can you help me with?",
    ]);
    // On a touch screen the keyboard stays down until it is asked for: it would cover half of this.
    await expect(composer(sheet(page))).not.toBeFocused();

    await ideas.getByRole("button", { name: "Show my open leads as a table" }).tap();
    const table = thread(sheet(page)).getByRole("table");
    await expect(table).toBeVisible();
    await expect(working(sheet(page))).toHaveCount(0);
    // Six columns do not fit a phone: the table moves sideways in its own box and the screen does not.
    // An amount keeps its currency beside it, and no row is more than two lines high.
    const box = await thread(sheet(page))
      .getByRole("group", { name: "Table" })
      .evaluate((el) => ({
        wide: el.scrollWidth,
        shown: el.clientWidth,
        lines: [...el.querySelectorAll("tbody tr")].map((tr) =>
          [...tr.children].map((td) => {
            const text = document.createRange();
            text.selectNodeContents(td);
            return new Set([...text.getClientRects()].map((r) => Math.round(r.top))).size;
          }),
        ),
      }));
    expect(box.wide).toBeGreaterThan(box.shown);
    expect(box.lines.map((cells) => cells[3])).toEqual([1, 1, 1]);
    expect(Math.max(...box.lines.flat())).toBeLessThanOrEqual(2);
    expect(await layoutProblems(page)).toEqual([]);

    // The answer is taken along as it was written, so it is still a table where it is pasted.
    await thread(sheet(page)).getByRole("button", { name: "Copy", exact: true }).tap();
    await expect(thread(sheet(page)).getByRole("button", { name: "Copied" })).toBeVisible();
    const copied = await page.evaluate(() => (globalThis as any).copied as string[]);
    expect(copied).toHaveLength(1);
    expect(copied[0]).toContain("| Acme renewal | Erika Example |");

    // And it leads to what it was read from; the sheet gives way to the page.
    const records = thread(sheet(page)).getByRole("list", { name: "Records behind this answer" });
    await records.getByRole("link", { name: "Leads" }).tap();
    await expect(page).toHaveURL(/#\/crm\/lead$/);
    await expect(sheet(page)).toHaveCount(0);
  });

  test("the history fills the sheet, every control is big enough for a finger, and choosing a chat shows it", async ({
    page,
    api,
    signIn,
  }) => {
    const n = tag();
    const question = `When does the Lapwing contract end ${n}, and who has to be told about it before then?`;
    await chat(api, "sam", question);
    const title = `${question.slice(0, 60)}...`;
    await signIn("sam");
    await aiButton(page).tap();
    await sheet(page).getByRole("button", { name: "Chats" }).tap();
    const list = history(sheet(page));
    const row = list.getByRole("button", { name: title, exact: true });
    await expect(row).toBeVisible();
    await expect(thread(sheet(page))).toBeHidden();
    expect(await layoutProblems(page)).toEqual([]);
    const small = (await audit(page)).small.filter((x) => !x.inline);
    expect(small, `under ${TOUCH} px`).toEqual([]);

    await row.tap();
    await expect(thread(sheet(page))).toContainText(question);
    await expect(list).toBeHidden();
    // The chat has the focus, not the field: no keyboard comes up over what was opened to be read.
    await expect(thread(sheet(page))).toBeFocused();
    await expect(sheet(page).getByRole("button", { name: "Chats" })).toBeVisible();
  });
});

// The panel at the narrowest widths and in the longest languages (audit UI7, UI8, UI11): the sheet and
// its header fit the screen, the names of the four levels do not run into each other, and the way in
// is there at 320 px, where the bar has no room for its button. The numbers are those of the boxes in
// the real browser; nothing is saved of the pictures.
for (const language of ["en", "de", "fi"] as const) {
  test.describe(`the assistant fits a phone, in ${language}`, () => {
    test.use({ baseURL: aiUrl(), language });

    for (const width of [320, 375, 768]) {
      test(`at ${width} px the sheet, its header and the level names fit`, async ({
        page,
        signIn,
      }) => {
        await page.setViewportSize({ width, height: 820 });
        await signIn("root");
        const entry = page.locator("button.ai-entry");
        if (width <= 336) {
          // 21rem: the bar's button gives way, and the account menu carries the way in.
          await expect(entry).toBeHidden();
          await page.locator(".avatar-btn").click();
          await page.getByRole("menuitem", { name: tr(language, "AI assistant") }).click();
        } else {
          await expect(entry).toBeVisible();
          await entry.click();
        }
        // The account menu opens the full page (as the approvals item does); the bar's button, the sheet.
        const where = width <= 336 ? "section.ai-page" : "[role=dialog].ai-sheet";
        const sheet = page.locator(where);
        await expect(sheet).toBeVisible();
        await expect(sheet.locator(".ai-head")).toBeVisible();
        // Settled: the composer is there and the chip (an administrator's) has been drawn.
        await expect(sheet.locator("textarea")).toBeEnabled();
        await expect(sheet.locator("button.ai-chip")).toBeVisible();

        // A panel that is still sliding in sits a few pixels to the side: measure it at rest.
        const atRest = () =>
          page.evaluate(() =>
            Promise.all(document.getAnimations().map((a) => a.finished.catch(() => null))),
          );
        const measured = async () => {
          await atRest();
          return page.evaluate((where) => {
            const vw = document.documentElement.clientWidth;
            const sheet = document.querySelector<HTMLElement>(where)!;
            const head = sheet.querySelector<HTMLElement>(".ai-head")!;
            const outside: string[] = [];
            for (const el of sheet.querySelectorAll<HTMLElement>("*")) {
              const r = el.getBoundingClientRect();
              if (r.width && el.closest("[hidden], [aria-hidden=true], .sr-only") === null)
                if (r.right > vw + 1 || r.left < -1)
                  outside.push(
                    `${el.tagName.toLowerCase()}.${el.className} ${Math.round(r.left)}..${Math.round(r.right)}`,
                  );
            }
            return {
              vw,
              sheet: { scroll: sheet.scrollWidth, client: sheet.clientWidth },
              head: { scroll: head.scrollWidth, client: head.clientWidth },
              page: document.documentElement.scrollWidth,
              outside,
            };
          }, where);
        };
        let m = await measured();
        expect(
          m.sheet.scroll,
          `the sheet scrolls sideways: ${JSON.stringify(m)}`,
        ).toBeLessThanOrEqual(m.sheet.client);
        expect(m.head.scroll, `the header overflows: ${JSON.stringify(m)}`).toBeLessThanOrEqual(
          m.head.client,
        );
        expect(m.page, `the page scrolls sideways: ${JSON.stringify(m)}`).toBeLessThanOrEqual(m.vw);
        expect(m.outside).toEqual([]);

        // The slider's names: four, side by side, none on top of its neighbour, all inside the screen.
        await sheet.locator("button.ai-chip").click();
        const names = page.locator(".ai-slider-names li");
        await expect(names).toHaveCount(4);
        await atRest();
        const boxes = await names.evaluateAll((items) =>
          items.map((li) => {
            const r = li.getBoundingClientRect();
            return { left: r.left, right: r.right, width: r.width, text: li.textContent ?? "" };
          }),
        );
        for (let i = 0; i < boxes.length; i++) {
          expect(boxes[i]!.width, `${boxes[i]!.text} has a box`).toBeGreaterThan(0);
          expect(boxes[i]!.left).toBeGreaterThanOrEqual(-1);
          expect(boxes[i]!.right).toBeLessThanOrEqual(width + 1);
          if (i > 0)
            expect(
              boxes[i - 1]!.right,
              `${boxes[i - 1]!.text} runs into ${boxes[i]!.text}`,
            ).toBeLessThanOrEqual(boxes[i]!.left + 1);
        }
        m = await measured();
        expect(
          m.page,
          `the page scrolls sideways with the slider open: ${JSON.stringify(m)}`,
        ).toBeLessThanOrEqual(m.vw);
        expect(m.outside).toEqual([]);
        await page.keyboard.press("Escape");
      });
    }
  });
}

test.describe("the page of the assistant on a narrow screen", () => {
  test.use({ baseURL: aiUrl() });

  // Below 50rem the history and the chat do not fit side by side: one shows at a time, and a button in
  // the header goes between them (audit UI11). Above it both stand side by side and there is no button.
  test("reaches the history by the header's button below 50rem, and shows both above it", async ({
    page,
    api,
    signIn,
  }) => {
    const question = `Where is the Plover invoice ${tag()}?`;
    await chat(api, "sam", question);
    await page.setViewportSize({ width: 700, height: 820 });
    await signIn("sam", "/ai");
    const toggle = page.getByRole("button", { name: "Chats", exact: true });
    await expect(toggle).toBeVisible();
    await expect(history(page)).toBeHidden();
    // The page is the assistant's own: no menu of its tables beside it, whose links all led back here.
    await expect(page.getByRole("navigation", { name: "AI assistant menu" })).toHaveCount(0);
    await toggle.click();
    await expect(history(page)).toBeVisible();
    const row = history(page).getByRole("button", { name: question, exact: true });
    await expect(row).toBeVisible();
    // Choosing a chat shows it, and the button is back to opening the history.
    await row.click();
    await expect(thread(page)).toContainText(question);
    await expect(page.getByRole("button", { name: "Chats", exact: true })).toBeVisible();

    await page.setViewportSize({ width: 1200, height: 820 });
    await expect(history(page)).toBeVisible();
    await expect(thread(page)).toBeVisible();
    await expect(page.locator(".ai-page .ai-history-btn")).toBeHidden();
  });
});

test.describe("the assistant on an instance with no model", () => {
  test.use({ baseURL: appUrl() });

  // Not configured is not the same as switched off: the button is there, so a person can see that the
  // assistant exists and why it is silent, and nothing is asked of a model.
  test("is there and says that AI is not set up, and sends nothing", async ({
    page,
    api,
    signIn,
  }) => {
    expect(await api.run("sam", "ai.status")).toMatchObject({ enabled: true, configured: false });
    await signIn("sam");
    await aiButton(page).click();
    await expect(sheet(page)).toBeVisible();
    await expect(sheet(page).getByText("AI is not set up")).toBeVisible();
    await expect(composer(sheet(page))).toBeDisabled();
    await expect(sheet(page).getByRole("button", { name: "Send", exact: true })).toBeDisabled();
    // Asked anyway (a script, an old page), the server says so and keeps no chat.
    const sent = await api.run("sam", "ai.send", { text: "Hello?" });
    expect(sent).toMatchObject({ status: "not_configured", messages: [] });
    expect(await api.run("sam", "ai_session.list")).toEqual([]);
  });
});
