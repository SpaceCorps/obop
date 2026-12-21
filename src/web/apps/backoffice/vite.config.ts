import { fileURLToPath } from "node:url";
import { defineConfig } from "../../config/index.ts";

const workspace = fileURLToPath(new URL("../../..", import.meta.url));
// The guide imports docs/MODULES.md?raw from the repository documentation directory.
const docs = fileURLToPath(new URL("../../../../docs/", import.meta.url));

// Under a public site the back office is served from /admin/ (set OBOP_ADMIN_BASE=/admin/).
export default defineConfig({
  base: process.env.OBOP_ADMIN_BASE ?? "/",
  server: { fs: { allow: [workspace, docs] } },
});
