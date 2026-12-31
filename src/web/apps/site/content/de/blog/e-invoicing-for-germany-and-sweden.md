---
title: "E-Rechnung für Deutschland und Schweden: woran wir bauen"
description: "Deutschland macht die strukturierte E-Rechnung ab 2028 zwischen Unternehmen in Deutschland zur Pflicht, und öffentliche Auftraggeber in Schweden empfangen sie schon heute. So will obop E-Rechnungen lesen, prüfen und erstellen, und das gibt es bereits."
screenshot: "/pictures/apps/invoicing.png"
date: "2026-12-11"
author: "Abhinav Singh"
---

Ab dem 1. Januar 2028 muss jedes in Deutschland ansässige Unternehmen seine Rechnungen an andere Unternehmen in Deutschland als strukturierte elektronische Rechnungen (E-Rechnungen) senden. Ein PDF genügt dann nicht mehr. Das ist der Hauptgrund, warum Deutschland das erste Land von obop ist, und mit der Arbeit an der E-Rechnung haben wir jetzt begonnen. Schweden verlangt für Rechnungen an öffentliche Auftraggeber dieselbe europäische Norm. Dieser Beitrag erklärt, warum die Arbeit nötig ist, was das Gesetz in Deutschland und Schweden verlangt, was obop heute kann und was Sie von obop erwarten können, wie eine E-Rechnung aufgebaut ist, wie die beiden wichtigsten Ansichten aussehen werden, welche Termine gelten und wie es weitergeht.

## Warum das nötig ist

Eine Rechnungs-App, die keine E-Rechnungen erstellen kann, ist in Deutschland für Rechnungen an andere Unternehmen bald nicht mehr nutzbar. Ab dem 1. Januar 2027 gilt das für Unternehmen mit mehr als 800.000 EUR Umsatz im vorangegangenen Jahr, ab dem 1. Januar 2028 für jedes Unternehmen in Deutschland. E-Rechnungen empfangen können muss jedes Unternehmen in Deutschland schon seit dem 1. Januar 2025. Ohne E-Rechnung könnte ein deutsches Unternehmen obop nach 2027 oder 2028, je nach seiner Größe, nicht mehr für Rechnungen an andere Unternehmen nutzen.

In Schweden gilt dieselbe europäische Norm für Rechnungen an öffentliche Auftraggeber. Ein schwedisches Unternehmen, das an eine Gemeinde, eine Region oder eine staatliche Behörde verkauft, braucht die E-Rechnung schon heute.

Viele Unternehmen sind noch nicht so weit. In einer Umfrage des Anbieters Quadient (April 2026, Selbstauskunft) unter mehr als 300 deutschen B2B-Unternehmen waren 89 Prozent zuversichtlich, die Fristen einzuhalten, aber nur 6 Prozent erfüllten die betrieblichen Anforderungen vollständig.

## Was das Gesetz verlangt

Das deutsche Recht (§ 14 UStG) definiert eine elektronische Rechnung als eine Rechnung, die in einem strukturierten elektronischen Format ausgestellt, übermittelt und empfangen wird. Dieses Format muss der europäischen Norm für die elektronische Rechnungsstellung, EN 16931, entsprechen oder ein anderes Format sein, das beide Seiten vereinbaren und das eine elektronische Verarbeitung weiterhin ermöglicht. Rechnungen sind acht Jahre aufzubewahren, wobei die Echtheit der Herkunft, die Unversehrtheit des Inhalts und die Lesbarkeit gewährleistet sein müssen (§ 14b UStG). obop wird die XML-Datei einer empfangenen E-Rechnung unverändert aufbewahren. Die Pflicht kommt in Stufen:

- **Seit dem 1. Januar 2025:** Jedes Unternehmen in Deutschland muss E-Rechnungen empfangen können.
- **Ab dem 1. Januar 2027:** Unternehmen mit mehr als 800.000 EUR Umsatz im vorangegangenen Jahr müssen sie ausstellen.
- **Ab dem 1. Januar 2028:** Jedes Unternehmen in Deutschland muss sie ausstellen.

Ausnahmen gelten unter anderem für Rechnungen bis 250 EUR (§ 33 UStDV) und bis Ende 2027 für EDI-Verfahren, die mit dem Empfänger vereinbart sind (§ 27 Abs. 38 UStG).

Deutschland akzeptiert mehrere Formate. obop soll drei davon unterstützen: XRechnung, ZUGFeRD 2.5.2 (dasselbe wie Factur-X 1.09.2, ein PDF mit dem XML darin) und Peppol BIS Billing 3.0. Hinter diesen Formaten stehen zwei XML-Syntaxen, UBL und CII, und beide transportieren denselben Inhalt nach EN 16931.

## Schweden

In Schweden gilt die Pflicht für Rechnungen an den öffentlichen Sektor. Das Gesetz [Lag (2018:1277) om elektroniska fakturor till följd av offentlig upphandling](https://www.riksdagen.se/sv/dokument-och-lagar/dokument/svensk-forfattningssamling/lag-20181277-om-elektroniska-fakturor-till_sfs-2018-1277/) trat am 1. April 2019 in Kraft. Für Vergabeverfahren, die ab diesem Tag begonnen wurden, müssen die Rechnungen eines Lieferanten an einen öffentlichen Auftraggeber elektronische Rechnungen sein, die der europäischen Norm EN 16931 entsprechen (4 §), und öffentliche Auftraggeber müssen solche Rechnungen empfangen und bearbeiten (5 §). Lieferant und Auftraggeber können eine andere Norm vereinbaren. Das Gesetz nennt kein Format. [Upphandlingsmyndigheten](https://www.upphandlingsmyndigheten.se/digitalisering-och-e-handel/e-handel/regler-for-e-handel-och-e-faktura/), [seit dem 1. Juli 2026 zuständig für die Vorschriften zum elektronischen Informationsaustausch staatlicher Behörden (MDFFS 2021:1)](https://www.upphandlingsmyndigheten.se/digitalisering-och-e-handel/e-handel/e-faktura-fran-statliga-myndigheter/), empfiehlt Peppol BIS Billing 3, eine Umsetzung von EN 16931, und [staatliche Behörden müssen es unterstützen](https://www.upphandlingsmyndigheten.se/digitalisering-och-e-handel/e-handel/e-faktura-fran-statliga-myndigheter/). Öffentliche Auftraggeber müssen in Peppol als Rechnungsempfänger registriert sein und sowohl UBL als auch CII empfangen können.

## Was obop heute kann

Heute verwaltet die App „Rechnungsstellung“ von obop Kundenrechnungen und ihre Positionen, rechnet die Summe aus und gibt jeder gebuchten Rechnung die nächste Nummer eines lückenlosen Nummernkreises pro Jahr. Gebucht wird von einem Menschen; ein KI-Agent darf es vorschlagen. Als Nächstes kommt die E-Rechnung dazu: Dateien nach EN 16931 lesen, prüfen und erstellen, mit einer Aufschlüsselung der Umsatzsteuer nach Steuersätzen.

## Was Sie von obop erwarten können

Das kommt, Schritt für Schritt.

**Empfangen.** Ein Mensch oder ein KI-Agent, der für ihn arbeitet, wird obop eine E-Rechnung als Datei übergeben: eine XML-Datei oder ein ZUGFeRD-PDF mit dem XML darin. obop wird sie lesen und anhand der Regeln von EN 16931 und ihres Formats prüfen: ob die Summen stimmen und die Pflichtfelder vorhanden sind. obop wird außerdem anhand von Verkäufer, Nummer, Betrag und Datum prüfen, ob die Eingangsrechnung schon gebucht ist. Das Ergebnis wird der Entwurf einer Eingangsrechnung sein. Die Datei selbst wird unverändert aufbewahrt, mit ihrem Fingerabdruck (einem SHA-256-Hash).

**Senden.** Wenn ein Mensch eine Rechnung bucht, wird obop zuerst prüfen, ob ihre Summen stimmen, und ihr erst dann ihre Nummer geben. Aus der gebuchten Rechnung wird obop für deutsche Kunden eine XRechnung- oder ZUGFeRD-Datei erstellen, diese Datei anhand der Regeln prüfen, sie unverändert aufbewahren und per E-Mail senden oder als Datei speichern. Das Lesen von Rechnungen nach Peppol BIS Billing 3.0 gehört zur laufenden Arbeit; das Erstellen solcher Rechnungen für schwedische Kunden ist für später geplant. Eine abgelehnte Rechnung wird ihre Nummer behalten; korrigiert wird sie mit einer Stornorechnung und einer neuen Rechnung. Der Versand über das Peppol-Netz kommt später, in der zweiten Welle des Plans. Er wird über einen zertifizierten Zugangspunkt (Access Point) laufen, den das Unternehmen selbst wählt, mit dessen eigenen Zugangsdaten. SpaceCorps wird keinen Zugangspunkt betreiben.

**KI-Agenten.** Ein KI-Agent wird eine E-Rechnung und das Ergebnis ihrer Prüfungen lesen und daraus den Entwurf einer Eingangsrechnung vorbereiten können. Das Buchen einer Ausgangs- oder Eingangsrechnung bleibt bei Menschen: Ein Agent wird es vorschlagen, und ein Mensch wird buchen. Will ein Agent eine E-Rechnung senden, wartet der Versand, bis ein Mensch ihn bestätigt. Wie alles in obop wird jeder Schritt ein Befehl sein, der in der CLI, der REST-API und über MCP gleich funktioniert. So kann ein KI-Agent eine eingehende Rechnung ebenso leicht lesen oder eine ausgehende vorbereiten wie ein Mensch.

## Wie eine E-Rechnung aufgebaut ist

- **EN 16931** ist der Inhalt: welche Angaben eine Rechnung enthält und was sie bedeuten. Jede hat eine Nummer, etwa BT-1 für die Rechnungsnummer oder BT-2 für das Rechnungsdatum.
- **UBL und CII** sind zwei XML-Formate, die diesen Inhalt transportieren können. Beide sind erlaubt, und ein Empfänger muss beide verarbeiten können.
- **XRechnung und Peppol BIS Billing 3.0** ergänzen die Regeln eines Landes oder eines Netzes: welche Felder Pflicht und welche Codes erlaubt sind. XRechnung ist das deutsche Regelwerk; Peppol BIS wird in ganz Europa verwendet und in Schweden empfohlen.
- **E-Mail, Datei und Peppol** sind Wege, die Datei zu übermitteln. Für E-Mail und Datei brauchen Sie mit niemandem einen Vertrag. Peppol ist ein Netz, dem Sie über einen Zugangspunkt beitreten.

## Designvorschauen

Wir haben die beiden Ansichten entworfen, mit denen Menschen arbeiten werden.

<figure class="mockup">
<div class="mockup-label">Designvorschau</div>
<div class="mockup-card">
<div class="mockup-head"><span class="mockup-title">Eingehende E-Rechnung · rechnung-4711.pdf</span><span class="mockup-tag">ZUGFeRD · EN 16931</span></div>
<dl class="mockup-rows">
<div><dt>Verkäufer</dt><dd>Müller Bürobedarf GmbH (TEST) · DE000000001</dd></div>
<div><dt>Rechnungsnummer</dt><dd>RE-2026-4711</dd></div>
<div><dt>Ausgestellt · Fällig</dt><dd>2026-11-12 · 2026-12-12</dd></div>
<div><dt>Netto · USt · Zahlbetrag</dt><dd>1.000,00 € · 190,00 € · 1.190,00 €</dd></div>
</dl>
<ul class="mockup-checks">
<li class="mockup-ok"><span class="mockup-icon" aria-hidden="true">✓</span><span><span class="sr-only">Bestanden: </span>Summen stimmen</span></li>
<li class="mockup-ok"><span class="mockup-icon" aria-hidden="true">✓</span><span><span class="sr-only">Bestanden: </span>Noch nicht gebucht</span></li>
<li class="mockup-warn"><span class="mockup-icon" aria-hidden="true">!</span><span><span class="sr-only">Warnung: </span>Verkäufer ist noch kein Kontakt</span></li>
</ul>
<div class="mockup-actions"><span class="mockup-btn mockup-btn-primary">Entwurf einer Eingangsrechnung anlegen</span><span class="mockup-btn">Verwerfen</span></div>
</div>
<figcaption>Empfangen: eine E-Rechnung, nachdem obop sie gelesen und geprüft hat und bevor ein Mensch den Entwurf der Eingangsrechnung anlegt. Beispieldaten.</figcaption>
</figure>

<figure class="mockup">
<div class="mockup-label">Designvorschau</div>
<div class="mockup-card">
<div class="mockup-head"><span class="mockup-title">INV-2026-00042 · Schmidt Logistik AG (TEST)</span><span class="mockup-tag">Gebucht</span></div>
<dl class="mockup-rows">
<div><dt>Gesamt inkl. USt</dt><dd>2.380,00 €</dd></div>
<div><dt>Format der E-Rechnung</dt><dd>XRechnung (CII) · ZUGFeRD-PDF</dd></div>
<div><dt>Käuferreferenz (BT-10)</dt><dd>PO-88213</dd></div>
</dl>
<ul class="mockup-checks">
<li class="mockup-ok"><span class="mockup-icon" aria-hidden="true">✓</span><span><span class="sr-only">Bestanden: </span>Regeln von EN 16931 erfüllt</span></li>
<li class="mockup-ok"><span class="mockup-icon" aria-hidden="true">✓</span><span><span class="sr-only">Bestanden: </span>Jede Position hat eine Steuer und eine USt-Kategorie</span></li>
<li class="mockup-warn"><span class="mockup-icon" aria-hidden="true">!</span><span><span class="sr-only">Warnung: </span>USt-IdNr. des Käufers fehlt</span></li>
</ul>
<div class="mockup-actions"><span class="mockup-btn mockup-btn-primary">XRechnung herunterladen</span><span class="mockup-btn">ZUGFeRD-PDF herunterladen</span></div>
</div>
<figcaption>Senden: eine gebuchte Rechnung mit ihren E-Rechnungsdateien, die geprüft sind, bevor jemand sie herunterlädt. Beispieldaten.</figcaption>
</figure>

## Die Termine

Für die stabile Version des deutschen Pakets ist der 30. September 2027 das Zieldatum, drei Monate bevor die Pflicht für alle gilt. Die Termine für Alpha (31. März 2027) und Beta (30. Juni 2027) sind Vorschläge. Stabil heißt das Paket erst, wenn es seine Testfälle besteht und ein Buchhalter es abgenommen hat. Ist das bis dahin nicht geschehen, bleibt es Beta, und das Datum bleibt, wo es ist.

## Wie es weitergeht

obop hat jetzt eine Bibliothek, `obop-edi`, die E-Rechnungen in beiden Syntaxen liest, CII und UBL: XRechnung, Peppol BIS Billing 3.0 und reines EN 16931. Sie liest Nummer, Datumsangaben, Verkäufer und Käufer, die Positionen, die Aufschlüsselung der Umsatzsteuer und die Summen in einen Datensatz, weist unsicheres XML zurück und wird mit eigenen Beispieldateien getestet. Mit der App „Rechnungsstellung“ ist sie noch nicht verbunden; eine E-Rechnung hochladen können Sie heute also noch nicht. Es fehlen noch die Prüfungen (ob die Summen stimmen, die Regeln von EN 16931 und XRechnung und die Suche nach Duplikaten), das Lesen des XML in einem ZUGFeRD-PDF und die Anbindung des Lesemoduls an die Rechnungsstellung.

Sie können die Arbeit im [Repository](https://github.com/SpaceCorps/obop) verfolgen; dort sind der [Plan für das deutsche Paket](https://github.com/SpaceCorps/obop/blob/main/docs/LOCALIZATION.md) und die [Entscheidungen](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md) dahinter öffentlich.

## Quellen

(abgerufen am 25. November 2026 oder am angegebenen Datum)

- [§ 14 UStG, Ausstellung von Rechnungen](https://www.gesetze-im-internet.de/ustg_1980/__14.html), Bundesministerium der Justiz (gesetze-im-internet.de)
- [§ 14b UStG, Aufbewahrung von Rechnungen](https://www.gesetze-im-internet.de/ustg_1980/__14b.html), Bundesministerium der Justiz (gesetze-im-internet.de)
- [§ 27 UStG, Allgemeine Übergangsvorschriften (Absatz 38)](https://www.gesetze-im-internet.de/ustg_1980/__27.html), Bundesministerium der Justiz (gesetze-im-internet.de)
- [§ 33 UStDV, Rechnungen über Kleinbeträge](https://www.gesetze-im-internet.de/ustdv_1980/__33.html), Bundesministerium der Justiz (gesetze-im-internet.de)
- [E-Rechnung Deutschland 2026: Die B2B-Halbzeitbilanz](https://www.quadient.com/de/ressourcen/e-rechnung-deutschland-bericht-2026), Quadient (2026-12-06)
- [E-Rechnung ab 2027 – sind deutsche Unternehmen wirklich bereit?](https://www.quadient.com/de-de/blog/e-rechnung-ab-2027-sind-deutsche-unternehmen-wirklich-bereit), Quadient (2026-12-06)
- [Lag (2018:1277) om elektroniska fakturor till följd av offentlig upphandling](https://www.riksdagen.se/sv/dokument-och-lagar/dokument/svensk-forfattningssamling/lag-20181277-om-elektroniska-fakturor-till_sfs-2018-1277/), Sveriges riksdag
- [Regler för e-handel och e-faktura](https://www.upphandlingsmyndigheten.se/digitalisering-och-e-handel/e-handel/regler-for-e-handel-och-e-faktura/), Upphandlingsmyndigheten
- [E-faktura från statliga myndigheter](https://www.upphandlingsmyndigheten.se/digitalisering-och-e-handel/e-handel/e-faktura-fran-statliga-myndigheter/), Upphandlingsmyndigheten (2026-12-06)
- [Förordning (2003:770) om statliga myndigheters elektroniska informationsutbyte, 3 § (ändrad genom SFS 2026:597)](https://www.riksdagen.se/sv/dokument-och-lagar/dokument/svensk-forfattningssamling/forordning-2003770-om-statl_sfs-2003-770/), Sveriges riksdag (2026-12-06)
- [XRechnung](https://xeinkauf.de/xrechnung/), XStandards Einkauf (KoSIT)
- [ZUGFeRD/Factur-X](https://www.ferd-net.de/standards/zugferd), FeRD
- [ZUGFeRD 2.5.2 english](https://www.ferd-net.de/publikationen-produkte/publikationen/detailseite/zugferd-252-english), FeRD
- [Peppol BIS Billing 3.0](https://docs.peppol.eu/poacc/billing/3.0/), OpenPeppol
- [docs/spec/finance.md (sections 4.6 and 5.7, the capability table and 'Agentic first')](https://github.com/SpaceCorps/obop/blob/main/docs/spec/finance.md), obop (2026-11-28)
- [crates/kernel/obop-edi](https://github.com/SpaceCorps/obop/tree/main/src/crates/kernel/obop-edi), obop (2026-12-06)
- [docs/LOCALIZATION.md](https://github.com/SpaceCorps/obop/blob/main/docs/LOCALIZATION.md), obop
- [docs/DECISIONS.md](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md), obop
