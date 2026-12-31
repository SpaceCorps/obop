---
title: "Den KI-Assistenten benutzen"
description: "So benutzen Sie den KI-Assistenten im Backoffice von obop und so richten Sie ihn ein: fragen, seine Vorschläge genehmigen, seine Stufe wählen, ein Modell mit eigenem Schlüssel verbinden, und was seine Meldungen bedeuten."
lead: "Für alle, die mit dem Assistenten arbeiten, und für die Person, die ihn einrichtet."
---

Was der Assistent kann, was er nicht erreicht und was Ihre Instanz verlässt, steht auf der Seite [Der KI-Assistent](/assistant/). Diese Seite ist die Anleitung.

## Etwas fragen

1. Wählen Sie _KI-Assistent_ in der oberen Leiste, oder drücken Sie Strg+J (Cmd+J auf einem Mac). Neben der Seite, auf der Sie sind, öffnet sich ein Fenster. Auf einem sehr schmalen Handy steht die Schaltfläche im Kontomenü.
2. Schreiben Sie eine Frage oder einen Auftrag und drücken Sie Enter. Umschalt+Enter beginnt eine neue Zeile.
3. Lesen Sie die Antwort. Die Zeile _1 Werkzeug verwendet_ lässt sich öffnen und zeigt, welcher Befehl lief, was er bekam und was er zurückgab.

Solange der Assistent arbeitet, steht auf der Senden-Schaltfläche _Anhalten_. Damit halten Sie die Antwort an: Der Assistent beginnt nichts Neues. Was er schon geändert hat, bleibt geändert, und der Chat sagt, dass Sie angehalten haben und was bis dahin getan wurde.

In dem, was er aus Ihren Datensätzen liest, sieht der Assistent Namen, E-Mail-Adressen und andere Felder, die als personenbezogen markiert sind, nur als Platzhalter. Er kann also keinen Kontakt nach dem Namen suchen: Geben Sie ihm etwas anderes, zum Beispiel den Titel eines Leads oder die Nummer eines Auftrags. In der Antwort sehen Sie wieder die echten Namen. Was Sie schreiben, und freien Text wie Titel und Beschreibungen, sieht er so, wie er dasteht: siehe [Was Ihre Instanz verlässt](/assistant/#was-ihre-instanz-verlasst-und-wohin-es-geht).

_Als ganze Seite öffnen_ zeigt denselben Chat auf einer eigenen Seite, mit Ihren früheren Chats daneben.

## Über seine Vorschläge entscheiden

Auf der Stufe _Assistent_ wird jede Änderung zu einer Anfrage.

1. Im Chat steht eine Karte mit _Wartet auf Ihre Genehmigung_. Wählen Sie _Prüfen_.
2. Die Anfrage zeigt, was sich ändern würde. _Genehmigen und anlegen_ (oder _Genehmigen und speichern_, _Genehmigen und löschen_) führt es aus. _Ablehnen_ verwirft es, mit einer Begründung, wenn Sie eine geben möchten; der Assistent kann die Begründung lesen.

Dieselben Anfragen finden Sie auf der Seite _Genehmigungen_, hinter der Schaltfläche mit dem Häkchen in der oberen Leiste. Die Zahl daran sagt, wie viele Anfragen auf Sie warten. Siehe [Der Genehmigungsablauf](/docs/agents/approvals/).

## Ihre Chats

Öffnen Sie oben im Bereich _Chats_, um Unterhaltungen zu suchen, umzubenennen oder zu archivieren. Zum Löschen wählen Sie den Papierkorb neben dem Chat und bestätigen die Auswahl.

- In obop können nur Sie Ihre Chats öffnen.
- _Löschen_ entfernt einen Chat und seine Nachrichten endgültig aus der Datenbank. In einem Backup, das vorher angelegt wurde, sind sie noch enthalten.
- obop löscht Chats nicht von selbst. Eine Frist dafür gibt es noch nicht.

## Wählen, wie viel er allein tun darf

Sie brauchen die Berechtigung eines Administrators (`platform.admin`). Öffnen Sie _Anpassen, KI-Agenten_, verschieben Sie den Regler und wählen Sie _Speichern_. Die Schaltfläche neben dem Nachrichtenfeld öffnet denselben Regler; eine Auswahl dort gilt erst mit _Für alle festlegen_. Vor _Voll_ wird an beiden Stellen nachgefragt.

Es gibt eine Stufe für die ganze Instanz, sie gilt also für alle. Eine Änderung mit dem Regler steht im Sicherheitsprotokoll.

## Ein Modell verbinden

Der Assistent braucht die Adresse und den Schlüssel eines Dienstes, der die Messages-API von Anthropic versteht. Tragen Sie beides auf dem Server ein und starten Sie obop neu; wie das mit Docker geht, steht unter [Mit eigenem Schlüssel betreiben](/assistant/#mit-eigenem-schlussel-betreiben):

```bash
OBOP_AI_BASE_URL=https://api.anthropic.com
OBOP_AI_KEY=your-key
```

| Variable               | Was sie bewirkt                                                                                                                                                                                                                                                                                           | Wenn sie nicht gesetzt ist                                |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| `OBOP_AI_BASE_URL`     | Die Adresse des Modellanbieters oder eines eigenen Proxys. Sie muss mit `https` beginnen, ein gültiges Zertifikat haben und zu einer öffentlichen IP-Adresse führen: Eine Adresse in einem privaten Netz oder auf demselben Rechner wird abgelehnt. obop schickt seine Fragen an `/v1/messages` darunter. | Der Assistent meldet _KI ist nicht eingerichtet_.         |
| `OBOP_AI_KEY`          | Der Schlüssel für diese Adresse. obop zeigt ihn nie an und schreibt ihn in kein Protokoll.                                                                                                                                                                                                                | Der Assistent meldet _KI ist nicht eingerichtet_.         |
| `OBOP_AI_EU`           | `1` sagt, dass der Modelldienst und alles dahinter die Daten in der EU behält. obop kann das nicht prüfen: Es ist Ihre eigene Angabe. Es zählt nur, wenn in der App _Konnektoren_ _Nur EU_ eingeschaltet ist.                                                                                             | Mit _Nur EU_ sendet der Assistent nichts.                 |
| `OBOP_AI_MODEL`        | Der Name des Modells.                                                                                                                                                                                                                                                                                     | Der erste aus `OBOP_AI_MODELS`, sonst `claude-sonnet-5-6` |
| `OBOP_AI_MODELS`       | Eine Liste von Modellnamen, durch Kommas getrennt, höchstens 16. Ein Administrator kann dann unter _Anpassen, KI-Agenten_ eines davon wählen.                                                                                                                                                             | Nur das eine Modell                                       |
| `OBOP_AI_AUTONOMY`     | Die Stufe, bis ein Administrator eine wählt: `0` Nur lesen, `1` Lesen und entwerfen, `2` Assistent, `3` Voll.                                                                                                                                                                                             | `2`                                                       |
| `OBOP_AI`              | `off` nimmt den Assistenten aus der Instanz heraus. Keine Seite im Backoffice kann ihn wieder einschalten.                                                                                                                                                                                                | Der Assistent ist da.                                     |
| `OBOP_AI_TURNS`        | An wie vielen Antworten die ganze Instanz gleichzeitig arbeitet, von 1 bis 64. Eine Frage, für die kein Platz frei ist, wartet bis zu 30 Sekunden auf einen.                                                                                                                                              | `32`                                                      |
| `OBOP_AI_PROMPT_CACHE` | `off` lässt die Markierungen weg, mit denen der Anbieter den wiederholten Teil einer Anfrage einige Minuten aufbewahrt und günstiger wieder liest. Für eine Adresse, die die Markierungen ablehnt.                                                                                                        | An                                                        |

- **Setzen Sie beim Anbieter ein Ausgabenlimit.** obop begrenzt den Umfang einer Antwort (siehe unten), aber nicht das Geld, das Sie ausgeben.
- **Erlauben Sie die Adresse.** Wenn ein Administrator in der App _Konnektoren_ eine Liste erlaubter Hosts führt, muss der Host der Adresse darauf stehen. Sind die Datenflüsse dort ausgeschaltet, ist auch der Assistent aus.

## Ausschalten

Ein Administrator schaltet ihn unter _Anpassen, KI-Agenten_ mit _KI-Assistent einschalten_ für alle aus. Die Schaltfläche in der oberen Leiste ist dann weg. Auf dem Server bewirkt `OBOP_AI=off` dasselbe.

## Grenzen

- Eine Antwort darf 120 Sekunden, 8 Fragen an das Modell und 80.000 Tokens brauchen. Sie darf 25 Datensätze sofort ändern.
- Eine Person kann 20 Nachrichten in der Minute senden, und 3 Chats können gleichzeitig antworten.
- Mit einer Frage bekommt der Assistent die früheren Nachrichten des Chats: höchstens 30 davon und höchstens 24.000 Zeichen. In einem Chat, der darüber hinauswächst, wird die ältere Hälfte weggelassen.
- Eine Anfrage, über die niemand entscheidet, endet nach 7 Tagen.

## Was die Meldungen bedeuten

Die Meldungen stehen in der Sprache des Backoffice.

| Meldung                                                                                                | Was sie bedeutet                                                                                                                                                                                                                      |
| ------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| KI ist nicht eingerichtet                                                                              | Die Adresse oder der Schlüssel fehlt, oder vor der Adresse fehlt `https://`. Siehe [Ein Modell verbinden](#ein-modell-verbinden).                                                                                                     |
| Der KI-Schlüssel wurde abgelehnt. Ein Administrator muss ihn prüfen.                                   | Der Anbieter akzeptiert `OBOP_AI_KEY` nicht.                                                                                                                                                                                          |
| Der KI-Dienst kennt das Modell ... nicht.                                                              | `OBOP_AI_MODEL` nennt ein Modell, das der Anbieter nicht hat.                                                                                                                                                                         |
| Der KI-Dienst ist nicht erreichbar. Versuchen Sie es später erneut.                                    | Der Anbieter ist überlastet oder nicht erreichbar, oder das Konto dort hat ein Limit erreicht oder kein Guthaben mehr. Oder obop lehnt die Adresse ab, weil sie mit `http://` beginnt oder in ein privates Netz führt.                |
| Ich habe vor dem Ende angehalten: ...                                                                  | Die Antwort hat eine der Grenzen oben erreicht. Die Meldung sagt, was bis dahin geändert wurde. Verlangen Sie weniger auf einmal.                                                                                                     |
| Die Datenflüsse sind in dieser Instanz ausgeschaltet.                                                  | Ein Administrator hat in _Konnektoren_ alle Datenflüsse ausgeschaltet.                                                                                                                                                                |
| Die Adresse des KI-Dienstes steht nicht auf der Liste der erlaubten Hosts dieser Instanz.              | Setzen Sie den Host aus `OBOP_AI_BASE_URL` in _Konnektoren_ auf die Liste.                                                                                                                                                            |
| Gerade nutzen viele Personen den Assistenten, und er konnte Ihre Nachricht nicht rechtzeitig annehmen. | Die Instanz hat die ganze Zeit, die Ihre Nachricht warten konnte, schon an so vielen Antworten gearbeitet, wie sie gleichzeitig annimmt (`OBOP_AI_TURNS`). Nichts wurde gespeichert oder geändert: Senden Sie sie gleich noch einmal. |
