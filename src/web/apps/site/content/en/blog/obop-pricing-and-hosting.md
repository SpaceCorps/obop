---
title: "obop pricing and hosting: free software, a free trial and planned servers"
description: "What obop costs today: free self-hosting under AGPL-3.0-only, a 14-day trial on obop.dev with no card, and planned dedicated servers that are not offered or charged."
date: "2026-12-23"
author: "obop"
---

obop pricing is short: the software is free, you can self-host it, and nothing is charged today. This post separates the three things that are easy to mix up, self-hosting, the free trial on obop.dev and the planned paid hosting, and says which of them exists now.

## What does obop cost?

obop is licensed under [AGPL-3.0-only](https://www.gnu.org/licenses/agpl-3.0.html), the whole project, with no paid edition, no held-back feature and no per-user fee. The [licence file](https://github.com/SpaceCorps/obop/blob/main/LICENSE) is in the repository, and the owner's rulings are in the [decision register](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md). One paid service is planned, a hosting service run by SpaceCorps. We wrote about the licence side in [AGPL-3.0-only and no paid tier](/blog/obop-apache-2-licence-and-no-paid-tier/).

Free software is not a free business. If you self-host, you still pay for your server, your backups, your domain and your time. obop adds no licence bill on top.

<figure>
<img src="/blog/obop-pricing-and-hosting/diagram-three-ways.png" alt="Diagram, not a screenshot: three ways to run obop, self-hosting for free, a 14-day free trial on obop.dev, and dedicated servers that are planned and not offered." width="1200" height="420" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from the repository's documents.</figcaption>
</figure>

## How do you self-host obop for free?

The repository has a [Compose file](https://github.com/SpaceCorps/obop/blob/main/docker-compose.yml) that starts PostgreSQL and obop together on localhost. From the [getting started guide](/docs/getting-started/):

```bash
git clone https://github.com/SpaceCorps/obop.git
cd obop
docker compose up --build
```

The first build compiles the Rust workspace and takes a while. The Compose file starts with demo data and no users, so you create the first administrator with `docker compose exec obop obop admin create alice --all-groups`. Before you use it for real work, read [self-hosting and operations](/docs/reference/self-hosting/), [deployment notes](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md) and our post on [backups, restore drills and migration gates](/blog/backups-restore-and-migrations/). obop is early software, and our [status report](/blog/what-obop-is-and-is-not-yet/) says plainly what is partly built.

The database can be [PostgreSQL](https://www.postgresql.org/) for real use or [SQLite](https://www.sqlite.org/) for trying it out. The Compose route needs [Docker](https://docs.docker.com/compose/).

## What is the free trial on obop.dev?

Since a ruling dated 22 December 2026, obop.dev has a free trial. You create an account, need no payment card, and start one instance on a SpaceCorps server. On the day of writing, the public plan list of obop.dev reported a trial of 14 days that was open. The rules, from the [deployment notes](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md):

- one live trial per account;
- no AI key, so the built-in assistant says it is not set up;
- no plan change, billing portal or subscription;
- the instance and its database are deleted when the trial ends, and nothing is exported first;
- the number of trials running at once is limited, so it can be full.

The trial is for trying obop, not for running a business. Do not put real personal or production data in it. Copy out anything you want to keep before the end date, which the sign-up app shows. The repository also says that the conditions set earlier for a free sandbox are not all met yet, so treat it as what it is, an early trial.

## Which hosting prices are planned?

SpaceCorps plans to run a dedicated server per business on [Sliplane](https://sliplane.io/), with obop and PostgreSQL on it. The price rule is the provider's list price of the same size times three, rounded up to a price ending in 9. The prices are in euro per month, excluding VAT:

| Server           | Planned price | Storage included |
| ---------------- | ------------- | ---------------- |
| 1 vCPU, 1 GB RAM | 29            | 20 GB            |
| 2 vCPU, 2 GB RAM | 59            | 20 GB            |
| 3 vCPU, 4 GB RAM | 89            | 20 GB            |
| 4 vCPU, 8 GB RAM | 139           | 20 GB            |
| 8 vCPU, 16 GB    | 269           | 20 GB            |
| 16 vCPU, 32 GB   | 679           | 20 GB            |

Extra NVMe storage is planned at 15 euro per 50 GB and month. The numbers come from one file, [hosting.ts](https://github.com/SpaceCorps/obop/blob/main/src/web/apps/site/data/hosting.ts), which also stops the site build if a price drops below three times the provider's. Adding people to such a server would cost nothing extra, because the price follows the server, not the users.

<figure>
<img src="/blog/obop-pricing-and-hosting/pricing-page-planned-servers.png" alt="Real screenshot of the obop pricing page on a local build: a free self-hosted card and three planned dedicated server cards, marked not yet offered or charged." width="1376" height="880" style="max-width:100%;height:auto">
<figcaption>Screenshot of the pricing page from a local build of this site.</figcaption>
</figure>

None of this can be bought. There is no billing, no terms of sale and no data processing agreement for hosted customers, and no date is promised. The [pricing page](/pricing/) says the same.

## Why are there also plans with an AI allowance on the page?

The pricing page also shows three proposed plans, Solo, Team and Business, with a monthly AI allowance. They are a separate proposal that the owner has not ratified, so they are not decided, offered or charged. We covered them in [hosted obop with an AI allowance](/blog/hosted-obop-with-an-ai-allowance-planned/), and do not repeat the detail here.

<figure>
<img src="/blog/obop-pricing-and-hosting/pricing-page-larger-servers.png" alt="Real screenshot of the pricing page on a local build showing the larger planned servers and the heading for proposed hosted plans, not decided and not offered." width="1376" height="880" style="max-width:100%;height:auto">
<figcaption>Screenshot of the lower part of the same page.</figcaption>
</figure>

## What does self-hosting ask of you?

Free of charge does not mean free of work. You choose and patch the server, put a proxy with TLS in front of obop, and keep the secret key and the database safe. You run backups, copy them to a second place and rehearse a restore, because an untested backup is only a hope. You read the release notes before an upgrade, and you decide who gets which permission group. If you use the built-in assistant on your own instance, you also bring your own model endpoint and key, and pay that provider directly; `OBOP_AI=off` turns the assistant off.

Administrator accounts deserve extra care. obop has [two-factor sign-in and passkeys](/blog/two-factor-sign-in-and-passkeys/), and agents should get their own narrow tokens, not a person's password. None of these steps costs a licence fee, but each takes an hour someone has to find. If nobody in your business can do them, self-hosting is probably not the right choice yet, and a local IT partner may be able to help.

## What can change before anything is sold?

Before a first sale, the register lists work that is still open: a processing agreement and sub-processor disclosure, terms of use and a privacy notice, VAT and invoicing for a hosting service, a payment provider, an approach to abuse and sanctions, and the on-call burden of running other people's servers. As a data processor, a host has duties under [Article 28 of the GDPR](https://gdpr-info.eu/art-28-gdpr/), and switching rules under the [EU Data Act](https://eur-lex.europa.eu/eli/reg/2023/2854/oj) are named too. So prices and terms could still change.

The exit is the same in every case. The software is the same, so you can leave a hosted server and run it yourself, and `obop backup` and `obop restore` are built in. The [FAQ](/docs/reference/faq/) answers more of these questions.

## Which option should you pick today?

To look around for a few days, use the trial. To run your own data, self-host and keep backups off the server. To have someone else run it for you, there is nothing to buy from SpaceCorps yet, although the licence lets anyone else host obop.

If self-hosting with containers is new to you, [Docker Compose Tutorial for Beginners: Run Your First Self-Hosted App](https://www.youtube.com/watch?v=-1cRd-QvVEk), by Plain Tutorial on YouTube, explains the tool that obop's local setup uses. It is not an obop video.

## What to read next

- [Self-hosting obop with Docker and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/).
- [obop and Odoo: a clean-room re-implementation](/blog/obop-and-odoo-clean-room-reimplementation/).
- The [instances concept](/docs/concepts/instances/) for what an instance is.
- The [roadmap](/roadmap/) and the [repository](https://github.com/SpaceCorps/obop).
