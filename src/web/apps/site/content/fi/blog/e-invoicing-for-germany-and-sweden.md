---
title: "Verkkolaskutus Saksaan ja Ruotsiin: mitä rakennamme"
description: "Saksa tekee rakenteisesta verkkolaskusta pakollisen Saksassa toimivien yritysten välillä vuodesta 2028, ja Ruotsin julkiset hankkijat ottavat niitä jo vastaan. Näin obop aikoo lukea, tarkistaa ja kirjoittaa niitä, ja tämä on valmiina jo nyt."
screenshot: "/pictures/apps/invoicing.png"
date: "2026-12-11"
author: "Abhinav Singh"
---

Jokaisen Saksaan sijoittautuneen yrityksen on 1.1.2028 alkaen lähetettävä laskunsa muille Saksassa toimiville yrityksille rakenteisina verkkolaskuina. PDF ei enää riitä. Tämä on tärkein syy siihen, että Saksa on obopin ensimmäinen maa, ja verkkolaskutus on työ, jonka olemme nyt aloittaneet. Ruotsi vaatii samaa eurooppalaista standardia julkisille hankkijoille lähetettäviltä laskuilta. Tässä kirjoituksessa kerrotaan, miksi työ on tarpeen, mitä laki vaatii Saksassa ja Ruotsissa, mitä obopissa on tänään ja mitä siltä voi odottaa, miten verkkolasku rakentuu, miltä kaksi tärkeintä näkymää tulevat näyttämään, mikä on aikataulu ja mitä seuraavaksi tapahtuu.

## Miksi tätä tarvitaan

Laskutussovellus, joka ei osaa kirjoittaa verkkolaskua, ei enää kelpaa Saksassa muille yrityksille lähetettäviin laskuihin. Tämä koskee 1.1.2027 alkaen yrityksiä, joiden liikevaihto edellisenä vuonna oli yli 800 000 euroa, ja 1.1.2028 alkaen jokaista Saksassa toimivaa yritystä. Jokaisen Saksassa toimivan yrityksen on pitänyt pystyä vastaanottamaan verkkolaskuja jo 1.1.2025 alkaen. Ilman verkkolaskutusta saksalainen yritys ei voisi käyttää obopia muiden yritysten laskuttamiseen vuoden 2027 tai 2028 jälkeen, yrityksen koon mukaan.

Ruotsissa sama eurooppalainen standardi koskee julkisille hankkijoille lähetettäviä laskuja. Ruotsalainen yritys, joka myy kunnalle, alueelle tai valtion virastolle, tarvitsee verkkolaskutusta jo tänään.

Monet yritykset eivät ole vielä valmiita. Ohjelmistotoimittaja Quadient kysyi asiaa yli 300 saksalaiselta B2B-yritykseltä (huhtikuu 2026, yritysten oma arvio): 89 prosenttia luotti ehtivänsä määräaikoihin, mutta vain 6 prosenttia täytti toiminnalliset vaatimukset kokonaan.

## Mitä laki vaatii

Saksan laki (§ 14 UStG) määrittelee verkkolaskun laskuksi, joka laaditaan, lähetetään ja vastaanotetaan rakenteisessa sähköisessä muodossa. Muodon on noudatettava eurooppalaista verkkolaskustandardia EN 16931 tai oltava jokin muu osapuolten sopima muoto, jota voi edelleen käsitellä sähköisesti. Laskut on säilytettävä kahdeksan vuotta niin, että niiden alkuperä, sisältö ja luettavuus on turvattu (§ 14b UStG). obop tulee säilyttämään vastaanotetun verkkolaskun XML-tiedoston muuttamattomana. Velvoite tulee voimaan vaiheittain:

- **1.1.2025 alkaen:** jokaisen Saksassa toimivan yrityksen on pystyttävä vastaanottamaan verkkolaskuja.
- **1.1.2027 alkaen:** yritysten, joiden liikevaihto edellisenä vuonna oli yli 800 000 euroa, on laadittava niitä.
- **1.1.2028 alkaen:** jokaisen Saksassa toimivan yrityksen on laadittava niitä.

Poikkeuksia ovat muun muassa enintään 250 euron laskut (§ 33 UStDV) sekä vuoden 2027 loppuun asti vastaanottajan kanssa sovitut EDI-menettelyt (§ 27 Abs. 38 UStG).

Saksa hyväksyy useita muotoja. obop aikoo tukea niistä kolmea: XRechnung, ZUGFeRD 2.5.2 (sama kuin Factur-X 1.09.2, PDF, jonka sisällä on XML) ja Peppol BIS Billing 3.0. Näiden muotojen taustalla on kaksi XML-syntaksia, UBL ja CII, ja molemmissa on sama EN 16931 -sisältö.

## Ruotsi

Ruotsissa velvoite koskee julkiselle sektorille lähetettäviä laskuja. [Lag (2018:1277) om elektroniska fakturor till följd av offentlig upphandling](https://www.riksdagen.se/sv/dokument-och-lagar/dokument/svensk-forfattningssamling/lag-20181277-om-elektroniska-fakturor-till_sfs-2018-1277/) tuli voimaan 1.4.2019. Siitä päivästä alkaen aloitetuissa hankinnoissa toimittajan julkiselle hankkijalle lähettämien laskujen on oltava eurooppalaista standardia EN 16931 noudattavia sähköisiä laskuja (4 §), ja julkisten hankkijoiden on otettava vastaan ja käsiteltävä tällaisia laskuja (5 §). Toimittaja ja hankkija voivat sopia toisesta standardista. Laki ei nimeä muotoa. [Upphandlingsmyndigheten](https://www.upphandlingsmyndigheten.se/digitalisering-och-e-handel/e-handel/regler-for-e-handel-och-e-faktura/), [joka on 1.7.2026 alkaen vastannut valtion virastojen sähköistä tiedonvaihtoa koskevista määräyksistä (MDFFS 2021:1)](https://www.upphandlingsmyndigheten.se/digitalisering-och-e-handel/e-handel/e-faktura-fran-statliga-myndigheter/), suosittelee Peppol BIS Billing 3:a, joka on EN 16931:n toteutus, ja [valtion virastojen on tuettava sitä](https://www.upphandlingsmyndigheten.se/digitalisering-och-e-handel/e-handel/e-faktura-fran-statliga-myndigheter/). Julkisten hankkijoiden on oltava rekisteröityinä Peppoliin laskujen vastaanottajina, ja niiden on pystyttävä ottamaan vastaan sekä UBL että CII.

## Mitä obopissa on tänään

Tänään obopin Laskutus-sovellus pitää kirjaa asiakaslaskuista ja niiden riveistä, laskee loppusumman ja antaa jokaiselle kirjatulle laskulle seuraavan numeron aukottomasta vuosittaisesta sarjasta. Ihminen kirjaa laskun; tekoälyagentti voi ehdottaa kirjaamista. Seuraavaksi sovellukseen tulee verkkolaskutus: EN 16931 -tiedostojen lukeminen, tarkistaminen ja kirjoittaminen sekä arvonlisäveron erittely verokannoittain.

## Mitä obopilta voi odottaa

Tätä on tulossa, vaihe vaiheelta.

**Vastaanottaminen.** Jatkossa ihminen tai hänen puolestaan työskentelevä tekoälyagentti antaa obopille verkkolaskutiedoston: XML-tiedoston tai ZUGFeRD-PDF:n, jonka sisällä on XML. obop lukee tiedoston ja tarkistaa, että se noudattaa EN 16931:n ja muotonsa sääntöjä: summat täsmäävät ja pakolliset kentät ovat mukana. Se tarkistaa myös myyjän, numeron, summan ja päivämäärän perusteella, ettei ostolaskua ole kirjattu aiemmin. Tuloksena on ostolaskun luonnos. Itse tiedosto säilytetään muuttamattomana sormenjälkensä (SHA-256-tiivisteen) kanssa.

**Lähettäminen.** Kun ihminen kirjaa laskun, obop tarkistaa jatkossa ensin, että laskun summat ovat oikein, ja antaa sille numeron vasta sitten. Kirjatusta laskusta se tekee saksalaisille asiakkaille XRechnung- tai ZUGFeRD-tiedoston, tarkistaa, että tiedosto on sääntöjen mukainen, säilyttää sen muuttamattomana ja lähettää sen sähköpostilla tai tallentaa sen tiedostoksi. Peppol BIS Billing 3.0 -laskujen lukeminen on osa nykyistä työtä; niiden kirjoittaminen ruotsalaisille asiakkaille on suunniteltu myöhemmäksi. Hylätty lasku säilyttää numeronsa; se korjataan hyvityslaskulla ja uudella laskulla. Lähettäminen Peppol-verkossa tulee myöhemmin, suunnitelman toisessa vaiheessa. Lähetys kulkee yrityksen itse valitseman sertifioidun yhteyspisteen kautta, yrityksen omilla tunnuksilla. SpaceCorps ei aio ylläpitää yhteyspistettä.

**Tekoälyagentit.** Tekoälyagentti voi jatkossa lukea verkkolaskun ja sen tarkistusten tuloksen sekä valmistella siitä ostolaskun luonnoksen. Laskujen ja ostolaskujen kirjaaminen jää ihmisille: agentti ehdottaa, ja ihminen kirjaa. Kun agentti pyytää lähettämään verkkolaskun, lähetys odottaa, kunnes ihminen vahvistaa sen. Kuten kaikessa obopissa, jokaisesta vaiheesta tulee komento, joka toimii samalla tavalla komentorivillä (CLI), REST-rajapinnassa ja MCP:ssä, joten tekoälyagentti voi lukea saapuvan laskun tai valmistella lähtevän laskun yhtä helposti kuin ihminen.

## Miten verkkolasku rakentuu

- **EN 16931** on sisältö: mitä tietoja laskussa on ja mitä ne tarkoittavat. Jokaisella tiedolla on numero, esimerkiksi laskun numero on BT-1 ja laskun päiväys BT-2.
- **UBL ja CII** ovat kaksi XML-muotoa, joilla sisältö voidaan esittää. Molemmat ovat sallittuja, ja vastaanottajan on osattava käsitellä molempia.
- **XRechnung ja Peppol BIS Billing 3.0** lisäävät siihen maan tai verkon säännöt: mitkä kentät ovat pakollisia ja mitkä koodit sallittuja. XRechnung on saksalainen; Peppol BIS on käytössä eri puolilla Eurooppaa, ja Ruotsissa sitä suositellaan.
- **Sähköposti, tiedosto ja Peppol** ovat tapoja välittää lasku. Sähköposti ja tiedosto eivät vaadi sopimusta kenenkään kanssa. Peppol on verkko, johon liitytään yhteyspisteen kautta.

## Näkymien luonnokset

Olemme suunnitelleet kaksi näkymää, joita ihmiset tulevat käyttämään.

<figure class="mockup">
<div class="mockup-label">Näkymän luonnos</div>
<div class="mockup-card">
<div class="mockup-head"><span class="mockup-title">Saapuva verkkolasku · rechnung-4711.pdf</span><span class="mockup-tag">ZUGFeRD · EN 16931</span></div>
<dl class="mockup-rows">
<div><dt>Myyjä</dt><dd>Müller Bürobedarf GmbH (TEST) · DE000000001</dd></div>
<div><dt>Laskun numero</dt><dd>RE-2026-4711</dd></div>
<div><dt>Laskun päiväys · Eräpäivä</dt><dd>2026-11-12 · 2026-12-12</dd></div>
<div><dt>Veroton · Alv · Maksettava</dt><dd>1 000,00 € · 190,00 € · 1 190,00 €</dd></div>
</dl>
<ul class="mockup-checks">
<li class="mockup-ok"><span class="mockup-icon" aria-hidden="true">✓</span><span><span class="sr-only">Hyväksytty: </span>Summat täsmäävät</span></li>
<li class="mockup-ok"><span class="mockup-icon" aria-hidden="true">✓</span><span><span class="sr-only">Hyväksytty: </span>Ei kirjattu aiemmin</span></li>
<li class="mockup-warn"><span class="mockup-icon" aria-hidden="true">!</span><span><span class="sr-only">Varoitus: </span>Myyjää ei ole vielä yhteystiedoissa</span></li>
</ul>
<div class="mockup-actions"><span class="mockup-btn mockup-btn-primary">Luo ostolaskun luonnos</span><span class="mockup-btn">Hylkää</span></div>
</div>
<figcaption>Vastaanotto: saapunut verkkolasku, jonka obop on lukenut ja tarkistanut, ennen kuin ihminen luo ostolaskun luonnoksen. Tiedot ovat esimerkkejä.</figcaption>
</figure>

<figure class="mockup">
<div class="mockup-label">Näkymän luonnos</div>
<div class="mockup-card">
<div class="mockup-head"><span class="mockup-title">INV-2026-00042 · Schmidt Logistik AG (TEST)</span><span class="mockup-tag">Kirjattu</span></div>
<dl class="mockup-rows">
<div><dt>Yhteensä sis. alv</dt><dd>2 380,00 €</dd></div>
<div><dt>Verkkolaskumuoto</dt><dd>XRechnung (CII) · ZUGFeRD PDF</dd></div>
<div><dt>Ostajan viite (BT-10)</dt><dd>PO-88213</dd></div>
</dl>
<ul class="mockup-checks">
<li class="mockup-ok"><span class="mockup-icon" aria-hidden="true">✓</span><span><span class="sr-only">Hyväksytty: </span>EN 16931 -säännöt täyttyvät</span></li>
<li class="mockup-ok"><span class="mockup-icon" aria-hidden="true">✓</span><span><span class="sr-only">Hyväksytty: </span>Jokaisella rivillä on vero ja alv-luokka</span></li>
<li class="mockup-warn"><span class="mockup-icon" aria-hidden="true">!</span><span><span class="sr-only">Varoitus: </span>Ostajan alv-tunnus puuttuu</span></li>
</ul>
<div class="mockup-actions"><span class="mockup-btn mockup-btn-primary">Lataa XRechnung</span><span class="mockup-btn">Lataa ZUGFeRD-PDF</span></div>
</div>
<figcaption>Lähetys: kirjattu lasku ja sen verkkolaskutiedostot, joiden sääntöjenmukaisuus on tarkistettu ennen kuin kukaan lataa niitä. Tiedot ovat esimerkkejä.</figcaption>
</figure>

## Aikataulu

Saksan paketin vakaan version tavoitepäivä on 30.9.2027, kolme kuukautta ennen kuin velvoite koskee kaikkia. Alfaversion (31.3.2027) ja betaversion (30.6.2027) päivät ovat ehdotuksia. Pakettia kutsutaan vakaaksi vasta, kun sen testitapaukset menevät läpi ja kirjanpitäjä on hyväksynyt sen. Jos näin ei ole käynyt, paketti pysyy betaversiona eikä tavoitepäivää siirretä.

## Mitä seuraavaksi

obopissa on nyt kirjasto, `obop-edi`, joka lukee verkkolaskuja molemmissa syntakseissa, CII ja UBL: XRechnung, Peppol BIS Billing 3.0 ja pelkkä EN 16931. Se lukee numeron, päivämäärät, myyjän ja ostajan, rivit, arvonlisäveron erittelyn ja summat yhdeksi tietueeksi, hylkää vaarallisen XML:n ja on testattu omilla esimerkkitiedostoilla. Sitä ei ole vielä yhdistetty Laskutus-sovellukseen, joten verkkolaskua ei voi vielä ladata obopiin. Tulossa ovat vielä tarkistukset (summien täsmääminen, EN 16931:n ja XRechnungin säännöt sekä kaksoiskappaleiden etsiminen), ZUGFeRD-PDF:n sisältämän XML:n lukeminen ja kirjaston yhdistäminen Laskutus-sovellukseen.

Voit seurata työtä [repositoriossa](https://github.com/SpaceCorps/obop), jossa [Saksan paketin suunnitelma](https://github.com/SpaceCorps/obop/blob/main/docs/LOCALIZATION.md) ja sen taustalla olevat [päätökset](https://github.com/SpaceCorps/obop/blob/main/docs/DECISIONS.md) ovat julkisia.

## Lähteet

(haettu 2026-11-25 tai lähteen kohdalle merkittynä päivänä)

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
