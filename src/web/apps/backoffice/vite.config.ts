import { fileURLToPath } from "node:url";
import { defineConfig } from "../../config/index.ts";

const workspace = fileURLToPath(new URL("../../..", import.meta.url));
// The guide is the only file served from outside the workspace. Builds bundle it as text.
const guide = fileURLToPath(new URL("../../../../docs/MODULES.md", import.meta.url));

// Under a public site the back office is served from /admin/ (set OBOP_ADMIN_BASE=/admin/).
export default defineConfig({
  base: process.env.OBOP_ADMIN_BASE ?? "/",
  server: { fs: { allow: [workspace, guide] } },
});
