---
title: "Luo agenttitunniste"
description: "Luo rajattu agenttitunniste hallinnassa, REST-rajapinnan kautta (POST /api/auth/agent-token) tai komentoriviltä (obop agent-token). Tunniste näytetään vain kerran, ja se voi vain kaventaa sitä, mitä sen omistaja saa tehdä."
lead: "Agenttitunniste on Bearer-tunniste, joka kuuluu yhdelle henkilölle ja sisältää luettelon käyttöoikeusryhmistä. Luo oma tunniste jokaiselle agentille ja tehtävälle."
---

## Mikä tunniste on

- Se kuuluu henkilölle, joka sen loi (_omistajalle_), ja sillä on osa tämän ryhmistä.
- Se näytetään **vain kerran**. obop tallentaa siitä vain tiivisteen, joten kadonnutta tunnistetta ei voi palauttaa; luo uusi.
- Se alkaa merkeillä `obop_`. Säilytä sitä kuin salasanaa.
- Vain ihminen voi luoda tunnisteita. Agentti ei voi luoda toista tunnistetta.
- Se ei vanhene. Omistaja voi mitätöidä sen milloin tahansa (katso [Luettele ja mitätöi](#luettele-ja-mitatoi)). Se ei myöskään toimi, kun omistajan tili on poistettu käytöstä, ja se lakkaa toimimasta pysyvästi, kun omistajan käyttöoikeudet päätetään.

## Valitse käyttöoikeusryhmät

Tunnisteen oikeudet (rajapinnassa _scopes_) ovat [käyttöoikeusryhmiä](/docs/concepts/permission-groups/). Mieti, mitä agentin pitää tehdä, ja anna sille vain siihen tarvittavat ryhmät. Sisäänrakennettujen sovellusten tavallisia ryhmiä:

| Ryhmä               | Agentti voi                                                        |
| ------------------- | ------------------------------------------------------------------ |
| `base.user`         | lukea ja muokata yhteystietoja (henkilötiedot pysyvät peitettyinä) |
| `crm.user`          | lukea ja muokata liidejä ja siirtää niitä myyntiputkessa           |
| `sales.user`        | lukea ja muokata tarjouksia ja tilauksia                           |
| `invoicing.user`    | lukea ja muokata laskuja ja peruuttaa luonnoksia                   |
| `invoicing.manager` | ehdottaa laskun kirjaamista (ihminen hyväksyy sen silti)           |
| `product.user`      | lukea tuotteita ja hintoja                                         |

Asennetut paketit tuovat omat ryhmänsä, esimerkiksi `helpdesk.agent`. [Sovellussivuilla](/apps/) luetellaan kunkin sovelluksen ryhmät.

## Hallinnassa

Avaa _Mukauta, Tietoturva_ ja siirry kohtaan **Agenttitunnisteet**. Kirjoita nimi (ohjelma tai agentti, joka käyttää tunnistetta), valitse ryhmät ja sitten **Luo agenttitunniste**. Tunniste näytetään vain kerran, ja vieressä on painike **Kopioi**; valitse **Valmis**, kun olet tallentanut tunnisteen. Osiossa luetellaan myös luomasi tunnisteet, ja jokaisella on painike **Mitätöi**.

## REST-rajapinnan kautta

Kirjaudu ensin sisään omalla tililläsi ja pyydä sitten tunniste. Tätä varten instanssin on oltava käynnissä; esimerkeissä käytetään paikallista instanssia portissa 8080.

```bash
curl -s -X POST http://127.0.0.1:8080/api/auth/login \
  -H 'content-type: application/json' \
  -d '{"username":"alice","password":"your password"}'
```

Vastaus on `{"token":"obop_..."}`: istuntotunniste, joka on voimassa 12 tuntia. Jos tilillä on käytössä kaksivaiheinen tunnistautuminen, vastaus on sen sijaan `{"mfa_required":true,"mfa_token":"..."}`; lähetä silloin todennussovelluksesi koodi muodossa `{"mfa_token":"...","code":"123456"}` osoitteeseen `POST /api/auth/login/mfa`, niin saat istuntotunnisteen. Luo agenttitunniste käyttämällä istuntotunnistetta Bearer-tunnisteena:

```bash
curl -s -X POST http://127.0.0.1:8080/api/auth/agent-token \
  -H "Authorization: Bearer $SESSION_TOKEN" \
  -H 'content-type: application/json' \
  -d '{"scopes":["base.user","crm.user"],"label":"triage-bot"}'
```

```json
{ "token": "obop_1e00c3..." }
```

Kenttä `scopes` on pakollinen, eikä se saa olla tyhjä. Siinä nimetään ryhmiä, jotka on merkitty omalle tilillesi. Ylläpitäjä (henkilö, jolla on `platform.admin`) voi nimetä minkä tahansa instanssin ryhmän, koska hänen ryhmänsä kattaa jo ne kaikki. Tunnisteessa on silti vain nimeämäsi ryhmät: `*` ei ole ryhmä, joten se hylätään, ja samoin hylätään ryhmä, jota mikään asennettu moduuli ei määrittele. Kentän `label` pituus on enintään 80 merkkiä yhdellä rivillä. Jos instanssi on luotu hallintapalvelussa, käytä osoitteen `127.0.0.1:8080` sijasta sen omaa osoitetta ja käyttäjätunnuksena sähköpostiosoitetta, jolla rekisteröidyit.

## Komentoriviltä

Jos ylläpidät obopia itse, voit luoda tunnisteen suoraan komentoriviltä. Komento käyttää tietokantaa suoraan, joten suorita se koneella, jolta tietokantaan on yhteys:

```bash
obop agent-token alice --scopes base.user,crm.user --label triage-bot
```

```text
obop_1e00c32430532fdcef...
shown once; store it like a password
```

Lisää `--db postgres://...` (tai aseta `OBOP_DATABASE_URL`), jos instanssi ei käytä oletusta `sqlite://obop.db`. Ryhmiä koskee sama sääntö kuin REST-rajapinnassa, nyt nimeämäsi käyttäjän osalta. Komentorivillä ei voi vielä luetella eikä mitätöidä tunnisteita.

## Luettele ja mitätöi

Näet ja mitätöit omat agenttitunnisteesi kohdassa _Mukauta, Tietoturva, Agenttitunnisteet_ tai REST-rajapinnan kautta istuntotunnisteellasi:

```bash
curl -s http://127.0.0.1:8080/api/auth/agent-tokens \
  -H "Authorization: Bearer $SESSION_TOKEN"
```

```json
{
  "tokens": [
    {
      "id": "5f0c...",
      "label": "triage-bot",
      "scopes": ["base.user", "crm.user"],
      "created_at": 1794650000
    }
  ],
  "delegable": ["base.user", "crm.user"]
}
```

`tokens` ei koskaan sisällä itse tunnistetta, vain jokaisen nimen ja sen, mitä se saa tehdä. `delegable` on luettelo ryhmistä, jotka voit antaa uudelle tunnisteelle. Mitätöi tunniste lähettämällä POST-pyyntö sen `id`:n mukaiseen osoitteeseen:

```bash
curl -s -X POST http://127.0.0.1:8080/api/auth/agent-tokens/5f0c.../revoke \
  -H "Authorization: Bearer $SESSION_TOKEN"
```

Tunniste lakkaa toimimasta heti. Vain omistaja voi tehdä tämän: ylläpitäjä ei voi luetella eikä mitätöidä toisen henkilön tunnisteita yksitellen (tilin poistaminen käytöstä tai käyttöoikeuksien päättäminen lopettaa ne kaikki). Sekä tunnisteen luominen että mitätöinti kirjataan tietoturvalokiin, ilman itse tunnistetta.

## Käytä tunnistetta MCP-yhteydessä

Samalla tunnisteella MCP-asiakasohjelma yhdistetään instanssin MCP-etäpalvelimeen `https://YOUR-INSTANCE/mcp`: lähetä tunniste muodossa `Authorization: Bearer obop_...` (asiakasohjelmissa on sitä varten `headers`-kenttä tai Bearer-tunnisteen muuttuja). Komentoriviltä tai REST-rajapinnan kautta luotu tunniste käy molempiin; mitään erityistä MCP:tä varten ei tarvitse luoda. Muista nämä asiat:

- Luo jokaiselle asiakasohjelmalle oma tunniste ja anna sille vain ne ryhmät, jotka se tarvitsee. MCP-työkalujen luettelossa ovat täsmälleen ne komennot, jotka ryhmät sallivat.
- Myös kirjautumisessa saatu istuntotunniste toimii, mutta se vanhenee 12 tunnissa (agenttitunniste ei vanhene), ja se toimii sinun nimissäsi: henkilötietoja ei peitetä, ja hyväksyntää vaativat komennot suoritetaan ilman hyväksyntää. Käytä agentille agenttitunnistetta.
- Tunniste on lähetettävä jokaisessa pyynnössä, ei vain ensimmäisessä; asiakasohjelmat tekevät niin, kun tunniste on niiden asetuksissa.
- Selainkirjautumista (OAuth) tukevat asiakasohjelmat eivät tarvitse kopioitua tunnistetta: ne yhdistetään kirjautumalla, ja ne saavat tunnin voimassa olevan tunnisteen, joka toimii vain osoitteessa `/mcp`. Emme ole vielä kokeilleet tätä Claude Desktopilla, claude.ai:lla emmekä Claude Codella; katso [Yhdistä MCP:n kautta](/docs/agents/mcp/#yhdista-selainkirjautumisella-oauth).

## Säilytä tunniste turvallisesti

- Tallenna se ympäristömuuttujaan tai salaisuuksien hallintaan, älä repositorioon.
- Luo mieluiten yksi tunniste agenttia ja tehtävää kohti ja anna kullekin vain ne ryhmät, jotka kyseinen agentti tarvitsee.
- Asiakasohjelman asetustiedostossa olevan tunnisteen voi lukea kuka tahansa ja mikä tahansa ohjelma, joka pääsee tiedostoon.

## Virheet

| Vastaus                                                                            | Merkitys                                                                                                             |
| ---------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `400 {"error":"an agent token needs at least one scope"}`                          | `scopes` oli tyhjä.                                                                                                  |
| `400 {"error":"you do not hold invoicing.manager, so you cannot delegate it"}`     | Pyysit ryhmää, jota tililläsi ei ole, etkä ole ylläpitäjä.                                                           |
| `400 {"error":"nope.user is not a registered permission group, ..."}`              | Ylläpitäjä pyysi ryhmää, jota mikään asennettu moduuli ei määrittele.                                                |
| `400 {"error":"only a human user can issue agent tokens"}`                         | Pyysit uutta tunnistetta agenttitunnisteella.                                                                        |
| `401`                                                                              | Istuntotunniste puuttuu, on väärä tai on vanhentunut.                                                                |
| `403 {"error":"two-factor authentication must be set up before you can continue"}` | Tilillä on ensin otettava käyttöön kaksivaiheinen tunnistautuminen; siihen asti tällä istunnolla voi tehdä vain sen. |

Seuraavaksi: [yhdistä MCP:n kautta](/docs/agents/mcp/) tai [käytä REST-rajapintaa](/docs/agents/rest/).
