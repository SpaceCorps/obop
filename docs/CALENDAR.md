# Calendar

Calendar is built in. Grant **Calendar** access (`calendar.user`) in People. A signed-in person can use the app without a Google account. Appointments, Planning and Timesheets remain separate.

## Book a meeting

1. Open **Calendar → Calendar settings**. Choose an IANA time zone and weekday working hours. Defaults are 09:00–17:00 UTC. Turn on sharing to let other people with Calendar access see your account name, check busy times and book meetings with you. Save before connecting Google.
2. Optionally select **Connect Google**. This entry point requests read access to events in your primary Google Calendar. The installation uses the [personal Google configuration](PERSONAL-GOOGLE.md). There is one grant per person. If Gmail is already connected, use the combined connection in Security to retain Gmail access. Disconnecting removes the shared grant.
3. In **My calendar**, check the week or switch to **Agenda**. Choose **Team availability** to select up to eleven colleagues who opted in. Your own calendar is always included.
4. Choose the first day and duration. Suggestions are spaced at 15-minute intervals and fit everyone's weekday hours. Pick a suggestion or enter a start time, give the meeting a title and select **Book meeting**. A personal event can also be outside working hours. A team meeting must fit everyone's hours. Bookings must start within the next 366 days.
5. The meeting appears on the participants’ calendars. Open it as organiser to cancel it for everyone. Turning sharing off hides future availability queries and prevents new bookings by colleagues. It leaves existing meetings in place.

## Privacy and limits

Other people, including administrators, see busy times for shared calendars. Only participants see meeting details. A Google event title is requested only for the owner. The team query requests times, cancellation, transparency and attendance status. Calendar uses no model service. The separate personal assistant can still look up the user's calendar as described in the Google setup guide.

Google is read-only. This version does not send email invitations, insert events into Google, import secondary calendars, or synchronise changes in the background. Refresh to see changes. A disconnected account contributes only local meetings. If a connected calendar fails, the app marks availability unknown and withholds suggestions and bookings. An external event could still change between the last check and the local write.

## Commands and providers

The signed-in person's commands use the standard dispatcher. Calendar data is unavailable to delegated agents. For REST, POST to `/api/calendar/<command>` with the corresponding JSON input.

| Command | Input |
| --- | --- |
| `settings` | `{}` |
| `configure` | `{"profile":{"zone":"Europe/Stockholm","open":540,"close":1020,"shared":true}}` |
| `week` | `{"day":"2027-03-15","people":["bea"],"duration":30}` |
| `book` | `{"people":["bea"],"title":"Review","start":1805101200,"duration":30}` with a current start from `week.slots` |
| `cancel` | `{"id":"<meeting id>"}` |

The server takes ownership from the signed-in account. Each booking rechecks availability, then checks sharing and local conflicts under a shared database lock before inserting one meeting. Durations are minutes. Stored instants and returned slots are UTC epoch seconds. The selected date is local to the organiser.

To add a connector, implement `CalendarProvider` beside `src/crates/modules/connectors/src/calendar/google.rs` and register it in the provider slice in `calendar::register`. Resolve the account through the provider's own authorisation, honour outbound policy, expand recurring events, handle all-day dates in the source zone and return intervals with an exclusive end. Return an error for partial results and omit titles on shared reads. The scheduler combines the providers without provider-specific logic.

Run `cargo test --locked -p connectors calendar` from `src/`. The [personal Google browser test](PERSONAL-GOOGLE.md#local-verification) also covers a two-person booking with a simulated Google account.
