<script setup lang="ts">
import { LOCALES, messages } from "../../../i18n/index.ts";
import { useSite } from "../composables.ts";
import IndustryMenu from "./IndustryMenu.vue";
import Icon from "./Icon.vue";
import Logo from "./Logo.vue";
import SearchBox from "./SearchBox.vue";

const { m, href, locale, fm, signUp } = useSite();

const navLabel = (to: string) => m.value.nav.find((n) => n.href === to)?.label;
interface Alt {
  lang: string;
  url: string;
}
function switchUrl(l: (typeof LOCALES)[number]): string {
  const alts = (fm.value["alternates"] as Alt[] | undefined) ?? [];
  const hit = alts.find((a) => a.lang === messages[l].htmlLang);
  if (hit) return hit.url;
  // An untranslated page: its English text lives at the unprefixed address, and another language has
  // no page of its own for it, so that language's home page.
  if (l === "en") return fm.value["fallback"] === true ? String(fm.value["pagePath"]) : "/";
  return `/${l}/`;
}
</script>

<template>
  <header
    class="site-header"
    :class="{ 'studio-header': fm.layout === 'home', 'catalog-header': fm.layout === 'industry' }"
  >
    <div class="wrap bar">
      <a class="logo-link" :href="href('/')" :aria-label="m.ui.home"
        ><Logo :size="fm.layout === 'home' ? 28 : 26"
      /></a>
      <nav class="main-nav" :aria-label="m.ui.mainNav">
        <template v-if="fm.layout === 'home'">
          <a href="#apps">{{ navLabel("/apps/") }}</a>
          <IndustryMenu />
          <a href="#assistant">{{ navLabel("/assistant/") }}</a>
          <a href="#pricing">{{ navLabel("/pricing/") }}</a>
          <a :href="href('/docs/')">{{ navLabel("/docs/") }}</a>
        </template>
        <template v-for="n in fm.layout === 'home' ? [] : m.nav" :key="n.href">
          <a :href="href(n.href)">{{ n.label }}</a>
          <IndustryMenu v-if="n.href === '/apps/'" />
        </template>
      </nav>
      <SearchBox class="header-search" />
      <a class="icon-btn search-link" :href="href('/search/')" :aria-label="m.ui.search"
        ><Icon name="search" :size="18"
      /></a>
      <details class="lang">
        <summary :aria-label="m.ui.language">
          <span aria-hidden="true">{{ locale.toUpperCase() }}</span>
        </summary>
        <ul>
          <li v-for="l in LOCALES" :key="l">
            <a
              :href="switchUrl(l)"
              :hreflang="messages[l].htmlLang"
              :lang="messages[l].htmlLang"
              :aria-current="l === locale ? 'true' : undefined"
              >{{ messages[l].langName }}</a
            >
          </li>
        </ul>
      </details>
      <button class="icon-btn theme-toggle" type="button" :aria-label="m.ui.theme" hidden>
        <Icon class="when-light" name="moon" :size="18" />
        <Icon class="when-dark" name="sun" :size="18" />
      </button>
      <div v-if="signUp" class="head-cta">
        <!-- The sign-up app is not a page of this site: `target` keeps the router of the site
             from taking the click for one of its own pages. `#sign-in` opens its sign-in form. -->
        <a class="btn ghost" href="/app/#sign-in" target="_self">{{ m.ui.signIn }}</a>
        <a class="btn primary" href="/app/" target="_self">{{ m.ui.tryFree }}</a>
      </div>
      <details class="menu">
        <summary :aria-label="m.ui.menu"><Icon name="menu" :size="20" /></summary>
        <div class="menu-panel">
          <SearchBox id="q-menu" />
          <div class="menu-links">
            <template v-for="n in m.nav" :key="n.href">
              <a :href="href(n.href)">{{ n.label }}</a>
              <a v-if="n.href === '/apps/'" lang="en" href="/industries/">Industries</a>
            </template>
          </div>
          <!-- A narrow screen has no room for the two in the bar, so they are here. -->
          <div v-if="signUp" class="menu-cta">
            <a class="btn" href="/app/#sign-in" target="_self">{{ m.ui.signIn }}</a>
            <a class="btn primary" href="/app/" target="_self">{{ m.ui.tryFree }}</a>
          </div>
        </div>
      </details>
    </div>
  </header>
</template>
