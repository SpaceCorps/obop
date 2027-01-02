# Personal Gmail and Calendar

An operator sets up a Google OAuth web client once per installation. Each person grants access from **Customize → Security → Gmail and Google Calendar**. Google sign-in and the shared Drive browser have separate credentials. The connection is optional. [Calendar](CALENDAR.md) also offers a calendar-only connection and team scheduling.

## Operator setup

1. Enable the Gmail and Calendar APIs in a Google Cloud project. Configure the consent screen and a web OAuth client. Register the exact redirect URI `https://your-instance.example/oauth/personal-google`, using the public origin even when the back office lives under `/admin/`.
2. Set `OBOP_PUBLIC_URL`, a persistent `OBOP_SECRET_KEY`, `OBOP_PERSONAL_GOOGLE_CLIENT_ID` and `OBOP_PERSONAL_GOOGLE_CLIENT_SECRET` on the server. Keep the secret in the deployment secret store. If the instance requires a data processing agreement, set `OBOP_PERSONAL_GOOGLE_DPA=1` only after confirming the agreement. EU-only instances, disabled data flows and servers with outbound connections disabled refuse access. If using a host allowlist, include `oauth2.googleapis.com` and `www.googleapis.com`. Restart the service.
3. Review Google's [Gmail scope requirements](https://developers.google.com/workspace/gmail/api/auth/scopes) and [user data policy](https://developers.google.com/terms/api-services-user-data-policy) before enabling real data. The app requests `gmail.readonly` and `calendar.events.readonly`. Gmail read access is restricted. Check applicable verification and security assessment requirements and the configured model provider's handling and retention of data.
4. Sign in as a person and select **Connect Google** in Security. Complete consent in that browser. The status shows which permissions were granted. Reconnecting replaces the previous grant. Disconnect removes the local grant and invalidates pending links. To revoke access at Google, use [Google account permissions](https://myaccount.google.com/permissions). Previous chat answers and approved business records remain.

## Using the assistant

Try “Find supplier invoices for monitors in Gmail since January. Show me the evidence and flag anything uncertain before proposing equipment.” The model interprets invoice text. Verify quantities, serials, tax treatment, ownership and duplicates before accepting changes. The model sees the queried messages and events. Raw Google responses are omitted from stored tool results. The question, tool arguments, model's summary and any proposals can remain. Access to chat history can include this information.

- **Equipment** is the register for devices kept for internal use. With Equipment and its dependencies installed, a manager can request a category and then a batch of items. Include one row per device, its serial where available, and location and invoice reference in notes. Equipment does not require sale products.
- **Inventory** tracks stock by product. The assistant can propose a warehouse and location, products and receipt moves. Products can appear in the sales catalogue. A manager validates receipts to change quantities. Review pending proposals, then continue the chat after approval so the assistant can look up the assigned IDs. Manager steps require the corresponding group and an assistant level that allows proposals.
- “Check my primary Google Calendar for Monday morning” requests only event titles and dates or times.

The personal_google commands are `status`, `connect`, `disconnect`, `gmail_search`, `gmail_read` and `calendar_events`. For example, POST `{"query":"after:2026/01/01 filename:pdf","limit":5}` to `/api/personal_google/gmail_search`, then use a returned `id` with `gmail_read`. Pass `next` as `after` to continue a search or event listing. Calendar requests require `start` and `end` with time offsets. Only the signed-in person and their in-app assistant can read Google data. Only people manage grants.

Pages contain up to ten matches. A read considers the first eight MIME leaves, at most 5 MiB and 6,000 extracted characters each. Text PDFs up to 20 pages are supported. Scans need manual review. Searches and the agent's turns have time and size limits. Review additional pages and flagged documents separately.

## Local verification

From `src`, build the Windows binary or the native binary for the test host, then run `vp build` in `web/apps/backoffice`. Set `OBOP_BIN` to the absolute binary path and run `vp env exec node personal-google.mjs` from `web/packages/e2e` with Playwright Chromium installed. The script starts a disposable SQLite instance and local Google and model stand-ins. It uses no real account. Run `cargo test -p obop-connectors personal` for PDF handling and `cargo test -p obop --test identity ai_tests::equipment` for the two approval workflows.
