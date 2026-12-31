---
title: "What AGPLv3 means for obop users and hosts"
description: "How to use, modify and host obop, when to share source, and what stays free."
screenshot: "/blog/self-hosting-obop-docker-postgresql/back-office-home-local-build.png"
date: "2026-12-28"
author: "obop"
---

obop is free to use and self-host. The current version uses the [GNU Affero General Public License, version 3 only](https://github.com/SpaceCorps/obop/blob/main/LICENSE). On 28 December 2026 the owner changed the licence for new work. Earlier [Apache 2.0 grants](https://github.com/SpaceCorps/obop/blob/061df2d8bd17b37bc5e610a1fbe3631fa1d3d0de/LICENSE-APACHE) remain in effect. The original address of this article still works.

## Can I run obop for my business?

Yes. You can run it on your own hardware, adapt it to your business or charge for hosting. You can also sell copies under the licence. You do not need to send your customer records, passwords or operating data to SpaceCorps.

## When do I share source?

If you give customers a binary, follow section 6 of the licence. One option for a download is to offer the corresponding source alongside it at no extra charge. Include the scripts and other material needed to build that version.

If you modify obop and people use it across a network, section 13 requires you to prominently offer those users the corresponding source for your running version at no charge. For example, a host can add a visible download link pinned to the deployed revision and include its own changes. A link to an unmodified upstream branch will not cover a customised build.

## What about extensions?

An extension's licence and its relationship to the rest of the program matter. Review linked modules before shipping a combined build. The [customer build guide](https://github.com/SpaceCorps/obop/blob/main/docs/CUSTOMER-BUILDS.md) describes the checks that obop performs.

## Is there a paid edition?

No. The same software is available to everyone, including the CLI, API and apps. [Hosting plans](/blog/obop-pricing-and-hosting/) concern the service of running obop. They do not unlock software features.

## How can I check the terms?

Read the [source](https://github.com/SpaceCorps/obop), the [notices](https://github.com/SpaceCorps/obop/blob/main/NOTICE) and the [owner decision](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md). Contributors keep their copyright and sign off contributions under the DCO.
