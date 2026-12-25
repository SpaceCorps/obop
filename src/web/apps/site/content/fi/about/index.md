---
title: "Tietoa obopista"
description: "Tietoa obopista: SpaceCorpsin kehittämä avoimen lähdekoodin yritysalusta ihmisille ja tekoälyagenteille. Lähtökohtina ovat tietosuoja, käyttöoikeudet ja avoin ylläpito."
lead: "obop on avoimen lähdekoodin käyttöjärjestelmä yrityksille: yksi alusta, yksi tietomalli ja rehellinen kuvaus siitä, mikä on valmista."
eyebrow: "Tietoa obopista"
---

## Mitä rakennamme

Modulaarista yritysohjelmistoa suurten, kaiken kattavien toiminnanohjausjärjestelmien (ERP) hengessä, mutta avointa, siirrettävää ja alusta asti tekoälyagenteille valmista. Sisäänrakennettuja sovelluksia ovat muun muassa yhteystiedot, tuotteet, CRM, myynti, laskutus ja liittimet (ne kuusi, joilla on oma sovellussivu), ja mukana toimitetaan 24 pakettia (kirjanpito, varastonhallinta, valmistus, henkilöstö, projektit, kassa, verkkokauppa, verkkosivusto, sähköpostimarkkinointi, asiakastuki, asiakirjat ja muita), jotka ovat vielä beta- tai kokeiluvaiheessa.

obop on puhtaalta pöydältä tehty uusi toteutus ideoista, jotka ovat vuosikymmenten aikana osoittautuneet toimiviksi yritysohjelmistoissa. Se ei kopioi kenenkään koodia.

## Periaatteet

- **Yksi yritys, yksi alusta.** Kaikilla sovelluksilla on sama tietomalli, joten mitään ei tarvitse liimata yhteen.
- **Agentit ovat täysivaltaisia käyttäjiä, mutta rajattuja.** Rajatut tunnisteet, peitetyt henkilötiedot ja ihmisen hyväksyntä jokaiselle poistolle ja niille vaiheille, jotka moduuli merkitsee hyväksyntää vaativiksi.
- **Avoin ja siirrettävä.** Lähdekoodi on julkinen, tietokantana toimii PostgreSQL, ja yrityksen tiedot ovat sen omia.
- **Rehellinen.** Kerromme, mikä on valmista ja mikä ei. Emme keksi asiakkaita, lainauksia emmekä lukuja: tällä sivustolla ei ole niitä, koska mitään todellista näytettävää ei vielä ole.
- **Selkeä kieli.** Dokumentaatio ja käyttöliittymä sanovat asiat niin kuin ne ovat.

## Kuka obopia tekee

obopia tekee [SpaceCorps Technology AB](https://spacecorps.tech/), joka julkaisee sen [GitHubissa](https://github.com/SpaceCorps). Koodi, päätökset ja tiekartta ovat [repositoriossa](https://github.com/SpaceCorps/obop).

SpaceCorps tekee myös [Space3d-pelimoottoria, Rustilla kirjoitettua 3D-moottoria, joka toimii usealla alustalla](https://space3d.dev/), ja [SpaceCorps 2027 -peliä, avaruuteen sijoittuvaa massiivista moninpeliä macOS:lle, Windowsille ja Linuxille](https://play.spacecorps.tech/).

## Tekniikka

Palvelin on kirjoitettu Rustilla. Verkkosovellukset käyttävät Vite+:aa ja Reactia. Tämä verkkosivusto on staattinen, ja se luodaan VitePressillä Markdown-tiedostoista ja yhteisestä design-järjestelmästä. Käyttöliittymä ja tärkeimmät sivut ovat saatavilla seitsemällä kielellä (käännökset on luonnosteltu koneellisesti); muut sivut näytetään englanniksi.

## Mihin seuraavaksi

- [Alusta](/platform/): näin se toimii.
- [Tiekartta](/roadmap/): mikä on valmista ja mikä ei.
- [Yhteisö](/about/community/) ja [palvelun tila](/about/status/).
- [Ota yhteyttä](/contact/).
