import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vite-plus/test";

/**
 * Source guard for the design rules of the website (web/apps/site), the sign-up app
 * (web/apps/platform) and the shared styles (web/packages/ui), written down in
 * docs/UI-GUIDELINES.md. It reads the style sheets and the Vue and React files and fails when a
 * rule that a person would have to remember is broken:
 *
 * 1. colours come from the tokens (tokens.css), never from a literal in a component;
 * 2. type comes from the tokens too: a font family is a `--font-*` token and a size is rem or a
 *    token, never px;
 * 3. one focus system: `outline: none` only where a ring is drawn some other way, and listed here
 *    with the reason;
 * 4. a disabled control keeps its pointer events (so the not-allowed cursor shows), and
 *    `cursor: default` is not put on something that can be clicked.
 *
 * The browser side (contrast of what is drawn, tab walks, no sideways scroll, the ultrawide
 * column) is web/packages/e2e (site.spec.ts, ultrawide.spec.ts). This file is its source twin and
 * runs in `vp test` without a browser. A listed exception names the file, the text of the line and
 * why; a new one needs a reason in the same diff, so the list only shrinks unless someone argues.
 */
const web = resolve(dirname(fileURLToPath(import.meta.url)), "../../..");

const ROOTS = [
  "apps/site/.vitepress/theme",
  "apps/site/client",
  "apps/platform/src",
  "packages/ui/src",
];
/** The one file that may hold colour literals and font stacks: it defines the tokens. */
const TOKEN_FILE = "packages/ui/src/tokens.css";

function files(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    if (name === "node_modules" || name === "dist") continue;
    const path = join(dir, name);
    if (statSync(path).isDirectory()) files(path, out);
    else if (/\.(css|vue|tsx)$/.test(name) && !/\.(test|stories)\./.test(name)) out.push(path);
  }
  return out;
}

const sources = ROOTS.flatMap((r) => files(join(web, r)))
  .map((path) => ({
    path: relative(web, path).replaceAll("\\", "/"),
    text: readFileSync(path, "utf8"),
  }))
  .filter((f) => f.path !== TOKEN_FILE);

/** The style text of a file: a style sheet whole, a Vue file's <style> blocks, a React file's CSS-in-JS strings are not used. */
function styleOf(path: string, text: string): string {
  if (path.endsWith(".css")) return text;
  if (path.endsWith(".vue")) {
    return [...text.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map((m) => m[1]).join("\n");
  }
  return "";
}

type Decl = { path: string; selector: string; prop: string; value: string; line: string };

/** Every declaration of every style block, with the selector of its rule. A small reader, not a CSS parser: enough for flat and one-level-nested rules. */
function declarations(): Decl[] {
  const out: Decl[] = [];
  for (const { path, text } of sources) {
    const css = styleOf(path, text).replace(/\/\*[\s\S]*?\*\//g, "");
    const stack: string[] = [];
    let buf = "";
    for (const ch of css) {
      if (ch === "{") {
        stack.push(buf.trim());
        buf = "";
      } else if (ch === "}") {
        pushDecl(buf, stack, out, path);
        buf = "";
        stack.pop();
      } else if (ch === ";") {
        pushDecl(buf, stack, out, path);
        buf = "";
      } else buf += ch;
    }
  }
  return out;
}

function pushDecl(buf: string, stack: string[], out: Decl[], path: string) {
  const m = /^\s*([a-z-]+)\s*:\s*([\s\S]+?)\s*$/.exec(buf);
  if (!m || stack.length === 0) return;
  const selector = [...stack].reverse().find((s) => !s.startsWith("@")) ?? "";
  out.push({
    path,
    selector,
    prop: m[1]!,
    value: m[2]!.replace(/\s+/g, " "),
    line: `${m[1]}: ${m[2]!.replace(/\s+/g, " ")}`,
  });
}

const decls = declarations();

/** An allowed exception: where, what, and why. */
type Allowed = { path: string; line: RegExp; why: string };
const permitted = (d: Decl, list: Allowed[]) =>
  list.some((a) => a.path === d.path && a.line.test(d.line));
const show = (ds: Decl[]) => ds.map((d) => `${d.path}: ${d.selector} { ${d.line} }`);

test("the guard reads the style sheets it is meant to guard", () => {
  expect(decls.length).toBeGreaterThan(2000);
  expect(new Set(decls.map((d) => d.path)).size).toBeGreaterThan(7);
});

// ---- 1. colour ----------------------------------------------------------------------------

/** A colour that is written out. `transparent`, `currentColor` and `inherit` are not literals. */
const COLOUR_LITERAL = /#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch)\(/;
/**
 * Pure black and pure white, with or without alpha. They are not part of a palette: they are the
 * ink of a shadow, the alpha of a mask and the glyph on a coloured tile, the same in both themes.
 */
const BLACK_OR_WHITE =
  /#(?:000|fff)(?:000|fff)?\b|oklch\(\s*[01](?:\.0+)?\s+0(?:\.0+)?\s+0(?:\.0+)?\s*(?:\/\s*[\d.]+%?\s*)?\)/gi;
const hasPaletteColour = (v: string) => COLOUR_LITERAL.test(v.replace(BLACK_OR_WHITE, ""));
const COLOUR_ALLOWED: Allowed[] = [
  {
    path: "apps/site/.vitepress/theme/style.css",
    line: /oklch\(/,
    why: "the code block and the hero panel are a fixed dark and a fixed brand surface in both themes (a syntax palette is not a UI colour); a token for them would be used nowhere else",
  },
];

test("colours come from tokens: no hex, rgb, hsl or oklch literal outside tokens.css", () => {
  const bad = decls.filter((d) => hasPaletteColour(d.value) && !permitted(d, COLOUR_ALLOWED));
  expect(show(bad)).toEqual([]);
});

// ---- 2. type ------------------------------------------------------------------------------

test("a font family is a --font-* token (or inherit)", () => {
  const bad = decls.filter(
    (d) =>
      (d.prop === "font-family" || (d.prop === "font" && /['"]/.test(d.value))) &&
      !/^(?:var\(--font-[a-z-]+\)|inherit|initial|unset)$/.test(d.value),
  );
  expect(show(bad)).toEqual([]);
});

test("text size is rem, em or a token, never px", () => {
  const bad = decls.filter(
    (d) =>
      (d.prop === "font-size" || d.prop === "line-height") &&
      // A px fallback inside var() is a default for a custom property, and `max(1rem, 16px)` is the
      // floor that stops iOS from zooming into a field; neither sets the size of text by itself.
      /(?:^|[^\w-])\d*\.?\d+px\b/.test(
        d.value.replace(/var\([^()]*\)/g, "").replace("max(1rem, 16px)", ""),
      ),
  );
  expect(show(bad)).toEqual([]);
});

// ---- 3. focus -----------------------------------------------------------------------------

const OUTLINE_ALLOWED: Allowed[] = [
  {
    path: "apps/site/.vitepress/theme/style.css",
    line: /^outline: none$/,
    why: "listed by selector below",
  },
];
const OUTLINE_SELECTORS_ALLOWED: { path: string; selector: RegExp; why: string }[] = [
  {
    path: "apps/site/.vitepress/theme/style.css",
    selector: /^main$/,
    why: "<main tabindex=-1> takes focus only when a skip link or a route change moves it there; a ring round the whole page would be noise",
  },
  {
    path: "apps/site/.vitepress/theme/style.css",
    selector: /^form\.search input$/,
    why: "the search field draws its ring on the form (form.search:focus-within), so the inner input must not draw a second one",
  },
  {
    path: "packages/ui/src/components.css",
    selector: /^input:not\(.*\):focus,\s*select:focus,\s*textarea:focus/,
    why: "a text field draws its focus as an accent border and the --ring shadow in the same rule, so the native outline would double it",
  },
  {
    path: "packages/ui/src/components.css",
    selector: /^\.dialog:focus$/,
    why: "the dialog box takes focus programmatically when it opens (focus trap); the controls inside carry the rings",
  },
  {
    path: "apps/site/.vitepress/theme/style.css",
    selector: /^\.app h3 a:focus-visible$/,
    why: "the card draws one ring round itself (.app:has(a:focus-visible)); the link inside must not draw another",
  },
];

test("outline: none / 0 only inside :focus-visible, or listed with the ring that replaces it", () => {
  const bad = decls.filter(
    (d) =>
      d.prop === "outline" &&
      /^(?:none|0|0 none)$/.test(d.value) &&
      !/:focus-visible|:focus-within/.test(d.selector.replace(/^.*,\s*/, "")) &&
      !OUTLINE_SELECTORS_ALLOWED.some((a) => a.path === d.path && a.selector.test(d.selector)) &&
      !permitted(d, []),
  );
  expect(show(bad)).toEqual([]);
  expect(OUTLINE_ALLOWED.length).toBeGreaterThan(0);
});

test("a listed outline exception still exists (an unused entry is removed)", () => {
  for (const a of OUTLINE_SELECTORS_ALLOWED) {
    const hit = decls.some(
      (d) => d.path === a.path && d.prop === "outline" && a.selector.test(d.selector),
    );
    expect(hit, `${a.path}: ${a.selector} (${a.why})`).toBe(true);
  }
});

// ---- 4. pointer ---------------------------------------------------------------------------

const POINTER_ALLOWED: { path: string; selector: RegExp; why: string }[] = [
  {
    path: "apps/site/.vitepress/theme/style.css",
    selector: /(?:::?before|::?after|hero-field|\.field)/,
    why: "decoration behind the content never takes a click",
  },
  {
    path: "apps/site/.vitepress/theme/style.css",
    selector: /^canvas\.ascii$/,
    why: "the ASCII field behind the hero is decoration",
  },
  {
    path: "packages/ui/src/components.css",
    selector: /^\.select-caret$/,
    why: "the chevron drawn over a native select; the select under it takes the click",
  },
  {
    path: "packages/ui/src/components.css",
    selector: /^\.tip-body$/,
    why: "a tooltip body must not take the pointer from the control it describes",
  },
  {
    path: "packages/ui/src/components.css",
    selector: /^\.toasts$/,
    why: "the toast stack spans the corner but lets clicks through to the page; each toast turns pointer events back on",
  },
  {
    path: "apps/site/.vitepress/theme/style.css",
    selector: /^fieldset\.seg input$/,
    why: "the visually hidden radio of a segmented control; its label is the target",
  },
];

test("pointer-events: none is never put on a disabled control", () => {
  const bad = decls.filter(
    (d) =>
      d.prop === "pointer-events" &&
      d.value === "none" &&
      /:disabled|\[disabled\]|\[aria-disabled/.test(d.selector),
  );
  expect(show(bad)).toEqual([]);
});

test("pointer-events: none only on decoration or a hidden input, each listed", () => {
  const bad = decls.filter(
    (d) =>
      d.prop === "pointer-events" &&
      d.value === "none" &&
      !POINTER_ALLOWED.some((a) => a.path === d.path && a.selector.test(d.selector)),
  );
  expect(show(bad)).toEqual([]);
});

test("cursor: default only on what cannot be clicked, each listed", () => {
  const allowed: { path: string; selector: RegExp; why: string }[] = [
    {
      path: "apps/site/.vitepress/theme/mockup.css",
      selector: /./,
      why: "the mock-up screens are pictures of the product, not controls",
    },
  ];
  const bad = decls.filter(
    (d) =>
      d.prop === "cursor" &&
      d.value === "default" &&
      !allowed.some((a) => a.path === d.path && a.selector.test(d.selector)),
  );
  expect(show(bad)).toEqual([]);
});
