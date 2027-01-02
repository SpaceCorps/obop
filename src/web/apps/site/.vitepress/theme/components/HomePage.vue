<script setup lang="ts">
import { useSite, GITHUB } from "../composables.ts";
import { servers } from "../../../data/pricing.ts";
import AppsGrid from "./AppsGrid.vue";
import AssistantDemo from "./AssistantDemo.vue";

const { m, href, locale, signUp } = useSite();
const journey = [
  ["Lead", "Someone asks about a warehouse pilot. You add it in CRM."],
  ["Quote", "Sales uses the same contact and products to prepare the quote."],
  ["Order", "The customer accepts. Confirm the order and create a draft invoice."],
  ["Invoice", "A person checks the amount and approves the invoice before posting."],
];
const ownership = [
  [
    "Your own database",
    "One per business, on PostgreSQL or SQLite. Export lists to CSV and back up when you like.",
    "/docs/getting-started/",
  ],
  [
    "Open source",
    "Read it, run it, change it. The server is written in Rust and licensed under AGPL-3.0-only.",
    GITHUB,
  ],
  [
    "Four ways in",
    "Web app, REST API, MCP and command line. The same actions and the same rules in each.",
    "/platform/",
  ],
  [
    "Room for your own apps",
    "Describe an app in a single file and upload it. obop checks the file and builds the forms and views.",
    "/marketplace/",
  ],
] as const;
</script>
<template>
  <div class="front">
    <section class="studio">
      <div class="studio-photo">
        <img
          src="/home/studio.webp"
          srcset="/home/studio-small.webp 1000w, /home/studio.webp 1983w"
          sizes="(max-width: 35rem) 35rem, (min-width: 96rem) 96rem, 100vw"
          fetchpriority="high"
          alt=""
        />
      </div>
      <div class="studio-copy">
        <h1>{{ m.home.titleA }}<br />{{ m.home.titleB }}</h1>
        <p>{{ m.home.lead }}</p>
        <div class="studio-links">
          <a v-if="signUp" class="btn primary large" href="/app/" target="_self">{{
            m.ui.tryFree
          }}</a>
          <a
            :class="['btn', 'large', signUp ? 'text-link' : 'primary']"
            :href="href('/docs/getting-started/')"
            >{{ m.home.ctaPrimary }}</a
          >
        </div>
      </div>
    </section>
    <section id="apps" class="front-section paper">
      <div class="front-wrap">
        <div class="front-intro">
          <h2>{{ m.home.appsTitle }}</h2>
          <p>{{ m.home.appsSub }}</p>
        </div>
        <AppsGrid />
        <div class="browse-links">
          <a class="btn large text-link" :href="href('/apps/')">{{ m.home.ctaSecondary }}</a>
          <a class="btn large text-link" href="/industries/" lang="en">Browse all industries →</a>
        </div>
      </div>
    </section>
    <section id="platform" class="journey" lang="en">
      <div class="packing">
        <picture>
          <source
            media="(max-width: 47.5rem) and (max-resolution: 1dppx)"
            srcset="/home/packing-small.webp"
          />
          <img src="/home/packing.webp" width="1962" height="801" loading="lazy" alt="" />
        </picture>
        <div>
          <h2>Write it once.<br />Let it flow.</h2>
        </div>
      </div>
      <ol class="front-wrap">
        <li v-for="[title, body] in journey" :key="title">
          <h3>{{ title }}</h3>
          <p>{{ body }}</p>
        </li>
      </ol>
    </section>
    <section id="assistant" class="front-section mist">
      <div class="front-wrap front-pair">
        <div class="front-copy">
          <h2>{{ m.home.assistantTitle }}</h2>
          <p>{{ m.home.assistantBody }}</p>
          <AssistantDemo controls />
          <p class="model-note">{{ m.home.assistantTicks.at(-1) }}</p>
          <a :href="href('/assistant/')">{{ m.home.assistantCta }}</a>
        </div>
        <div>
          <AssistantDemo />
          <details class="real-screen">
            <summary>{{ m.home.mockCaption }}</summary>
            <figure>
              <img
                :src="`/pictures/assistant/chat.${locale}.png`"
                :alt="m.home.assistantAlt"
                width="640"
                height="880"
                loading="lazy"
              />
              <figcaption>{{ m.home.assistantCaption }}</figcaption>
            </figure>
          </details>
        </div>
      </div>
    </section>
    <section class="front-section paper">
      <div class="front-wrap front-pair">
        <div class="privacy-card" lang="en">
          <div class="privacy-toggle" role="group" aria-label="Who is looking">
            <button type="button" aria-pressed="true">You</button
            ><button type="button" aria-pressed="false">An AI agent</button>
          </div>
          <dl aria-live="polite">
            <div
              v-for="[label, plain, masked] in [
                ['Name', 'Anna Lind', 'NAME_2'],
                ['Email', 'anna@example.com', 'EMAIL_1'],
                ['Tax ID', 'SE 000000-0000', 'withheld'],
              ]"
              :key="label"
            >
              <dt>{{ label }}</dt>
              <dd>
                <span>{{ plain }}</span
                ><code>{{ masked }}</code>
              </dd>
            </div>
          </dl>
        </div>
        <div class="front-copy">
          <h2>{{ m.home.pillars[1]?.title }}</h2>
          <p>{{ m.home.pillars[1]?.body }}</p>
          <a :href="href('/docs/agents/mcp/')">{{ m.discovery.mcp }}</a>
        </div>
      </div>
    </section>
    <section id="open" class="front-section">
      <div class="front-wrap ownership">
        <h2>{{ m.home.openTitle }}</h2>
        <div lang="en">
          <article v-for="[title, body, to] in ownership" :key="title">
            <h3>
              <a :href="href(to)">{{ title }}</a>
            </h3>
            <p>{{ body }}</p>
          </article>
        </div>
      </div>
    </section>
    <section id="pricing" class="front-section paper">
      <div class="front-wrap front-pair">
        <div class="self-host">
          <h2>{{ locale === "en" ? "Free on your own server" : m.pricing.plans[0]?.name }}</h2>
          <span>{{ m.pricing.plans[0]?.price }}</span>
          <p>
            {{
              locale === "en"
                ? "The whole project, every app, for as many years as you like."
                : m.pricing.plans[0]?.blurb
            }}
          </p>
          <a class="btn primary large" :href="href('/docs/getting-started/')">{{
            m.home.ctaPrimary
          }}</a>
          <div class="on-prem">
            <h3>{{ m.pricing.onPrem }}</h3>
            <p>{{ m.pricing.onPremBody }}</p>
            <a :href="href('/contact/#on-premises')">{{ m.pricing.onPremCta }} →</a>
          </div>
        </div>
        <div class="hosted">
          <h3>{{ locale === "en" ? "Hosted for you, planned" : m.home.pricingTitle }}</h3>
          <p>{{ m.home.pricingSub }}</p>
          <dl>
            <div v-for="server in servers(m)" :key="server.name">
              <dt>
                <span>{{ server.name }}</span>
                <small>{{ server.credits }} {{ m.pricing.tokens }}</small>
              </dt>
              <dd>
                <span v-for="offer in server.offers" :key="offer.kind">
                  {{ offer.label }} <strong>{{ offer.price }}</strong>
                </span>
              </dd>
            </div>
          </dl>
          <p class="model-note">{{ m.home.pricingFine }}</p>
          <a :href="href('/pricing/')">{{ m.home.pricingCta }}</a>
        </div>
      </div>
    </section>
    <section id="faq" class="front-section">
      <div class="front-wrap">
        <h2>{{ m.home.faqTitle }}</h2>
        <details v-for="f in m.home.faq" :key="f.q">
          <summary>{{ f.q }}</summary>
          <p>{{ f.a }}</p>
        </details>
      </div>
    </section>
    <section class="dusk">
      <img
        src="/home/dusk.webp"
        srcset="/home/dusk-small.webp 1000w, /home/dusk.webp 1962w"
        sizes="(max-width: 47.5rem) 55rem, (min-width: 96rem) 96rem, 100vw"
        width="1962"
        height="801"
        loading="lazy"
        alt=""
      />
      <div class="front-wrap">
        <h2 v-if="locale === 'en'">Take a breath.<br />Then take a look.</h2>
        <h2 v-else>{{ m.home.ctaTitle }}</h2>
        <a v-if="signUp" class="btn large light" href="/app/" target="_self">{{ m.ui.tryFree }}</a>
        <a v-else class="btn large light" :href="href('/docs/getting-started/')">{{
          m.home.ctaButton
        }}</a>
      </div>
    </section>
    <component :is="'script'" type="module" src="/site/home.js" />
  </div>
</template>
