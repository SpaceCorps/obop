import { t } from "@obop/ui";
import type { App } from "../Chrome.tsx";
import { useData } from "../data.tsx";
import { href } from "../route.ts";
import { useProductDocsVisible } from "../productDocs.ts";
import { Button, Notice } from "../ui.tsx";
import type { Provider } from "./model.ts";
import {
  extensionDocs,
  extensionName,
  messagingRecipes,
  recipeAllowed,
  recipeTitle,
  type MessagingExtension,
  type MessagingRecipe,
} from "./messagingRecipes.ts";

/** A recipe starts only the normal Connectors wizard. It never creates or activates a connection by itself. */
export function MessagingSetup({
  app,
  extension,
  providers,
  isAdmin,
  onRecipe,
}: {
  app: App;
  extension: MessagingExtension;
  providers: Provider[];
  isAdmin: boolean;
  onRecipe: (recipe: MessagingRecipe) => void;
}) {
  const d = useData();
  const docsVisible = useProductDocsVisible();
  const recipes = messagingRecipes(extension).filter((recipe) => d.models.has(recipe.model));
  const link = (model: string) => href({ app: app.id, model });
  return (
    <div className="cx-stack">
      <h2>
        {extensionName[extension]} · {t("Setup")}
      </h2>
      <Notice tone="info">
        {t(
          "Install and configure the separate messaging bridge first. Installing this extension alone does not connect or send anything.",
        )}
      </Notice>
      <p>
        {t(
          "Use the existing Connectors catalogue to enable the native receive and send webhooks. Review permissions, consent and the privacy preview before connecting.",
        )}
      </p>
      <p>
        <a href={link("catalog")}>{t("Catalog")}</a>
        {" · "}
        <a href={extensionDocs[extension]} target="_blank" rel="noopener noreferrer">
          {t("Provider documentation")}
        </a>
        {docsVisible && (
          <>
            {" · "}
            <a
              href="https://github.com/SpaceCorps/obop/blob/main/docs/CONNECTOR-MESSAGING.md"
              target="_blank"
              rel="noopener noreferrer"
            >
              {t("Bridge setup guide")}
            </a>
          </>
        )}
      </p>
      <p>
        {t(
          "Create a registered channel and an explicit destination route. Public mirroring is off unless both the source and destination are approved.",
        )}
      </p>
      <p>
        {d.models.has(`${extension}_channel`) && (
          <a href={link(`${extension}_channel`)}>{t("Channels")}</a>
        )}
        {" · "}
        {d.models.has(`${extension}_route`) && (
          <a href={link(`${extension}_route`)}>{t("Routes")}</a>
        )}
      </p>
      <h3>{t("Connection recipes")}</h3>
      <p>
        {t(
          "Each recipe preselects only the necessary model, fields and event. You supply the endpoint and a dedicated signing secret.",
        )}
      </p>
      {recipes.map((recipe) => {
        const provider = providers.find((p) => p.id === recipe.provider);
        const enabled = recipeAllowed(recipe, d.models, provider, isAdmin);
        return (
          <section className="cx-choice" key={recipe.kind}>
            <div>
              <strong>{recipeTitle(recipe.kind)}</strong>
              <span className="hint block">
                <code>{recipe.provider}</code>
                {" · "}
                <code>{recipe.model}</code>
              </span>
              <span className="hint block">
                {recipe.values.events && <code>{recipe.values.events}</code>}
                {recipe.endpoint && (
                  <>
                    {" "}
                    · <code>{recipe.endpoint}</code>
                  </>
                )}
              </span>
              <span className="hint block">
                {t("Required role")}: <code>{recipe.role}</code>
              </span>
              <span className="hint block">{recipe.fields.join(", ")}</span>
              {!enabled && (
                <span className="hint block">
                  {t("Enable the native provider and grant the required model permissions first.")}
                </span>
              )}
            </div>
            <Button variant="primary" disabled={!enabled} onClick={() => onRecipe(recipe)}>
              {t("Connect a service")}
            </Button>
          </section>
        );
      })}
      <h3>{t("Optional integrations")}</h3>
      <dl className="cx-facts">
        {(
          [
            ["Helpdesk", "helpdesk_ticket"],
            ["CRM", "lead"],
            ["Observability", "observation_source"],
          ] as const
        ).map(([label, model]) => (
          <FragmentRow key={label} label={label} available={d.models.has(model)} />
        ))}
      </dl>
      <p className="hint">
        {t(
          "Optional modules are not installed automatically. Handoffs require separate scoped credentials and an approved staff action; metrics never contain private message text.",
        )}
      </p>
    </div>
  );
}
function FragmentRow({ label, available }: { label: string; available: boolean }) {
  return (
    <>
      <dt>{label}</dt>
      <dd>{available ? t("Available") : t("Unavailable or not permitted")}</dd>
    </>
  );
}
