import { useCallback, useEffect, useRef, useState } from "react";
import { call } from "../api.ts";
import type { Health, NotLoadedPackage } from "./PackageHealth.tsx";
import { markTaken } from "./status.ts";
import type { Plan, Row } from "./types.ts";

/** Fill in what an older server does not send, so the page can rely on every field. */
export function normalize(r: Partial<Row> & { id: string }): Row {
  return {
    name: r.id,
    version: "",
    description: "",
    summary: "",
    source: "marketplace",
    author: "",
    authors: [],
    license: "",
    license_kind: "none",
    license_url: null,
    homepage: null,
    repository: null,
    documentation: null,
    support: null,
    keywords: [],
    categories: [],
    icon: "",
    maturity: "",
    requires_core: "*",
    compatible: true,
    dependencies: [],
    supported_modules: [],
    launcher: true,
    dependents: [],
    update_available: null,
    models: [],
    groups: [],
    ...r,
  } as Row;
}

export type Loaded = {
  installed: Row[];
  market: Row[];
  /** What the server has not loaded of what is installed (`module.not_loaded`). */
  health: Health;
  loading: boolean;
  error: string;
  /** Asks for the lists again; gives the installed modules when they could be read. */
  reload: () => Promise<Row[] | void>;
};

/** The answer of `module.not_loaded`; anything but a list is "it could not be checked". */
export function healthOf(r: Awaited<ReturnType<typeof call>>): Health {
  if (r.kind === "ok") {
    const rows = (r.value as { not_loaded?: NotLoadedPackage[] } | null)?.not_loaded;
    return Array.isArray(rows) ? { kind: "ok", rows } : { kind: "error", message: "" };
  }
  return { kind: "error", message: r.kind === "error" ? r.message : "" };
}

/** The installed modules, the marketplace and what is not loaded, loaded again after any change. */
export function useModules(token: string, enabled = true): Loaded {
  const [installed, setInstalled] = useState<Row[]>([]);
  const [market, setMarket] = useState<Row[]>([]);
  const [health, setHealth] = useState<Health>({ kind: "loading" });
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const seq = useRef(0);
  const reload = useCallback(async () => {
    const mine = ++seq.current;
    // What is not loaded is asked apart and shown when it comes. The server that answers it waits
    // for a change that is running in the same process (an upgrade is half way through, and the
    // list must not name a package it is changing), so the page must not wait for it: the
    // modules and the marketplace are shown as soon as they are there.
    const asked = call(token, "module.not_loaded");
    const [a, b] = await Promise.all([
      call(token, "module.list"),
      call(token, "marketplace_listing.list"),
    ]);
    if (mine !== seq.current) return;
    const rows = a.kind === "ok" ? markTaken((a.value as Row[]).map(normalize)) : undefined;
    if (rows) setInstalled(rows);
    // An unreachable marketplace must not hide what is installed.
    if (b.kind === "ok") setMarket((b.value as Row[]).map(normalize));
    setError(a.kind === "error" ? a.message : b.kind === "error" ? b.message : "");
    setLoading(false);
    const c = await asked;
    if (mine === seq.current) setHealth(healthOf(c));
    return rows;
  }, [token]);
  useEffect(() => {
    if (enabled) void reload();
  }, [reload, enabled]);
  return { installed, market, health, loading, error, reload };
}

/** What installing a marketplace package or an uploaded manifest would do (read-only). */
export async function preview(
  token: string,
  input: { id: string } | { manifest: string },
): Promise<{ plan: Plan } | { error: string }> {
  const r = await call(token, "module_plan.preview", input);
  if (r.kind === "ok") {
    const p = r.value as Plan;
    return {
      plan: { ...p, steps: p.steps ?? [], blockers: p.blockers ?? [], warnings: p.warnings ?? [] },
    };
  }
  return { error: r.kind === "error" ? r.message : "" };
}
