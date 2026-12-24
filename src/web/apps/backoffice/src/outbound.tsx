import { useEffect, useState } from "react";
import { Notice, t } from "@obop/ui";
import { call } from "./api.ts";
import { findField } from "./serverMessage.ts";

/**
 * Says at the top of a page about mail or connections that this instance calls nobody, and why
 * (`egress_policy.outbound`, D117): a free trial, or a server whose operator switched it off.
 * Nothing is asked for a person whose metadata does not hold the field, and nothing is shown while
 * the answer is not known: an action that is refused gives the same reason itself.
 */
export function OutboundNotice({ token }: { token: string }) {
  const [state, setState] = useState("on");
  const known = findField("egress_policy", "outbound") !== undefined;
  useEffect(() => {
    if (!known) return;
    let live = true;
    void call(token, "egress_policy.list").then((r) => {
      const row = r.kind === "ok" && Array.isArray(r.value) ? r.value[0] : undefined;
      if (live && row) setState(String((row as { outbound?: unknown }).outbound ?? "on"));
    });
    return () => {
      live = false;
    };
  }, [token, known]);
  if (state === "trial")
    return (
      <Notice tone="info" title={t("Not in a free trial")}>
        {t(
          "While it is a free trial, this instance sends no mail, calls no webhooks and connects to no other service. What you set up here is kept.",
        )}
      </Notice>
    );
  if (state === "off")
    return (
      <Notice tone="info" title={t("Switched off on this server")}>
        {t(
          "Whoever runs this server switched off mail, webhooks and connections to other services. What you set up here is kept.",
        )}
      </Notice>
    );
  return null;
}
