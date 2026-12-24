import { fileURLToPath } from "node:url";
import { defineConfig } from "../../config/index.ts";

const workspace = fileURLToPath(new URL("../../..", import.meta.url));
// The guide imports docs/MODULES.md?raw from the repository documentation directory.
const docs = fileURLToPath(new URL("../../../../docs/", import.meta.url));

// Under a public site the back office is served from /admin/ (set OBOP_ADMIN_BASE=/admin/).
export default defineConfig({
  base: process.env.OBOP_ADMIN_BASE ?? "/",
  server: { fs: { allow: [workspace, docs] } },
  // `vp check` only reports type errors when lint.options.typeCheck is on (it needs typeAware). The
  // type-aware rules that only advise are off: they name 225 places, nearly all of them a stored value
  // that is turned into text on purpose.
  lint: {
    options: { typeAware: true, typeCheck: true },
    rules: {
      "typescript/no-base-to-string": "off",
      "typescript/no-meaningless-void-operator": "off",
      "typescript/no-misused-spread": "off",
      "typescript/no-redundant-type-constituents": "off",
      "typescript/unbound-method": "off",
    },
  },
});
