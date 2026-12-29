import { expect, test, type Api } from "../support/fixtures.ts";

// Events e2e: the "Done when" flow through the back office.
// Install the package, add a category and a space, create an event,
// walk the status flow (announce, mark done, cancel), build the programme,
// add attendees and check in at the door.

async function withEvents(api: Api, run: () => Promise<void>) {
  const root = await api.token("root");
  const modules = (await api.run("root", "module.list")) as unknown[];
  const had = new Set(modules.map((m) => (m as Record<string, unknown>).id as string));
  const added: string[] = [];
  try {
    if (!had.has("events")) {
      await api.run("root", "marketplace_listing.install", { id: "events" });
      added.push("events");
    }
    await run();
  } finally {
    for (const id of added.reverse()) await api.post("/api/module/uninstall", { id }, root);
  }
}

test.describe("Events", () => {
  test.setTimeout(90_000);

  test("create an event, announce, mark done, see it in the list", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    await withEvents(api, async () => {
      const cat = await api.create("root", "events_category", {
        name: uid("Lecture"),
      });
      const eventName = uid("Rust for beginners");
      const event = await api.create("root", "events_event", {
        name: eventName,
        category_id: cat.id,
        // In the past: an event is marked done only after it has started.
        starts_at: "2025-01-14T18:00:00Z",
        ends_at: "2025-01-14T20:00:00Z",
      });

      // Sign in and open the event in the list view (the side panel).
      await signIn("root", `/events/events_event?view=list&id=${event.id}`);

      // The side panel is open with the event.
      await expect(page.getByRole("heading", { name: eventName })).toBeVisible();
      await expect(page.getByText("Draft").first()).toBeVisible();

      // The record holds its programme and its attendee list, each with a way to add one (E5, E6).
      for (const name of ["Programme items", "Attendees"]) {
        const section = page.getByRole("region", { name, exact: true });
        await expect(section.getByRole("button", { name: "Add", exact: true })).toBeVisible();
      }

      // Announce the event (E4).
      await page.getByRole("button", { name: "Announce" }).click();
      await expect(page.getByText("Announced").first()).toBeVisible();

      // Mark as done (E4) — the UI asks to confirm.
      await page.getByRole("button", { name: "Mark done" }).click();
      await expect(page.getByText("Mark this event as done?")).toBeVisible();
      await page.getByRole("button", { name: "Mark done" }).last().click();
      await expect(page.getByText("Done").first()).toBeVisible();

      // The record is immutable: no Save button (E4 criterion 4).
      await expect(page.getByRole("button", { name: "Save" })).toHaveCount(0);

      // Verify through the API.
      const updated = (await api.run("root", "events_event.get", {
        id: event.id,
      })) as Record<string, unknown>;
      expect(updated.state).toBe("done");
      await page.waitForLoadState("networkidle");
    });
  });

  test("cancel an announced event (E4)", async ({ page, signIn, api, uid }) => {
    await withEvents(api, async () => {
      const cat = await api.create("root", "events_category", {
        name: uid("Concert"),
      });
      const event = await api.create("root", "events_event", {
        name: uid("Jazz night"),
        category_id: cat.id,
        starts_at: "2027-02-14T21:00:00Z",
        ends_at: "2027-02-15T01:00:00Z",
      });

      // Announce first.
      await api.run("root", "events_event.announce", { id: event.id });

      await signIn("root", `/events/events_event?view=list&id=${event.id}`);
      await expect(page.getByText("Announced").first()).toBeVisible();

      // Cancel — danger action is in the More actions menu.
      await page.getByRole("button", { name: "More actions" }).click();
      await page.getByRole("menuitem", { name: "Cancel" }).click();
      await expect(page.getByText("Cancel this event?")).toBeVisible();
      await page.getByRole("button", { name: "Cancel" }).last().click();
      await expect(page.getByText("Cancelled").first()).toBeVisible();

      await page.waitForLoadState("networkidle");
    });
  });

  test("check in an attendee at the door (E7)", async ({ api, uid }) => {
    await withEvents(api, async () => {
      const cat = await api.create("root", "events_category", {
        name: uid("Workshop"),
      });
      const event = await api.create("root", "events_event", {
        name: uid("Rust workshop"),
        category_id: cat.id,
        starts_at: "2027-03-01T09:00:00Z",
        ends_at: "2027-03-01T17:00:00Z",
      });
      const att = await api.create("root", "events_attendee", {
        event_id: event.id,
        name: uid("Lisa Ek"),
        party_size: 3,
      });

      // Check expected people.
      const before = (await api.run("root", "events_event.get", {
        id: event.id,
      })) as Record<string, unknown>;
      expect(before.expected_people).toBe(3);

      // Check in.
      await api.run("root", "events_attendee.check_in", { id: att.id });

      // Verify arrived people.
      const after = (await api.run("root", "events_event.get", {
        id: event.id,
      })) as Record<string, unknown>;
      expect(after.arrived_people).toBe(3);
      expect(after.expected_people).toBe(3);
    });
  });

  test("overlapping programme items in one space are refused (E5)", async ({ api, uid }) => {
    await withEvents(api, async () => {
      const cat = await api.create("root", "events_category", {
        name: uid("Conference"),
      });
      const space = await api.create("root", "events_space", {
        name: uid("Hall A"),
      });
      const event = await api.create("root", "events_event", {
        name: uid("Tech conf"),
        category_id: cat.id,
        starts_at: "2027-04-01T09:00:00Z",
        ends_at: "2027-04-01T18:00:00Z",
      });

      await api.create("root", "events_programme_item", {
        event_id: event.id,
        title: uid("Talk 1"),
        presenter_name: "Anna",
        space_id: space.id,
        starts_at: "2027-04-01T10:00:00Z",
        ends_at: "2027-04-01T10:45:00Z",
      });

      // Overlapping item in the same space should fail.
      await expect(
        api.create("root", "events_programme_item", {
          event_id: event.id,
          title: uid("Talk 2"),
          presenter_name: "Bob",
          space_id: space.id,
          starts_at: "2027-04-01T10:30:00Z",
          ends_at: "2027-04-01T11:00:00Z",
        }),
      ).rejects.toThrow(/already in use/);
    });
  });

  test("event that ends before it starts is refused (E3)", async ({ api, uid }) => {
    await withEvents(api, async () => {
      const cat = await api.create("root", "events_category", {
        name: uid("Bad category"),
      });

      await expect(
        api.create("root", "events_event", {
          name: uid("Bad event"),
          category_id: cat.id,
          starts_at: "2027-05-01T20:00:00Z",
          ends_at: "2027-05-01T18:00:00Z",
        }),
      ).rejects.toThrow(/ends before it starts/);
    });
  });
});
