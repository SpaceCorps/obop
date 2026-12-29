---
title: "Der KI-Assistent"
description: "Der KI-Assistent im Backoffice von obop: was er kann, in welchen vier Stufen Sie festlegen, was er allein tun darf, was er nicht erreicht, was Ihre Instanz verlässt und wie Sie ihn mit Ihrem eigenen Schlüssel betreiben."
lead: "Fragen Sie in einfachen Worten nach Ihren eigenen Datensätzen, oder sagen Sie, was sich ändern soll. Sie bestimmen, wie viel er allein tun darf, und genehmigen kann nur ein Mensch."
eyebrow: "Im Backoffice"
---

Das Backoffice von obop hat einen KI-Assistenten. Er gehört wie alles andere in obop zur kostenlosen AGPL-3.0-only-Version. Er antwortet, sobald die Person, die die Instanz betreibt, ein KI-Modell mit ihm verbunden hat: siehe [Mit eigenem Schlüssel betreiben](#mit-eigenem-schlussel-betreiben).

## Der Stand heute

- Der Assistent ist neu. Wir haben ihn mit einem Skript getestet, das das KI-Modell ersetzt, noch nicht mit einem echten Modell.
- In der kostenlosen Testphase ist kein KI-Modell verbunden, dort antwortet der Assistent also nicht.
- Hosting-Tarife mit einem KI-Kontingent sind ein Vorschlag. Sie sind nicht beschlossen, werden nicht angeboten und nicht berechnet; siehe [Preise](/pricing/).

## Was er kann

Öffnen Sie ihn mit der Schaltfläche _KI-Assistent_ in der oberen Leiste oder mit Strg+J (Cmd+J auf einem Mac), und schreiben Sie, was Sie wissen möchten oder was geschehen soll.

<figure class="shot">
<img src="/pictures/assistant/chat.de.png" alt="Der Assistent im Backoffice. Eine Person fragt, welche Leads noch offen sind, und bekommt eine Liste mit vier Leads und ihrer Summe. Dann bittet sie um einen neuen Lead für ein Café, und eine Karte sagt, dass diese Änderung auf Genehmigung wartet." width="640" height="760" loading="lazy">
<figcaption>Das echte Backoffice mit Beispieldaten. Die Antworten in diesem Bild stammen aus einem Skript, nicht von einem KI-Modell.</figcaption>
</figure>

- **Er antwortet aus Ihren Datensätzen.** Fragen Sie, welche Leads noch offen sind und was sie zusammen wert sind. Namen und E-Mail-Adressen sieht er nur als Platzhalter, er kann also keinen Kontakt nach dem Namen suchen: Fragen Sie nach dem Titel eines Leads oder der Nummer eines Auftrags. Eine Zeile über der Antwort lässt sich öffnen und zeigt, welche Werkzeuge er benutzt hat.
- **Er legt Datensätze an und ändert sie.** Einen Kontakt, eine Aufgabe, ein Angebot. Wie viel davon geschieht, ohne dass er Sie fragt, entscheiden Sie, siehe unten.
- **Er nutzt dieselben Befehle wie Sie.** Jede App bringt ihre Befehle mit, der Assistent kann also auch mit einer neuen App arbeiten.
- **Er hat Ihre Berechtigungen und nie mehr.** Eine App oder ein Datensatz, der Ihnen verschlossen ist, bleibt auch dem Assistenten verschlossen, wenn er für Sie arbeitet.

## Wie viel er allein tun darf

Ein Administrator wählt unter _Anpassen, KI_ eine von vier Stufen für die ganze Instanz. Eine neue Instanz beginnt mit _Assistent_.

<div class="levels">

| Stufe               | Geschieht sofort                         | Wartet auf einen Menschen                                                                                                                                |
| ------------------- | ---------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Nur lesen           | Lesen und antworten                      | Nichts. Er kann nichts ändern.                                                                                                                           |
| Lesen und entwerfen | Lesen, Datensätze anlegen und bearbeiten | Nichts. Er kann nichts bestätigen, versenden, bezahlen oder löschen und keinen Status ändern.                                                            |
| Assistent           | Lesen und antworten                      | Jede Änderung                                                                                                                                            |
| Voll                | Lesen, Datensätze anlegen und bearbeiten | Jeder andere Schritt, [den er erreicht](#was-er-nicht-erreicht), zum Beispiel einen Auftrag bestätigen, einen Status ändern oder einen Datensatz löschen |

</div>

<figure class="shot">
<img src="/pictures/assistant/levels.de.png" alt="Die KI-Seite unter Anpassen: ein Schalter, der den Assistenten einschaltet, und ein Schieberegler mit den vier Stufen Nur lesen, Lesen und entwerfen, Assistent und Voll. Er steht auf Assistent." width="688" height="442" loading="lazy">
<figcaption>Die vier Stufen unter Anpassen.</figcaption>
</figure>

## Er genehmigt seine eigenen Änderungen nie

Eine Änderung, die wartet, liegt auf der Seite „Genehmigungen“. Die Anfrage zeigt, was sich ändern würde, wer gefragt hat und wann. Nur ein Mensch kann sie genehmigen oder ablehnen, und nur einer, der die Berechtigung für diese Änderung hat. Der Assistent hat keine Möglichkeit, etwas zu genehmigen, und er kann seine eigene Stufe nicht ändern.

<figure class="shot">
<img src="/pictures/assistant/approval.de.png" alt="Eine Anfrage auf der Seite „Genehmigungen“: Ein Agent möchte einen Lead anlegen, mit einem erwarteten Umsatz von 4800.00, der Phase Neu und dem Titel Café Nordlicht: neue Tische. Darunter stehen die Schaltflächen Ablehnen und Genehmigen und anlegen." width="448" height="420" loading="lazy">
<figcaption>Die Änderung aus dem ersten Bild. Es wird nichts angelegt, bevor ein Mensch die Schaltfläche drückt.</figcaption>
</figure>

Eine Anfrage, über die niemand entscheidet, endet nach 7 Tagen, und es ist nichts geschehen.

## Was er nicht erreicht

Auf jeder Stufe, und wer auch immer fragt, gehört das nicht zu seinen Werkzeugen:

- Benutzer und ihre Berechtigungen, Passwörter, Schlüssel, Tokens, angemeldete Geräte und die Wege zur Anmeldung
- das Sicherheitsprotokoll, die Verbindungen zu anderen Systemen und das Installieren oder Aktualisieren von Apps
- die App Personal, und Lohnabrechnung oder Bonitätsbewertung, falls eine App sie je mitbringt
- jeder Schritt, für den die Berechtigung eines Managers, eines Genehmigers oder eines Administrators nötig ist, zum Beispiel eine Rechnung buchen

Das erledigen Sie selbst, im selben Backoffice. Die Apps Zeiterfassung, Planung und Spesen stehen nicht auf dieser Liste: Dort arbeitet er mit Ihren Berechtigungen, wie überall sonst.

## Was Ihre Instanz verlässt und wohin es geht

In obop selbst läuft kein KI-Modell. Um Ihnen zu antworten, schickt Ihre Instanz Text an das Modell, das mit ihr verbunden wurde.

- **Was Sie schreiben, wird Wort für Wort gesendet**, zusammen mit bis zu 30 früheren Nachrichten desselben Chats und einer Beschreibung seiner Werkzeuge.
- **Was ein Werkzeug zurückgibt, wird auch gesendet, aber personenbezogene Daten sind ersetzt.** Ein Feld, das als personenbezogen markiert ist, kommt als Platzhalter wie `CONTACT_NAME_1` an. Felder, die als besonders schützenswert markiert sind, zum Beispiel Personal- und Gesundheitsangaben, werden weggelassen. Ihre Instanz setzt die echten Namen wieder ein, bevor sie Ihnen die Antwort zeigt.
- **Freier Text wird so gesendet, wie er ist.** Ein Titel oder eine Beschreibung ist nicht als personenbezogen markiert, ein Name, den jemand dort eingetragen hat, wird also nicht ersetzt. Dasselbe gilt für Ihre eigenen Nachrichten: Schreiben Sie nichts hinein, was das Modell nicht sehen darf.
- **Wohin der Text geht, bestimmen Sie auf Ihrem eigenen Server selbst.** Er geht an die eine Adresse, die Sie eintragen, und an keine andere. SpaceCorps liegt nicht auf diesem Weg.

obop speichert Ihre Chats in der Datenbank Ihrer Instanz. Wie lange der Anbieter aufbewahrt, was er bekommen hat, regeln seine Bedingungen. In obop können nur Sie Ihre Chats öffnen, auch ein Administrator kann es nicht; wer die Datenbank selbst betreibt, kann sie lesen. Ein Administrator sieht im Sicherheitsprotokoll, wann und wie oft Sie den Assistenten benutzt haben, aber nicht, was Sie geschrieben haben. Sie können einen Chat jederzeit löschen. Alte Chats löscht obop noch nicht von selbst.

## Mit eigenem Schlüssel betreiben

Auf Ihrem eigenen Server braucht der Assistent zwei weitere Einstellungen: die Adresse und den Schlüssel eines Modellanbieters. Mit Docker entfernen Sie den alten Container und starten ihn wieder mit dem Befehl, den Sie bisher benutzt haben, mit demselben Image und allen bisherigen Einstellungen. Neu sind nur die beiden Zeilen mit `OBOP_AI`:

```bash
docker rm -f obop
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://user:password@host:5432/obop \
  -e OBOP_AI_BASE_URL=https://api.anthropic.com \
  -e OBOP_AI_KEY="$YOUR_KEY" \
  obop
```

`docker rm` entfernt den Container, nicht Ihre Datensätze: Sie liegen in PostgreSQL. Mit Docker Compose tragen Sie die beiden Einstellungen in `docker-compose.yml` unter `environment` beim Dienst `obop` ein und führen `docker compose up -d` aus.

Die Adresse muss die Messages-API von Anthropic verstehen; es kann auch ein eigener Proxy sein. Sie muss mit `https://` beginnen, ein gültiges Zertifikat haben und zu einer öffentlichen IP-Adresse führen: Eine Adresse in einem privaten Netz oder auf demselben Rechner lehnt obop ab. Der Anbieter rechnet direkt mit Ihnen ab, und obop schlägt nichts auf. Alle Einstellungen stehen in der Dokumentation unter [Den KI-Assistenten benutzen](/docs/assistant/). Wenn Sie ihn nicht möchten, nimmt `OBOP_AI=off` ihn aus der Instanz heraus.

Möchten Sie lieber einen Agenten benutzen, den Sie schon haben? Geben Sie ihm ein eigenes Token: siehe [KI-Agenten](/docs/agents/).
