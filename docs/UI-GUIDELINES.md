# UI guidelines for the website and the sign-up app

Rules for the public website (`web/apps/site`), the sign-up app (`web/apps/platform`) and the styles they share
(`web/packages/ui`). They follow the way the Riorec design system is kept honest: a short list of rules, and a test
for each rule that can be tested, so a rule is not something a reviewer has to remember. The back office
(`web/apps/backoffice`) is not covered by the source guard yet; its rules are in `docs/brand/BRAND.md`.

## The rules

1. **Colour comes from tokens.** Write `var(--surface)`, `var(--text-subtle)`, `var(--accent-fill)`. Never a hex,
   `rgb()`, `hsl()` or `oklch()` literal in a style sheet or a `<style>` block; `web/packages/ui/src/tokens.css` is
   the one file that defines colours. Pure black and pure white (shadows, masks, the glyph on a coloured tile) are the
   only literals allowed. Both themes must work: check dark mode.
2. **Type comes from tokens.** A font family is `var(--font-sans)` or `var(--font-mono)`. A text size is a `--text-*`
   token or `rem`/`em`, never `px`, so the page follows the reader's text size.
3. **One focus system.** Every control shows `outline: 2px solid var(--focus)` on `:focus-visible`. Do not turn the
   outline off unless something else draws the ring (a field draws it on its box, a card draws it round itself) and
   say which in the guard's list.
4. **Disabled controls keep their pointer events**, so the `not-allowed` cursor shows. `pointer-events: none` is for
   decoration only. `cursor: default` is not put on anything that can be clicked.
5. **Motion is small and tokenised.** Durations and curves are `--dur-1..4` and `--ease-*`, never a number; only colour, border, shadow, opacity and transform move (never size, position, margin or `transition: all`); every button has a pressed state; hover and press give back within `--dur-2`. `prefers-reduced-motion` is handled once in `packages/ui/src/base.css` and ends every transition and animation, so a component needs no override. Folds and menus open at their final size on purpose: the e2e suite measures the moment they open. Looping motion is for loading only (`ui-spin`, `ui-shimmer`).
6. **Logical properties** (`inline-size`, `margin-inline`, `padding-block`), never `left`/`right`/`width` for layout.
   (The apps style sheets already have a browser test for this in `site.spec.ts`.)
7. **A page is as wide as its kind.** Text is a reading measure (about 58rem on the site); tiles and tables may use
   the shell width (`--shell-max`, 120rem). The shell stops at that width on an ultrawide screen
   (`web/packages/e2e/tests/ultrawide.spec.ts`).
8. **Every new text is translated or marked English.** The site has seven languages; `vp run i18n:check` holds the
   structure. A string that is not translated yet is marked `lang="en"`, never passed off as the other language.
9. **Claims are true.** A sentence about what obop does is checked against the code (`scripts/lib/claims.ts` on the
   site). Do not write that something is certified, compliant or live unless the repository shows it.

## What checks them

| Rule | Check | Runs in |
| --- | --- | --- |
| 1 colour, 2 type, 3 focus, 4 pointer, 5 motion | `web/packages/ui/src/design-guard.test.ts` (reads every style sheet, Vue `<style>` block and React file of the three packages) | `vp test`, CI `web` job |
| Contrast of what is drawn, in light and dark, hovered and not | `site.spec.ts` (`contrast`), `colors.test.ts` and `tokens.test.ts` for the tokens themselves | CI `e2e` and `web` jobs |
| Keyboard: tab walk, focus ring on every stop, never under the sticky header | `site.spec.ts`; `signup-steps.spec.ts` walks the sign-up app from the start page to a running instance | CI `e2e` |
| What a screen reader is told in the sign-up app: names, messages tied to their field, the live region, the focus after each step | `web/apps/platform/src/steps.test.tsx`, `signup-steps.spec.ts` (no screen reader runs there) | CI `web` and `e2e` |
| No sideways scroll, no word cut in the middle, large text, 320 px phone | `site.spec.ts`; `signup-steps.spec.ts` for the sign-up app in every language, 320 to 2560 px (not large text) | CI `e2e` |
| Ultrawide column | `ultrawide.spec.ts` | CI `e2e` |
| Translations | `vp run i18n:check`, `strings.test.ts` | CI `web` |

## Making a UI change

1. Start from a token. If none fits, say so in the PR; adding a token is a change of its own in `tokens.css` with its
   contrast row in `tokens.test.ts`.
2. Check it at 320 px, 1440 px and 1920 px or wider, in light and dark, with the keyboard, and at 200 percent text.
3. Run `vp check`, `vp test` and, for a page, the e2e spec of that page (see `web/packages/e2e/README.md`). Say in the PR what you ran. Put a screenshot of the changed screen in the PR for a visual change.
4. An exception to a guard goes in the list at the top of `design-guard.test.ts` with the file, the line and the
   reason. The test also fails when a listed exception no longer exists, so the list cannot grow stale.

Not built, on purpose for now: per-pull-request preview sites and pixel-diff visual regression. Both are in the
Riorec setup; they cost infrastructure (a previewer service on Sliplane, baseline images) and are for the owner to
decide.
