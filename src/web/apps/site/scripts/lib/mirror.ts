import { BOOKING_URL } from "../../data/booking.ts";
import { servers, rates, additions } from "../../data/pricing.ts";
import type { Messages } from "../../i18n/types.ts";
import { appName, type App } from "./apps.ts";

export function bookingLink(p: Messages["pricing"]) {
  return `[${p.onPremCta}](${BOOKING_URL}) · Google Calendar`;
}

function onPremises(p: Messages["pricing"]) {
  return [`### ${p.onPrem}`, "", p.onPremBody, "", bookingLink(p), ""];
}

/** Plain Markdown equivalents of the pages that are drawn from data (home, apps index, pricing). */
export function homeMirror(m: Messages, prefix: string, apps: App[], signUp: boolean): string {
  const h = m.home;
  const out: string[] = [];
  out.push(`**${h.titleA} ${h.titleB}**`, "", h.lead, "");
  out.push(
    ...(signUp ? [`- [${m.ui.tryFree}](/app/)`] : []),
    `- [${h.ctaPrimary}](${prefix}/docs/getting-started/)`,
    `- [${h.ctaSecondary}](${prefix}/apps/)`,
    "- [Industries](/industries/)",
    "",
  );
  out.push(`## ${h.appsTitle}`, "", h.appsSub, "");
  for (const a of apps) {
    out.push(
      `- [${a.name}](${prefix}/apps/${a.slug}/): ${m.apps.taglines[a.id] ?? a.tagline} (${a.builtin ? m.apps.status.available : m.apps.status.marketplace})`,
    );
  }
  out.push("", `## ${h.pillarsTitle}`, "", h.pillarsSub, "");
  for (const p of h.pillars) out.push(`### ${p.title}`, "", p.body, "", `*${p.tag}*`, "");
  out.push(`### ${h.flowLabel}`, "");
  h.flow.forEach((f, i) => out.push(`${i + 1}. **${f.title}.** ${f.body}`));
  out.push("", `## ${h.assistantTitle}`, "", h.assistantBody, "");
  for (const t of h.assistantTicks) out.push(`- ${t}`);
  out.push(
    "",
    `[${h.assistantCta}](${prefix}/assistant/)`,
    "",
    `[${m.discovery.mcp}](${prefix}/docs/agents/mcp/)`,
  );
  out.push("", `## ${h.marketTitle}`, "", h.marketBody, "");
  for (const t of h.marketTicks) out.push(`- ${t}`);
  out.push("", `## ${h.stepsTitle}`, "");
  h.steps.forEach((s, i) => out.push(`${i + 1}. **${s.title}.** ${s.body}`));
  out.push("", `## ${h.openTitle}`, "", h.openBody, "");
  for (const p of h.openPoints) out.push(`- **${p.title}.** ${p.body}`);
  out.push("", `## ${h.pricingTitle}`, "", h.pricingSub, "");
  const own = m.pricing.plans[0]!;
  out.push(`- **${own.name}** · ${own.price}. ${own.blurb}`);
  for (const s of servers(m))
    out.push(
      `- **${s.name}** · ${s.credits} ${m.pricing.tokens} · ${s.offers.map((o) => o.label + " " + o.price).join(" · ")}`,
    );
  out.push("", `*${h.pricingFine}*`, "", `[${h.pricingCta}](${prefix}/pricing/)`, "");
  out.push(...onPremises(m.pricing), `## ${h.faqTitle}`, "");
  for (const f of h.faq) out.push(`### ${f.q}`, "", f.a, "");
  out.push(
    `## ${h.ctaTitle}`,
    "",
    h.ctaBody,
    "",
    `[${h.ctaButton}](${prefix}/docs/getting-started/)`,
    "",
  );
  return out.join("\n");
}

/** The apps index as the page shows it: the built-in apps ("Ready to use"), then the rest by category. */
export function appsIndexMirror(m: Messages, prefix: string, apps: App[], locale: string): string {
  const link = (a: App) =>
    `- [${appName(a, locale)}](${prefix}/apps/${a.slug}/): ${m.apps.taglines[a.id] ?? a.tagline}`;
  const out: string[] = [m.apps.lead, "", `## ${m.apps.store.ready}`, ""];
  for (const a of apps.filter((x) => x.builtin)) out.push(link(a));
  out.push("", `## ${m.apps.store.more}`, "");
  const cats = Object.keys(m.apps.categories) as (keyof Messages["apps"]["categories"])[];
  for (const c of cats) {
    const list = apps.filter((a) => !a.builtin && a.category === c);
    if (list.length === 0) continue;
    out.push(`### ${m.apps.categories[c]}`, "");
    for (const a of list) out.push(link(a));
    out.push("");
  }
  return out.join("\n");
}

export function pricingMirror(m: Messages): string {
  const p = m.pricing;
  const period = p.plans[1]!.period;
  const out = [
    p.lead,
    "",
    `## ${p.selfHostTitle} · ${p.plans[0]!.price}`,
    "",
    p.selfHostBody,
    "",
    `[${m.discovery.question}](/apps/crm/#lead-to-invoice)`,
    ...(m.htmlLang === "en"
      ? [
          "",
          "[Try the CRM with Docker Compose and PostgreSQL](/blog/self-hosting-obop-docker-postgresql/)",
        ]
      : []),
    "",
    `[${p.cta}](/docs/getting-started/)`,
    "",

    `### ${p.ownAI}`,
    "",
    p.ownBody,
    "",
    `[${p.ownGuide}](/docs/assistant/)`,
    "",
    `## ${p.hosted}`,
    "",
    `*${p.plannedBadge}*`,
    "",
    p.vmGuide,
    p.hostedLead,
    "",
    `### ${p.serverTitle}`,
    "",
    p.basis,
    p.usage,
    "",
  ];
  for (const s of servers(m)) {
    out.push(
      `- **${s.name}** · ${p.team} ${s.team} · ${p.traffic} ${s.traffic} · ${p.coverage} ≈ ${Math.floor(s.credits / rates.regular)} · ${s.storage} NVMe · ${s.credits} ${p.tokens}`,
    );
    for (const o of s.offers) {
      const specs = ` · ${o.vcpu} vCPU · ${o.ram} RAM`;
      out.push(`  - ${o.label} · ${o.price}${period} · ${p.perPerson} ${o.perPerson}${specs}`);
    }
  }
  out.push("", p.note, "", ...onPremises(p), `### ${p.aiTitle} (${p.optional})`, "", p.aiLead, "");
  for (const a of additions)
    out.push(
      `- ≈ ${Math.floor(a.credits / rates.regular)} ${p.more} · +${a.credits} ${p.tokens} · $${a.usd} (${p.oneTime})${a.discount ? ` · −${a.discount}%` : ""}`,
    );
  out.push(
    "",
    `## ${p.enterprise}`,
    "",
    p.custom,
    `[${m.footer.groups.flatMap((g) => g.links).find((l) => l.href === "/contact/")!.label}](/contact/)`,
    "",
    `## ${p.faqTitle}`,
    "",
  );
  for (const f of p.faq) out.push(`### ${f.q}`, "", f.a, "");
  return out.join("\n");
}
