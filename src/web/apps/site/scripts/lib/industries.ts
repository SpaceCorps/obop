import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import type { App } from "./apps.ts";
import { SITE_ROOT, WORKSPACE } from "./paths.ts";

type Industry = { name: string; group: string; apps: string[] };
type Story = { title: string; steps: { app: string; text: string }[] };

const stepTitles: Record<string, string> = {
  equipment: "Check company equipment",
  inventory: "Check stock by location",
  purchase: "Review the purchase order",
  pos: "Take payment at the till",
  appointments: "Find a time on the calendar",
  planning: "Plan the week’s shifts",
  knowledge: "Share the instructions",
  projects: "Track outstanding tasks",
  timesheets: "Review time by task",
  expenses: "Check the expense claim",
  manufacturing: "Plan the production run",
  subscriptions: "Review recurring plans",
  accounting: "Check the journal entries",
  fleet: "Check the service history",
  field_service: "Assign the service visit",
};

export function industries(apps: App[]) {
  const catalog = JSON.parse(
    readFileSync(join(WORKSPACE, "packages/industries.json"), "utf8"),
  ) as Record<string, Industry>;
  const stories = JSON.parse(
    readFileSync(join(SITE_ROOT, "data/industry-stories.json"), "utf8"),
  ) as Record<string, Story>;
  const byId = new Map(apps.map((app) => [app.id, app]));
  return Object.entries(catalog).map(([slug, entry]) => {
    const story = stories[slug];
    if (!/^[a-z0-9-]+$/.test(slug) || story?.steps.length !== 3)
      throw new Error("Missing industry story for " + slug);
    const modules = entry.apps.map((id) => {
      const app = byId.get(id);
      if (
        !app ||
        app.builtin ||
        app.dependencies.some((d) => !byId.get(d.id)?.builtin && !entry.apps.includes(d.id))
      )
        throw new Error("Check industry dependencies for " + slug + " / " + id);
      return { id, name: app.name, href: "/apps/" + app.slug + "/", tagline: app.tagline };
    });
    const steps = story.steps.map((step) => {
      const path = "/pictures/industries/" + slug + "-" + step.app + ".png";
      const title = stepTitles[step.app];
      const app = modules.find((a) => a.id === step.app);
      if (!app || !step.text || !title || !existsSync(join(SITE_ROOT, "public", path)))
        throw new Error("Missing industry app or screenshot for " + slug + " / " + step.app);
      return { ...step, title, path, name: app.name };
    });
    if (new Set(steps.map((step) => step.app)).size !== steps.length)
      throw new Error("Duplicate industry step for " + slug);
    return {
      slug,
      href: "/industries/" + slug + "/",
      group: entry.group,
      name: entry.name,
      title: story.title,
      modules,
      steps,
    };
  });
}
