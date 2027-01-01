---
title: "Self-hosted web shop in obop: what the eCommerce package does and does not do"
description: "Run a self-hosted web shop with obop: listings, stock, discount codes, taxes, bank transfer or Stripe Checkout, refunds, and the parts that are not tried yet."
date: "2026-12-22"
author: "obop"
---

A self-hosted web shop in obop is the public side of an ordinary instance: the same data that your staff edit in the back office is what visitors browse and order from. This post explains how to set it up, how the server prices an order, how payment and refunds work, and which parts have only been tried against stand-ins. It is drawn from the [web shop documentation](/docs/web-shop/), the storefront design document and the `ecommerce` package.

## What is in the shop?

Two packages make it. `website` holds pages, blog posts, menu items and contact form submissions. `ecommerce` holds categories, listings, extra listing pictures, translations, shipping methods, discount codes, tax rates, orders, order lines and payments. The package is marked beta, at version 0.6.2, under AGPL-3.0-only. It depends on the base and Products packages, so a listing points at a product you already have. A new listing takes its title, price and SKU from that product. The package file is [ecommerce.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/ecommerce.toml), and there is an [eCommerce app page](/apps/ecommerce/) with the summary. Products and contacts are covered in [the base post](/blog/contacts-and-products-base/).

The pages are server-rendered HTML in seven languages, with no login and no client framework. Visitors get a product grid at `/shop`, product pages, a cart, a confirmation page, a contact form, a sitemap and a feed.

<figure>
<img src="/blog/web-shop-and-ecommerce-package/apps-ecommerce-page.png" alt="Real screenshot of the eCommerce app page on a local build of the obop site, showing maturity Beta and version 0.6.2." width="1376" height="880" style="max-width:100%;height:auto">
<figcaption>Screenshot of the eCommerce app page, from a local build of this site. It is not a picture of a running shop.</figcaption>
</figure>

## How do you turn the shop on?

Start the server with the public site enabled. The back office then moves to `/admin/`. The design document gives this sequence for a demo shop with invented tea and ceramics:

```bash
obop modules install-from website --db sqlite://shop.db
obop modules install-from ecommerce --db sqlite://shop.db
obop site seed --db sqlite://shop.db
echo "a long password" | obop admin create owner --all-groups --db sqlite://shop.db
obop serve --public-site --static web/apps/backoffice/dist --db sqlite://shop.db --addr 127.0.0.1:8080
```

The back office must first be built with `OBOP_ADMIN_BASE=/admin/`. In production set `OBOP_PUBLIC_URL` so that canonical links and the sitemap use your real address. Settings such as the shop name, accent colour and currency are changed with `obop site set KEY VALUE`. The whole list is in [STOREFRONT.md](https://github.com/SpaceCorps/obop/blob/main/docs/STOREFRONT.md). For running the server itself, see [self-hosting with Docker and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/).

<figure>
<img src="/blog/web-shop-and-ecommerce-package/docs-web-shop-page.png" alt="Real screenshot of the Run a web shop documentation page from a local build of the obop site." width="1376" height="880" style="max-width:100%;height:auto">
<figcaption>Screenshot of the web shop documentation page, from a local build of this site.</figcaption>
</figure>

## How are prices, stock and taxes decided?

The server computes every total, in whole minor currency units such as cents. Nothing the browser sends can change a price, a discount, a tax or an order state. The visitor supplies a few declared fields, and everything else comes from published records.

Stock has three policies per listing. `block_when_out` refuses an order when the units are gone, and the units are taken in the same atomic step that creates the order, so two buyers cannot both get the last one. `allow_backorder` takes units and lets the count go below zero. `always_available` does not track stock. Cancelled, failed and expired orders put the units back once.

Discount codes are a percentage or a fixed amount, with an optional minimum order, a maximum number of uses, a per-customer limit and a start and end date. A wrong code gets one generic message whatever the reason, and repeated guesses are slowed down. Tax rates are set by country and category, and you choose whether listed prices include the tax. There is no VAT engine: VAT numbers, reverse charge and the One-Stop-Shop are out of scope, and you enter the rates yourself. Currency codes follow [ISO 4217](https://en.wikipedia.org/wiki/ISO_4217).

<figure>
<img src="/blog/web-shop-and-ecommerce-package/diagram-checkout-on-the-server.png" alt="Diagram, not a screenshot: the browser sends listing and address, the server computes totals, one atomic batch creates the order and takes stock, then payment follows." width="1200" height="630" style="max-width:100%;height:auto">
<figcaption>A diagram drawn for this post from the storefront design document.</figcaption>
</figure>

## How do you get paid and refund?

You choose the methods with the `payment_methods` setting.

- `manual` shows your bank details and holds the stock for `payment_hold_days`, seven by default. You mark the order paid when the money arrives.
- `stripe` sends the buyer to [Stripe Checkout](https://docs.stripe.com/payments/checkout). It needs a connection with a restricted API key and a webhook signing secret, plus a [Stripe webhook](https://docs.stripe.com/webhooks) pointing at `/hooks/pay/stripe`. The return page ignores what the browser sends and asks Stripe.
- `fake` is a demo provider, available only when the operator sets `OBOP_DEMO_PAYMENTS=1`.

Stripe has been tried only against a local stand-in, not against Stripe itself. Treat card payment as untested until you have run it in your own test account.

The order moves from pending to paid, shipped and delivered, or ends as cancelled or refunded. A refund needs the `ecommerce.manager` group. For a card payment the money goes back through Stripe first, using an [idempotency key](https://docs.stripe.com/api/idempotent_requests), and if Stripe refuses, the order is not refunded. For a bank transfer obop only records the refund and you send the money yourself. An AI agent can only propose a refund, and a person approves it, as described in [how agents propose and people approve](/blog/how-obop-agents-propose-and-people-approve/). A delivered, cancelled or refunded order cannot be edited, apart from its contact link and tracking number.

One gap to know about: an agent that holds `ecommerce.manager` can set a listing's published flag directly, because that boolean has no approval step. Give agents the narrowest scope you can; see [agent tokens and scopes](/blog/obop-agent-tokens-scopes-and-revocation/).

## What about pictures, search and safety?

Uploaded pictures can be PNG, JPEG, GIF or WebP, up to 5 MiB by default. Each one is re-encoded, which removes location data and camera details, and SVG is refused because it can carry scripts. Add alt text to every picture; the [WCAG](https://www.w3.org/TR/WCAG22/) guidance explains why. By default files live beside your SQLite file or in the database on PostgreSQL. An S3 bucket works as an alternative and was tried against a test S3 server; the Google Drive option was tried only against a stand-in.

For search engines, each page has a title, description, canonical link and structured data, including [Product](https://schema.org/Product) with price and availability. Google's [product structured data guide](https://developers.google.com/search/docs/appearance/structured-data/product) explains what that markup can do. The shop also writes a [sitemap](https://www.sitemaps.org/protocol.html) and an [llms.txt](https://llmstxt.org/) file, and every page is available as Markdown.

The visitor door only reaches what a package declares public. Unpublished and missing records answer the same way. Checkout needs a [CSRF](https://owasp.org/www-community/attacks/csrf) token, is rate limited and has a honeypot field, and pages carry a strict [content security policy](https://developer.mozilla.org/en-US/docs/Web/HTTP/Guides/CSP). The threat table in the design document names a test for most rows. The crate is [obop-site](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-site), with payments in [obop-payments](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-payments).

## What does it not do yet?

- There are no email receipts. The confirmation page and a printable receipt are the receipt.
- Stripe has not been tried against the real service.
- Reads scan the records of a model, which is fine for hundreds of listings and not for hundreds of thousands. Put a CDN in front.
- Free delivery is judged on the lines before the discount.
- Behind NAT, many visitors share one address and so share rate limits.
- Feeds and `llms.txt` are in the default language.

A public picture that a CDN or browser has cached stays there after you unpublish the record, until it is purged.

## Where can I see how hosted checkout works?

[Stripe Hosted-Page Checkout Tutorial: Redirect Flow + Secure Webhooks](https://www.youtube.com/watch?v=BJH7aaLPEyM), by scriptpapi on YouTube, shows the redirect and webhook pattern. It is a general Stripe tutorial, not an obop video, and its code is not obop's code.

## What to read next

- [Sales: from quotation to order](/blog/sales-quotations-to-orders/), the staff-side order flow.
- [Connectors and webhooks](/blog/connectors-webhooks-and-gdpr-data-flows/), how keys and outside services are handled.
- [Backups, restore and migrations](/blog/backups-restore-and-migrations/), before real orders arrive.
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
- The [roadmap](/roadmap/).
