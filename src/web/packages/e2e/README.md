# @obop/e2e

End-to-end tests: Playwright drives the real built app in a real browser. Nothing is mocked; every run
starts a fresh instance (new temp directory, new SQLite files, free ports) and removes it afterwards.

## Run it

From the workspace root (`src/`), build what is under test once, then run the suite:

```sh
cargo build                              # target/debug/obop, obop.exe on Windows (or point OBOP_BIN at another binary)
cargo build -p obop --example customer_probe  # for modules-not-loaded.spec.ts (or OBOP_E2E_PROBE_BIN); left out without it, except in CI
cargo build -p obop-agent --example fake_anthropic  # the scripted model of ai-panel.spec.ts (or OBOP_E2E_FAKE_AI_BIN); left out without it, except in CI
(cd web/apps/backoffice && vp build)     # web/apps/backoffice/dist
(cd web/apps/backoffice && OBOP_ADMIN_BASE=/admin/ vp build --outDir dist-admin)  # the same for /admin/ (the shop and brand specs)
deploy/build-site.sh                     # web/site: the website + sign-up app
cd web/packages/e2e && vp run e2e        # the suite (vp run e2e:ui for Playwright's UI mode)
```

In Git Bash on Windows put `MSYS_NO_PATHCONV=1` in front of the `dist-admin` build: the shell otherwise
rewrites `/admin/` into a path of the Git installation, the page loads nothing, and `requireBuilt`
refuses the build.

Pass Playwright arguments after the script name, for example `vp run e2e tests/kanban.spec.ts -g drag`
or `vp run e2e --repeat-each=5`. Failed tests keep a trace and screenshot in `test-results/`; in CI the
HTML report goes to `playwright-report/`. `OBOP_E2E_KEEP=1` keeps the temp directory with the databases.

## Browser

- Locally the suite uses the system Chrome (`channel: "chrome"`), because Playwright's own browsers are
  not downloaded. `PW_CHROME_PATH=/path/to/chrome` uses a specific executable
  (macOS: `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`); `PW_CHANNEL=msedge` picks another channel.
- With `CI` set it uses Playwright's bundled Chromium. Install it with
  `vp exec playwright install --with-deps chromium`.

## How it is built

- `playwright.config.ts` picks the temp directory and ports, and declares two `webServer`s. Playwright
  starts web servers before `globalSetup`, so each one is launched through `support/serve.ts`, which first
  creates the accounts with the CLI (`obop admin create`, password on stdin) and then starts the server:
  `obop serve --static web/apps/backoffice/dist` with admin `root` (group `platform.admin`) and restricted
  user `sam` (`base.user,crm.user,sales.user,product.user`), and `obop platform serve --provisioner fake --static web/site` for the control plane.
- Ports and shutdown: `support/ports.ts` picks the ports of a run (one for each server) together (every probe socket stays open
  until all are chosen, so no two servers can be given the same port; `tests/ports.spec.ts` checks it). Playwright
  stops its web servers only after `globalTeardown`, so the teardown (`support/shutdown.ts`) first asks each
  launcher (`serve.ts`) to stop its server, waits until all have exited, and only then removes the temp directory.
  It fails the run if a server does not stop or the directory cannot be removed; `retries` stays 0, so a test that
  passes only on a retry stays visible.
- One instance backs the whole run, so specs run one at a time. Tests that assert counts or totals install a
  throwaway module (`scratchModule`) and so own all of its data; every other test uses uniquely named
  records (`uid`) and restores anything instance-wide it changes (theme, installed modules).
- `support/fixtures.ts`: `signIn(user)` (API login, then open the app), `api` (REST client), `scratchModule`,
  and an automatic guard that fails any test with a page error or console error. Chrome logs every 4xx/5xx
  response as a console error, so a test that provokes one on purpose declares it with `allowHttpErrors(400)`.
- `support/host.ts` stands in for the phone host app (`web/apps/host-app`) in `tests/host.spec.ts`: the user agent ends in the host's token, the page's messages are answered in Node by `createHostBridge` of `@obop/host-bridge`, and only the native handlers are stand-ins.
- Drag and drop: a pointer drag needs the card and the drop target on screen together, so tests drop on a
  column header. See the "tall board" test in `tests/kanban.spec.ts` for the synthetic-event variant.
- Redirects back to a client: `page.route()` is never called for a request that is a redirect target (Playwright
  sends it on to the network), so a test that needs the browser's redirect to a loopback client (the OAuth specs)
  starts a real listener with `support/callback.ts` and registers its address, instead of routing an invented one.
  A route-based version passes on a desktop Chrome, which reloads its error page, and times out in CI's headless shell.
- `test.fixme` marks a known application bug with its reproduction in a comment; fix the app, then remove it.

## The set-up page of an empty instance

`tests/setup.spec.ts` (D96) starts an instance of its own with an empty database and no `obop admin create`, with
`OBOP_SECRET_KEY` set and the default two-factor policy (it removes `OBOP_REQUIRE_MFA_FOR_ADMINS`), reads the set-up
code from the server's standard error, creates the first administrator on the page at 390 px, enrols an authenticator
app and reaches the launcher; a second visit shows the sign-in form. The server is stopped at the end of the spec.

## The AI assistant

`tests/ai-panel.spec.ts` (D110) drives the assistant's panel in the real built app against the real server and a
scripted model. Its instance is `serve.ts ai` (its own port and database; the accounts `root`, `sam` and `dana`): the
launcher first starts the model, `fake_anthropic` (the example of `crates/kernel/obop-agent`, which answers the
Messages shape of the Anthropic API with a fixed script and calls no real model) on a port of its own, then
`obop serve` with `OBOP_AI_BASE_URL`, `OBOP_AI_KEY` and `OBOP_AI_MODEL` pointing at it, and stops both at the end of
the run. What the model does with the words a person types is in the header of `fake_anthropic.rs` and of the spec
("create" asks for `lead__create`, "budget" is the proxy's budget error, anything else a greeting), so the spec's
sentences keep clear of those words. Every other instance is started with the `OBOP_AI*` variables cleared, so it has
no model and its assistant says that AI is not set up. Without the build the instance is not started and the spec is
skipped; CI builds the example, and a missing build fails the launcher there.

## Paying for a hosted instance

`tests/pay.spec.ts` (D114) buys an instance in the sign-up app on a control plane that sells plans: `serve.ts pay`,
with a fake provisioner, a port and a database of its own. The Stripe it asks is `support/stripe.ts` (`serve.ts stripe`),
a stand-in with a payment page and an invoice page that have buttons and ask for no card, and with signed events that a
spec can hold back. The stand-in does what Stripe's public documentation says and proves nothing about Stripe. Its price
of the Business plan is wrong on purpose, so that plan must not be offered. Every other server is started with the
Stripe and llmproxy variables cleared, so a value in your shell cannot turn payments on for it.

## The paid way

`tests/paid.spec.ts` (D110, proposed: nothing is offered or charged) signs a person up, chooses a plan, pays, sees the
instance run, moves it to another plan, cancels in the portal and sees it end, on a control plane that has every Stripe
setting and an llmproxy (`serve.ts paid`). The launcher starts two stand-ins before the server and stops them with it:

- `support/paid-stripe.ts`: the API calls the control plane makes, the payment page, the customer portal and the signed
  events. It refuses what Stripe's public documentation says Stripe refuses (another key, a parameter that is not
  documented, a missing value, an idempotency key spent on another request) in Stripe's error shape, and signs events as
  documented, the entries for debugging included. Its pages have the names `https://checkout.stripe.test` and
  `https://billing.stripe.test`, because the control plane takes only https addresses from Stripe, and the spec routes
  those names to it. Events go out at once; `GET /control?deliver=hold` holds them, and
  `GET /control/send?event=<id>&signature=good|wrong|old|none` sends one, so a spec can have them late, twice, in the
  wrong order or badly signed. `GET /control/state` says what was made and asked for.
- `support/llmproxy.ts`: LiteLLM's key calls, one key for each alias, a budget that starts again on the first of the
  month (UTC). `GET /control/keys` lists the keys without their secrets.

Neither was ever compared with the real service (docs/ISSUES.md, Z17). Every other server of the suite is started with
the Stripe and llmproxy variables cleared, so a real key in a shell reaches none of them.

## The sign-up app with the keyboard only

`tests/signup-steps.spec.ts` goes from the start page of the website to a running instance and to its end without a
pointer, on a phone, a tablet, a laptop and a wide screen (375, 768, 1280 and 2560 px, light and dark), and through the
stand-in's payment pages and back. After each step it checks where the focus is, that every stop draws a ring, what the
page's live region said (each change once, by the name of the instance, and never the clocks that run on the page), and
that every control has a name (`unnamedControls` with `strict`: a picture counts by its own name). A second test opens
the form and the plans in all seven languages from 320 to 2560 px and looks for cut-off text and sideways scroll. No
screen reader runs here: the tests hold what one is given to read.

## Languages

The suite pins English: the `language` option (default `en`) stores `obop-lang` before any page script
runs, and `locale` is `en-US`. `tests/i18n.spec.ts` opts out per test (`test.use({ language: null })`) or
opens a language with `?lang=de`. It reads the expected wording from the catalogues in
`web/apps/*/locales/<lang>/messages.json`, so a reworded translation does not break it.
`tests/default-language.spec.ts` opens a further instance (`serve.ts language`, its own port and database, only
`root` and `sam`) that starts with `OBOP_DEFAULT_LANGUAGE=sv`, in a browser that asks for English: the screens
before sign-in must speak Swedish. The launcher clears the variable for every other instance, so a value in
your shell cannot turn their English into something else.
`support/layout.ts` finds sideways scroll, controls outside the viewport and cut-off text from element boxes.

## The QA sweep

`tests/qa-sweep.spec.ts` is a manual-style pass, skipped unless `OBOP_QA=1`: it visits every screen at
1440, 1024, 768 and 390 px, light and dark, in English and German, reports layout problems and saves a
screenshot of each to `OBOP_QA_OUT` (default `/tmp/obop-qa`); the console guard fails it on any console or page error.
