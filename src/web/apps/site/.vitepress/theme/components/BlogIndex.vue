<script setup lang="ts">
import { computed } from "vue";
import { Content } from "vitepress";
import { useSite } from "../composables.ts";
import type { Post } from "../../../scripts/lib/blog.ts";
import PageHeader from "./PageHeader.vue";

type Entry = Post & { english: boolean };
const { fm, href, locale, m } = useSite();
const current = computed(() => Number(fm.value.archivePage));
const links = computed(() => fm.value.archivePages as string[]);
const posts = computed<Entry[]>(() => fm.value.archive);
const featured = computed(() => current.value === 1);
</script>
<template>
  <div class="wrap page archive" :data-locale="locale">
    <PageHeader />
    <div class="tools">
      <h2>
        {{ m.blog.allPosts }}
        <span aria-live="polite">{{ fm.postCount }}</span>
      </h2>
      <div class="actions">
        <label hidden>
          <svg aria-hidden="true" viewBox="0 0 24 24">
            <circle cx="10" cy="10" r="7" />
            <path d="m15 15 6 6" />
          </svg>
          <input type="search" :placeholder="m.blog.searchPosts" :aria-label="m.blog.searchPosts" />
        </label>
        <a class="btn" href="/blog/feed.xml" target="_self"
          ><svg aria-hidden="true" viewBox="0 0 24 24">
            <path d="M3 5a16 16 0 0 1 16 16M3 12a9 9 0 0 1 9 9" />
            <circle cx="4" cy="20" r="1" /></svg
          >RSS</a
        >
      </div>
    </div>
    <div class="articles">
      <article
        v-for="(post, i) in posts"
        :key="post.path"
        :class="{ feature: featured && i === 0 }"
      >
        <a :href="href(post.path)">
          <div class="meta">
            <strong v-if="featured && i === 0">{{ m.blog.latest }}</strong
            ><time :datetime="post.date">{{ post.date }}</time
            ><span :hidden="!post.english">EN</span>
            <svg aria-hidden="true" viewBox="0 0 24 24"><path d="M5 19 19 5M5 5h14v14" /></svg>
          </div>
          <div :lang="post.english ? 'en' : undefined">
            <h3>{{ post.title }}</h3>
            <p>{{ post.description }}</p>
          </div>
          <svg
            class="art"
            v-if="featured && i === 0"
            aria-hidden="true"
            viewBox="0 0 320 210"
            fill="none"
          >
            <g transform="translate(160 105)">
              <rect
                v-for="n in 25"
                :key="n"
                :transform="'rotate(' + n * 4 + ')'"
                :x="-24 - n * 3"
                :y="-24 - n * 3"
                :width="48 + n * 6"
                :height="48 + n * 6"
                :rx="10 + n * 0.7"
                :opacity="1 - n * 0.029"
                stroke="currentColor"
                stroke-width="1.6"
              />
            </g>
          </svg>
        </a>
      </article>
    </div>
    <p role="status" hidden>{{ m.ui.searchEmpty }}</p>
    <nav v-if="links.length > 1" :aria-label="m.blog.allPosts">
      <a v-if="current > 1" rel="prev" :href="href(links[current - 2]!)">← {{ m.ui.prev }}</a>
      <template v-for="(url, i) in links" :key="url">
        <a
          v-if="i === 0 || i === links.length - 1 || Math.abs(i + 1 - current) <= 2"
          :href="href(url)"
          :aria-current="i + 1 === current ? 'page' : undefined"
          >{{ i + 1 }}</a
        >
        <span v-else-if="Math.abs(i + 1 - current) === 3">…</span>
      </template>
      <a v-if="current < links.length" rel="next" :href="href(links[current]!)"
        >{{ m.ui.next }} →</a
      >
    </nav>
    <div class="more" hidden>
      <button class="btn">{{ m.ui.next }} →</button>
    </div>
    <div class="prose"><Content /></div>
  </div>
</template>
<style scoped>
.archive {
  overflow-wrap: anywhere;
}
.archive input {
  min-inline-size: 0;
}
.archive [hidden] {
  display: none;
}
.tools,
.actions,
.meta,
nav,
.tools label,
h2,
.more {
  display: flex;
  align-items: center;
  gap: 0.8rem;
  flex-wrap: wrap;
}
.tools {
  justify-content: space-between;
  margin-block: 1.75rem 1.2rem;
}
h2 {
  font-size: var(--text-xl);
  letter-spacing: var(--tracking-snug);
  margin: 0;
}
h2 span {
  background: var(--surface-3);
  border-radius: var(--radius-pill);
  font-size: var(--text-sm);
  padding: 0.14rem 0.55rem;
}
.actions {
  max-inline-size: 100%;
}
.tools label {
  flex-wrap: nowrap;
  position: relative;
  max-inline-size: 100%;
  min-inline-size: 0;
}
.tools label svg {
  position: absolute;
  inset-inline-start: 0.85rem;

  color: var(--text-muted);
}
.tools svg,
.meta svg {
  inline-size: 1.1rem;
  block-size: 1.1rem;
  stroke: currentColor;
  fill: none;
  stroke-width: 1.8;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.archive .tools label input[type="search"] {
  font: inherit;
  color: var(--text);
  background: var(--surface);
  padding: 0.55rem 0.8rem 0.55rem 2.4rem;
  inline-size: min(19rem, 100%);
  border: 1px solid var(--border-strong);
  border-radius: var(--radius-lg);
}
input::placeholder {
  color: var(--text-muted);
}
input:focus-visible {
  outline: 2px solid var(--focus);
  outline-offset: 2px;
}
.articles {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 1.2rem;
}
article a {
  display: block;
  color: var(--text);
  padding: 1.4rem;
  block-size: 100%;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: var(--radius-xl);
  text-decoration: none;
}
article a:hover {
  border-color: var(--accent-fill);
  box-shadow: var(--shadow-2);
}
article a:hover h3,
.meta svg,
.meta strong,
.art {
  color: var(--accent-ink);
}
.meta {
  font-size: var(--text-sm);
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}
.meta svg {
  margin-inline-start: auto;
}
h3 {
  margin: 0.85rem 0 0.6rem;
  font-size: var(--text-xl);
  letter-spacing: var(--tracking-snug);
  line-height: 1.26;
  text-wrap: pretty;
}
article p {
  margin: 0;
  font-size: var(--text-base);
  color: var(--text-muted);
  line-height: 1.55;
}
.feature {
  grid-column: 1/-1;
}
.feature a {
  position: relative;
  padding: 2rem;
  padding-inline-end: 32%;
  background: linear-gradient(115deg, var(--surface), var(--accent-soft));
  overflow: clip;
}
.feature h3 {
  font-size: clamp(1.55rem, 3vw, 2.1rem);
  letter-spacing: -0.03em;
}
.feature p {
  font-size: var(--text-md);
}
.feature .meta svg {
  display: none;
}
.art {
  position: absolute;
  inset-inline-end: 0;
  inset-block: 0;
  inline-size: 32%;
  block-size: 100%;
}
nav,
.more {
  justify-content: center;
  margin-block: 2rem;
  gap: 0.4rem;
}
nav a {
  min-inline-size: 2.5rem;
  text-align: center;
  padding: 0.5rem;
  border-radius: var(--radius-md);
  color: var(--text);
  text-decoration: none;
}
nav a:hover {
  background: var(--surface-2);
}
nav a[aria-current] {
  background: var(--accent-fill);
  color: var(--on-accent);
}
.prose {
  color: var(--text-muted);
  font-size: var(--text-sm);
  margin-block-start: 2rem;
}
@media (max-width: 60rem) {
  .articles {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
@media (max-width: 42rem) {
  .articles {
    grid-template-columns: minmax(0, 1fr);
  }
  .art {
    display: none;
  }
  .feature a {
    padding: 1.35rem;
  }
  .actions {
    inline-size: 100%;
  }
  .tools label {
    flex: 1 1 10rem;
  }
  .archive .tools label input[type="search"] {
    inline-size: 100%;
  }
}
@media (max-width: 19rem) {
  article a,
  .feature a {
    padding: 0.65rem;
  }
  .actions label {
    flex-basis: 100%;
  }
}
</style>
