import { expect, test } from "vite-plus/test";
import { LOCALES, messages } from "../../i18n/index.ts";
import { homeMirror } from "./mirror.ts";
import { leadsToSignUp } from "./paths.ts";

// A site that is served on its own (deploy/site.Dockerfile, OBOP_SITE_SIGNUP=0) has no sign-up app:
// "Try it free" would lead to a 404 (docs/ISSUES.md, AA9). The pages themselves are checked by the
// build, which refuses to finish while one of them links there (scripts/postbuild.ts).
for (const l of LOCALES)
  test(`the Markdown copy of the home page leads to a sign-up app only where there is one (${l})`, () => {
    const prefix = l === "en" ? "" : `/${l}`;
    const start = `(${prefix}/docs/getting-started/)`;
    const beside = homeMirror(messages[l], prefix, [], true);
    expect(beside).toContain(`[${messages[l].ui.tryFree}](/app/)`);
    expect(beside).toContain(start);
    const alone = homeMirror(messages[l], prefix, [], false);
    expect(leadsToSignUp(alone)).toBe(false);
    expect(alone).toContain(start);
  });

test("a link to the sign-up app is found in a page and in Markdown, and nothing else is", () => {
  expect(leadsToSignUp('<a class="btn" href="/app/#sign-in">Sign in</a>')).toBe(true);
  expect(leadsToSignUp("- [Try it free](/app/)")).toBe(true);
  // The privacy page names the address in a sentence, and /apps/ is a page of the site.
  expect(leadsToSignUp('<code>/app/</code> <a href="/apps/">Apps</a> [Apps](/apps/)')).toBe(false);
});
