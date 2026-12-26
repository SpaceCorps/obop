---
title: "Plattform"
description: "So funktioniert die obop-Plattform: Instanzen mit einer Datenbank pro Unternehmen, Module und der Marktplatz, Berechtigungsgruppen, Datenklassen und Maskierung, Genehmigungen sowie die Schnittstellen MCP, REST und CLI."
lead: "Ein Programm, ein Datenmodell, vier Zugänge. Diese Seite erklärt, wie die Teile zusammenpassen."
eyebrow: "So funktioniert es"
---

## Eine Instanz pro Unternehmen

Jedes Unternehmen läuft in einer eigenen **Instanz** mit eigener Datenbank, eigenen Benutzern und eigener Adresse. Sie betreiben das Programm selbst: Ein `obop serve` ist eine Instanz. Dasselbe Programm hat einen zweiten Modus, eine Steuerungsebene (`obop platform serve`), über die sich Personen registrieren und eigene Instanzen anlegen; wer eine Instanz anlegt, wird ihr erster Administrator. SpaceCorps betreibt eine davon für die kostenlose Testphase (wählen Sie oben auf der Seite „Kostenlos testen“); kostenpflichtiges Hosting wird noch nicht angeboten. Siehe [Instanzen](/docs/concepts/instances/).

Als Speicher dient SQLite zum Ausprobieren und PostgreSQL für den Produktivbetrieb. Datensätze werden vorerst als JSON-Dokumente gespeichert; die Befehlsschicht prüft die Feldtypen, ein Schema-Manager ist geplant.

## Module sind Apps

Eine App ist ein **Modul**: eine Beschreibung von Modellen, Feldern, Berechtigungsgruppen und Workflow-Aktionen. Sechs integrierte Apps haben eine eigene Seite auf dieser Website (Kontakte, Produkte, CRM, Verkauf, Rechnungsstellung, Konnektoren). 24 weitere werden als Pakete mitgeliefert, 22 davon ebenfalls mit einer eigenen Seite. Sie fügen Apps mit einem Klick aus dem Marktplatz hinzu oder laden eine eigene Datei hoch.

Weil jedes Modul über eine gemeinsame Registry läuft, ist ein Kontakt in CRM, Verkauf und Rechnungsstellung derselbe Kontakt, und jedes Modul erhält dieselbe API, dieselben Oberflächen, Berechtigungen und Datenschutzregeln. Siehe [Apps und Module](/docs/concepts/apps-and-modules/) und die [Liste der Apps](/apps/).

## Marktplatz

Der Marktplatz ist ein statischer Host, der `index.json` und je Paket eine `obop.toml` ausliefert. Der mitgelieferte Katalog ist Teil des Programms; Sie können eine Instanz auch auf Ihren eigenen Host verweisen lassen. Jeder Download wird wie ein Upload geprüft. Siehe [Marktplatz](/marketplace/).

## Berechtigungen

Modelle, Felder und Aktionen geben an, welche Berechtigungsgruppe sie verlangen, zum Beispiel `crm.user` oder `invoicing.manager`. Personen sind Gruppen zugeordnet; ein Agent-Token hat einen Teil der Gruppen seines Eigentümers. Siehe [Berechtigungsgruppen](/docs/concepts/permission-groups/).

## Datenklassen und Maskierung

Für jedes Feld ist festgelegt, zu welcher Datenklasse es gehört (keine, öffentliches Verzeichnis, intern, vertrauliche Personaldaten, besondere Kategorie, Finanzdaten, Geheimnis) und ob es personenbezogene Daten enthält. Menschen sehen Werte im Rahmen ihrer Berechtigungen, außer in Feldern der Klasse „Geheimnis“, die nie ausgegeben werden. Agenten sehen personenbezogene Daten nur als Platzhalter und sensible Klassen gar nicht. Sie können einen Platzhalter zurückgeben, um sich auf einen Wert zu beziehen, ohne ihn zu sehen. Siehe [Datenklassen und Maskierung](/docs/concepts/data-classes-and-masking/).

## Workflows und Genehmigungen

Jede Statusänderung ist eine Aktion mit eigenem Namen. Eine Aktion kann eine strengere Gruppe und eine Genehmigung verlangen. Eine genehmigungspflichtige Aktion kann ein Agent nur vorschlagen: Der Server liefert einen Plan zurück und ändert nichts, bis eine Person ihn genehmigt. Auch das Löschen von Datensätzen schlagen Agenten nur vor. Siehe [Workflows und Genehmigungen](/docs/concepts/workflows-and-approvals/).

## Vier Zugänge, dieselben Befehle

| Schnittstelle | Für                       | Wie                                                                                                       |
| ------------- | ------------------------- | --------------------------------------------------------------------------------------------------------- |
| Web-App       | Menschen                  | Aus den Modulbeschreibungen erzeugt: Listen, Boards, Formulare.                                           |
| REST          | Skripte, Dienste, Agenten | `POST /api/{model}/{command}` mit einem Bearer-Token. [REST-Referenz](/docs/reference/rest-api/)          |
| MCP           | KI-Agenten                | `obop mcp` über stdio oder `/mcp` über HTTP, ein Tool pro Befehl. [Über MCP verbinden](/docs/agents/mcp/) |
| CLI           | Shells und Cron           | `obop call model command key=value`. [CLI-Referenz](/docs/reference/cli/)                                 |

Alle nutzen denselben Dispatcher, daher sind Berechtigungsprüfungen, Maskierung und Genehmigungen überall gleich.

## Was es (noch) nicht ist

Das sollten Sie wissen, bevor Sie sich festlegen:

- Über deklarative Pakete hinaus gibt es keine Stufen mit eigenem Code (keine WebAssembly-Komponenten, keine Remote-Apps). Ein App-Paket führt also keinen eigenen Code aus und kann keine Aufrufe anderer Systeme deklarieren, wohl aber berechnete Summen und Aktionen, die andere Datensätze in derselben Datenbank ändern.
- Nur manche Apps (zum Beispiel Spesen, Zeiterfassung, Dokumente, Dashboards und die Abwesenheitsanträge in Personal) beschränken, welche Datensätze eine Person sieht. CRM, Verkauf und Rechnungsstellung tun das nicht.
- Das Sicherheitsprotokoll erfasst zum Beispiel Ereignisse zu Konten, Anmeldungen, Sicherheitseinstellungen, Modulen und Unterschriften, ist aber kein Verlauf der Änderungen an den Geschäftsdaten.
- Den geplanten Export aller Daten eines Unternehmens gibt es noch nicht. Eine Liste lässt sich in der Web-App als CSV exportieren (bis zu 20.000 Datensätze), und `obop backup --plain` schreibt die Datensätze und hochgeladenen Dateien einer Datenbank in eine unverschlüsselte Datei (kurzlebige Werte wie Sitzungen fehlen; Geheimnisse bleiben versiegelt, aber wenn Sie `OBOP_SECRET_KEY` nicht gesetzt haben, steht der Schlüssel, den obop für sie erzeugt hat, in der Datei).
- Eine Steuerungsebene schaltet für die Instanzen, die sie anlegt, keine zeitgesteuerten Backups ein (wer eine Instanz selbst betreibt, kann sie einschalten).

Die [Roadmap](/roadmap/) zeigt, was gebaut ist und was nicht.
