---
title: "obop design system: tokens, a registry-driven back office and UI rules"
description: "How the obop design system works: one package of tokens and components, screens built from module metadata, and UI rules that tests enforce, like no hex colours."
date: "2026-12-18"
author: "obop"
---

The obop design system is one package, `@obop/ui`, that the back office, the sign-up app and the public website all use. This post explains how its tokens and components are organised, how the back office builds screens from module descriptions instead of hand-made pages, which UI rules the repository checks with tests, and which parts of the design specification are still plans. Every statement comes from the repository documents and code.

## What is in the design system package?

The package lives in [web/packages/ui](https://github.com/SpaceCorps/obop/tree/main/src/web/packages/ui), and [docs/brand/DESIGN-SYSTEM.md](https://github.com/SpaceCorps/obop/blob/main/docs/brand/DESIGN-SYSTEM.md) describes how it is organised. The main pieces are:

- [tokens.css](https://github.com/SpaceCorps/obop/blob/main/src/web/packages/ui/src/tokens.css), the design tokens as CSS custom properties: colour ramps, semantic colours, type, spacing, radius, elevation, motion and density. The fonts, Geist and Geist Mono, are self-hosted.
- `base.css`, a reset, document defaults, the focus ring and a few utilities, using logical properties only.
- `components.css`, the styles of every primitive, with no hard-coded colours, sizes or radii.
- `primitives.tsx`, the React primitives: button, input, select, checkbox, switch, badge, table, tabs, dialog, menu, tooltip, toast and more.
- `colors.ts`, plain colour maths: hex and OKLCH conversion, WCAG contrast and an automatic correction to reach AA contrast.
- The icon set, the logo and the module tiles.

The [OKLCH colour space](https://developer.mozilla.org/en-US/docs/Web/CSS/color_value/oklch) is used for the ramps because lightness steps look even to the eye. The tokens themselves are [CSS custom properties](https://developer.mozilla.org/en-US/docs/Web/CSS/Using_CSS_custom_properties), so a theme is a set of values rather than a second stylesheet.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-design-system-and-ui-rules/diagram-tokens-to-pages.png" alt="Diagram, not a screenshot: tokens.css feeds base.css and components.css, which the back office, sign-up app and website import; a row below lists the checks that guard them." width="1100" height="420" loading="lazy" style="max-width:100%;height:auto">
<figcaption>A diagram of how the style layers and checks fit together, based on the design system documents. It is not a screenshot.</figcaption>
</figure>

## How does theming work?

The root element carries three attributes: `data-theme` (`light` or `dark`, and absent means follow the system), `data-density` (`comfortable` or `compact`) and `data-radius` (`sharp`, `soft` or `round`). A function called `applyTheme()` sets them and writes the accent colour's custom properties. The stylesheet then selects light or dark values, so a switch is an attribute change and never a second bundle. A test keeps the two copies of the dark theme in `tokens.css` identical.

The accent colour is a setting of the theme, and `applyTheme()` expands it into a ramp of custom properties. The colour maths in `colors.ts` includes a correction so an accent can still reach AA contrast. The [brand page](/brand/) of the website shows the logo, colour, typography and accessibility rules to the public.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-design-system-and-ui-rules/brand-page.png" alt="Screenshot of the obop brand page on the website, captured from a local build of the site in its dark theme." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The brand page, captured from a local build of the site. A real page, not a design preview.</figcaption>
</figure>

## How does the back office draw screens it was never told about?

The back office does not have a hand-written page for each model. A module declares its models, fields and actions in a manifest, and also a small description of the screen: which fields are the title and subtitle, which columns the list shows, what a card shows, what the quick-create form asks for, the default order and the default view. The Contacts module, for example, asks for a gallery of cards with a photo, name and email, ordered by name, and a filter that hides erased contacts. The post on [Contacts and Products](/blog/contacts-and-products-base/) shows that module.

The same idea is in the CRM module, whose default view is a kanban board with a column for each stage. The browser app reads the module list from `GET /api/meta`, so it only draws what the signed-in caller may see. The post on [writing a module manifest](/blog/writing-an-obop-module-manifest/) and the [module manifest reference](/docs/reference/module-manifest/) explain the format, and the [REST reference](/docs/reference/rest-api/) lists the meta endpoint. A new module therefore gets lists, cards, forms and boards from the same primitives, and a person who learns one app has learned them all.

## Which UI rules does the repository enforce?

[docs/UI-GUIDELINES.md](https://github.com/SpaceCorps/obop/blob/main/docs/UI-GUIDELINES.md) lists nine rules for the website, the sign-up app and the shared styles. The back office is not covered by the source guard yet, and its rules are in the brand documents. The rules are:

1. Colour comes from tokens, never a hex, `rgb()`, `hsl()` or `oklch()` literal, apart from pure black and white.
2. Type comes from tokens, and sizes are `rem` or `em`, never `px`, so the page follows the reader's text size.
3. One focus system: a 2px outline on `:focus-visible`.
4. Disabled controls keep their pointer events so the `not-allowed` cursor shows.
5. Motion is small and tokenised, and reduced motion ends every transition in one place.
6. Logical properties such as `inline-size` and `margin-inline`, never `left` and `right` for layout.
7. A page is as wide as its kind: a reading measure for text and a capped shell width for tiles and tables.
8. Every new text is translated or marked as English, in a site with seven languages.
9. Claims are true: a sentence about what obop does is checked against the code.

The last rule is unusual and is the one that keeps blog posts like this one honest. The site has a script, `scripts/lib/claims.ts`, that checks claims against the repository.

## What checks the rules?

A rule that no test checks becomes a rule a reviewer must remember. The guidelines pair each testable rule with a check. The file [design-guard.test.ts](https://github.com/SpaceCorps/obop/blob/main/src/web/packages/ui/src/design-guard.test.ts) reads every style sheet, every Vue style block and every React file of the three packages and fails on a literal colour, a pixel font size, a removed focus ring or a `transition: all`. An exception goes in a list at the top of that file with the file, the line and the reason, and the test fails again if a listed exception no longer exists, so the list cannot go stale.

Other checks cover contrast in light and dark, keyboard walks that make sure a focus ring shows on every stop, no sideways scroll on a 320 px phone, large text, and the ultrawide layout. The translation structure is checked with `vp run i18n:check`. These run in the continuous integration jobs named in the guidelines. A change to a screen starts from a token, is checked at 320, 1440 and 1920 px, in both themes, with the keyboard and at 200 percent text, and the pull request says what was run.

```bash
cd src/web/apps/site
vp check && vp test && vp run i18n:check
```

## What is planned but not built?

The [UX specification](https://github.com/SpaceCorps/obop/blob/main/docs/spec/ux.md) is much larger than what is built, and it marks proposals as proposals. It plans tokens in the format of the [Design Tokens Community Group](https://www.w3.org/community/design-tokens/), a compiler that emits the CSS, a compact and a touch density for accountants and warehouse scanners, business branding with an automatic contrast check, and [WCAG 2.2](https://www.w3.org/TR/WCAG22/) AA as a release gate. It also says that visual regression tests and per-pull-request preview sites are not built, on purpose for now, because they need infrastructure the owner has yet to decide on. Treat the specification as a plan and the [roadmap](/roadmap/) as the place to look for status.

<figure style="margin:1.5rem 0">
<img src="/blog/obop-design-system-and-ui-rules/home-page.png" alt="Screenshot of the obop home page, captured from a local build of the site in its dark theme." width="1100" height="800" loading="lazy" style="max-width:100%;height:auto">
<figcaption>The home page, captured from a local build of the site, built with the same tokens. A real page, not a design preview.</figcaption>
</figure>

## How can you use it?

The package is used by importing its stylesheet and primitives:

```tsx
import "@obop/ui/styles.css";
import { Button, Input, Icon } from "@obop/ui";
```

To add a component you write it in `primitives.tsx` with a native element first, style it with tokens in `components.css`, and add a specimen to the Brand book in the back office so the documentation cannot drift from the code. The Brand book renders from the package itself, and its contrast numbers are measured in the browser. For a general introduction to the idea, see the video [Understanding design tokens, from UX tool to production](https://www.youtube.com/watch?v=uZk9J8asEcY) by Debora Ornellas on the Wey Wey Web channel. It is a conference talk about design tokens in general and not about obop.

## What to read next

Read the [docs overview](/docs/), the [apps overview](/apps/) and the post on [the shared data model](/blog/obop-data-model-one-shared-model/). The source is on [GitHub](https://github.com/SpaceCorps/obop), and the [changelog](/changelog/) lists changes between versions.
