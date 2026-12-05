# Rutsa: product requirements (PROPOSED)

- **Status:** Draft 0.3. PROPOSED. This is the product view of Rutsa (working name, 1.2): the problem, who it is for, what it must do, how it competes and what is still to decide. The technical design of the `mileage` package and the obop phone app stays in [mobile.md](mobile.md), which this document does not replace. Nothing here is ratified unless it cites an owner ruling (OR-n) in [DECISIONS.md](../DECISIONS.md). Section 11.1 lists product positions discussed with the owner on 2026-11-10 to 2026-11-12; they are relayed, not quoted, unconfirmed, and PROPOSED until each is recorded as an owner ruling (OR-n). Phase 1 is built as a local prototype that runs on the phone alone (`web/apps/rutsa`, section 14); what it leaves to phase 2 is in section 15.
- **Date:** 2026-12-03 (first draft 2026-11-11; 1.2 added 2026-11-14; BR-35, BR-36, US-17 and US-18 added 2026-11-18; the local prototype, 1.1, 5.5, 10, 14 and 15, added 2026-12-03)
- **Scope:** Rutsa as a product built on obop and its `mileage` module: automatic recording of business trips, sorting them into business and private, approval, turning approved kilometres into money for the employee, and the logbook a tax authority accepts. Country rules are data, not code.

**Reading notes.** Decisions are cited by ID and owner rulings as OR-n. Facts are marked as in [mobile.md](mobile.md): **verified** means a page was read on the date above; **search** means it comes from a search result summary and the page itself was not opened; **general knowledge** means no source was checked and it must be verified before anything depends on it. Nothing here is legal or tax advice. Prices of other products come from third-party comparison sites, disagree with each other and must be checked on each vendor's site.

## 1. Summary

Employers in Sweden, Germany and many other countries may pay employees a tax-free amount for every kilometre they drive for work in their own (or privately leased) car, and an employee with a company car pays less benefit tax when a logbook shows the private use. Both need a trip log that the tax authority accepts, and today most people keep it by hand, late and incomplete, and lose money.

Rutsa records trips on the phone without Start and Stop buttons, sorts them into business and private with the obop calendar, contacts and fleet, lets a manager approve them, and turns approved kilometres into an expense claim in the same obop instance. Private trips never leave the phone; the employer sees only business trips, and the raw route of those is deleted after a set time.

### 1.1 Product shape

Rutsa comes in two shapes (PROPOSED). Both record trips with the same rules (`@obop/trip-core`) and look the same to a driver; they differ in where the trips are kept.

- **Rutsa, local.** A phone app that runs alone: no sign-in, no server, the trips kept encrypted on the phone and sent nowhere. A driver or a sole trader uses it on their own, and sends a report from it (BR-32 to BR-34, phase 2). Phase 1 built it as a prototype (section 14).
- **Rutsa for companies on obop.** The obop phone app with the `mileage` module: a driver signs in to the company's obop instance, and the module records, classifies and sends business trips for approval and payment. This is the product that sections 2 to 9 describe in full.

Whether the local app stays a product of its own or becomes the offline mode of the one obop phone app that holds modules (D93, [mobile-host.md](mobile-host.md), PROPOSED) is the owner's to rule; until then both stay PROPOSED, and the local app is kept apart from the host (`web/apps/rutsa`, with no sign-in and no server code).

| Part | Who uses it | What it does | State |
|---|---|---|---|
| **Rutsa, local** (`web/apps/rutsa`) | A driver on their own, a sole trader | Start, Pause, Resume, Restart and Stop by hand, trips added by hand, the list and the screen of a trip, all on the phone; later the report (BR-32) | Phase 1 built as a prototype (14), PROPOSED |
| **Rutsa for companies**, the obop phone app with the `mileage` module preinstalled | Employees (drivers) | One obop app for the phone: sign in to the company's obop instance, then the `mileage` module records, classifies and sends trips. Further modules can be added to the same app later | Proposed (11.1); the host design in [mobile-host.md](mobile-host.md) is PROPOSED too. The phone app is `web/apps/mileage-app` ([mobile.md](mobile.md) 8.3 to 8.9) |
| **obop back office** (browser) | Approvers, finance, administrators | Approve trips, set rates and vehicles, pay claims, export the logbook. Its screens are generated from the module (D46); no separate desktop app | The Mileage app tile and the trip and point lists exist |
| **obop server**, module `mileage` | Nobody directly | Stores trips, checks the distance, governs the states, computes totals. The only place where business logic lives | Built ([mobile.md](mobile.md) 8.6) |

### 1.2 Name

**Rutsa** is the working name of the product: the app in the stores and on the phone. It blends the Swedish *rutt* (route) and *ersättning* (allowance). The technical names stay as they are: the module, its models and its groups are `mileage`, and "Mileage" in [mobile.md](mobile.md) and [ISSUES.md](../ISSUES.md) means the module and the existing app spike. A separate product name avoids confusing the product with them, and "Mileage" is used by many store apps.

Searched on 2026-11-14 (search): no app named Rutsa in the App Store or Google Play, and no mileage app with a similar name. Names checked and dropped: AutoMiles (a mileage tracker of the same name exists), Milo (three mileage trackers), Rutera (a mileage tracker with a trademark), Rutta (an existing app, and an unfortunate meaning in Italian). Before the name is used publicly: a trademark search (PRV and EUIPO, classes 9 and 42), the domains, and the owner's confirmation (11.1).

## 2. The problem

### 2.1 Who loses money today

| Situation | What the rules allow | What goes wrong without a good log |
|---|---|---|
| Employee drives **their own or a privately leased car** for work | A tax-free mileage allowance per kilometre (rates in 8.1). In Sweden a privately leased car counts as an own car (search, skatteverket.se) | No log, no tax-free payment: either nothing is paid, or the employer pays it as salary and about a third goes to tax |
| Employee has a **company car** that is also used privately | The benefit is taxed; a logbook can show that private use is small. In Sweden a logbook is not required by law, but without one the authority may assume private use (search, skatteverket.se). Germany: a Fahrtenbuch instead of the flat 1 % rule (general knowledge) | The employee pays more benefit tax than needed |
| **Finance / payroll** | Pays allowances and books them | Collects paper or spreadsheet logs from everyone, checks them by hand, types the amounts in |

### 2.2 Why the existing habit fails

- People forget to write trips down, and reconstruct them weeks later from memory.
- Kilometres are rounded by eye, which is a risk in a tax audit.
- Business and private trips are mixed, and nobody sorts them.
- The log and the payment live in different tools.

## 3. Goals and non-goals

**Goals**

1. The driver does nothing during a normal working day except confirm a summary (one tap per day or per week).
2. Every approved business kilometre becomes money for the employee in the same obop instance, without retyping.
3. The log meets what the tax authority of the configured country asks for; Sweden first.
4. The employer never sees private trips, and raw routes of business trips are deleted after a set time.
5. A new country is configuration data, not new code.

**Non-goals**

- Monitoring working time, performance or where an employee is outside working hours. The Swedish data-protection authority (IMY) does not accept GPS monitoring of working time or of position outside working time (search, imy.se and legal commentary); an electronic logbook for the tax authority is an accepted purpose. Trip data is used for the logbook and the allowance only.
- Fleet telematics, live vehicle tracking, route optimisation, dispatch maps.
- A device in the car (OBD dongle) for now.
- Filing anything with a tax authority directly.
- A separate desktop app: managers and finance use the obop back office in the browser.

## 4. Personas

| Persona | Needs | Group (from [mobile.md](mobile.md) 2) |
|---|---|---|
| **Driver** (employee, salesperson, technician, consultant) | Get paid for business kilometres without effort; keep private trips private | `mileage.driver` |
| **Approver** (manager or finance) | See and approve the month's business trips quickly; trust the numbers | `mileage.reviewer` |
| **Finance** | Approved amounts arrive as expense claims, ready to pay and book | groups of the `expenses` package |
| **Administrator** | Set the country, rates, vehicles and retention; handle stuck trips and lost phones | `mileage.admin` |
| **Sole trader** | The same log for their own tax deduction, with no approver | Later (11.1: companies first) |

## 5. How it works

### 5.1 A day for Anna

1. Anna has a meeting with a customer at 14:00 in the obop calendar, at the customer's address from Contacts.
2. She gets into her car. She presses nothing. The phone notices it is in a vehicle and starts recording.
3. She arrives; the phone notices the drive has ended and stops recording.
4. On the phone, the trip is matched: it ended near the meeting address at 13:55, so it is proposed as **business**, purpose "Meeting with Example AB".
5. In the evening a notification shows the day's trips: two business, one private. Anna checks them with one tap.
6. Only the business trips go to obop. The private trip never leaves the phone.
7. At the end of the month her manager approves the month in the obop back office.
8. obop computes kilometres times the rate and creates one expense claim for Anna in `expenses`. Finance pays it as usual.
9. The logbook for the month and the year can be exported in the Swedish format.

### 5.2 How a trip is detected (no Start and Stop)

| Signal | Use |
|---|---|
| Motion sensors (iOS Core Motion, Android activity recognition): "in a vehicle" | Main start and stop signal, low battery use |
| The car's Bluetooth, CarPlay or Android Auto connecting and disconnecting | Stronger signal where the car has it |
| A vehicle dispatched to the driver in `fleet` (`dispatch`, `return_to_pool`) | Opens and closes the window in which trips of a company car are expected |
| A calendar event with a location | A hint that a trip is likely; also used to classify |
| Manual Start and Stop | Always available as a fallback, and the alternative to automatic recording that a driver can choose |

Detection is not done by AI. It needs a native module of our own on both platforms: `expo-location` has no motion detection, and the library that has it is excluded as the default (OR-34 d, [mobile.md](mobile.md) 4.1).

### 5.3 How a trip is classified

Rules first, on the phone:

| Rule | Result |
|---|---|
| The trip ends near the location of a calendar event of the driver, close to its start time | Business, purpose = the event title |
| The trip ends at the address of a contact or lead in obop | Business, purpose = the contact |
| Home to the usual workplace and back | Commute (not a business trip in Sweden or Germany) |
| Outside working hours, on a weekend, or no match | Proposed as private |

AI is optional and only for unclear trips (for example, proposing a purpose text). If it is used, it runs on the device: the SpaceCorps project `open-apple-models` runs Apple's on-device model with tool calling on iOS; an Android equivalent is not ready. The driver always confirms; nothing is approved by a rule or a model alone (D18).

### 5.4 What is kept, where and for how long (proposed, 11.1)

| Data | Phone | Server |
|---|---|---|
| Raw points of a **private** trip | Until the daily confirmation, at most 7 days | Never sent |
| Raw points of a **business** trip | At most 7 days | Sent so the server computes and checks the distance; deleted **90 days after approval** by default, configurable per company |
| The logbook of a business trip: date, start and end address, kilometres, purpose, vehicle, odometer where needed | — | Kept as long as the bookkeeping rules require. In Sweden accounting records are kept seven years after the end of the calendar year in which the financial year ended (Bokföringslagen chapter 7, search); that a logbook behind an allowance counts as such a record is a reading of search results, not verified |
| Calendar and contact matching | Done on the phone | — |

This keeps the built rule that the server computes the distance and never trusts the phone's number ([mobile.md](mobile.md) 5.4: a prior app once recorded a trip of 8,666 km), but only for trips the employer pays for. The retention job that deletes raw points is not built (ISSUES M5).

**Open: the company car.** The table and BR-5 fit the allowance for an own car, where only business trips matter. For a company car the Swedish logbook lists every trip, private ones without a purpose, because it shows the split between business and private use (search: Företagarna, Fortnox; Skatteverket's own page not read). 2.1 and US-9 AC1 describe that logbook, and with BR-5 as written the server cannot produce it. What the phone sends for the private trips of a company car (for example a row with date and kilometres but no points, or only a total per period) is not decided; it is a privacy position for the owner, and until it is ruled BR-5 stands as written.

[mobile.md](mobile.md) 5.6 and its open question 4 (15) still treat what happens to private trips as open; mobile.md is out of step with this section until the owner rules on it.

### 5.5 Technology

The stack is set in [mobile.md](mobile.md) and [CLAUDE.md](../../CLAUDE.md); this section only points to it.

| Part | Technology |
|---|---|
| Phone app | React Native with Expo SDK 58 (OR-34 e; [mobile.md](mobile.md) 8.7), TypeScript, `expo prebuild`; iOS built with Xcode on a Mac. Started through `vp run` (the mobile-toolchain exception, OR-34 b); pnpm only |
| Calls to obop | Rutsa for companies: `@obop/client` (types generated from the OpenAPI document) and the mobile OAuth sign-in (D64 amendment). Rutsa, local: none; its release build has no network permission on Android (14.2) |
| Trip detection | Phase 1: Start and Stop by hand, `expo-location` with `expo-task-manager` for GPS while a trip records (a foreground service on Android, the background mode `location` on iOS). Later: an Expo native module of our own (Swift, Kotlin) for motion and Bluetooth |
| Distance rules | `@obop/trip-core`, shared test vectors with the server; the local app computes the distance on the phone with the same rules (14.2) |
| Local storage | `expo-sqlite` with SQLCipher, encrypted at rest with the key in the Android Keystore or the iOS Keychain ([mobile.md](mobile.md) 3; the local app: 14.2) |
| On-device AI (optional) | `open-apple-models` (Swift) through an Expo native module; iOS only, and per its README only iOS 27 and later on devices with Apple Intelligence, so the rules of 5.3 must work without it |
| Live Activity | A widget extension in SwiftUI with ActivityKit and WidgetKit, added to the Expo app through a native module; designed with SwiftUI previews and the simulator (5.6) |
| Server | The Rust module `crates/modules/mileage`; rates and claims in the `mileage` module and the `expenses` package |

Xcode runs only on macOS. The TypeScript parts can be written on any system and tried on an Android emulator; iOS builds, the Live Activity and the native modules need a Mac. Development builds use the developer's own free Apple ID and a Mac the developer arranges; signing, TestFlight builds for device tests and publishing are done from the owner's Mac and Apple account (11.1, Q37).

### 5.6 The Live Activity and devices

Device and version facts here are general knowledge and are checked when the work starts.

| Presentation | When | Shows |
|---|---|---|
| Compact | Phone unlocked, the island collapsed | Elapsed time on the left, distance on the right |
| Expanded | A long press on the island | Time, distance, Stop and Pause |
| Lock screen | Phone locked | As expanded, with the buttons |
| Minimal | Another activity runs at the same time | The obop icon |

| Device or system | Result | Setting needed |
|---|---|---|
| iPhone with a Dynamic Island (14 Pro and later, except budget models without one) | Island and lock screen | No |
| iPhone without a Dynamic Island (11 to 14, 14 Plus, SE) | Lock screen and banner only; the same code | No |
| iOS 16.1 to 16.x | Live Activity without buttons; below the minimum of BR-24 | — |
| iOS 26 and later | Liquid Glass for system elements; own components use a glass view where available | No |
| Earlier iOS | Plain look | No |

The system chooses the presentation; the app has no switch for it.

## 6. Business requirements

| ID | Requirement | Priority |
|---|---|---|
| BR-1 | A trip is recorded without the driver pressing Start or Stop on a normal working day | Proposed, needs the ruling of 11.2 (OR-34 c still requires legal sign-off before auto-stop) |
| BR-2 | Manual Start and Stop stay available, and a driver can choose them instead of automatic recording | Must |
| BR-3 | The server computes the distance; the phone's number is never trusted | Must (built) |
| BR-4 | Each trip is classified as business, private or commute, proposed automatically and confirmed by the driver | Must |
| BR-5 | Private trips and their points are never sent to the server | Must |
| BR-6 | Retention as in 5.4: raw points 7 days on the phone, 90 days after approval on the server (configurable per company); the logbook as long as the bookkeeping rules of the country require | Must |
| BR-7 | An approver who is not the driver approves business trips; a driver never approves their own | Must (built) |
| BR-8 | Approved kilometres become one expense claim per driver per month in the `expenses` package, which then follows its own flow to payment. A payroll line is later | Must |
| BR-9 | Rates come from configuration (8.2): the official tax-free rate of the country by default; a company can override it, per employee and per vehicle type; tiers by yearly distance; dated changes | Must |
| BR-10 | A rate above the tax-free rate is allowed: the app warns, and the claim splits the amount into a tax-free part and a taxable part | Must |
| BR-11 | The monthly and yearly logbook can be exported (PDF and CSV); Sweden first, Germany second | Must |
| BR-12 | A trip can reference a vehicle from `fleet`; for a company car the logbook holds the odometer at the start and end of the year and of each trip, as Skatteverket lists | Should |
| BR-13 | Trips of a dispatched company car are linked to that car automatically | Should |
| BR-14 | Recording is always visible (notification or status indicator) and the driver can pause it | Must |
| BR-15 | Automatic recording only in the working hours the driver sets, and only after the driver switches it on | Must |
| BR-16 | The app works on Android and iOS; iOS ships first, Android follows | Must (OR-36 requires both platforms and sets no order; iOS first is proposed, 11.1) |
| BR-17 | Every capability exists in the CLI, the REST API and MCP; the phone app and the back office are clients | Must (OR-4, D80) |
| BR-18 | Trips can be imported from a Google Timeline export | Built (`obop import timeline`) |
| BR-19 | No limit on the number of trips per month | Should |
| BR-20 | A published privacy notice tells employees what is stored, where, for how long and for which purpose, before recording starts | Must |
| BR-21 | Trip data is not used to monitor working time, performance or position outside working hours | Must |
| BR-22 | A trip being recorded shows as a Live Activity on iOS with the presentations of 5.6 (compact, expanded on a long press, lock screen, minimal), with the time, the distance and Stop and Pause buttons; on Android the ongoing notification shows the same | Must for the release, after the first prototype |
| BR-23 | The first prototype uses a minimal standard iOS look; the release uses the obop design system (the `ui-native` tokens and components) with Liquid Glass where the iOS version has it and a plain fallback elsewhere | Must for the release |
| BR-24 | The app runs on iOS 17 and later (the first version with buttons in a Live Activity) | Must (proposed minimum) |
| BR-25 | The app learns from repeats: when the driver gives the same classification and purpose to trips between the same two places twice, it offers to propose them that way from then on; a learned rule only proposes (BR-4), and the driver can see and delete each rule | Should |
| BR-26 | The driver can save named places (home, office, a customer) with a radius; proposals use them (home to office is commute, office to a customer is business); places stay on the phone | Should |
| BR-27 | A trip can be classified without opening it: from the notification at its end (Business, Private) and by a swipe in the trip list (one direction business, the other private) | Should |
| BR-28 | The driver can add a trip by hand afterwards (date, start and end address, kilometres, purpose); it is stored like a recorded trip but marked as manual, and the report and the logbook show that mark | Must |
| BR-29 | A home screen widget shows today's and this month's business kilometres and the recording state, with Start and Stop | Should |
| BR-30 | Siri and Shortcuts can start and stop a recording and say this month's business kilometres | Could |
| BR-31 | Odometer: the driver enters the reading at the start of the year (and when a vehicle is added); the reading at the start and end of each trip is computed from it and the trip distances; the app reminds the driver to enter the real reading (monthly and at the end of the year) and shows the difference to the computed one, which the driver accepts or explains in a note. A strict mode, off by default, asks for the reading at each trip. A missing reading never blocks or stops a recording | Should (needed for a company car, BR-12) |
| BR-32 | A report for a period is made on the phone as a PDF: page 1 is a summary (period, driver, vehicle, number of business trips, kilometres, rate, amount); each business trip follows as a block with date, start and end time, start and end address, kilometres, duration, purpose and a map of the route, which the driver can switch off. Private trips never appear in it | Must |
| BR-33 | The report has two variants: an employee's claim to the employer (no VAT) and a sole trader's document (VAT, the F-skatt statement, the organisation number) | Must for the employee; the sole trader later (11.1) |
| BR-34 | The driver keeps a list of recipients (name, email, company) and sends the report from the phone's own mail app, with the PDF and a CSV of the same trips (one row per trip) attached; the app sends nothing itself | Must |
| BR-35 | The driver can lock the app with a PIN (4 to 6 digits) or a password. It is offered on the first start, with "Set up later", and can be turned on, changed or turned off in Settings. A locked app asks for the PIN or the password when it comes back from the background after the time the driver chose (at once, 1 minute, 5 minutes); Face ID or a fingerprint can unlock it instead where the phone has one. The lock never stops a recording that runs: positions are stored while the app is locked | Should, before the release |
| BR-36 | Without location access the app stays usable: the trips, the trips added by hand and the settings work. Where a position is needed (Start, later a map of where the driver is) the app says why it cannot go on, in plain words for each case (not asked yet or refused once; refused for good; only an approximate location allowed; location switched off on the phone), with "Open Settings" (the app's own page in the system settings) and "Close" (back to where the driver was). When the driver comes back from the settings, the app checks again and goes on by itself | Must |

## 7. User stories

Each story has acceptance criteria (AC). "Built" marks what exists today.

**US-1 Automatic recording.** As a driver, I want my drives recorded without pressing anything, so that I never forget a trip.
- AC1: Getting into a car and driving starts a recording within a set time; stopping and leaving the car ends it.
- AC2: A walk, a bus or a train ride is not recorded as a car trip.
- AC3: Recording is visible while it runs; I can pause it; it only runs in my working hours.

**US-2 Manual fallback.** As a driver, I can start and stop a trip by hand, and I can choose manual recording instead of automatic. *(Built: the backend, and the app in `web/apps/mileage-app` on main.)*

**US-3 Proposed classification.** As a driver, I want each trip proposed as business, private or commute with a purpose, so that I only have to confirm.
- AC1: A trip ending near a calendar event's location around its start time is proposed as business, with the event title as purpose.
- AC2: A trip ending at a contact's address is proposed as business.
- AC3: Home to work is proposed as commute.
- AC4: I can change the proposal before confirming.

**US-4 Daily confirmation.** As a driver, I want one summary per day (or week) that I confirm with one tap.
- AC1: Only trips I confirmed as business are sent to obop.
- AC2: Private trips are deleted from the phone after the confirmation.

**US-5 Privacy.** As a driver, I want my employer to see only my business trips.
- AC1: No request from the app contains points of a private trip.
- AC2: 90 days after approval (or the company's setting) the raw points of a business trip are gone from the server; date, addresses, distance and purpose stay.

**US-6 Approval.** As an approver, I want to see a month of business trips per driver with distance, addresses, purpose and integrity flags, and approve them together in the back office.
- AC1: I cannot approve my own trips. *(Built.)*
- AC2: I can reject a trip with a reason; the driver can correct and resubmit. *(Built.)*

**US-7 Getting paid.** As a driver, I want my approved kilometres paid without filling in anything.
- AC1: After approval, one expense claim per driver per month is created in `expenses` with the kilometres times my rate.
- AC2: If my rate is above the tax-free rate, the claim shows a tax-free part and a taxable part.
- AC3: The claim lists the trips it covers.

**US-8 Finance.** As finance, I want approved mileage to arrive as normal expense claims I can pay and book as usual.

**US-9 Swedish logbook.** As a driver or finance, I want the month's and the year's logbook in a form Skatteverket accepts.
- AC1: The export holds, per trip, the date, start and end address, kilometres and purpose (purpose not needed for private trips), and for a company car the odometer at the start and end of each trip and of the year, the registration number and the year. How the private trips of a company car reach the export is open (5.4, "Open: the company car").

**US-10 Company car.** As a driver of a company car, I want trips linked to the car I was given in `fleet`.

**US-11 Rates.** As an administrator, I want the official rate of my country preset, and to change it for the company, an employee or a vehicle type, with a date from which it applies.
- AC1: A new instance in Sweden starts with 25 SEK per mil for an own car and 12 SEK (9.50 SEK electric) for a company car.
- AC2: Setting a rate above the tax-free rate shows a warning that the difference is taxable.

**US-12 Import.** As a driver, I can import past drives from Google Timeline and classify them. *(Built as `obop import timeline`.)*

**US-13 Lost phone.** As an administrator, I revoke a lost phone; it can no longer send. *(Device revocation built, D64 amendment.)*

**US-14 Less tapping.** As a driver, I want the app to learn my usual trips, so that after a week I mostly just confirm.
- AC1: After I classify two trips between the same two places the same way, the app offers a rule; if I accept, the next such trip is proposed that way. (BR-25)
- AC2: I can save home, office and customers as places, and a trip from home to the office is proposed as commute. (BR-26)
- AC3: I can mark a trip business or private from the notification at its end, or by a swipe in the list, without opening it. (BR-27)
- AC4: I can see and delete every learned rule and place.

**US-15 Odometer.** As a driver of a company car, I want the odometer in my logbook without writing it down at every trip.
- AC1: I enter the reading once at the start of the year; each trip then shows a computed reading at its start and end. (BR-31)
- AC2: Once a month and at the end of the year the app asks for the real reading and shows the difference; I accept it or add a note.
- AC3: With strict mode on, the app asks for the reading at each trip; with it off it never asks per trip.
- AC4: A trip is recorded even when no reading was entered.

**US-16 Sending the report.** As a driver, I want to send my month's trips to my employer or my accountant in a few taps.
- AC1: I pick a period and a recipient from my list; the phone's mail app opens with the PDF and the CSV attached and the recipient filled in. (BR-32, BR-34)
- AC2: The PDF starts with a summary page and then one block per business trip; I can switch the maps off.
- AC3: No private trip is in the PDF or the CSV.
- AC4: A trip I added by hand is marked as manual in both. (BR-28)
- AC5: As a sole trader, I can choose the variant with VAT and the F-skatt statement. (BR-33)

**US-17 Lock the app.** As a driver, I want my trips behind a PIN or a password, so that someone who holds my unlocked phone cannot read where I have been.
- AC1: On the first start I can set a PIN or a password, or choose "Set up later". (BR-35)
- AC2: In Settings I can turn the lock on, change the PIN or the password, choose when it locks, or turn it off.
- AC3: With the lock on, after the chosen time in the background the app asks for the PIN, the password or Face ID before it shows a trip.
- AC4: A recording that runs goes on while the app is locked.

**US-18 Location turned off.** As a driver who has not allowed location, I want to know why a trip cannot start and how to fix it, and still use the rest of the app.
- AC1: With location refused I can still see my trips and add one by hand. (BR-36)
- AC2: When I press Start without location, I see why, with Open Settings and Close; Close takes me back to where I was.
- AC3: Open Settings opens the page of Rutsa in the system settings.
- AC4: With only an approximate location allowed, I am told that the distance cannot be measured with it.
- AC5: When I come back from the settings with location allowed, the trip starts without another tap.

## 8. Countries and rates

### 8.1 Default rates, own or privately leased car, 2026

All from search results; each must be checked against the authority's page before it ships as a default.

| Country | Tax-free rate | Notes |
|---|---|---|
| Sweden | 25 SEK per mil (10 km) | Company car: 12 SEK per mil, 9.50 SEK fully electric. Commute is not a business trip; a separate deduction above a yearly threshold |
| Germany | 0.30 EUR per km | Motorcycle 0.20 EUR. Commute is separate (Entfernungspauschale, 0.38 EUR per km from 2026) |
| Netherlands | 0.25 EUR per km | One source still lists 0.23 (2025) |
| Finland | 0.55 EUR per km | 0.59 in 2025 |
| Norway | 3.50 NOK per km | Same for electric cars |
| Denmark | 3.94 DKK per km up to 20,000 km a year, 2.28 DKK above | Needs tiers (BR-9) |

### 8.2 Rate configuration

The core is the same everywhere; a country is a small set of data shipped like other country packs ([LOCALIZATION.md](../LOCALIZATION.md)).

| Setting | Level |
|---|---|
| Rate per vehicle type (own car, company car, electric company car, motorcycle) | Country default → company override → employee override |
| Tiers by yearly distance | Country default (Denmark), company may change |
| Unit (km or mil) and currency | Country |
| Tax-free limit | Country; used for the warning and the split of BR-10 |
| Required logbook fields and export format | Country |
| Valid from | Every rate and limit is dated |

Amounts above the tax-free rate are taxable salary (general knowledge for all countries listed).

## 9. Competitive analysis

### 9.1 The market

| Group | Examples | Price (third-party sites, unverified) | Strong | Weak |
|---|---|---|---|---|
| Automatic mileage apps | MileIQ, Driversnote, Everlance, TripLog | MileIQ: 40 drives a month free, then about 13.99 USD a month (5.99 in 2024). Driversnote: 15 trips free, about 11 USD per driver a month. Everlance and TripLog about 8 to 17 USD | Automatic detection from motion sensors; polished apps. Driversnote sorts trips by working hours | A separate tool: data in the vendor's cloud, payroll and accounting only through integrations. MileIQ and Everlance focus on the US |
| Swedish logbook apps | Trackson, TripTrackIt, Fleetr | Mostly on request | Built for Skatteverket. Trackson sends an approved logbook to Fortnox payroll | Narrow tools; accounting still through an integration |
| Logbook with a device in the car (Germany) | Vimcar | About 24.90 EUR a month with an OBD plug | Reads the real odometer | Needs hardware; a user review says its TÜV certificate is about data protection, not tax compliance |
| Finance and expense platforms | Pleo, Fortnox, Bokio | Part of their plans | Mileage, payment and accounting in one place; Pleo states it meets Skatteverket's requirements and has a GPS variant | Mainly start and end addresses typed in, not automatic recording |
| Odoo (obop's reference) | Odoo Expenses | Part of Odoo | Mileage claims from a rate | No GPS mileage of its own; only third-party modules, at least one not available on Odoo Online |

### 9.2 What Rutsa has that they do not

1. **One system, no integration.** Trip, approval, expense claim and accounting in one database (the obop principle). The others glue a logbook to payroll through integrations.
2. **Better classification.** Matching with the obop calendar, contacts and fleet, not only working hours and frequent places.
3. **Visible and in reach.** A Live Activity in the Dynamic Island shows the trip being recorded and stops it with one tap (BR-22).
4. **Privacy by design.** Private trips never leave the phone; raw routes are deleted after 90 days; the data is not used to monitor people (BR-21).
5. **Price.** obop is free and open (OR-1, OR-2); no trip limits. Market leaders' prices are rising.
6. **Open surface.** Every capability in CLI, API and MCP: an agent can prepare the month for a human to approve.

### 9.3 What we lack today

1. Automatic detection (proposed, needs the ruling of 11.2; the native module is to build).
2. Kilometres to money (BR-8, BR-10): `expenses` has the claim flow, but no rate configuration and no link from approved trips to a claim.
3. The Swedish logbook export (BR-11) and the odometer fields (BR-12).
4. The phone app for companies is `web/apps/mileage-app`; the local Rutsa is a prototype (14), with the report and its mail still to build (15.1).
5. The retention job (ISSUES M5).
6. For Germany later, an unchangeable log: the record immutability of D77 is not built.

### 9.4 Verdict

As a stand-alone app in the stores, Rutsa would compete with products that have years of polish, automatic detection and many countries. As a part of obop for small and medium businesses, it fills a gap nobody else fills: from the trip to the payment and the books in one system, private by design, and free. The product is positioned as the second, and needs three things to be credible: automatic detection (or at least one-tap start from a calendar reminder), kilometres to money, and the Swedish logbook.

## 10. Phases

| Phase | Content | Depends on |
|---|---|---|
| 0 (built) | Backend: trips, points, server distance, review, monthly totals; device sign-in; Google Timeline import | done ([mobile.md](mobile.md) 8.5, 8.6) |
| 1 | Rutsa, local, as a prototype (built, section 14): manual Start, Pause, Resume, Restart and Stop, trips added by hand, the list of trips and the screen of a trip, all on the phone in an encrypted database, in a look after iOS's own. Goal: prove that trips are recorded and computed correctly on the phone. One code base for both systems, run on the Android emulator; the iOS build is written and not run yet (14.4). The calendar reminder with one-tap start moves to phase 3, with the calendar | OR-34 as it stands |
| 1b | The Live Activity of BR-22 (Dynamic Island and lock screen on iOS, the ongoing notification on Android) | The first working prototype of phase 1 |
| 2 | Classification on the phone (calendar, contacts, fleet); daily confirmation; only business trips sent; retention of 5.4. For the local app the key piece is an interactive map of a trip, which makes the full edit of a trip possible (15.1); also the report and its mail (BR-32 to BR-34), the full run of the manual checks and the first iOS run (15) | Phase 1 |
| 3 | Rate configuration with Swedish defaults; approved trips become expense claims with the tax-free and taxable split; the Swedish logbook export with odometer fields; the calendar reminder with one-tap start (moved from phase 1) | — |
| 4 | Automatic start and stop (motion, Bluetooth, fleet dispatch) | The ruling recorded in DECISIONS.md (11.2) |
| 4b | The obop design (BR-23): `ui-native` tokens and components, Liquid Glass where available, the Live Activity in the same style | Phase 1 working |
| Release | Phases 1 to 4b complete, BR-22 done, the checks of 11.3 done. A prototype with phase 1 may go to testers earlier; the public release is the complete app | 11.2 recorded before phase 4 |
| Later | A payroll line instead of an expense claim; the German logbook; sole traders; on-device AI for unclear trips; more countries; an OBD option | — |

## 11. Decisions

### 11.1 Proposed, relayed, unconfirmed (2026-11-10 to 2026-11-12)

None of these rows is in DECISIONS.md, and the register treats a decision as made only when it is an owner ruling (OR-n). Each row stays PROPOSED until the owner confirms it and it is recorded there; this document then cites the OR number.

| Topic | Proposal |
|---|---|
| Automatic start and stop | Allowed, under BR-5, BR-6, BR-14, BR-15, BR-20 and BR-21; data is minimised before any AI, what is stored is stated, and a public page sets out the data terms. A legal check comes before the first release, not before development (2026-11-10) |
| Name | Rutsa, a working name; the module stays `mileage` (1.2) |
| Phone app | Rutsa, one obop phone app with the `mileage` module preinstalled; the back office in the browser for approvers and finance (1.1) |
| Local app | Rutsa also as a phone app that runs alone, with no sign-in and no server, built as the prototype of phase 1 (1.1, 14); whether it stays a product of its own or becomes the offline mode of the one host app (D93) is open |
| Platforms | iOS first, Android follows (BR-16) |
| Price | Free (OR-1, OR-2). The only planned paid service is SpaceCorps hosting (OR-22) |
| Rates | Configurable, with the official rate of each country as default (8) |
| Above the tax-free rate | Allowed, with a warning and a split claim (BR-10) |
| Privacy | Only business trips are sent; private trips stay on the phone (5.4) |
| Retention | Phone 7 days; server 90 days after approval by default, configurable; logbook per bookkeeping rules (5.4) |
| Money | Expense claim in `expenses` first; payroll line later (BR-8) |
| First country | Sweden for the logbook; Germany second (BR-11) |
| Sole traders | Later; companies first |
| Apple account and release | Development with the developer's own free Apple ID; signing, TestFlight and publishing from the owner's account at the end (5.5) |
| Order of work | A manual Start and Stop prototype with a minimal iOS look first; automatic start and stop, the Live Activity (BR-22) and the obop design (BR-23) after it; the public release only when phases 1 to 4b and the checks of 11.3 are done (10) |

### 11.2 To record in DECISIONS.md

The proposal on automatic start and stop (11.1) would change OR-34 c (auto-stop only after legal sign-off) and covers automatic start, which no ruling covers. Until the owner rules on it and it is recorded in DECISIONS.md as an OR-n, OR-34 c stands and phase 4 is not built. The other rows of 11.1 are recorded the same way when the owner confirms them.

### 11.3 To check before release (not owner questions)

- The rates of 8.1 against each authority's page.
- Whether a logbook behind an allowance is accounting information that must be kept seven years in Sweden (Skatteverket guidance VL00-5).
- IMY's current guidance on positioning employees: informing them in advance, offering manual recording as an alternative, the retention period.

## 12. Risks

| Risk | Mitigation |
|---|---|
| Store review of background location (Google Play declaration and video; Apple "Always" permission) | Disclosures in the app and on the website; tap-to-start path as fallback ([mobile.md](mobile.md) 4.2) |
| Employee positioning is sensitive (GDPR; IMY has ruled against detailed positioning without information or an alternative, Wihlborgs 2014, search; in Germany works councils, general knowledge) | BR-2, BR-5, BR-14, BR-15, BR-20, BR-21; legal check before release (11.3) |
| Detection misses or splits trips; Android vendors kill background apps | Manual fallback; "keep running" guide; field test on real phones |
| Battery drain | Motion sensors first, GPS only while driving |
| Wrong rates or log format | Rates are dated data per country, checked before release (11.3) |
| The phone's distance is manipulated | The server computes the distance from the points of business trips (BR-3) |

## 13. Sources

- Skatteverket, amounts 2026: https://www.skatteverket.se/privat/skatter/beloppochprocent/2026 (search)
- Skatteverket, travel and car allowances: https://www.skatteverket.se/foretag/arbetsgivare/lonochersattning/traktamenteochbilersattning (search)
- Skatteverket, logbook: https://www.skatteverket.se/privat/skatter/arbeteochinkomst/formaner/bilforman/korjournal (search)
- Skatteverket, guidance on accounting records (VL00-5): https://www4.skatteverket.se/download/18.22f626eb14fb326a4b6da0a/1698823437809/VL00-5-rakenarkiv.pdf (search)
- Bokföringslag (1999:1078): https://data.riksdagen.se/dokument/sfs-1999-1078.html (search)
- IMY decision Wihlborgs 2014: https://www.imy.se/globalassets/dokument/beslut/2014-02-11-wihlborgs-gps.pdf (search)
- Lawline, GPS in the car as monitoring: https://lawline.se/answers/far-arbetsgivare-anvanda-gpsen-i-bilen-som-overvakning (search)
- Germany, Kilometerpauschale 2026: https://www.lexware.de/wissen/mitarbeiter-gehalt/wissenswertes-zur-kilometerpauschale/ and https://www.taxmaro.com/post/kilometerpauschale-2026 (search)
- Finland: https://www.perk.com/uk/blog/mileage-allowance-finland/ (search)
- Norway: https://www.perk.com/uk/blog/mileage-allowance-norway/ (search)
- Denmark: https://www.bdo.dk/getattachment/6a75b0c0-0844-48f1-90d6-53a2ecd1393e/Tax-free-mileage-allowances_2026.pdf?lang=en-GB (search)
- Netherlands: https://www.rydoo.com/compliance/netherlands/netherlands-mileage/ (search)
- Driversnote pricing: https://driversnote.com/pricing (search)
- MileIQ pricing (third party): https://frontdeskreview.com/software/mileage-tracking/mileiq/ (search)
- Everlance and TripLog: https://www.g2.com/compare/everlance-vs-triplog (search)
- Pleo mileage: https://blog.pleo.io/sv/hantera-milersattning-med-pleo (search)
- Trackson and Fortnox: https://www.fortnox.se/integrationer/integration/trackson-ab/trackson-korjournal (search)
- Vimcar: https://www.leasingmarkt.de/magazin/technik/vimcar-fahrtenbuch (search)
- Odoo third-party GPS mileage: https://store.softhealer.com/blog/odoo-store-9/fleet-dashboard-v19-15277 (search)
- obop: [mobile.md](mobile.md), [mobile-host.md](mobile-host.md), [people.md](people.md) 4.5, `packages/fleet.toml`, `packages/expenses.toml`, `crates/modules/mileage`, `crates/obop/src/import_timeline`

## 14. Phase 1: the local prototype (built, PROPOSED)

Built on the branch `feat/rutsa-prototype` (November and December 2026) as `web/apps/rutsa`, the package `@obop/rutsa` (Apache-2.0). Everything in this section is how the prototype is made, not a ruling; the choices of 14.3 are PROPOSED.

### 14.1 What it does

| Part | What the driver sees | Covers |
|---|---|---|
| Recording | Start, Pause, Resume and Stop with one round button in a switcher at the bottom of every screen, as the record button of a camera; Restart starts the open trip again from now (the same trip, its positions cleared); Stop and Restart ask first. While a trip records: its time without the pauses, its km so far and a pulsing dot. On Android a notification says that a trip records; on iOS the system shows its location indicator | BR-2, BR-14, US-2 |
| Recovery | When the app opens or comes back to the front, a trip that records gets its location updates started again if the system ended them (the app's process ended, the phone restarted); a look at the notifications starts nothing. Warnings on the home screen when no position came in the first minute, when the last one is three minutes old, when the updates stopped, and why the km stay at 0 | BR-14 |
| Record (the home screen) | Today and This month in km; Recent trips: the trips of today and yesterday | — |
| History | The trips by day with the km of each day; a trip added by hand is marked | — |
| A trip's screen | The card of the trip (its name, state, time, km, when it started or ended), From and To, Date, Time, the positions stored and those the distance left out, the Note. Edit makes the name, From, To and Note editable in place, Done keeps them all at once, Cancel drops them; Delete trip (asked first) for a trip that ended | BR-28 in part |
| Manual add | A trip typed afterwards: its name, how long it took (hours, minutes, seconds), its km, From and To, its date and start (the pickers of the system), a Note. The checks of 14.3; the trip is marked as added by hand | BR-28 (without the purpose, which comes with the classification) |
| Without location | The trips, Manual add and the rest work. Start without location shows why, for each case (not asked yet or refused once, refused for good, approximate only, location off on the phone), with Open settings; back from the settings the trip starts by itself. A status banner at the top says what is off while the phone cannot record well | BR-36, US-18 |
| Before the first trip | An explanation of what is recorded, when, and that Rutsa keeps the route encrypted and sends it nowhere, before the system dialog; then a note on keeping the app running | BR-20 (in the app) |
| A database that cannot be opened | A screen that says why (no SQLCipher in the build, a key that does not fit, a file of a newer version, anything else), Try again, Stop recording, and Erase trips after two confirmations where erasing can help | — |
| Profile | A placeholder for phase 2 | — |

Texts in English only. The look is after iOS's own (grouped cards, a header that floats over the content and fades, a dark theme), which is how phase 1 reads BR-23's "minimal standard iOS look"; the obop design of BR-23 is phase 4b.

### 14.2 How it is made

| Part | How |
|---|---|
| Layers | `src/core/`: the rules, pure TypeScript, tested with `vp test` against SQLite of Node (`node:sqlite`). `src/native/`: the phone (expo-sqlite, the secure store, expo-location, the background task). `src/ui/`: `components/` (drawn from what they are given), `trip-form/` (the parts of a trip's form), `view/` (what the screens show, as pure functions with tests), `hooks/`, `record/` (the recording's state and actions apart from its buttons), `screens/`, `Routes.tsx`, `look.ts` (the colours and shared sizes). `src/i18n/`: the texts. `src/layers.test.ts` holds the rules: `core` reaches only `core` and `@obop/trip-core`, `native` never `ui`, `ui/view` neither the phone nor React, the components never the phone, and no colour outside `look.ts` and the theme |
| Storage | SQLite with SQLCipher. Tables `trip`, `segment` (a Pause ends one, Resume opens the next), `point` and `meta`, STRICT with CHECK rules; seven ordered migrations in one transaction each, the version in `PRAGMA user_version`, a file of a newer version refused. At most one open trip (a unique index); a trip's points and segments are deleted with it; an untitled trip has a number, "Untitled trip 12" |
| The key | 32 random bytes made at the first start, kept in the Android Keystore or the iOS Keychain, never next to the file; stored as pending until it has opened a file, so a start cut off between the two is met again. A file no key opens (it came back from a backup without its key) is replaced, and the driver is told; plain SQLite is refused. Android's backup of the app is off |
| Recording | `expo-location` updates (high accuracy, every 5 s and 5 m) deliver to a background task (`expo-task-manager`); on Android a foreground service of type location with its notification, on iOS the background mode `location` with "While Using" only, no "Always". The task stores the fixes of the open trip; a fix that is not plausible, older than the start of its segment, not later than the last one, or less than 2 s and 50 m after it is dropped (`core/thin.ts`). Each change is one transaction; the screens and the task share one connection and one queue |
| Distance | `analyseTrack` of `@obop/trip-core` over each segment, summed, so a pause adds no straight line; the count while a trip records and the km stored at Stop are the same computation |
| Recovery | `Recording.ensure`: when the app opens or comes back to the front, a recording trip gets its updates started again unless this process started them and the segment has had a position within a minute (a car that stands sends none, which is no reason); the driver's Restart recording forces it. A paused trip, or none, gets updates left running stopped |
| Work in the background | The lists of trips are read again only when a trip changes, not for each position stored; the clocks, the polls of the permissions and the count of the open trip rest while the app is in the background and read at once on the return; the location task records on without them |
| Release build | No `INTERNET` permission on Android (a manifest of the release build type removes it; the debug build keeps it for Metro). The permissions libraries add and the app never uses are removed. The system's own dialogs and pickers are dark |
| Tools | `vp run` scripts: `start`, `android:prebuild`, `android:build`, `android:build:release`, `ios:prebuild`, `ios:pods`, `ios:build:simulator`, `ios:run:device`; `emulator:ship` (check, test, build, install and open on the emulator), `emulator:drive` and `emulator:check` (a route fed to the emulator, the km on the screen compared with its length), `simulator:route` (the same route for the iOS Simulator) |

### 14.3 Choices made in phase 1 (PROPOSED)

| Topic | Choice |
|---|---|
| No sign-in, no server | The trips stay on the phone; the repository is one interface (`core/repository.ts`), so a server can be added behind it later |
| Ending a trip | Stop asks in a dialog and ends the trip; its details (name, From, To, Note) are typed afterwards on its screen. A window of details at Stop with a switch was built and taken out after it was tried |
| Restart | Starts the open trip again from now: the same trip with its number and details, its positions and segments cleared |
| Manual add | From and To required; km over 0 and at most 2,000; a duration up to 23:59:59; no start or end in the future; no overlap with another trip, the open one counted until now; an average speed over 150 km/h asks first and is not refused. Times typed in the phone's time zone, stored in UTC |
| Untitled trips | Numbered: the next number is one more than the highest held; a name gives the number up, clearing the name takes the next one |
| The key on iOS | The Keychain class is `AFTER_FIRST_UNLOCK`, not "this device only" as in `mileage-app`: the phone holds the only copy of the trips, so the key may move with the database into an encrypted backup of the iPhone or to a new iPhone. The texts therefore never say on iOS that the trips stay on the phone only; they say that Rutsa keeps them encrypted and sends them nowhere, and that a backup may hold them. On Android the key never leaves the phone and the app's backup is off, so a new Android phone starts with no trips until the export of phase 2 |
| Theme and language | Dark only (the choice of a light theme is in Profile, phase 2); English only, and `LANGUAGE = "en"` also sets the formats of numbers and dates whatever the phone's locale (Swedish and the phone's formats come in phase 2) |
| A gap in a recording | When the app's process ends during a trip and is opened hours later, the trip still records, its time runs on and its km join the last position before the gap to the first after it with a straight line, unmarked. Moved to phase 2 (15.1) |

### 14.4 What was run, and what was not

| Run | Not run |
|---|---|
| `vp check` and `vp test` (460 tests, 1 skipped), also in CI | iOS: no Simulator run, no device, no pods, no SQLCipher pod build. Untested there: the Keychain class and the backup, the order of the location checks when Location Services are off, background updates with "While Using", the inline date and time pickers, `Intl` of Hermes with time zones and the 24-hour clock. There is no `ios:gate`, no privacy manifest and no export-compliance answer yet |
| The release APK on the Android emulator (`emulator:ship`): recording, Pause, Resume, Restart, Stop, recovery after a force stop and after `adb reboot`, recording in the background and with the screen off, the screens and Manual add, by hand and with screenshots | A real phone, Android or iOS, and a real drive |
| `emulator:check`: a synthetic route fed to the emulator gives the km of its reference length | The full list of manual checks (15.2); most checks with TalkBack, the largest font size and "Remove animations" |
| The screen of a failed database, once, with a build flag that is removed since | A way to show that screen without a special build (15.1) |

### 14.5 Taken from `mileage-app`

The parts that both apps need were copied from `web/apps/mileage-app` and changed for a local app; `mileage-app` is not changed by phase 1. Each copy names its source in its first comment. Moving the shared parts into one package is possible later, but it changes `mileage-app`, and is its own piece of work.

| Rutsa | From `mileage-app` | How it differs |
|---|---|---|
| `core/sql.ts` | `core/sql.ts` | The same queue and transactions; comments only |
| `core/fix.ts`, `core/thin.ts` | `core/fix.ts`, the thinning of `core/store.ts` | `plausible` is in `fix.ts`; the choice of the fixes of a delivery is the pure `acceptFixes`, which also drops a fix older than the start of its segment (Pause and Resume) |
| `core/liveness.ts`, `core/signal.ts` | the same files | The health is measured from the start of the current segment (a Resume), with the positions of that segment only; the note about 0 km reads the counters summed over the segments |
| `core/open-db.ts`, `native/database.ts`, `native/store.ts` | `core/open-outbox.ts`, `native/database.ts`, `native/store.ts` | No session and no server; a stale file is replaced on both systems (iOS only there) |
| `core/progress.ts`, `core/progress-reader.ts` | the same files | The count over the segments; the reader for any count |
| `core/permission-flow.ts` | `ui/permission-step.ts` | In `core`; adds what US-18 asks: the step after a refusal of the system, the notifications of Android 13, a return from the settings that goes on by itself |
| `native/keychain.ts` | `native/keychain.ts` | One item, the key; the class `AFTER_FIRST_UNLOCK` (14.3); `delete` for Erase trips |
| `native/recorder.ts`, `native/task.ts`, `native/bus.ts` | the same files | The task's work is the pure `core/delivery.ts`, which stops the updates when no trip is open; no upload; `recordingLive` (started by this process); the bus says what changed |
| `native/permissions.ts` | `native/permissions.ts` | Adds whether the notifications of Android 13 are allowed (for the status banner) and the location settings of Android (Open settings when location is off on the phone) |
| `i18n/index.ts`, `ui/system/` | `i18n/index.ts`, `ui/foreground.ts`, `ui/announce.ts`, `ui/os-text.ts` | English only, no choice of language; `onReturn` and `onReturnFromAway` for the return from the settings |
| `scripts/gradle.mjs`, `scripts/check-sdk.mjs`, `scripts/ios/xcode.mjs`, `scripts/lib/is-main.mjs` | the same files | Identical |
| `scripts/emulator/route.mjs`, `scripts/simulator/route.mjs`, `scripts/emulator/drive.mjs` | the same files | The same route; `drive.mjs` without the airplane-mode schedule that tests the upload of `mileage-app` |
| `config/ios.ts`, `app.config.ts` | the same files | No sign-in scheme and no release gate yet (15.1); the release build without `INTERNET` (`config/release-manifest.ts`) |

Not taken: the sign-in (`@obop/client`, `auth.ts`), the upload (`sync.ts`, `engine.ts`, `api.ts`), the host (`host-config.ts`, `host-state.ts`), the trips of another person (`Foreign.tsx`) and the server schema of `mileage-app`. The dependencies are the exact versions of `mileage-app` (they passed the cooldown of the pin policy, D23), plus `@react-native-community/datetimepicker` 9.2.1 (the version of Expo SDK 58, MIT) for the pickers of Manual add.

## 15. Proposed for phase 2

### 15.1 Work

The key piece of phase 2 is an **interactive map**: the route of a trip drawn on a map, on its screen and in its edit. The trip's screen shows where it went, and the edit works on the map, so a trip can be edited in full: its parts seen where they were driven, a stretch recorded by mistake picked on the route and taken out, a gap or a forgotten part drawn or picked between two places, and the start and end places of a trip and of a trip added by hand chosen on the map instead of typed. The rows below that edit a trip are built on it.

| Topic | Proposal |
|---|---|
| The interactive map | The route of a recorded trip on its screen (its segments, the pauses between them, its start and end), and in its edit; places picked on the map for From and To, for a typed part and for Manual add. The same map is the map of the report (BR-32). It needs map tiles, and with them the network: the release build of phase 1 has none (14.2), and a tile request tells the tile server which area is looked at. Which map (the system's own map on iOS, a map library with its tile source on Android, or tiles kept on the phone), what may leave the phone for it, and the licence of the library and of the tiles (compatible with Apache-2.0) are decided with it; the local app's promise that it sends nothing is reworded to what the map needs, before the map ships |
| The edit of a trip | On the map. A trip that ended is made of parts in the order of their times: recorded parts (the segments between pauses) and typed parts (start, end, km, From, To; a table of their own, a migration). Its km and time are the sums of its parts, the gaps between parts count for neither; its kind follows its parts (recorded, manual or mixed), and the report says the km measured and the km typed. A typed part can be changed or deleted, a recorded part only deleted or shortened (a stretch recorded by mistake, picked on the route). The open trip cannot be edited. The checks of a part are those of Manual add. Joining two trips that follow each other belongs here too |
| A gap in a recording | Found when the recording was started again after its process ended (`ensure` answers `restarted`) and the first position after it is some hundred metres from the last before it (a car that stood sends no position on iOS, which is no gap). The trip is marked in the list and on its screen ("Recording stopped from 10:00 to 18:00, the km of this part are not measured"), the gap is shown on the map, and the screen offers to correct it in the edit of a trip. Whether the straight line across the gap counts (it is the least the car drove) is decided with it |
| Manual add with places | Places picked on the map instead of text. Typed km compared with the shortest route between the places needs a routing service and a geocoder (addresses for the places), so more leaves the phone than for the map: a privacy decision of its own. A company setting that forbids typed km, for the version for companies |
| Profile | The profile, the settings with the app lock of BR-35, the export of trips (also to move them to a new Android phone), the theme (the choice is stored in `meta` already) and the language (Swedish, the phone's formats) |
| Ending a trip | A category at Stop with the classification (BR-4, US-3, US-4); the end of a trip from its notification (BR-27); the automatic stop of phase 4. A state for a trip in a sent report, which could lock it against an edit |
| Numbers of untitled trips | A counter in `meta`, so the number of a deleted trip is not given again |
| The count of the open trip | Sums in SQL or a running total instead of reading all positions of the trip; the time of a trip without its pauses kept at Stop, so the widget does not read the positions of the last trip; `segment_started_at` computed only for the open trip |
| Old positions | Deleting positions after a time, decided with the map of the report (BR-32), which needs them; deleting several trips at once |
| The screen of a failed database | A way to show it on a phone without a special build (for example a hidden switch of a debug build) |
| iOS | The first run in the Simulator and on an iPhone, the checks of 14.4, `ios:gate`, the privacy manifest and the export-compliance answer |

### 15.2 Manual checks to run

Phase 1 ran the checks it needed by hand and with screenshots on the Android emulator; the full list moves to phase 2, run on the emulator, the iOS Simulator and a real phone:

- **Permissions and the status banner:** each case of location (not asked, refused once, refused for good, approximate only, Location Services off), the notifications of Android 13, Open settings to the right page, a closed banner that stays closed until the next start, location switched off in the quick settings (the banner within about 15 s), no banner on the screen of the permissions.
- **Recording:** Stop from a pause; Pause, a move, Resume (the km of the move not counted); no position in the first minute; the last position three minutes old; Restart recording with location off; Fix it and the return from the settings; Resume without location; the recording after a force stop and after a restart of the phone; a recording stopped for 15 s; Restart after a drive (the km from 0 again); Cancel in the dialogs of Stop and Restart.
- **History and Record:** no trips yet; a trip with From and To but no name; a trip over midnight under the day of its start; a day of another year; after midnight Today from 0 and yesterday's trips under Yesterday; a trip added by hand marked; the end of the list above the switcher.
- **A trip's screen and Edit:** clearing the name gives the next number; a long note grows and the screen scrolls; the back button of Android cancels; typing then leaving at once keeps the text; the open trip editable without Delete trip; a trip of yesterday ("Yesterday 23:40").
- **Manual add:** every check of 14.3 under its place; an end past midnight; the pickers closed with Cancel change nothing; Manual add without location; the decimal keyboard and a comma in the km.
- **The look:** the switcher on every screen, the record widget's buttons on each tab and in a row on the open trip's screen; the phone on its side; the fades without streaks or steps; a trip of 10 hours and more on the card; the largest font size.
- **Accessibility:** TalkBack and VoiceOver (the round button as Start, Stop or Resume; a day and Recent trips as headers; a row read once; "Recording started" and "Recording stopped"); "Remove animations" stops the pulsing dot.

On the Android emulator (from `web/apps/rutsa`; the emulator started with `emulator -avd <name> -timezone Europe/Stockholm`, or by `vp run emulator:ship`):

| What | Command |
|---|---|
| Check, test, build, install and open | `vp run emulator:ship`; `-- --fresh` after a change in a shared package only (Gradle keeps the last bundle otherwise), `-- --wipe` for a first start, `-- --no-build` to install again |
| Feed a drive (10 fixes, about 0.5 km, PowerShell) | `for ($i = 0; $i -lt 10; $i++) { $lat = 59.30 + $i * 0.0005; adb emu geo fix 18.0 ([string]$lat); Start-Sleep 5 }` |
| A route and its check | `vp run emulator:drive`, `vp run emulator:check` |
| End the app's process | `adb shell am force-stop org.obop.rutsa` |
| First start again (the trips and the settings erased) | `adb shell pm clear org.obop.rutsa` |
| Location off or on for the whole phone | `adb shell cmd location set-location-enabled false` (or `true`) |
| Take the notifications away | `adb shell pm revoke org.obop.rutsa android.permission.POST_NOTIFICATIONS` |
| Back, Home, the app switcher | `adb shell input keyevent 4`, `3`, `187` |
| A screenshot | `adb shell screencap -p /sdcard/shot.png`, then `adb pull /sdcard/shot.png` |

`pm revoke` of the location keeps Expo's own note that it asked already, so the app reads it as refused for good; `pm clear` resets both.

### 15.3 The steps of phase 1

Comments in the code of `web/apps/rutsa` and the commits of phase 1 name the steps it was built in:

| Step | What it built |
|---|---|
| A1 to A4 | The app package on Expo SDK 58, its configuration and placeholder identity (`org.obop.rutsa`), the build scripts, CI |
| B1 to B8 | The logic without a phone: types, the SQL layer, the schema, fixes and their thinning, the repository and its SQLite store, totals and formats, the English texts |
| C1 | The encrypted database on the phone (the key, the file, the cases where they do not fit) |
| C2 | The location permissions and the readiness of the phone to record |
| C3 | The background location task |
| C4 | Start, Pause, Resume and Stop, the order of their steps and their rollbacks |
| C5 | The recovery of a recording after the app's process ended (`Recording.ensure`) |
| D1 | Navigation, the data hooks, the screen of a failed database |
| D2 | The screen of the permissions (US-18) |
| D3 | The home screen (Record) and the status banner |
| D4 | The recording on the home screen, since in the switcher of every screen |
| D4b | A window of details at Stop, taken out after it was tried (14.3) |
| D5 | The list of trips (History) |
| D6 | The screen of a trip, its details changed in place |
| D7 | Manual add |
| E1, E2 | The route scripts and the check of a recorded trip on the emulator |
| F0a to F0d | The pass over the architecture: the layers of `ui/`, `look.ts`, the large files cut, the work in the background |
