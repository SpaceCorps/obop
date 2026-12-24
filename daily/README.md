# obop blog: one post a day

One topic, one post, on https://obop.dev/blog/. The scheduled task `obop-daily-blog-posts` runs this file in `~/build/mobile/obop-site`.
Posts are authored the way the site already does it (docs/site/SITE.md, "Add a blog post"): one Markdown file per post in
`src/web/apps/site/content/en/blog/<slug>.md`, front matter `title`, `description`, `date: "YYYY-MM-DD"`, `author` optional. The build
makes the page, the entry in `/blog/`, `/blog/feed.xml`, the sitemap, `llms.txt`, BlogPosting structured data and the Markdown copy
(`src/web/apps/site/scripts/lib/blog.ts`). Nothing else has to be edited by hand except the files named below.

```
node src/daily/check.mjs topics                  the rotation is well formed (>= 24 topics, ids unique, source paths exist)
node src/daily/check.mjs post <slug> [--online]  the post meets the rules below (--online also requests every link and the video)
node src/daily/check.mjs built                   after a build: every post is in dist, /blog/, the feed and the sitemap
```

## Pick the topic

1. `daily/topics.json` holds the rotation, `daily/state.json` (`{"used": {"<id>": {"date": "YYYY-MM-DD", "slug": "..."}}}`) says what has a post.
2. Take the first topic that is not in `used`, in file order, unless the task names one. **One topic = one post.** Never write a second
   post on a topic that is used; if two topics overlap, link to the earlier post. When every topic is used, add new ones first (distinct,
   with `id`, `kind`, `angle` and `sources`), keep the validator green and say so in the PR.
3. Use the date of the day you publish (`date +%F`), not a future date. Several posts on one day are fine; give each its own topic.

## Write the post

- **Sources.** Read the topic's `sources` first (the site docs under `src/web/apps/site/content/en/docs/`, `docs/`, `CLAUDE.md`, `README.md`, the
  crate or package named). Every fact, command, number and date must be in them or in the code. Check a claim in the code when the docs
  disagree with each other (they sometimes do; say what is built and what is not, or leave the claim out). Say plainly what is early,
  tried only in automated tests, or planned. No invented numbers, users, benchmarks, prices or dates. No comparison with another product
  unless a document in the repository supports it, and then say which.
- **Length and shape.** 1,100 to 1,600 words of prose (code blocks and HTML do not count), `##` sections only (the title is the H1; no H1 in the
  body), 5 to 8 sections, each answering one question a searcher has. Open with 2 to 3 sentences that contain the main keyword and say
  what the reader will learn. Include one real command or snippet from the docs. End with a `## What to read next` section.
  No emoji, no hype, no filler. Plain English, short sentences.
- **Front matter.** `title` (keyword first, under 90 characters), `description` of 100 to 165 characters (the validator fails above 165),
  `date`, `author: "obop"` (the first post has a person's name; use `obop` unless the task names an author).
- **At least 15 distinct links** in the body: the repository and the exact files used (`https://github.com/SpaceCorps/obop/blob/main/...`),
  site pages (`/docs/...`, `/apps/...`, `/roadmap/`, `/blog/<slug>/` of earlier posts), and outside references the text depends on
  (standards, protocols, the tool's own documentation). Each URL must be one you have requested (`curl -sI`) or know exists. Link to earlier
  posts where relevant.
- **At least 3 images**, each an `<img>` with `src`, `alt`, `width`, `height` and `style="max-width:100%;height:auto"`, files in
  `src/web/apps/site/public/blog/<slug>/` (served at `/blog/<slug>/<file>`; the site's CSP allows images from the site itself only). The
  width and height must have the file's proportions (the validator compares them to the file). Put each in a
  `<figure>` with a `<figcaption>`. The alt text says what the picture shows and whether it is a real screenshot (of the app, back office or
  site running locally, with sample data) or a diagram. Never present a design preview or a diagram as a screenshot. Take screenshots from
  the build you just made: `cd src/web/apps/site && vp build`, serve `dist/` and capture the pages; the back office runs with
  `cargo run -- serve --demo ...` (docs/getting-started). Use a PNG of 1200 px wide or less, no personal data.
  A `<figure class="mockup">` design preview (SITE.md) counts as design, not as one of the three images.
- **One video** link in the body that you have verified: a YouTube/Vimeo page whose oEmbed answers (`curl -s "https://www.youtube.com/oembed?format=json&url=<url>"`)
  and that is about the post's subject (a protocol, standard or tool the post depends on, not a generic playlist). Link it as text with the
  title and channel (the site's CSP allows no frames, so no embed). `check.mjs post --online` repeats the oEmbed check.
- Do not add the post to `translation-status.json`; other languages show the English text with the site's notice.

## Build and check

```
cd src/web/apps/site && vp build            # also rewrites data/lastmod.json: commit that change
cd ../../../.. && node src/daily/check.mjs post <slug> --online
node src/daily/check.mjs built
(cd src/web/apps/site && vp check --fix && vp check && vp test && vp run i18n:check)   # CI's web job fails on markdown formatting
```

## Publish

1. `git switch main && git pull`, then a branch `blog/<date>-<first-slug>`. Repo-local identity: `rorychatt <40919111+rorychatt@users.noreply.github.com>`.
2. Commit the posts, their images, `data/lastmod.json` and `daily/state.json` (the topics marked used with date and slug) **in the same PR**,
   so state reaches `main` with the posts. Commit message ends with `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`.
3. `git push -u origin HEAD`, `gh pr create` (body: what was published, the checks run; end it with
   `🤖 Generated with [Claude Code](https://claude.com/claude-code)`).
4. `gh pr checks <n> --watch` until every check is green (the CI run is long, about an hour; wait). A red check: read the log, fix, push.
5. `gh pr merge <n> --squash`. **Not `--auto`:** the repository has `allow_auto_merge` off (`gh api repos/SpaceCorps/obop --jq .allow_auto_merge`).
   Do not use `--admin`. Merge only after the checks are green.
6. After the merge the posts go live by themselves, about an hour later: when `ci` and `image` have passed on `main`, the workflow
   `deploy` tries the image out, deploys it and looks at the posts (docs/DEPLOY.md, "The daily posts go live by themselves").
   Ask every few minutes, for at most two hours, with a cache-busting query:
   `curl -s "https://obop.dev/blog/<slug>/?v=$(date +%s)"` returns 200 with the title, and `/blog/`, `/blog/feed.xml` and
   `/sitemap-en.xml` list the slug. If a URL is not live then, find out why (`gh run list --workflow deploy.yml --limit 5`,
   `gh run view <id> --log`) and say so first in the report; do not claim it. Look at these runs when the posts are live, too: a red
   one means that something else on obop.dev is not right, and that also comes first in the report.
   - `gh run rerun <id> --failed`, once, is fine in two cases: `ci` or `image` failed on `main` for a reason outside the code (a network
     error, a flaky test), or `deploy` stopped with "GitHub did not say" or "Sliplane did not take the deploy". It checks everything again.
   - Everything else is for the owner, and so is what docs/DEPLOY.md says about it: report it and leave it. Never start `deploy` by hand,
     never turn it on when it is off, and change nothing at Sliplane or in the settings and secrets of the repository.
7. Report the URLs, the topics used, what the checks said and anything skipped.

## Never

- Do not edit or create scheduled tasks. Do not push to `main` directly. Do not publish a post that fails `check.mjs`.
- Do not copy text from other sites; summarise and link.
