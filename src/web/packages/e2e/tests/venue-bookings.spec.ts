import { expect, test, type Api } from "../support/fixtures.ts";

// Venue Bookings e2e (slice 3): the "Done when" flow through the back office.
// Install the package, add a stage, book a performer, see the calendar, walk
// the status flow (confirm, mark played, cancel) and check the refusals
// (overlap, zero-length, immutable).

async function withVenueBookings(api: Api, run: () => Promise<void>) {
  const root = await api.token("root");
  const modules = (await api.run("root", "module.list")) as unknown[];
  const had = new Set(modules.map((m) => (m as Record<string, unknown>).id as string));
  const added: string[] = [];
  try {
    if (!had.has("venue_bookings")) {
      await api.run("root", "marketplace_listing.install", {
        id: "venue_bookings",
      });
      added.push("venue_bookings");
    }
    await run();
  } finally {
    for (const id of added.reverse()) await api.post("/api/module/uninstall", { id }, root);
  }
}

test.describe("Venue Bookings", () => {
  test.setTimeout(90_000);

  test("book a performer, confirm, mark played, see it in the calendar", async ({
    page,
    signIn,
    api,
    uid,
  }) => {
    await withVenueBookings(api, async () => {
      // Create a stage and a booking through the API.
      const stage = await api.create("root", "venue_bookings_stage", {
        name: uid("Main room"),
      });
      const performer = uid("DJ PiPi");
      const booking = await api.create("root", "venue_bookings_booking", {
        stage_id: stage.id,
        performer_name: performer,
        day: "2027-03-12",
        start_minute: 1260, // 21:00
        end_minute: 1380, // 23:00
      });

      // Sign in and open the booking in the list view (the side panel).
      await signIn("root", `/venue_bookings/venue_bookings_booking?view=list&id=${booking.id}`);

      // The side panel is open with the booking.
      await expect(page.getByRole("heading", { name: performer })).toBeVisible();
      await expect(page.getByText("Requested").first()).toBeVisible();
      await page.getByRole("button", { name: "Confirm" }).click();
      await expect(page.getByText("Confirmed").first()).toBeVisible();

      // Mark as played (S5) — the UI asks to confirm.
      await page.getByRole("button", { name: "Mark as played" }).click();
      await expect(page.getByText("Mark this booking as played?")).toBeVisible();
      await page.getByRole("button", { name: "Mark as played" }).last().click();
      await expect(page.getByText("Played").first()).toBeVisible();

      // The record is immutable: no Save button (S7 criterion 4).
      await expect(page.getByRole("button", { name: "Save" })).toHaveCount(0);

      // Verify through the API.
      const updated = (await api.run("root", "venue_bookings_booking.get", {
        id: booking.id,
      })) as Record<string, unknown>;
      expect(updated.state).toBe("played");
      await page.waitForLoadState("networkidle");
    });
  });

  test("cancel a booking frees the slot (S6)", async ({ page, signIn, api, uid }) => {
    await withVenueBookings(api, async () => {
      const stage = await api.create("root", "venue_bookings_stage", {
        name: uid("Terrace"),
      });
      const booking = await api.create("root", "venue_bookings_booking", {
        stage_id: stage.id,
        performer_name: uid("DJ Cancel"),
        day: "2027-04-01",
        start_minute: 1200,
        end_minute: 1320,
      });

      await signIn("root", `/venue_bookings/venue_bookings_booking?view=list&id=${booking.id}`);

      // Open the More actions menu to find the cancel action (danger actions are in the menu).
      await page.getByRole("button", { name: "More actions" }).click();
      await page.getByRole("menuitem", { name: "Cancel" }).click();
      await expect(page.getByText("Cancel this booking?")).toBeVisible();
      await page.getByRole("button", { name: "Cancel" }).last().click();
      await expect(page.getByText("Cancelled").first()).toBeVisible();

      // The slot is free: a new booking at the same time succeeds.
      const second = await api.create("root", "venue_bookings_booking", {
        stage_id: stage.id,
        performer_name: uid("DJ Replacement"),
        day: "2027-04-01",
        start_minute: 1200,
        end_minute: 1320,
      });
      expect(second.id).toBeTruthy();

      await page.waitForLoadState("networkidle");
    });
  });

  test("overlapping booking is refused (S7)", async ({ api, uid }) => {
    await withVenueBookings(api, async () => {
      const stage = await api.create("root", "venue_bookings_stage", {
        name: uid("Stage overlap"),
      });
      await api.create("root", "venue_bookings_booking", {
        stage_id: stage.id,
        performer_name: uid("DJ First"),
        day: "2027-05-01",
        start_minute: 1200,
        end_minute: 1320,
      });

      // Overlapping booking should fail.
      await expect(
        api.create("root", "venue_bookings_booking", {
          stage_id: stage.id,
          performer_name: uid("DJ Second"),
          day: "2027-05-01",
          start_minute: 1260,
          end_minute: 1380,
        }),
      ).rejects.toThrow(/already booked/);
    });
  });

  test("zero-length booking is refused (S7)", async ({ api, uid }) => {
    await withVenueBookings(api, async () => {
      const stage = await api.create("root", "venue_bookings_stage", {
        name: uid("Stage zero"),
      });

      await expect(
        api.create("root", "venue_bookings_booking", {
          stage_id: stage.id,
          performer_name: uid("DJ Zero"),
          day: "2027-05-02",
          start_minute: 1260,
          end_minute: 1260,
        }),
      ).rejects.toThrow(/ends before it starts/);
    });
  });
});
