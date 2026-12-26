---
title: "KI-Agenten"
description: "So richten Sie KI-Agenten für obop ein: das Agentenmodell, Tokens mit eingeschränkten Berechtigungen, maskierte personenbezogene Daten und Genehmigungen, mit denen ein Mensch bei den genehmigungspflichtigen Schritten die Kontrolle behält."
lead: "Für obop sind KI-Agenten vollwertige Benutzer, deren Rechte bewusst begrenzt sind. Diese Seite erklärt das Modell; die nächsten Seiten zeigen, wie Sie einen Agenten einrichten."
---

Dieser Abschnitt handelt von Agenten, die Sie von außen verbinden. obop hat auch einen eigenen Assistenten im Backoffice, der kein Token braucht: siehe [Den KI-Assistenten benutzen](/docs/assistant/).

## Das Agentenmodell

Ein **Agent** ist alles, was mit einem Agent-Token auf obop zugreift: ein MCP-Client wie Claude Desktop oder Cursor, ein Skript, das die REST-API aufruft, oder die Kommandozeile. Agenten arbeiten mit denselben Datensätzen und denselben Befehlen wie Menschen. Vier Regeln machen das sicher.

1. **Eingeschränkt.** Ein Agent-Token trägt eine Liste von Berechtigungsgruppen (seine _Scopes_). Es kann die Rechte seines Eigentümers nur einschränken, nie erweitern. Eine Gruppe, die der Eigentümer nicht hat, wird abgelehnt.
2. **Maskiert.** Personenbezogene Daten kommen als Platzhalter wie `EMAIL_1` zurück. Felder mit Finanzdaten, Personaldaten und besonderen Kategorien personenbezogener Daten werden zurückgehalten. Ein Agent kann trotzdem mit Datensätzen arbeiten und Platzhalter zurückgeben, sieht aber nie die echten Werte. Siehe [Maskierungs-Tokens](/docs/agents/masking/).
3. **Vorschlagen, nicht ausführen.** Gewöhnliche Aktionen kann ein Agent innerhalb seiner Scopes ausführen. Befehle, die als genehmigungspflichtig gekennzeichnet sind (zum Beispiel eine Rechnung buchen, eine Zahlung erstatten, etwas veröffentlichen oder einen Datensatz löschen), kann er nur _vorschlagen_. Der Server liefert eine Plan-ID zurück und ändert nichts. Eine Person genehmigt den Plan. Siehe [Der Genehmigungsablauf](/docs/agents/approvals/).
4. **Derselbe Eingang.** REST, MCP und die CLI laufen über einen gemeinsamen Dispatcher. Für einen Agenten gelten also genau dieselben Berechtigungen, dieselbe Maskierung und dieselben Genehmigungen, egal auf welchem Weg er sich verbindet.

## Drei Wege, sich zu verbinden

| Schnittstelle | Wann sie passt                                                                                                   | Seite                                     |
| ------------- | ---------------------------------------------------------------------------------------------------------------- | ----------------------------------------- |
| MCP           | Ein MCP-Client (Claude Desktop, Claude Code, Cursor, VS Code, Windsurf und andere) soll obop als Tools aufrufen. | [Über MCP verbinden](/docs/agents/mcp/)   |
| REST          | Ein Skript oder Dienst ruft HTTP-Endpunkte auf.                                                                  | [Die REST-API nutzen](/docs/agents/rest/) |
| CLI           | Eine Shell oder ein Cron-Job ruft `obop call` auf.                                                               | [Die CLI nutzen](/docs/agents/cli/)       |

## Einrichtung in fünf Schritten

1. Legen Sie fest, was der Agent tun soll und welche Gruppen er dafür braucht. Weniger ist besser.
2. [Erstellen Sie ein Agent-Token](/docs/agents/tokens/) mit genau diesen Scopes.
3. Verbinden Sie den Agenten über [MCP](/docs/agents/mcp/), [REST](/docs/agents/rest/) oder die [CLI](/docs/agents/cli/).
4. Probieren Sie zuerst einen harmlosen Lesezugriff, dann eine genehmigungspflichtige Änderung, und genehmigen Sie sie als Person.
5. Lesen Sie [Empfehlungen zur Sicherheit](/docs/agents/safety/), bevor Sie das Token an etwas weitergeben, das unbeaufsichtigt läuft.

## Was es heute gibt und was nicht

- Gebaut: Tokens mit eingeschränkten Berechtigungen und die Seite zum Erstellen und Widerrufen, Maskierung und Wiederherstellung der Werte, Pläne zur Genehmigung und die Seite „Genehmigungen“, MCP über stdio und über HTTP unter `/mcp`, REST und die CLI.
- Gebaut, aber nur mit unserem eigenen Testclient und automatisierten Tests ausprobiert, nicht mit Claude Desktop, claude.ai oder Claude Code: die Anmeldung im Browser (OAuth) für MCP-Clients.
- Noch nicht gebaut: ein Ablaufdatum, das Sie für ein Agent-Token festlegen können, und ein Weg, auf dem ein Administrator das Token einer anderen Person widerruft. Jede Person widerruft ihre eigenen unter _Anpassen, Sicherheit, Agent-Tokens_; eine App, die über die Anmeldung im Browser verbunden wurde, wird unter _Anpassen, Sicherheit, Verbundene Apps_ widerrufen.

Beispiele für Prompts und Abläufe finden Sie unter [Beispiel-Workflows](/docs/agents/workflows/), bei Problemen unter [Fehlerbehebung](/docs/agents/troubleshooting/).
