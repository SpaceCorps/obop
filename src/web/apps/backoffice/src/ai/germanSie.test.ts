// The German catalogue addresses the person as "Sie" (docs/brand/LOCALIZATION.md, section 3: formal
// "Sie", avoided where possible). The strings of the AI assistant said "du" and "dein" for a while,
// and the screens next to them said "Sie" (audit UI14). This reads the whole catalogue, so a new
// string that slips back into "du" is caught where it is made.
import { describe, expect, it } from "vite-plus/test";
import de from "../../locales/de/messages.json";

/** The pronouns of "du". `{dir}` and the like are placeholders, not words: they are cut out first. */
const DU = /\b(du|dich|dir|dein|deine|deinen|deinem|deiner|deines)\b/i;
/**
 * A sentence that begins with the imperative of "du" and goes on with another word ("Versuche es
 * erneut."). The verbs are those the app's texts use; a noun that looks the same ("Versuche",
 * "Frage" alone) has no word after it.
 */
const DU_IMPERATIVE =
  /(^|[.!?:;]\s+)(Versuche|Prüfe|Wähle|Lege|Gib|Klicke|Öffne|Stelle|Gehe|Melde|Wende|Warte|Beachte|Verwende|Nutze|Verbinde|Aktiviere|Deaktiviere|Bestätige|Überprüfe|Schließe|Speichere|Lade|Beschreibe|Trage|Füge|Erstelle|Ändere|Lösche|Starte|Bitte warte|Bitte versuche|Bitte prüfe)\s+\S/;

const words = (text: string) => text.replace(/\{[^}]*\}/g, "");

describe("the German catalogue of the back office", () => {
  const entries = Object.entries(de as Record<string, string>);

  it("never says du, dich, dir or dein: it says Sie", () => {
    const bad = entries.filter(([, v]) => DU.test(words(v))).map(([k, v]) => `${k} => ${v}`);
    expect(bad).toEqual([]);
  });

  it("does not begin a sentence with the imperative of du", () => {
    const bad = entries
      .filter(([, v]) => DU_IMPERATIVE.test(words(v)))
      .map(([k, v]) => `${k} => ${v}`);
    expect(bad).toEqual([]);
  });

  it("has the formal form in the strings of the assistant", () => {
    const at = (key: string) => (de as Record<string, string>)[key];
    expect(at("Waiting for your approval")).toBe("Wartet auf Ihre Genehmigung");
    expect(at("You said:")).toBe("Sie sagten:");
    expect(at("How much should your agents do for you?")).toBe(
      "Wie viel sollen Ihre Agenten für Sie übernehmen?",
    );
  });
});
