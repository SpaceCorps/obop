---
title: "Open-source mileage tracking app in obop: GPS trips, checked by the server"
description: "How the obop mileage app records GPS trips, computes distance on the server and sends them to review. It runs on an emulator and Simulator, not on real phones yet."
date: "2026-12-23"
author: "obop"
---

Mileage tracking in obop means that a driver starts a trip on a phone, the phone keeps the GPS points, and the server works out the distance and lets a reviewer confirm it. This post explains what is built: the server module, the Android and iOS app, the review step and the privacy rules. The app has been run on an Android emulator and in the iOS Simulator, and never on a real phone.

## What is the obop mileage app for?

Many small firms need a record of business trips: who drove, when, how far and for what purpose. obop keeps that record next to the rest of the business data. The [mobile design document](https://github.com/SpaceCorps/obop/blob/main/docs/spec/mobile.md) describes a first slice with one goal, a single background-recorded trip from a real phone, and it lists what has been built toward it.

The server side is a built-in Rust module in [crates/modules/mileage](https://github.com/SpaceCorps/obop/tree/main/src/crates/modules/mileage). It has two models, a trip and a GPS point, three permission groups (driver, reviewer and administrator) and seven actions: end, submit, confirm, reject, reopen, discard and discard_stuck. Because it is an ordinary obop module, the same commands are reachable from the [REST API](/docs/agents/rest/), [MCP](/docs/agents/mcp/) and the [command line](/docs/agents/cli/).

<figure>
<img src="/blog/obop-mileage-app-gps-trip-tracking/back-office-trips-to-review.png" alt="Real screenshot of the obop back office on a local build, the Mileage trips list filtered to one synthetic business trip of 7.9 km in review." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of a local instance with made-up data: one trip waiting for review.</figcaption>
</figure>

## How does a trip move from phone to total?

A trip starts in the state `recording`. The driver ends it, which makes it `ended`, and then submits it, which makes it `in_review`. A reviewer confirms or rejects it. Only confirmed trips count in monthly totals, and the month is taken from the time of confirmation in the instance's time zone. A rejected trip can be reopened, corrected and submitted again. A discarded trip stays in the database for the audit trail but never counts.

<figure>
<img src="/blog/obop-mileage-app-gps-trip-tracking/diagram-trip-flow.png" alt="Diagram, not a screenshot: the phone keeps an encrypted outbox, the server computes distance, a reviewer decides, and confirmed trips form the monthly total." width="1200" height="420" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from the mobile design document.</figcaption>
</figure>

The phone uploads points in batches with `mileage_point.bulk_create` and an idempotency key, so a repeated upload creates nothing twice within 24 hours. After that window, a unique constraint on the trip and the sequence number refuses a duplicate. If some points have not arrived yet, `end` answers with the code `incomplete` and HTTP 409, and the app tries again. A trip holds at most 20,000 points.

## Why does the server compute the distance?

The design notes mention an earlier mileage app that enforced nothing on the server, where one implausible segment produced a trip of 8,666 km. In obop the number from the phone is never read. When the trip ends, the server recomputes it from the stored points:

- a point with a reported accuracy worse than 100 m is dropped;
- a step faster than 70 m/s (about 252 km/h) is held back, and three consistent points in a row can re-anchor the track;
- points recorded more than 10 seconds before the start are dropped;
- the distance is a [haversine](https://en.wikipedia.org/wiki/Haversine_formula) sum over the accepted points.

Each anomaly leaves a flag, such as `seq_gap` or `speed_jump`, that the reviewer sees. The same rules exist in TypeScript for the app, and both versions are tested against one shared file of cases. The speed cap and the accuracy limit are proposed values built into the code. No field test has set them.

## What does the reviewer see?

The review panel in the back office draws the accepted route with a start and end marker, shows the date, time, duration and purpose, and offers Confirm and Reject. A reviewer cannot confirm or reject their own trip. The server enforces that rule, including when an AI agent proposed the action and a person approves it. In the screenshot below the signed-in user is also the driver, so the buttons are visible but the server would refuse them. The repository tracks buttons that the guards refuse as an open [issue note](https://github.com/SpaceCorps/obop/blob/main/docs/ISSUES.md).

<figure>
<img src="/blog/obop-mileage-app-gps-trip-tracking/back-office-trip-review.png" alt="Real screenshot of the trip review panel on a local build: a synthetic 7.9 km route with start and end markers and Confirm and Reject buttons." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the review panel. The route is synthetic test data.</figcaption>
</figure>

No map tiles are drawn under the route, on purpose. The design rules out a third-party geocoder or tile server by default, because it would send exact positions to someone else.

## What is in the Android and iOS app?

The app lives in [web/apps/mileage-app](https://github.com/SpaceCorps/obop/tree/main/src/web/apps/mileage-app) and uses [Expo](https://docs.expo.dev/) with [React Native](https://reactnative.dev/). It signs in through the system browser with [PKCE](https://www.rfc-editor.org/rfc/rfc7636), following the [OAuth rules for native apps](https://www.rfc-editor.org/rfc/rfc8252). It records with [expo-location](https://docs.expo.dev/versions/latest/sdk/location/) and a background task, keeps the points in a [SQLCipher](https://www.zetetic.net/sqlcipher/) encrypted database, and refuses to run on a plain one. Recording starts and stops only by hand. Automatic stop is excluded until a legal sign-off.

For the iOS build the app asks for "When In Use" location only. Whether a locked iPhone keeps delivering points with that permission is an open risk that only a device test can answer. To build the Android debug app yourself, the package scripts run from the app directory:

```bash
vp run android:prebuild
vp run android:build
```

Other limits: there is no store listing and no release signing, no review screen in the app, and the Swedish labels are a machine draft that no native speaker has read. The Android location library uses Google Play services, which is not open source, and the project has that listed as an open question. A plan to put obop's phone features into one [host app](https://github.com/SpaceCorps/obop/blob/main/docs/spec/mobile-host.md) is only proposed.

## How is location data protected?

Location is sensitive. In the current build the positions and the start and end times carry the class `confidential_hr`, so an AI agent's token does not receive them. See [masking](/docs/agents/masking/) and [data classes](/docs/concepts/data-classes-and-masking/) for how obop handles such fields. A trip marked private keeps its distance and times, but the server deletes its route when the trip ends, and a private trip is never reviewed. Reading a route is written to the audit log.

A retention job that thins or deletes old points is designed but not built, so points stay until someone removes them. The design also notes that a data protection impact assessment is needed, and that nothing in it is legal advice. If you operate in the EU, read [Article 35 of the GDPR](https://gdpr-info.eu/art-35-gdpr/) and ask a specialist. A company-car logbook for tax purposes is not offered.

## How does background location work in Expo?

[Background Location Tracking in React Native with Expo](https://www.youtube.com/watch?v=LLggE7Fegdg), by Coding 4 Dev on YouTube, walks through expo-location with expo-task-manager, the two libraries the obop app is built on. It is a general tutorial, not an obop video, and obop's own choices about permissions and privacy differ from a typical tutorial.

## What to read next

- [obop agent tokens, scopes and revocation](/blog/obop-agent-tokens-scopes-and-revocation/), for how narrowed tokens work.
- [How agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/).
- [One command, three doors](/blog/one-command-three-doors-cli-rest-mcp/).
- [What obop is, and what it is not yet](/blog/what-obop-is-and-is-not-yet/).
- The [roadmap](/roadmap/) and the [getting started guide](/docs/getting-started/).
