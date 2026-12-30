---
title: "Website builder in obop: pages, blog, menu and approval to publish"
description: "The obop Website package: Markdown pages and posts, menus, a contact form, sitemap and feed, approval to publish, and what agents can still edit."
date: "2026-12-30"
author: "obop"
---

A website builder inside your business software means the pages, the blog and the contact form live beside your contacts and orders. The obop Website package stores that content as records and serves it as a public site when you switch the site on. This post covers what you can publish, who must approve it, and one limit you should know before you give an assistant access.

## What does the Website package hold?

The package is [website.toml](https://github.com/SpaceCorps/obop/blob/main/src/packages/website.toml), version 0.6.0, marked beta. It holds pages, menu entries, blog posts, translations of pages and posts, and the messages visitors send through forms. The [app page](/apps/website/) gives the short version.

```bash
obop modules install-from website
```

A page has a title, a slug, a body in Markdown, an optional cover picture with alt text, and a title and description for search results. A blog post adds a summary, tags, an author name and a public byline. The author name is for your own records and is never shown on the site. Only the byline is. The body accepts a safe subset of [Markdown](https://commonmark.org/): headings, lists, links, emphasis, code, quotes and tables.

This is not a drag-and-drop block editor. The [retail and marketing specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/retail-commerce-marketing.md) designs a block builder with themes for a later wave. That is a plan, not something you can use today.

## How do you put the site online?

The public site is off until you start the server with it:

```bash
obop serve --public-site --static web/apps/backoffice/dist
```

The environment variable `OBOP_PUBLIC_SITE=1` does the same. With the site on, visitors see it at the root address and the back office moves to `/admin/`, so build the back office for that path. If it runs behind a proxy, set the proxy option so that rate limits see real visitor addresses. The [deployment notes](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md) explain both.

<figure>
<img src="/blog/obop-website-package/public-home.png" alt="Real screenshot of the public home page served by a local obop instance with invented sample content and a four-item menu." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of a local site. The page with the slug home is the front page.</figcaption>
</figure>

You set the site name, tagline, accent colour, footer text and the shop checkout's links to your terms and privacy pages with `obop site set KEY VALUE`, or in the Site settings screen. Menu entries can sit in the top menu or in the footer, and can be nested.

## What does a first setup look like?

Start small. Create one page with the slug `home`, one about page and one page for your privacy text. Write the body, add a search description, and leave each page as a draft while you read it through. Then publish them one by one. Add menu entries for the pages you want visitors to find, and put legal pages in the footer. Set the site name before you share the address, because an instance that has none shows a default name. Send yourself one test message through the contact form, find it under Form submissions, and mark it handled. That takes you through every part of the package once, with content you can throw away.

## Who can publish, and what needs approval?

Pages and posts move through draft, published and archived. Publishing needs the website manager group, and an assistant that tries it gets a plan instead of a result. Nothing changes until a person approves. Publishing a page with no date sets today. A draft address answers as not found.

<figure>
<img src="/blog/obop-website-package/pages.png" alt="Real screenshot of the page list on a local build with sample data: two published pages and one draft." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of the page list. The draft is not on the public site.</figcaption>
</figure>

Unpublishing returns a page to draft, and archiving retires it for good. An archived address says that the page is gone, and the record can no longer be changed. Neither step asks for approval. The general rules are in [the approval loop](/docs/agents/approvals/).

## Can an assistant change a live page?

Yes, and this matters. The approval sits on the publish action, not on edits. In a local test, an [agent token](/docs/agents/tokens/) with the Website groups updated the body of a published page without any approval, and the change was accepted at once. The same token unpublished the page. Only publishing a draft was held for a person.

So do not treat the approval as a lock on your public text. The package gives write access on pages and posts to the website user group. If an assistant should only draft, think carefully before you give it that group at all. Reading and suggesting text in chat, then pasting it yourself, is the safe option. Check the [safety notes](/docs/agents/safety/) and review who holds which token.

## How does the contact form work?

When the site is on, there is a contact page with a form. It asks for name, email, an optional phone, a message and a consent box. A hidden field catches simple bots, requests are checked against a forged-form token, and each source is rate limited. The package limits submissions to ten per hour for each source, with a higher cap across all sources.

<figure>
<img src="/blog/obop-website-package/submissions.png" alt="Real screenshot of the form submissions list on a local build: one new message from an invented visitor." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot after sending one test message on a local site.</figcaption>
</figure>

Each message arrives as a new record. You mark it handled or spam. Sender details and the message are personal data, so an assistant reads them as stand-in tokens. See [data classes and masking](/docs/concepts/data-classes-and-masking/). Do not expect an email alert from the form. Check the list.

Consent is recorded as a yes on the message. It is not a mailing-list subscription. If you want to email people later, that is a separate decision, covered in the [email marketing post](/blog/email-marketing-in-obop/).

## What do search engines and visitors get?

The site serves a [sitemap](https://www.sitemaps.org/protocol.html) at `/sitemap.xml`, an [Atom feed](https://www.rfc-editor.org/rfc/rfc4287) of blog posts at `/feed.xml`, a `robots.txt` that keeps the back office and API out, and an [llms.txt](https://llmstxt.org/) file. Pages are also offered as Markdown. You can read how each is built in [seo.rs](https://github.com/SpaceCorps/obop/blob/main/src/crates/kernel/obop-site/src/seo.rs).

After you go live, submit the sitemap to your search engine. Google describes the format in its [sitemap guide](https://developers.google.com/search/docs/crawling-indexing/sitemaps/overview), and the video [How to Submit Sitemap in Google Search Console](https://www.youtube.com/watch?v=El_5C6AQni8) by RankYa on YouTube shows the steps in Google's tool. It is a general tutorial, not about obop. A sitemap helps discovery and promises no ranking.

Translations of pages and posts can be added for German, French, Polish, Finnish, Swedish and Spanish beside English. Visitors who read that language see the translation, as long as its page is published. You write the translations yourself.

## What is missing?

- No block editor and no visual theme builder.
- No approval on edits to already published content.
- One built-in contact form. There is no form designer.
- No email notification for new messages.
- No multiple websites or custom domain handling in the package.

If you sell online, the same public site carries the shop from the [web shop package](/blog/web-shop-and-ecommerce-package/). The [web shop guide](/docs/web-shop/) covers pictures, stock and payment.

## Is it right for you?

It fits a small business that wants a handful of pages, a blog and a contact form, managed in the same place as the rest of the work. It does not fit a marketing team that needs layout control. Try it with invented content first, using [getting started](/docs/getting-started/). Read your privacy text before the form goes live, since the form collects personal data and the [data protection principles](https://gdpr-info.eu/art-5-gdpr/) apply. The code is in the [obop repository](https://github.com/SpaceCorps/obop).

## What to read next

- [Web shop and ecommerce](/blog/web-shop-and-ecommerce-package/).
- [Email marketing in obop](/blog/email-marketing-in-obop/).
- [Masking personal data from agents](/blog/masking-personal-data-from-ai-agents/).
- [What obop is and is not yet](/blog/what-obop-is-and-is-not-yet/).
