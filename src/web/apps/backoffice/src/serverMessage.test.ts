import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it } from "vite-plus/test";
import { provideCatalogue, setLanguage, type Lang } from "@obop/ui";
import { NETWORK_MESSAGE, serverFault } from "./net.ts";
import type { FieldMeta, ModelMeta, ModuleMeta } from "./api.ts";
import { formatDate } from "./format.ts";
import {
  openTime,
  registerMeta,
  serverMessage,
  storageFaultMessage,
  unbilledPeriod,
} from "./serverMessage.ts";

// Every stable server message pattern (docs/MODULES.md sections 3.5, 4.1, 6.1 and the D55 install
// errors) is shown in the person's language. For each language the real catalogue is loaded and every
// sample must come out translated: not as received, with no placeholder left over.
const LANGS: Lang[] = ["de", "fr", "pl", "fi", "sv", "es"];

const SAMPLES: string[] = [
  NETWORK_MESSAGE,
  serverFault(500),
  "storage_busy",
  "storage_unavailable",
  "storage_timeout",
  'lead.stage starts as "new" when a record is created; it moves on through the model\'s actions',
  'lead.stage: moving from "new" to "won" is the mark_won action, which needs the crm.manager group',
  'stage must be new to do this, it is "won"',
  'unknown op "like" (use eq, ne, contains, in, gt, gte, lt, lte, is_null)',
  'unknown option "sort" (use filter, order, limit, offset, aggregate and lang)',
  "at most 50 filter conditions",
  "at most 5 order keys",
  "limit must be an integer from 1 to 5000",
  "offset must be zero or more",
  "filter on lead.stage: contains only works on text fields",
  "filter on lead.title: value must be a string",
  "aggregate would produce more than 10000 groups; narrow the filter or group by a coarser field",
  "aggregate is only available on search",
  "helpdesk needs hr >=0.2, which is not installed and not offered by the marketplace",
  "helpdesk needs hr >=0.2, <1, but the marketplace offers hr 0.1.0",
  "fleet 0.1.0 needs core ^0.9, you run 0.2.0",
  "dependency cycle: a -> b -> a",
  "fleet 0.1.0 is already installed",
  "fleet 0.1.0 is already installed; 0.0.9 would be a downgrade, which is refused",
  "crm is a built-in module and is part of the core",
  "model fleet_vehicle already exists",
  "base is required by crm (and, through them, sales); uninstall those first",
  "upgrading hr to 0.3.0 would break helpdesk, which needs hr ^0.2",
  "invalid obop.toml: expected an equals sign at line 3",
  "manifest is larger than 256 KiB",
  'module id "Fleet" must be lowercase letters, digits and _, starting with a letter',
  "version must look like 1.2.3 (got x)",
  "summary must be one line of at most 140 characters",
  'homepage must be an https:// URL (got "http://x")',
  "module needs a name and a description",
  "declarative packages run no code and may not declare network destinations",
  "package is too large (more than 50 models or 200 fields)",
  'model "x" must be "fleet" or start with "fleet_"',
  'permission group "x" must look like module.role',
  "fleet_vehicle.state: a select needs options",
  "fleet_vehicle.owner: a ref needs `to`, the target model",
  "fleet_vehicle.plate: field has no description",
  "no mail server is set up: add one under Customize, Mail",
  "not in a free trial: mail, webhooks and connections to other services are switched off",
  "switched off on this server: mail, webhooks and connections to other services (OBOP_CONNECTORS_OUTBOUND)",
  "no mail server sends messages of the kind invoice: list it on a server or mark one as the default",
];

const read = (lang: string): Record<string, string> =>
  JSON.parse(readFileSync(new URL(`../locales/${lang}/messages.json`, import.meta.url), "utf8"));

afterEach(async () => {
  registerMeta([]);
  await setLanguage("en", false);
});

describe("server messages in every language", () => {
  it("are shown exactly as received in English", async () => {
    await setLanguage("en", false);
    // (A refused database call is a code word, which is a sentence in English too: see below.)
    for (const raw of SAMPLES.filter((s) => !s.startsWith("storage_")))
      expect(serverMessage(raw)).toBe(raw);
  });

  for (const lang of LANGS) {
    it(`${lang}: every known pattern is translated`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      const untranslated: string[] = [];
      for (const raw of SAMPLES) {
        const out = serverMessage(raw);
        if (out === raw || /[{}]/.test(out)) untranslated.push(`${raw} -> ${out}`);
      }
      expect(untranslated).toEqual([]);
    });
  }

  it("shows a refused database call as a sentence, in English too, and not as a wrong password", async () => {
    await setLanguage("en", false);
    const busy = "The server is busy. Try again in a moment.";
    expect(serverMessage("storage_busy")).toBe(busy);
    expect(serverMessage("storage_timeout")).toContain("took too long");
    // The sign-in form decides by status: a 503 is the server's trouble, whatever else the form
    // would have said about a failed sign-in.
    expect(storageFaultMessage(503, "storage_busy")).toBe(busy);
    expect(storageFaultMessage(503, "storage_unavailable")).toContain("cannot be reached");
    expect(storageFaultMessage(401, "")).toBeNull();
    expect(storageFaultMessage(503, "something_else")).toBeNull();
    expect(storageFaultMessage(503, undefined)).toBeNull();
  });

  // `module.not_loaded` (D98 C3, D121), as `obop-pkg/src/installer.rs` words it: the sentences of
  // its log, half of a line and with backticks, are replaced in English too.
  const NOT_LOADED: [string, string[]][] = [
    [
      'its id `ai` is the id of a built-in module of this version of obop, so it is not registered. Its record and its records are untouched; nothing of the built-in module was changed. To keep using it, go back to the version of obop that still loads it, install it there under another id, copy its records over, delete the old ones and uninstall this one; then update again (docs/DEPLOY.md, "When a new version takes a name of yours")',
      ["ai", "docs/DEPLOY.md"],
    ],
    [
      'it declares a model named `ai_message`, which this version of obop keeps for its own records (a built-in model or a table of the program), so it is not registered. Its records are untouched. Uninstall the package; its records stay where they are. A new version that renames the model is accepted only while the model holds no records. To take the records along: docs/DEPLOY.md, "When a new version takes a name of yours"',
      ["ai_message", "docs/DEPLOY.md"],
    ],
    [
      "it needs the package ai, which is not loaded: a built-in module of this version of obop has the id `ai`",
      ["ai"],
    ],
    [
      "it needs the package notes, which is not loaded: it needs the package ai_session, which is not loaded: this version of obop has taken the name of its model `ai_session`",
      ["notes", "ai_session"],
    ],
    [
      "it needs the module probe, which is compiled in and switched off; name probe in the instance's list of optional modules",
      ["probe"],
    ],
  ];
  for (const lang of ["en", ...LANGS] as Lang[]) {
    it(`${lang}: says why a package is not loaded and what to do, with the ids as they are`, async () => {
      if (lang !== "en") provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      // The title of the id is the built-in module's now, and not the package's.
      registerMeta([{ id: "ai", name: "AI assistant", models: [] }]);
      for (const [raw, says] of NOT_LOADED) {
        const out = serverMessage(raw);
        for (const word of says) expect(out).toContain(word);
        expect(out).not.toMatch(
          /[`{}]|AI assistant|compiled in|which is not loaded:|this version of/,
        );
        expect(out[0]).toBe(out[0]!.toUpperCase());
      }
    });
  }

  it("names modules, fields and options the way the interface does", async () => {
    provideCatalogue("de", read("de"));
    await setLanguage("de", false);
    registerMeta([
      {
        id: "crm",
        name: "CRM",
        labels: { de: "Kundenpflege" },
        models: [],
      },
    ]);
    const out = serverMessage("crm is a built-in module and is part of the core");
    expect(out).toContain("Kundenpflege");
    expect(
      serverMessage(
        'lead.stage: moving from "new" to "won" is the mark_won action, which needs the crm.manager group',
      ),
    ).toContain("crm.manager");
  });
});

// A package that carries its own option words (`option_labels` in /api/meta, D52) must see them in
// every refused-change message, not the client's generic option table. The generic table of the
// real Swedish catalogue says "Ny" for new and "Stängd" for closed, and has no entry for
// "Under review"; the package below says something else for each.
describe("server messages use the package's own option labels", () => {
  const status = (extra: Partial<FieldMeta> = {}): FieldMeta => ({
    name: "status",
    kind: "select",
    description: "",
    class: "none",
    personal_data: false,
    required: false,
    options: ["new", "under_review", "closed"],
    labels: { sv: "Läge" },
    option_labels: {
      new: { sv: "Öppnad" },
      under_review: { sv: "Granskas" },
      closed: { sv: "Avslutad" },
    },
    ...extra,
  });
  const owner: FieldMeta = {
    name: "owner",
    kind: "text",
    description: "",
    class: "none",
    personal_data: false,
    required: true,
    labels: { sv: "Ansvarig" },
  };
  const model = (name: string, fields: FieldMeta[]): ModelMeta => ({
    name,
    description: "",
    can_create: true,
    can_update: true,
    can_delete: true,
    actions: [],
    fields,
  });
  const desk = (...models: ModelMeta[]): ModuleMeta[] => [{ id: "desk", name: "Desk", models }];
  /** The words of the generic option table that the package's words replace. */
  const GENERIC = [/\bNy\b/, /\bStängd\b/, /Under review/, /\bUnder_review\b/];

  async function swedish() {
    provideCatalogue("sv", read("sv"));
    await setLanguage("sv", false);
  }
  function packageWordsOnly(out: string, words: string[]) {
    for (const w of words) expect(out).toContain(w);
    for (const g of GENERIC) expect(out).not.toMatch(g);
  }

  it("in a refused move, with the model and field named by the sentence", async () => {
    await swedish();
    registerMeta(desk(model("desk_ticket", [status(), owner])));
    const refused = serverMessage(
      'desk_ticket.status cannot change from "new" to "closed"; from "new" it can only go to: under_review',
    );
    expect(refused).toBe(
      "Läge kan inte ändras från Öppnad till Avslutad; från Öppnad kan det bara ändras till: Granskas",
    );
    const dead = serverMessage(
      'desk_ticket.status cannot change from "closed" to "new": no transition leaves "closed"',
    );
    expect(dead).toBe(
      "Läge kan inte ändras från Avslutad till Öppnad: ingen åtgärd leder vidare från Avslutad",
    );
    packageWordsOnly(refused + dead, ["Öppnad", "Avslutad", "Granskas"]);
  });

  it("for a start value, an action's group and the list of allowed values", async () => {
    await swedish();
    registerMeta(desk(model("desk_ticket", [status(), owner])));
    const starts = serverMessage(
      'desk_ticket.status starts as "new" when a record is created; it moves on through the model\'s actions',
    );
    expect(starts).toContain("Läge börjar som Öppnad");
    const moving = serverMessage(
      'desk_ticket.status: moving from "under_review" to "closed" is the close action, which needs the desk.agent group',
    );
    expect(moving).toBe(
      "Läge: att gå från Granskas till Avslutad är åtgärden Stäng, som kräver gruppen desk.agent",
    );
    const one = serverMessage("desk_ticket.status must be one of: new, under_review, closed");
    expect(one).toBe("Läge måste vara något av: Öppnad, Granskas, Avslutad");
    const empty = serverMessage(
      'desk_ticket.status: moving from (empty) to "closed" is the close action, which needs the desk.agent group',
    );
    expect(empty).toContain("från tom till Avslutad");
    packageWordsOnly(starts + moving + one + empty, ["Öppnad", "Granskas", "Avslutad"]);
  });

  it("for the state a missing required field blocks", async () => {
    await swedish();
    registerMeta(desk(model("desk_ticket", [status(), owner])));
    const out = serverMessage(
      'desk_ticket.owner is required and must be set before status can change to "closed"',
    );
    expect(out).toBe("Ansvarig är obligatoriskt innan Läge kan ändras till Avslutad");
    packageWordsOnly(out, ["Avslutad"]);
  });

  it("when the sentence names only the field, found in the modules' metadata", async () => {
    await swedish();
    registerMeta(desk(model("desk_ticket", [status(), owner])));
    const out = serverMessage('status must be new to do this, it is "under_review"');
    expect(out).toBe("Läge måste vara Öppnad för att det här ska gå, men är Granskas");
    packageWordsOnly(out, ["Öppnad", "Granskas"]);
    // The server writes an unset value as the bare word, not as a quoted option.
    expect(serverMessage("status must be new to do this, it is empty")).toBe(
      "Läge måste vara Öppnad för att det här ska gå, men är tom",
    );
  });

  it("when several models share the field name and agree on the words", async () => {
    await swedish();
    registerMeta(
      desk(model("desk_ticket", [status(), owner]), model("desk_task", [status(), owner])),
    );
    expect(serverMessage('status must be new to do this, it is "closed"')).toBe(
      "Läge måste vara Öppnad för att det här ska gå, men är Avslutad",
    );
  });

  it("keeps the shared option words but not a title the models do not share", async () => {
    await swedish();
    // The same option words, but one model calls the field "Läge" and the other "Fas": the
    // sentence does not say which model it means, so it must not name the first one's title.
    registerMeta(
      desk(
        model("desk_ticket", [status(), owner]),
        model("desk_task", [status({ labels: { sv: "Fas" } }), owner]),
      ),
    );
    const out = serverMessage('status must be new to do this, it is "closed"');
    expect(out).toBe("Status måste vara Öppnad för att det här ska gå, men är Avslutad");
    expect(out).not.toMatch(/Läge|Fas/);
    // Either order of the models gives the same answer.
    registerMeta(
      desk(
        model("desk_task", [status({ labels: { sv: "Fas" } }), owner]),
        model("desk_ticket", [status(), owner]),
      ),
    );
    expect(serverMessage('status must be new to do this, it is "closed"')).toBe(out);
    // A title is the same in every model that has the field: it is used.
    registerMeta(
      desk(
        model("desk_ticket", [status(), owner]),
        model("desk_task", [status({ labels: { sv: "Läge" } }), owner]),
      ),
    );
    expect(serverMessage('status must be new to do this, it is "closed"')).toBe(
      "Läge måste vara Öppnad för att det här ska gå, men är Avslutad",
    );
    // Titles that differ only in another language do not matter in this one.
    registerMeta(
      desk(
        model("desk_ticket", [status(), owner]),
        model("desk_task", [status({ labels: { sv: "Läge", fi: "Tila" } }), owner]),
      ),
    );
    expect(serverMessage('status must be new to do this, it is "closed"')).toContain("Läge måste");
  });

  it("falls back to the generic table when the field cannot be known", async () => {
    await swedish();
    // Unknown model, and unknown field of a known model.
    registerMeta(desk(model("desk_ticket", [status(), owner])));
    expect(serverMessage("other.status must be one of: new, closed")).toBe(
      "Status måste vara något av: Ny, Stängd",
    );
    expect(serverMessage("desk_ticket.phase must be one of: new, closed")).toBe(
      "Phase måste vara något av: Ny, Stängd",
    );
    // No metadata at all.
    registerMeta([]);
    expect(
      serverMessage(
        'desk_ticket.status cannot change from "new" to "closed"; from "new" it can only go to: under_review',
      ),
    ).toContain("från Ny till Stängd; från Ny kan det bara ändras till: Under review");
    // Two models agree on the field's title and give the same value different words: the title is
    // kept, and only the option words, which cannot be chosen between, come from the generic table.
    registerMeta(
      desk(
        model("desk_ticket", [status(), owner]),
        model("desk_task", [status({ option_labels: { new: { sv: "Planerad" } } }), owner]),
      ),
    );
    expect(serverMessage('status must be new to do this, it is "closed"')).toBe(
      "Läge måste vara Ny för att det här ska gå, men är Stängd",
    );
  });

  it("falls back per option: only the options without a package word use the generic table", async () => {
    await swedish();
    registerMeta(
      desk(model("desk_ticket", [status({ option_labels: { new: { sv: "Öppnad" } } }), owner])),
    );
    expect(serverMessage("desk_ticket.status must be one of: new, closed")).toBe(
      "Läge måste vara något av: Öppnad, Stängd",
    );
  });

  it("ignores another language's package words", async () => {
    provideCatalogue("de", read("de"));
    await setLanguage("de", false);
    registerMeta(desk(model("desk_ticket", [status(), owner])));
    const out = serverMessage("desk_ticket.status must be one of: new, closed");
    expect(out).not.toContain("Öppnad");
    expect(out).not.toContain("Avslutad");
  });
});

// B12: a refusal reads like a person wrote it, in English too: no engine suffix, no technical names.
describe("server messages without engine text", () => {
  const field = (name: string, labels?: Record<string, string>): FieldMeta => ({
    name,
    kind: "ref",
    description: "",
    class: "none",
    personal_data: false,
    required: true,
    ...(labels ? { labels } : {}),
  });
  const order: ModelMeta = {
    name: "sale_order",
    description: "",
    can_create: true,
    can_update: true,
    can_delete: true,
    fields: [field("customer_id", { en: "Customer" })],
    actions: [],
  };

  it("drops the assertion suffix", async () => {
    await setLanguage("en", false);
    expect(
      serverMessage(
        "An invoice with no amount cannot be posted (assertion total_minor > 0 failed)",
      ),
    ).toBe("An invoice with no amount cannot be posted");
    expect(
      serverMessage("Payments do not cover the total (assertion sum(x) >= total failed)"),
    ).toBe("Payments do not cover the total");
    expect(
      serverMessage(
        "The resource is already booked at that time: pick another time or another resource (rule no_double_booking failed)",
      ),
    ).toBe("The resource is already booked at that time: pick another time or another resource");
  });

  it("keeps every failing assertion of an action, each without its suffix (Q17)", async () => {
    await setLanguage("en", false);
    expect(
      serverMessage(
        "Choose the production location first (assertion is_set(location_id) failed); " +
          "Add the components first (assertion count(lines) > 0 failed)",
      ),
    ).toBe("Choose the production location first; Add the components first");
    // Through a failed step of an effect too.
    expect(
      serverMessage(
        "manufacturing_order.confirm: effect 1 (run action) failed, nothing was changed: " +
          "A (assertion is_set(a) failed); B (assertion count(lines) > 0 failed)",
      ),
    ).toBe("A; B");
  });

  it("names the field by its label in English", async () => {
    await setLanguage("en", false);
    registerMeta([{ id: "sales", name: "Sales", models: [order] }]);
    expect(serverMessage("sale_order.customer_id is required")).toBe("Customer is required");
    expect(serverMessage("sale_order.note is required")).toBe("Note is required");
  });

  it("says plainly who files a record for someone with their own login (R1)", async () => {
    await setLanguage("en", false);
    expect(
      serverMessage(
        "This employee has their own login, so the record would be theirs and out of your sight: ask someone with hr.manager to file it. Nothing was saved",
      ),
    ).toBe(
      "This person has their own login, so the record would be theirs and you could not see it. Ask someone with hr.manager to file it. Nothing was saved.",
    );
    expect(
      serverMessage(
        "This employee has their own login, so the record would be theirs and out of your sight: ask an administrator to file it. Nothing was saved",
      ),
    ).toBe(
      "This person has their own login, so the record would be theirs and you could not see it. Ask an administrator to file it. Nothing was saved.",
    );
  });

  it("says what format or which days a field takes (K45)", async () => {
    await setLanguage("en", false);
    registerMeta([{ id: "sales", name: "Sales", models: [order] }]);
    expect(
      serverMessage("sale_order.currency must be a currency code of ISO 4217, such as EUR"),
    ).toBe("Currency must be a currency code of ISO 4217, such as EUR");
    expect(
      serverMessage("sale_order.iban must be a valid IBAN, such as DE89 3704 0044 0532 0130 00"),
    ).toBe("IBAN must be a valid IBAN, such as DE89 3704 0044 0532 0130 00");
    expect(
      serverMessage(
        "sale_order.vat must be a VAT number with its country prefix, such as DE123456789",
      ),
    ).toBe("VAT must be a VAT number with its country prefix, such as DE123456789");
    expect(
      serverMessage("sale_order.email must be an email address, such as name@example.com"),
    ).toBe("Email must be an email address, such as name@example.com");
    const below = serverMessage(
      "sale_order.ordered_on must be at least 1900-01-01; this is 0313-12-13",
    );
    expect(below).toMatch(/^Ordered on must be at least .+1900; this is .+313$/);
  });

  for (const lang of LANGS)
    it(`${lang}: translates a value that is no email address`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      const out = serverMessage(
        "sale_order.email must be an email address, such as name@example.com",
      );
      expect(out).not.toContain("must be an email address");
      expect(out).toContain("name@example.com");
      expect(out).not.toMatch(/[{}]/);
    });

  it("says what was wrong inside a failed step of an action", async () => {
    await setLanguage("en", false);
    registerMeta([{ id: "sales", name: "Sales", models: [order] }]);
    expect(
      serverMessage(
        "sale_order.confirm: effect 1 (create) failed, nothing was changed: sale_order.customer_id is required",
      ),
    ).toBe("Customer is required");
  });

  const used = [
    'sale_order.note must be unique: "R-1" is already used by another record',
    'sale_order.note must be unique: "R-1" is already used by another record with the same customer_id',
    "sale_order.note must be unique: that value is already used by another record",
    "sale_order.note must be unique: another record with that value was saved at the same moment",
  ];

  it("says which value another record has already (U150)", async () => {
    await setLanguage("en", false);
    registerMeta([{ id: "sales", name: "Sales", models: [order] }]);
    expect(used.map((s) => serverMessage(s))).toEqual([
      "Note: R-1 is already used by another record.",
      "Note: R-1 is already used by another record with the same Customer.",
      "Note: another record already uses this value.",
      "Note: another record already uses this value.",
    ]);
  });

  for (const lang of LANGS)
    it(`${lang}: translates a value another record has already`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      for (const out of used.map((s) => serverMessage(s))) {
        expect(out).not.toContain("must be unique");
        expect(out).not.toMatch(/[{}]/);
      }
    });

  // The server adds the id it did not find to the sentence (crud.rs, store.rs): a save and an
  // import row both send it, and the sentence must still be translated (J9).
  const missing =
    "sale_order.customer_id must be the id of an existing party record; there is no party not-an-id";

  it("names the field and the value of a reference that points nowhere", async () => {
    await setLanguage("en", false);
    registerMeta([{ id: "sales", name: "Sales", models: [order] }]);
    expect(serverMessage(missing)).toBe(
      "Customer must point to an existing Party record, not “not-an-id”",
    );
    expect(serverMessage("sale_order.customer_id must be the id of an existing party record")).toBe(
      "Customer must point to an existing Party record",
    );
  });

  for (const lang of LANGS)
    it(`${lang}: translates a reference that points nowhere`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      const out = serverMessage(missing);
      expect(out).not.toContain("must be the id");
      expect(out).not.toContain("customer_id");
      expect(out).toContain("not-an-id");
      expect(out).not.toMatch(/[{}]/);
    });
});

describe("paying an invoice that is not in the ledger", () => {
  const raw =
    "the invoice is not in the ledger yet (it has no move), so no receivable was booked for it and 1400 cannot be credited with its payment; book the invoice first (invoice_posting.create_move) and match its receivable item, or book the payment to a revenue account (nothing was written)";

  it("tells a person to choose another account, without the command name", async () => {
    await setLanguage("en", false);
    const out = serverMessage(raw);
    expect(out).toContain("1400 is a receivable");
    expect(out).not.toContain("invoice_posting");
  });

  for (const lang of LANGS)
    it(`${lang}: is translated`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      const out = serverMessage(raw);
      expect(out).toContain("1400");
      expect(out).not.toContain("invoice_posting");
      expect(out).not.toMatch(/[{}]/);
    });
});

describe("billing time without the groups it needs", () => {
  const raw =
    "billing time needs the invoicing.user and timesheets.manager groups (an agent needs them in its scopes)";
  const en =
    "Billing time needs the right to make invoices and to approve time entries. Ask an administrator.";

  it("says it in words, without group ids", async () => {
    await setLanguage("en", false);
    expect(serverMessage(raw)).toBe(en);
  });

  for (const lang of LANGS)
    it(`${lang}: is translated`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      const out = serverMessage(raw);
      expect(out).not.toBe(en);
      expect(out).not.toContain("timesheets.manager");
    });
});

describe("billing a period without time to bill", () => {
  const raw = "no approved, billable, unbilled time entries of this project in the period";
  const en = "There is no approved, billable time to bill in this period.";

  it("says it as a sentence", async () => {
    await setLanguage("en", false);
    expect(serverMessage(raw)).toBe(en);
  });

  for (const lang of LANGS)
    it(`${lang}: is translated`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      const out = serverMessage(raw);
      expect(out).not.toBe(en);
      expect(out).not.toBe(raw);
    });
});

// U225 and U226: the refusals of time billing, as time_billing.rs words them.
describe("billing time that is not approved, or a period without any", () => {
  const drafts =
    "3 billable time entries of this project in the period are not submitted yet (ann, bob) and 1 waits for approval; have them submitted and approved, or take Billable off them (nothing was written)";
  const agents =
    "1 billable time entry of this project in the period is not submitted yet; have it submitted and approved, or take Billable off it (nothing was written)";
  const waiting =
    "2 billable time entries of this project in the period wait for approval; approve them or take Billable off them (nothing was written)";
  const none = "no approved, billable, unbilled time entries of this project in the period";
  const elsewhere = `${none}; there is unbilled time from 2026-12-14 to 2026-12-23`;
  const noted = `${none} (approved time entries not marked billable, left out: 1 (0.75 h)); there is unbilled time from 2026-12-14 to 2026-12-23`;
  const billed = `${none}; all approved, billable time is billed already`;
  const rest = [
    "from is after to",
    "the total is zero; nothing to bill",
    "hourly_rate_minor must be greater than zero",
  ];

  it("counts drafts and waiting entries apart and names the workers", async () => {
    await setLanguage("en", false);
    expect(serverMessage(drafts)).toBe(
      "3 billable time entries in this period are not submitted yet (ann, bob). 1 more waits for approval. Have them submitted and approved, or take Billable off them.",
    );
    expect(serverMessage(agents)).toBe(
      "1 billable time entry in this period is not submitted yet. Have it submitted and approved, or take Billable off it.",
    );
    expect(serverMessage(waiting)).toBe(
      "2 billable time entries in this period wait for approval. Approve them or take Billable off them.",
    );
  });

  it("names the days that have unbilled time, as the region writes them", async () => {
    await setLanguage("en", false);
    const from = formatDate("2026-12-14");
    const to = formatDate("2026-12-23");
    expect(serverMessage(elsewhere)).toBe(
      `There is no approved, billable time to bill in this period. There is unbilled time from ${from} to ${to}.`,
    );
    expect(serverMessage(noted)).toBe(
      `There is no approved, billable time to bill in this period. There is unbilled time from ${from} to ${to}. Approved time entries not marked billable, left out: 1 (0.75 h).`,
    );
    expect(serverMessage(billed)).toBe(
      "There is no approved, billable time to bill in this period. All approved, billable time is billed already.",
    );
    expect(serverMessage(`${none}; there is unbilled time from 2026-12-14 to 2026-12-14`)).toBe(
      `There is no approved, billable time to bill in this period. There is unbilled time on ${from}.`,
    );
    expect(openTime(drafts)).toEqual({ drafts: 3, waiting: 1 });
    expect(openTime(waiting)).toEqual({ drafts: 0, waiting: 2 });
    expect(openTime(none)).toBeUndefined();
    expect(unbilledPeriod(elsewhere)).toEqual({ from: "2026-12-14", to: "2026-12-23" });
    expect(unbilledPeriod(billed)).toBeUndefined();
  });

  for (const lang of LANGS)
    it(`${lang}: every refusal of the command is translated`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      for (const raw of [drafts, agents, waiting, none, elsewhere, billed, ...rest]) {
        const out = serverMessage(raw);
        expect(out, raw).not.toBe(raw);
        expect(out, raw).not.toMatch(/billable|unbilled|\{|#/);
      }
    });
});

// The errors of an import (J9): the CSV reader, the header check, the cells and the all-or-nothing
// refusal. Their translations come with the next catalogue extraction; until then a language
// without them shows the English sentence of the rule, never the server's raw text.
describe("the errors of an import", () => {
  const qty: FieldMeta = {
    name: "qty",
    kind: "number",
    description: "",
    class: "none",
    personal_data: false,
    required: false,
    labels: { en: "Quantity" },
  };
  const line: ModelMeta = {
    name: "sale_line",
    description: "",
    can_create: true,
    can_update: true,
    can_delete: true,
    fields: [qty],
    actions: [],
  };
  const READER = [
    "the file is larger than 1024 KiB; split it into smaller files",
    "the file contains a NUL character; it is not a CSV text file",
    "the file is empty: the first line must name the fields",
    "more than 200 columns",
    "more than 1000 rows; split the file (at most 1000 rows per import)",
    "line 1: column 3 has no name",
    'line 1: the column "qty" appears twice',
    "line 4: 2 column(s), but the header has 3",
    "line 4: a cell is longer than 64 KiB",
    "line 4: a quote is opened but never closed",
    "line 4: text after the closing quote of a cell",
    "line 4: a quote inside an unquoted cell; wrap the cell in quotes and double the quote",
    'the column "id" cannot be imported: ids are assigned by the system, and references are written as the id of the record they point to',
    'unknown column "qtx": the columns must be field names of sale_line (qty, name)',
  ];

  it("are sentences in another language, not the server's text", async () => {
    provideCatalogue("de", read("de"));
    await setLanguage("de", false);
    registerMeta([{ id: "sales", name: "Sales", models: [line] }]);
    for (const raw of READER) {
      const out = serverMessage(raw);
      expect(out, raw).not.toBe(raw);
      expect(out, raw).not.toMatch(/[{}]/);
    }
    expect(serverMessage("line 4: 2 column(s), but the header has 3")).toContain("4");
  });

  it("are sentences in English too, with the model by its name", async () => {
    await setLanguage("en", false);
    registerMeta([{ id: "sales", name: "Sales", models: [line] }]);
    for (const raw of READER) expect(serverMessage(raw), raw).not.toBe(raw);
    expect(serverMessage("line 2: text after the closing quote of a cell")).toBe(
      "Line 2: there is text after the closing quote of a cell.",
    );
    const unknown = serverMessage(READER.at(-1)!);
    expect(unknown).toMatch(/^The column “qtx” is not a field of /);
    expect(unknown).not.toContain("sale_line");
  });

  it("name the field of a cell by its label, in English too", async () => {
    await setLanguage("en", false);
    registerMeta([{ id: "sales", name: "Sales", models: [line] }]);
    expect(serverMessage('sale_line.qty must be a whole number, not "abc"')).toBe(
      "Quantity must be a whole number, not “abc”",
    );
    expect(serverMessage('sale_line.qty must be true or false, not "maybe"')).toBe(
      "Quantity must be yes or no, not “maybe”",
    );
    expect(
      serverMessage(
        'sale_line.qty must be a whole number of minor currency units such as cents, without a decimal point, not "1.5"',
      ),
    ).toBe("Quantity must be an amount in cents, without a decimal point, not “1.5”");
    expect(serverMessage("sale_line.qty is computed and read-only")).toBe(
      "Quantity is calculated and cannot be set",
    );
  });

  it("list each refused row with its own message and drop the hint for agents", async () => {
    await setLanguage("en", false);
    registerMeta([{ id: "sales", name: "Sales", models: [line] }]);
    expect(
      serverMessage(
        "3 of 5 row(s) are invalid, so nothing was created. " +
          'row 1 (line 2): sale_line.qty must be a whole number, not "x"; ' +
          "row 4: limit_violated: sale_line.qty must be at most 10; this is 12; " +
          "and 1 more (use dry_run for the full list)",
      ),
    ).toBe(
      "3 of 5 rows are not valid, so nothing was imported. " +
        "Row 1 (line 2): Quantity must be a whole number, not “x”; " +
        "Row 4: Quantity must be at most 10; this is 12; and 1 more",
    );
    expect(
      serverMessage(
        "1 of 1 row(s) are invalid, so nothing was created. row 1 (line 2): sale_line.qty is required",
      ),
    ).toBe(
      "1 of 1 rows is not valid, so nothing was imported. Row 1 (line 2): Quantity is required",
    );
  });
});

describe("a frozen record (U187)", () => {
  const id = "01a2a8e8-6b1c-7c01-9d1f-000000000001";
  const state: FieldMeta = {
    name: "state",
    kind: "select",
    description: "",
    class: "none",
    personal_data: false,
    required: true,
    options: ["draft", "done", "no_show"],
  };
  const of = (name: string, guard: ModelMeta["guard"]): ModelMeta => ({
    name,
    description: "",
    can_create: true,
    can_update: true,
    can_delete: true,
    actions: [],
    fields: [state],
    guard,
  });
  const events: ModuleMeta[] = [
    {
      id: "events",
      name: "Events",
      models: [
        of("events_event", {
          immutable_when: { field: "state", values: ["done"] },
          message: "A done or cancelled event cannot be changed.",
        }),
        of("events_attendee", { children_of: "event_id" }),
        of("appointments_appointment", { immutable_when: { field: "state", values: ["no_show"] } }),
      ],
    },
  ];
  const FROZEN = [
    `events_attendee ${id} belongs to events_event ${id}, which is locked and can no longer be changed: events_attendee.state is fixed`,
    `appointments_appointment ${id} is no_show and can no longer be changed: appointments_appointment.end_minute is fixed`,
    `appointments_appointment ${id} is no_show: only reopen can move it on`,
    `appointments_appointment ${id} is no_show and cannot be deleted`,
    `appointments_appointment ${id} is dated in a locked period and can no longer be changed: appointments_appointment.day is fixed`,
    `appointments_appointment ${id} is in a state that is final: no action takes it back`,
    `appointments_appointment ${id} keeps what it was created with and can no longer be changed: appointments_appointment.day is fixed (only state can still change)`,
    `events_attendee ${id} cannot be changed: events_attendee records are kept as they were written`,
    `appointments_appointment ${id} belongs to events_attendee ${id}, which is locked and cannot be deleted`,
  ];

  it("is answered with the package's words or its state, never with ids", async () => {
    await setLanguage("en", false);
    registerMeta(events);
    expect(serverMessage(FROZEN[0])).toBe("A done or cancelled event cannot be changed.");
    expect(serverMessage(FROZEN[1])).toBe("This record is No show and can no longer be changed.");
    expect(serverMessage(FROZEN[3])).toBe("This record is No show and cannot be deleted.");
    for (const raw of FROZEN) expect(serverMessage(raw)).not.toMatch(/01a2|_/);
  });

  for (const lang of LANGS) {
    it(`${lang}: is translated`, async () => {
      provideCatalogue(lang, read(lang));
      await setLanguage(lang, false);
      registerMeta(events);
      const untranslated = FROZEN.filter((raw) => {
        const out = serverMessage(raw);
        return out === raw || /01a2|[{}]|events_|appointments_/.test(out);
      });
      expect(untranslated).toEqual([]);
    });
  }
});
