declare module "*?raw" {
  const text: string;
  export default text;
}

// Style sheets imported for their effect.
declare module "*.css";

declare module "*.png" {
  const url: string;
  export default url;
}

// `import.meta.glob`, for the lazy language catalogues and the registrations of extensions.ts (the
// app does not pull in vite/client).
interface ImportMeta {
  glob(pattern: string, options: { eager: true; import?: string }): Record<string, unknown>;
  glob(pattern: string, options?: { import?: string }): Record<string, () => Promise<unknown>>;
}

declare module "*?worker&url" {
  const url: string;
  export default url;
}
