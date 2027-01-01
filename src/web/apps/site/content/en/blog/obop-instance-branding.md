---
title: "Instance branding in obop: your name and logo on your own instance"
description: "Set your own name and logo on an obop instance with one branding record. See the command, the logo rules, which pages change and what still says obop."
screenshot: "/blog/obop-instance-branding/sign-in.png"
date: "2027-01-01"
author: "obop"
---

Instance branding lets you show the people who use your obop instance your own name and logo instead of "obop". This post explains the one record behind it, how to set it from the command line, which pages read it, what keeps the product name and how far the feature has been tested.

## What is the branding record?

There is one record per instance, called `instance_brand`. It holds the product name, a short slug, a logo, a sign-in title and message per language, and one switch that hides two product pages. Every server-side place that shows the name reads that record through one reader. The [branding specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/branding.md) describes it in detail. Its design is still marked as proposed, although the server and back office parts are on the main branch.

It is a record rather than a set of environment variables for practical reasons. It carries a logo, several server processes must agree on it and every change is audited.

<figure>
<img src="/blog/obop-instance-branding/surfaces.png" alt="Diagram, not a screenshot: one branding record read by the sign-in pages, back office, public site, MCP server and authenticator label, with the phone app left out." width="1200" height="560" style="max-width:100%;height:auto">
<figcaption>Diagram of the record and the places that read it.</figcaption>
</figure>

## How do you set your name and logo?

Use the command line on the machine that holds the database:

```bash
obop admin brand check logo.svg
obop admin brand configure --name "Northwind Tools" --logo-file logo.svg
obop admin brand status
```

`check` tests the artwork without touching a database. `configure` merges only the fields you give over what is stored, so you can swap the logo later without repeating the name. The first call needs `--name`. Add `--dry-run` to see refusals before anything is written, and `--db` if the database is not the default. `obop admin brand clear` restores the stock look.

The same record has `get`, `configure` and `clear` commands over [REST](/docs/agents/rest/) and [MCP](/docs/agents/mcp/), and a tab in Customize. Changing it takes a person who holds `platform.admin`. An agent token cannot rebrand the instance, even though agents use the same commands elsewhere. A change made in a terminal reaches a running server within about two seconds.

## Can you keep the brand in a file?

Yes. `configure --from brand.toml` reads the `[record]` table of a [TOML](https://toml.io/en/) file, whose keys are the fields of the record. That keeps the values in version control and lets you apply them again on a new instance.

```toml
[record]
name = "Northwind Tools"
title_sv = "Logga in"
```

Applying the same values twice changes nothing and writes no audit event, so the command is safe to repeat. An unknown key or table is refused, which catches typing mistakes. To remove one value, pass it empty, such as `--title sv=`, or use `--clear-logo`. The name cannot be cleared, only replaced. A change that does go through is recorded in the security log.

## What are the rules for the name and logo?

The name is 1 to 40 characters. Titles beside the logo are up to 60 characters in each of seven languages: English, German, French, Polish, Finnish, Swedish and Spanish. An empty title falls back to the English one, then to the name. The slug uses lower-case letters, digits and hyphens, and is derived from the name if you leave it empty.

The logo is one [SVG](https://developer.mozilla.org/en-US/docs/Web/SVG) file, up to 256 KiB, used both as the logo and as the tab icon. If SVG is new to you, Fireship's [SVG Explained in 100 Seconds](https://www.youtube.com/watch?v=emFMHH2Bfvo) is a short introduction. obop does not store your file as it is. A strict parser reads it and rewrites it, and what the parser does not accept is refused with a reason. That matters because an SVG file can contain script, which [OWASP describes as a risk for uploads](https://cheatsheetseries.owasp.org/cheatsheets/File_Upload_Cheat_Sheet.html). The sign-in and consent pages put the rewritten artwork inline and keep their [content security policy](https://developer.mozilla.org/en-US/docs/Web/HTTP/Guides/CSP).

There is no separate dark mode logo, so pick colours that work on light and dark backgrounds. Without a logo, obop draws a tile with the first letter or digit of your name.

<figure>
<img src="/blog/obop-instance-branding/sign-in.png" alt="Real screenshot of the sign-in page that a chat client opens on a local obop build, branded with the sample name Northwind Tools and a sample logo." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of a local instance with a made-up brand.</figcaption>
</figure>

## Which pages show your brand?

According to the specification, these read the record:

- The back office, including its sign-in screen and browser tab.
- The [OAuth sign-in and consent pages](/blog/obop-mcp-oauth-sign-in/) that chat clients open.
- The page a person signs a document on, and the return page of connectors.
- The public site and the shop.
- The authenticator app label and the passkey name, described in [two-factor sign-in](/blog/two-factor-sign-in-and-passkeys/).
- The MCP `initialize` answer, the discovery documents, the [OpenAPI](https://www.openapis.org/) title and the Slack message.
- The logo route, `/api/brand/logo.svg`.

Two settings can override it. `OBOP_MFA_ISSUER` still wins for the authenticator label, and the `site.*` settings still win on the [public website](/blog/obop-website-package/). Colour is not part of the record. The accent comes from the instance theme.

<figure>
<img src="/blog/obop-instance-branding/back-office.png" alt="Real screenshot of the back office of the same local build, showing the sample logo and name in the shell." width="1200" height="750" style="max-width:100%;height:auto">
<figcaption>Screenshot of the back office after signing in, with sample data.</figcaption>
</figure>

`obop admin brand status`, and the `get` command, show the effective values and where each one came from. That is the place to look when a page still says obop.

## What still says obop?

Branding is about what end users see, not about hiding what the software is. Several things keep the product name on purpose:

- The tool name `obop__meta` and the `obop_` token prefix, which are part of the wire format.
- The control-plane app and the wording meant for operators and administrators.
- The Brand book and the Guide in Customize, until you switch on `--hide-product-docs`.
- The [LICENSE](https://github.com/SpaceCorps/obop/blob/main/LICENSE), the [NOTICE](https://github.com/SpaceCorps/obop/blob/main/NOTICE) file and their attribution. The [Apache 2.0 licence](https://www.apache.org/licenses/LICENSE-2.0) requires you to keep them, and our [licence post](/blog/obop-apache-2-licence-and-no-paid-tier/) explains more.

The record also says nothing about who may use the name "obop" itself.

The phone app is the one exception to the record. Its name under the icon and its permission prompts are fixed when the app is built, before it knows any server. A branding block for the phone build is described in the specification but is not built, and the [mileage app](/blog/obop-mileage-app-gps-trip-tracking/) still uses the obop name.

## What happens if the database cannot be read?

The brand is data, so the pages that use it depend on the store. The specification says that while the store cannot be read, those surfaces answer with a temporary error (503) instead of falling back to the obop name. That way a branded instance never shows the wrong name during an outage. The cost is that this also applies to an instance with no brand set.

## How far has it been tested?

Read this part before you promise a customer a white-label product. The specification's own status note, dated 10 November 2026, says the feature had automated tests and a browser check with Chrome on Windows, but had not run on a live instance, with a real MCP or OAuth client or on a phone. It also says the translations of the new wording are machine drafted and unconfirmed.

The screenshots here come from a short local run on macOS. That shows the pages render, not that every surface was checked.

Before you roll it out:

1. Run `check` on your logo.
2. Run `configure` with `--dry-run`.
3. Apply it, then open the sign-in page, the back office, a signing link and your public site.
4. Enrol a test authenticator and look at the label.

If your instance is behind a proxy, set `OBOP_PUBLIC_URL` first, as the [deployment guide](https://github.com/SpaceCorps/obop/blob/main/docs/DEPLOY.md) explains.

## What to read next

- [The brand command source](https://github.com/SpaceCorps/obop/blob/main/src/crates/obop/src/brand_cmd.rs)
- [Design system and UI rules](/blog/obop-design-system-and-ui-rules/)
- [Getting started with your own instance](/docs/getting-started/)
- [Self-hosting and operations](/docs/reference/self-hosting/)
- [The repository on GitHub](https://github.com/SpaceCorps/obop)
