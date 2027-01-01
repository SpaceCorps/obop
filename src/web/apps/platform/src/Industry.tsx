import catalog from "../../../../packages/industries.json";

const labels: Record<string, string> = {
  pos: "Point of Sale",
  projects: "Project",
  hr: "HR",
  field_service: "Field Service",
};

export function readIndustry(returning: boolean) {
  let slug = new URLSearchParams(location.search).get("industry");
  // Only resume a choice in this tab when an identity provider sent us back.
  if (!slug && returning) {
    try {
      slug = sessionStorage.getItem("obop-industry");
    } catch {
      /* Storage is optional. */
    }
  }
  return slug && Object.hasOwn(catalog, slug) ? (slug as keyof typeof catalog) : undefined;
}

export function rememberIndustry(slug: string | undefined) {
  try {
    if (slug) sessionStorage.setItem("obop-industry", slug);
    else sessionStorage.removeItem("obop-industry");
  } catch {
    /* Password sign-up still works without storage. */
  }
}

export type Choice = ReturnType<typeof readIndustry>;

export function Industry({ slug }: { slug: Choice }) {
  if (!slug) return null;
  const { name, apps } = catalog[slug];
  return (
    <p className="hint" lang="en">
      <strong>{name} trial</strong>
      <br />
      {[...new Set([...apps, "hr", "equipment"])]
        .map((id) => labels[id] ?? id.charAt(0).toUpperCase() + id.slice(1))
        .join(" · ")}
      {" · "}
      <a href="/industries/">Change industry</a>
    </p>
  );
}
