// Takes the website's pictures of the AI assistant again, in every language of the site:
//
//   node support/site-pictures.ts [language ...]        (docs/site/SITE.md, "Pictures of the product")
//
// It starts the real server with sample data and the real back office (the builds that the suite
// uses, see `env.ts`), signs in as an administrator, asks the assistant two questions and writes PNG
// files at twice the size they are shown at to `web/apps/site/public/pictures/assistant/`, each
// picture in one size for every language. The model is a script in this file: no real model is
// called, and the pages say so under the pictures. The tools the script asks for are run by the
// server, so the records, the proposal and the approval in the pictures are real.
import { chromium, type Locator, type Page } from "@playwright/test";
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { tr } from "./catalogue.ts";
import { backofficeDist, obopBinary, secretKey, workspace } from "./env.ts";
import { freePorts } from "./ports.ts";

/** What the person asks and the scripted model answers. `{sum}` is the sum of the open leads. */
type Talk = { ask: string; answer: string; order: string; title: string; proposed: string };
const TALK: Record<string, Talk> = {
  en: {
    ask: "Which leads are still open, and what are they worth together?",
    answer:
      "Four leads are open, worth {sum} euros together:\n\n• Training Q3, qualified\n• Fleet telematics, new\n• Annual support contract, qualified\n• Office refit, new",
    order: "Create a lead for Café Nordlicht: new tables, about 4,800 euros.",
    title: "Café Nordlicht: new tables",
    proposed:
      "I have proposed the lead “Café Nordlicht: new tables” with an expected value of 4,800 euros. It is created when you approve it.",
  },
  de: {
    ask: "Welche Leads sind noch offen, und was sind sie zusammen wert?",
    answer:
      "Vier Leads sind offen, zusammen {sum} Euro:\n\n• Training Q3, qualifiziert\n• Fleet telematics, neu\n• Annual support contract, qualifiziert\n• Office refit, neu",
    order: "Leg einen Lead für das Café Nordlicht an: neue Tische, etwa 4.800 Euro.",
    title: "Café Nordlicht: neue Tische",
    proposed:
      "Ich habe den Lead „Café Nordlicht: neue Tische“ mit einem erwarteten Wert von 4.800 Euro vorgeschlagen. Er wird angelegt, wenn Sie ihn genehmigen.",
  },
  fr: {
    ask: "Quelles pistes sont encore ouvertes, et que valent-elles ensemble ?",
    answer:
      "Quatre pistes sont ouvertes, pour {sum} euros au total :\n\n• Training Q3, qualifiée\n• Fleet telematics, nouvelle\n• Annual support contract, qualifiée\n• Office refit, nouvelle",
    order: "Crée une piste pour le Café Nordlicht : nouvelles tables, environ 4 800 euros.",
    title: "Café Nordlicht : nouvelles tables",
    proposed:
      "J’ai proposé la piste « Café Nordlicht : nouvelles tables » avec une valeur attendue de 4 800 euros. Elle sera créée quand vous l’approuverez.",
  },
  pl: {
    ask: "Które leady są jeszcze otwarte i ile są razem warte?",
    answer:
      "Otwarte są cztery leady, razem {sum} euro:\n\n• Training Q3, zakwalifikowany\n• Fleet telematics, nowy\n• Annual support contract, zakwalifikowany\n• Office refit, nowy",
    order: "Utwórz lead dla Café Nordlicht: nowe stoły, około 4800 euro.",
    title: "Café Nordlicht: nowe stoły",
    proposed:
      "Propozycja jest gotowa: lead „Café Nordlicht: nowe stoły” o spodziewanej wartości 4800 euro. Powstanie, gdy ją zatwierdzisz.",
  },
  fi: {
    ask: "Mitkä liidit ovat vielä avoinna, ja minkä arvoisia ne ovat yhteensä?",
    answer:
      "Neljä liidiä on avoinna, yhteensä {sum} euroa:\n\n• Training Q3, kvalifioitu\n• Fleet telematics, uusi\n• Annual support contract, kvalifioitu\n• Office refit, uusi",
    order: "Luo liidi Café Nordlichtille: uudet pöydät, noin 4 800 euroa.",
    title: "Café Nordlicht: uudet pöydät",
    proposed:
      "Ehdotin liidiä ”Café Nordlicht: uudet pöydät”, odotettu arvo 4 800 euroa. Se luodaan, kun hyväksyt sen.",
  },
  sv: {
    ask: "Vilka leads är fortfarande öppna, och vad är de värda tillsammans?",
    answer:
      "Fyra leads är öppna, värda {sum} euro tillsammans:\n\n• Training Q3, kvalificerad\n• Fleet telematics, ny\n• Annual support contract, kvalificerad\n• Office refit, ny",
    order: "Skapa ett lead för Café Nordlicht: nya bord, ungefär 4 800 euro.",
    title: "Café Nordlicht: nya bord",
    proposed:
      "Jag har föreslagit leadet ”Café Nordlicht: nya bord” med ett förväntat värde på 4 800 euro. Det skapas när du godkänner det.",
  },
  es: {
    ask: "¿Qué oportunidades siguen abiertas y cuánto valen en total?",
    answer:
      "Hay cuatro oportunidades abiertas, por {sum} euros en total:\n\n• Training Q3, cualificada\n• Fleet telematics, nueva\n• Annual support contract, cualificada\n• Office refit, nueva",
    order: "Crea una oportunidad para el Café Nordlicht: mesas nuevas, unos 4.800 euros.",
    title: "Café Nordlicht: mesas nuevas",
    proposed:
      "He propuesto la oportunidad «Café Nordlicht: mesas nuevas» con un valor esperado de 4.800 euros. Se crea cuando la apruebes.",
  },
};

const WINDOW = { width: 1280, height: 820 };
const PERSON = { name: "anna", password: "pictures only, not a secret" };
const out = resolve(workspace, "web/apps/site/public/pictures/assistant");
const [appPort, modelPort] = (await freePorts(2)) as [number, number];
const base = `http://127.0.0.1:${appPort}`;

/** The leads of the sample data, beside the one a new SQLite database is filled with. */
const LEADS = [
  { title: "Office refit", minor: 325_000, moves: [] },
  { title: "Fleet telematics", minor: 3_125_000, moves: [] },
  { title: "Training Q3", minor: 3_825_000, moves: ["qualify"] },
  { title: "Warehouse pilot", minor: 1_725_000, moves: ["qualify", "mark_won"] },
];
/** What that one is worth: "Annual support contract" in `crates/modules/crm/src/lib.rs`. */
const SEEDED_MINOR = 500_000;
/** The open leads together, in euros: the sum the answer names. */
const OPEN_EUR =
  LEADS.filter((l) => !l.moves.includes("mark_won")).reduce((n, l) => n + l.minor, SEEDED_MINOR) /
  100;

/** The Messages shape, answered from `TALK`: a tool for each of the two questions, then the words. */
function startModel(talk: Talk) {
  const server = createServer((req, res) => {
    let raw = "";
    req.on("data", (c: Buffer) => (raw += c.toString()));
    req.on("end", () => {
      const body = JSON.parse(raw || "{}") as {
        messages?: { role: string; content: unknown }[];
        tools?: { name: string }[];
      };
      const last = body.messages?.at(-1)?.content;
      const asked = JSON.stringify(body.messages ?? []);
      const answered = Array.isArray(last) && last.some((b) => b.type === "tool_result");
      let content: object[];
      if (answered) {
        // The tool has answered, and every open lead must be in what it said. The words are those of
        // `TALK`, with the sum of the sample leads.
        const said = last.map((b: { content?: unknown }) => String(b.content ?? "")).join("");
        content = [
          { type: "text", text: asked.includes(talk.order) ? talk.proposed : talk.answer },
        ];
        if (!asked.includes(talk.order))
          for (const l of LEADS.filter((x) => !x.moves.includes("mark_won")))
            if (!said.includes(l.title)) throw new Error(`the tool did not list ${l.title}`);
      } else {
        const [name, input] = JSON.stringify(last ?? "").includes(talk.order)
          ? ["lead__create", { title: talk.title, expected_revenue_minor: 480_000 }]
          : ["lead__list", {}];
        // With many tools the assistant is given only `call_tool` to reach one.
        const direct = body.tools?.some((x) => x.name === name);
        content = [
          direct
            ? { type: "tool_use", id: `call_${Date.now()}`, name, input }
            : {
                type: "tool_use",
                id: `call_${Date.now()}`,
                name: "call_tool",
                input: { name, arguments: input },
              },
        ];
      }
      res.setHeader("content-type", "application/json");
      res.end(
        JSON.stringify({
          content,
          stop_reason: answered ? "end_turn" : "tool_use",
          usage: { input_tokens: 40, output_tokens: 12 },
        }),
      );
    });
  });
  return new Promise<() => void>((ok) =>
    server.listen(modelPort, "127.0.0.1", () =>
      ok(() => {
        server.close();
        server.closeAllConnections();
      }),
    ),
  );
}

async function call(token: string | null, path: string, body: object = {}) {
  const r = await fetch(`${base}${path}`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      ...(token ? { authorization: `Bearer ${token}` } : {}),
    },
    body: JSON.stringify(body),
  });
  const json = (await r.json()) as { token?: string; value?: { id?: string }; error?: string };
  if (!r.ok) throw new Error(`${path}: ${r.status} ${json.error ?? ""}`);
  return json;
}

/** Everything that moves has come to rest, so a picture never catches a panel half way in. */
const atRest = (page: Page) =>
  page.evaluate(() =>
    Promise.all(document.getAnimations().map((a) => a.finished.catch(() => null))).then(() => null),
  );

/**
 * Makes `what` `height` pixels high, so that a picture has one size in every language (the pages
 * name it) and no empty half. `last` is the last line in it and must stay clear of `foot`.
 */
async function fit(page: Page, what: Locator, height: number, last: Locator, foot: Locator) {
  await atRest(page);
  const window = page.viewportSize()!;
  const now = (await what.boundingBox())!.height;
  await page.setViewportSize({ ...window, height: window.height - Math.round(now) + height });
  await atRest(page);
  const [a, b] = [(await last.boundingBox())!, (await foot.boundingBox())!];
  if (a.y + a.height + 12 > b.y) throw new Error(`the words do not fit in ${height} pixels`);
}

/** One picture of `what`, with `margin` pixels of the page around it. */
async function shoot(page: Page, what: Locator, name: string, lang: string, margin = 0) {
  await atRest(page);
  // Round corners would show the dimmed page behind the panel; the website rounds the picture itself.
  if (margin === 0) await what.evaluate((e: HTMLElement) => void (e.style.borderRadius = "0"));
  const b = (await what.boundingBox())!;
  const clip = {
    x: Math.floor(b.x - margin),
    y: Math.floor(b.y - margin),
    width: Math.ceil(b.width + 2 * margin),
    height: Math.ceil(b.height + 2 * margin),
  };
  await page.screenshot({ path: join(out, `${name}.${lang}.png`), clip });
  console.log(`${name}.${lang}.png  ${clip.width}x${clip.height}`);
}

async function take(lang: string, talk: Talk) {
  const dir = mkdtempSync(join(tmpdir(), "obop-pictures-"));
  const db = `sqlite://${join(dir, "pictures.sqlite")}`;
  const env = {
    ...process.env,
    OBOP_SECRET_KEY: secretKey,
    OBOP_REQUIRE_MFA_FOR_ADMINS: "0",
    OBOP_CONNECTORS_ALLOW_LOOPBACK: "1",
    OBOP_DEFAULT_LANGUAGE: "",
    OBOP_PUBLIC_URL: base,
    OBOP_AI: "",
    OBOP_AI_BASE_URL: `http://127.0.0.1:${modelPort}`,
    OBOP_AI_KEY: "a scripted model needs no key",
    OBOP_AI_MODEL: "",
    OBOP_AI_MODELS: "",
    OBOP_AI_PLAN: "",
    OBOP_AI_AUTONOMY: "",
  };
  const made = spawnSync(
    obopBinary(),
    ["admin", "create", PERSON.name, "--all-groups", "--db", db],
    { input: `${PERSON.password}\n`, encoding: "utf8", env, windowsHide: true },
  );
  if (made.status !== 0) throw new Error(made.stderr);
  const stopModel = await startModel(talk);
  const server = spawn(
    obopBinary(),
    ["serve", "--addr", `127.0.0.1:${appPort}`, "--db", db, "--static", backofficeDist],
    { stdio: "ignore", env, windowsHide: true },
  );
  const gone = new Promise<void>((ok) => server.once("exit", () => ok()));
  const browser = await chromium.launch(
    process.env.PW_CHROME_PATH
      ? { executablePath: process.env.PW_CHROME_PATH }
      : process.env.CI
        ? {}
        : { channel: process.env.PW_CHANNEL ?? "chrome" },
  );
  try {
    for (let i = 0; ; i++) {
      if (
        await fetch(`${base}/healthz`).then(
          (r) => r.ok,
          () => false,
        )
      )
        break;
      if (i > 300) throw new Error("the server did not start");
      await new Promise((r) => setTimeout(r, 100));
    }
    const token = (
      await call(null, "/api/auth/login", { username: PERSON.name, password: PERSON.password })
    ).token!;
    for (const l of LEADS) {
      const lead = await call(token, "/api/lead/create", {
        title: l.title,
        expected_revenue_minor: l.minor,
      });
      for (const move of l.moves) await call(token, `/api/lead/${move}`, { id: lead.value!.id });
    }
    const context = await browser.newContext({
      baseURL: base,
      viewport: WINDOW,
      deviceScaleFactor: 2,
      colorScheme: "light",
      reducedMotion: "reduce",
      timezoneId: "UTC",
    });
    await context.addInitScript(
      ([l, t, u]) => {
        localStorage.setItem("obop-lang", l!);
        sessionStorage.setItem("obop-token", t!);
        sessionStorage.setItem("obop-user", u!);
      },
      [lang, token, PERSON.name],
    );
    const page = await context.newPage();
    await page.goto("/#/crm/lead");
    await page.getByText("Fleet telematics").first().waitFor();

    // The chat: a question that reads, and a change that waits.
    await page.locator("button.ai-entry").click();
    const sheet = page.locator("[role=dialog].ai-sheet");
    const composer = sheet.locator("textarea");
    const sum = new Intl.NumberFormat(lang, { maximumFractionDigits: 0 }).format(OPEN_EUR);
    talk.answer = talk.answer.replace("{sum}", sum);
    await composer.fill(talk.ask);
    await composer.press("Enter");
    await sheet.getByText(sum).waitFor();
    await composer.fill(talk.order);
    await composer.press("Enter");
    const card = sheet.locator("a.ai-proposal[data-state=waiting]");
    await card.waitFor();
    await sheet.getByText(talk.proposed).waitFor();
    await composer.blur();
    await fit(page, sheet, 880, sheet.locator(".ai-msg").last(), sheet.locator(".ai-composer"));
    await shoot(page, sheet, "chat", lang);

    if (lang === "en") {
      const full = await context.newPage();
      await full.goto("/#/ai");
      await full.locator(".ai-page textarea").waitFor();
      await full.getByText(talk.ask.slice(0, 20), { exact: false }).first().click();
      await full.locator(".ai-page a.ai-proposal").waitFor();
      await atRest(full);
      await full.screenshot({
        path: join(out, "../../blog/the-ai-agent-inside-obop/ai-panel-chat-and-proposal.png"),
      });
      await full.close();
    }

    // The request in the approvals inbox, where only a person decides.
    await card.click();
    const request = page.locator("aside[data-plan-panel]");
    await request.getByRole("button", { name: tr(lang, "Approve and create") }).waitFor();
    await fit(page, request, 420, request.locator(".appr-who"), request.locator(".appr-foot"));
    await shoot(page, request, "approval", lang);
    if (lang === "en") {
      await page.screenshot({
        path: join(out, "../../blog/the-ai-agent-inside-obop/approvals-inbox-agent-request.png"),
      });
    }

    // The four levels, in Customize.
    await page.setViewportSize(WINDOW);
    await page.goto("/#/customize/ai?tab=ai");
    const levels = page.locator(".ai-settings .ai-step");
    await levels.getByRole("slider").waitFor();
    await levels.evaluate((e) => e.scrollIntoView({ block: "center" }));
    await shoot(page, levels, "levels", lang, 16);
  } finally {
    await browser.close();
    server.kill();
    await gone;
    stopModel();
    rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
  }
}

const wanted = process.argv.slice(2);
mkdirSync(out, { recursive: true });
for (const [lang, talk] of Object.entries(TALK))
  if (wanted.length === 0 || wanted.includes(lang)) await take(lang, talk);
