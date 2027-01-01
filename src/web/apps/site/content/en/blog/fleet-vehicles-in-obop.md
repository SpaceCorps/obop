---
title: "Fleet management in obop: vehicles, drivers and service records"
description: "Fleet management in obop: vehicles, drivers, service records, odometer and cost totals, what needs approval, and what the package never checks for you."
date: "2026-12-29"
author: "obop"
---

Small fleet management usually starts as a spreadsheet of number plates and a calendar reminder. This post shows what the obop Fleet package records about vehicles, drivers and service jobs, how a vehicle moves between states and where the limits are. The most important limit comes first: it records a driver's status and licence expiry, but nothing checks them when you assign a vehicle.

## What does the Fleet package record?

The package is [fleet.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/fleet.toml), version 0.4.1, marked beta. It has three models: vehicles, drivers and vehicle services. Because it is a package, the whole definition of fields, groups and actions is in that one file, and you can read it before you install it. The [app page](/apps/fleet/) gives the short version.

```bash
obop modules install-from fleet
```

A vehicle has a plate, make and model, VIN, fuel type, odometer reading, date acquired and a current driver. The [VIN](https://en.wikipedia.org/wiki/Vehicle_identification_number) is a plain text field: the package does not decode it or check its format. A driver has a name, work phone, licence number and licence expiry date. A service job has a kind (maintenance, repair, inspection, tyres or other), a date, an odometer reading, a cost, a workshop name and notes.

[Fleet management](https://en.wikipedia.org/wiki/Fleet_management) in the wider sense also covers fuel, telematics and running costs. This package does none of those. The video [What Is Fleet Management?](https://www.youtube.com/watch?v=MSgag5jbiuw) by Samsara on YouTube is a useful introduction to the wider idea. It comes from a company that sells fleet products and is not about obop.

The list and board views use the same fields. The board groups vehicles by state or fuel, and there is a calendar for service dates and a report of service cost by vehicle and kind of job. Vehicles can be filtered to those available or in maintenance. Reading needs `fleet.user`. Changing vehicles and drivers needs `fleet.manager`, while anyone with `fleet.user` can add and edit service jobs. That split lets the person who drove to the workshop record the visit without being able to change who drives what.

## How does a vehicle move between states?

A vehicle is available, in service, in maintenance or retired. Every new vehicle starts as available, and the state changes only through actions. Dispatch puts an available vehicle in service, and return to pool brings it back. Send to workshop and back in service do the same for maintenance.

<figure>
<img src="/blog/fleet-vehicles-in-obop/vehicles.png" alt="Real screenshot of the vehicle board on a local build with sample data: one vehicle available, one in service, none in maintenance and one retired." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the vehicle board with invented vehicles.</figcaption>
</figure>

Retire is different. It works only from available, needs the `fleet.approver` group and has no way back. In the back office it asks you to confirm. When an agent token calls it, the server answers with a plan and changes nothing until a person approves it, as the [approval loop](/docs/agents/approvals/) describes. I checked that on a local build with an agent token.

The other actions do not need approval. That includes dispatch, so an agent holding the right group can put a vehicle in service on its own.

## What does the package not check about drivers?

A driver is active or suspended. Suspend and reactivate change that status, and nothing else reads it. On the test build, I suspended a driver and then dispatched the vehicle assigned to that driver. The server accepted it.

The licence expiry date is the same. The driver list has a filter for active drivers whose licence expires within 30 days, and the date is marked when it is near or past. That is a warning on screen, not a lock. If an expired licence must stop a trip, a person has to look before pressing dispatch.

<figure>
<img src="/blog/fleet-vehicles-in-obop/drivers.png" alt="Real screenshot of the driver list on a local build with sample data: two invented drivers with phone, licence number and an active or suspended state." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the driver list. One driver is suspended and can still be assigned.</figcaption>
</figure>

Licence number and expiry are classed as confidential HR data and are limited to `fleet.manager`. Names and phone numbers are [personal data](https://gdpr-info.eu/art-4-gdpr/) too. When an agent read the driver list in my test, it got [masking tokens](/docs/agents/masking/) in place of the name and phone, and the two licence fields were withheld. The [data classes page](/docs/concepts/data-classes-and-masking/) explains how that is decided.

## How do service records and odometer readings work?

A service job is planned, done or cancelled. It starts as planned, and you complete or cancel it. The list opens without cancelled jobs, so its total leaves out work that did not happen.

<figure>
<img src="/blog/fleet-vehicles-in-obop/services.png" alt="Real screenshot of the service list on a local build with sample data: three jobs with vehicle, kind, date, cost and state, and a cost total." width="1920" height="1140" style="max-width:100%;height:auto">
<figcaption>Screenshot of the service list with a cost total of the jobs shown.</figcaption>
</figure>

The total includes planned jobs that have a cost. In the screenshot, one repair is still planned and its amount is counted. Filter on done if you want only finished work. The cost is what you type from the workshop invoice; nothing is posted to the books.

The vehicle also shows a last known [odometer](https://en.wikipedia.org/wiki/Odometer) reading. It is the higher of the number entered on the vehicle and the readings on its finished services. In my test a vehicle entered at 48,000 km had a completed service at 49,200 km, and the vehicle showed 49,200. A planned job does not count.

## How do you use it from the API or an agent?

Every action is also a command. Over the [REST API](/docs/reference/rest-api/), dispatching a vehicle looks like this:

```bash
curl -s -X POST http://127.0.0.1:8080/api/fleet_vehicle/dispatch \
  -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -d '{"id":"<vehicle id>"}'
```

The same command is available over [MCP](/docs/agents/mcp/) and the CLI. An assistant could list the services planned for next month or record a finished tyre change. Give it only the groups it needs, and note that the licence data stays out of reach unless a person looks. The [agent safety page](/docs/agents/safety/) and [permission groups](/docs/concepts/permission-groups/) are the places to start.

## What does a typical week look like?

On Monday, the person who looks after the vehicles opens the board and sees which are free, which are out and which are at the workshop. They open the planned services and check the dates against the week ahead. They open the driver list with the expiring licence filter and, where a date is close, ask the driver for the new one and type it in.

When a vehicle goes to the workshop, they use send to workshop, so nobody dispatches it from the board. When it comes back, they use back in service, complete the service job and enter the odometer reading and the invoiced cost. If the job was cancelled, they cancel it, so it drops out of the default list and its total. None of these steps happens on its own.

## What is missing?

- No running costs, fuel use or mileage allowance.
- No reminder that a service or inspection is due.
- No check of driver status or licence before a vehicle is assigned or dispatched.
- No booking calendar that stops two people taking the same vehicle.
- No link from a service cost to accounting.

The [services specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/services.md) describes more for fleet work later, and the [product document](https://github.com/SpaceCorps/obop/blob/main/docs/PRODUCT.md) puts fleet in a late wave. Those are plans, not features. For trip tracking, obop has a separate [mileage app](/blog/obop-mileage-app-gps-trip-tracking/), and this package does not read its trips. For laptops and tools, use the [equipment register](/blog/obop-equipment-register/).

Before relying on the package, try the limit for yourself: suspend a driver on a test instance and dispatch their vehicle. Decide who owns the weekly check of licences and planned jobs, and keep only the driver details you need, which is what [data minimisation](https://gdpr-info.eu/art-5-gdpr/) asks.

## What to read next

- [Field service jobs](/blog/field-service-jobs-in-obop/).
- [The equipment register](/blog/obop-equipment-register/).
- [Modules and the free marketplace](/blog/modules-and-marketplace/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
