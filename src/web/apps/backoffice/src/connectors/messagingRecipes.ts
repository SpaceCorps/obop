import { t } from "@obop/ui";
import type { ModelInfo } from "../data.tsx";
import type { Provider } from "./model.ts";

export const PROVIDER_EXTENSIONS = [
  "discord_connector",
  "telegram_connector",
  "whatsapp_connector",
  "instagram_connector",
] as const;
export type MessagingExtension = (typeof PROVIDER_EXTENSIONS)[number];
export const extensionName: Record<MessagingExtension, string> = {
  discord_connector: "Discord",
  telegram_connector: "Telegram",
  whatsapp_connector: "WhatsApp",
  instagram_connector: "Instagram",
};
export const providerExtension = (model: string) =>
  PROVIDER_EXTENSIONS.find((id) => model.startsWith(`${id}_`));
export const extensionDocs: Record<MessagingExtension, string> = {
  discord_connector: "https://docs.discord.com/developers/resources/message",
  telegram_connector: "https://core.telegram.org/bots/api",
  whatsapp_connector: "https://developers.facebook.com/documentation/business-messaging/whatsapp/",
  instagram_connector:
    "https://developers.facebook.com/documentation/business-messaging/instagram-messaging/",
};
export type RecipeKind =
  | "inbox"
  | "participants"
  | "publicIn"
  | "publicOut"
  | "manual"
  | "handoff"
  | "receipt";
export type MessagingRecipe = {
  extension: MessagingExtension;
  kind: RecipeKind;
  provider: "webhook_in" | "webhook_out";
  model: string;
  fields: string[];
  values: Record<string, string>;
  plaintext: string[];
  role: string;
  endpoint?: string;
};
export const recipeTitle = (kind: RecipeKind) => {
  switch (kind) {
    case "inbox":
      return t("Receive messages");
    case "participants":
      return t("Receive observed participants");
    case "publicIn":
      return t("Receive opted-in public messages");
    case "publicOut":
      return t("Mirror approved public messages");
    case "manual":
      return t("Send approved messages");
    case "handoff":
      return t("Run approved module handoffs");
    case "receipt":
      return t("Receive handoff receipts");
  }
};
export function messagingRecipes(extension: MessagingExtension): MessagingRecipe[] {
  const make = (
    kind: RecipeKind,
    suffix: string,
    inbound: boolean,
    fields: string[],
    role: string,
    action?: string,
    plaintext: string[] = [],
    endpoint?: string,
  ): MessagingRecipe => {
    const model = `${extension}_${suffix}`;
    return {
      extension,
      kind,
      provider: inbound ? "webhook_in" : "webhook_out",
      model,
      fields,
      role: `${extension}.${role}`,
      values: inbound ? { target_model: model, mapping: "" } : { events: `${model}.${action}` },
      plaintext: plaintext.map((f) => `${model}.${f}`),
      endpoint,
    };
  };
  const rows = [
    make(
      "inbox",
      "message",
      true,
      [
        "event_key",
        "external_event_id",
        "source_channel",
        "origin",
        "sender_id",
        "sender_name",
        "content",
      ],
      "ingest",
    ),
    make(
      "participants",
      "participant",
      true,
      [
        "identity_key",
        "origin",
        "source_scope",
        "external_author_id",
        "display_name",
        "first_seen_on",
      ],
      "ingest",
    ),
    make(
      "manual",
      "outbound",
      false,
      ["number", "route_key", "state", "content"],
      "reader",
      "approve",
      ["content"],
      "/obop/out",
    ),
    make(
      "handoff",
      "handoff",
      false,
      [
        "number",
        "source_message",
        "target_module",
        "target_record",
        "subject",
        "summary",
        "priority",
        "state",
      ],
      "reader",
      "approve",
      ["subject", "summary"],
      "/obop/handoff",
    ),
    make(
      "receipt",
      "handoff_receipt",
      true,
      [
        "receipt_key",
        "handoff_number",
        "source_message",
        "target_module",
        "target_record",
        "target_reference",
      ],
      "receipt_publisher",
    ),
  ];
  if (extension === "discord_connector" || extension === "telegram_connector") {
    const fields = ["event_key", "source_channel", "origin", "sender_name", "content"];
    rows.splice(
      2,
      0,
      make("publicIn", "public_message", true, fields, "publisher"),
      make(
        "publicOut",
        "public_message",
        false,
        fields,
        "reader",
        "create",
        ["sender_name", "content"],
        "/obop/out",
      ),
    );
  }
  return rows;
}
export function recipeAllowed(
  recipe: MessagingRecipe,
  models: Map<string, ModelInfo>,
  provider?: Provider,
  isAdmin = false,
): boolean {
  const m = models.get(recipe.model)?.model;
  return (
    !!m &&
    !!models.get("connection")?.model.can_create &&
    !!provider?.enabled &&
    (isAdmin || provider.users_may_use) &&
    (recipe.provider !== "webhook_in" || m.can_create) &&
    recipe.fields.every((name) => m.fields.some((f) => f.name === name))
  );
}
/** Only the exact reviewed content fields get a per-field override, never a data-class override. */
export function recipeFieldPolicy(
  recipe: MessagingRecipe | undefined,
  approved: boolean,
): Record<string, string> {
  return recipe && approved
    ? Object.fromEntries(recipe.plaintext.map((field) => [field, "allow"]))
    : {};
}
