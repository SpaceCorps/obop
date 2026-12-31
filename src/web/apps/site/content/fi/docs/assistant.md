---
title: "Tekoälyavustajan käyttö"
description: "Näin käytät obopin hallintanäkymän tekoälyavustajaa ja näin se otetaan käyttöön: kysyminen, ehdotusten hyväksyminen, tason valinta, mallin yhdistäminen omalla avaimella ja viestien merkitys."
lead: "Kaikille, jotka työskentelevät avustajan kanssa, ja sille, joka ottaa sen käyttöön."
---

Mitä avustaja osaa, mihin se ei pääse ja mitä instanssistasi lähtee ulos, kerrotaan sivulla [Tekoälyavustaja](/assistant/). Tämä sivu on käyttöohje.

## Kysy jotain

1. Valitse yläpalkista _Tekoälyavustaja_ tai paina Ctrl+J (Macilla Cmd+J). Avoinna olevan sivun viereen avautuu paneeli. Hyvin kapeassa puhelimessa painike on tilivalikossa.
2. Kirjoita kysymys tai tehtävä ja paina Enter. Shift+Enter aloittaa uuden rivin.
3. Lue vastaus. Rivin _Käytetty 1 työkalua_ voi avata: se näyttää, mikä komento ajettiin, mitä se sai ja mitä se palautti.

Kun avustaja työskentelee, lähetyspainikkeessa lukee _Pysäytä_. Sillä pysäytät vastauksen: avustaja ei aloita enää mitään uutta. Jo tehdyt muutokset pysyvät voimassa, ja keskustelussa kerrotaan, että pysäytit vastauksen ja mitä siihen mennessä ehdittiin tehdä.

Siinä, mitä avustaja lukee tietueistasi, se näkee nimet, sähköpostiosoitteet ja muut henkilötiedoiksi merkityt kentät vain peitetunnisteina. Se ei siis voi etsiä yhteystietoa nimellä: anna sille jotain muuta, esimerkiksi liidin otsikko tai tilauksen numero. Vastauksessa näet taas oikeat nimet. Sen, mitä kirjoitat, ja vapaan tekstin, kuten otsikot ja kuvaukset, se näkee sellaisenaan: katso [Mitä instanssistasi lähtee ulos](/assistant/#mita-instanssistasi-lahtee-ulos-ja-minne).

_Avaa koko sivuna_ näyttää saman keskustelun omalla sivullaan, aiemmat keskustelusi vieressä.

## Päätä sen ehdotuksista

Tasolla _Avustaja_ jokaisesta muutoksesta tulee pyyntö.

1. Keskustelussa on kortti _Odottaa hyväksyntääsi_. Valitse _Tarkista_.
2. Pyyntö näyttää, mikä muuttuisi. _Hyväksy ja luo_ (tai _Hyväksy ja tallenna_, _Hyväksy ja poista_) toteuttaa sen. _Hylkää_ hylkää sen; voit antaa syyn, ja avustaja voi lukea sen.

Samat pyynnöt ovat sivulla _Hyväksynnät_, yläpalkin valintamerkkipainikkeen takana. Painikkeen luku kertoo, montako pyyntöä odottaa sinua. Katso [Hyväksyntäkierros](/docs/agents/approvals/).

## Keskustelusi

Avaa paneelin yläreunasta _Keskustelut_. Voit hakea keskusteluja, nimetä niitä uudelleen tai arkistoida niitä. Poista keskustelu valitsemalla sen vieressä oleva roskakori ja vahvistamalla poisto.

- obopissa vain sinä voit avata keskustelusi.
- _Poista_ poistaa keskustelun ja sen viestit tietokannasta pysyvästi. Aiemmin otettu varmuuskopio sisältää ne edelleen.
- obop ei poista keskusteluja itse. Niille ei ole vielä säilytysaikaa.

## Valitse, mitä se saa tehdä yksin

Tarvitset ylläpitäjän käyttöoikeuden (`platform.admin`). Avaa _Mukauta, Tekoälyagentit_, siirrä liukusäädintä ja valitse _Tallenna_. Viestikentän vieressä oleva painike avaa saman säätimen; siinä tehty valinta tulee voimaan vasta, kun valitset _Aseta kaikille_. Ennen tasoa _Täysi_ kysytään vahvistus kummassakin paikassa.

Koko instanssilla on yksi taso, joten se koskee kaikkia. Liukusäätimellä tehty muutos kirjataan tietoturvalokiin.

## Yhdistä malli

Avustaja tarvitsee sellaisen palvelun osoitteen ja avaimen, joka ymmärtää Anthropicin Messages-rajapintaa. Aseta molemmat palvelimella ja käynnistä obop uudelleen; [Käytä omalla avaimellasi](/assistant/#kayta-omalla-avaimellasi) näyttää, miten se tehdään Dockerissa:

```bash
OBOP_AI_BASE_URL=https://api.anthropic.com
OBOP_AI_KEY=your-key
```

| Muuttuja               | Mitä se tekee                                                                                                                                                                                                                                                                                                 | Kun sitä ei ole asetettu                                             |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| `OBOP_AI_BASE_URL`     | Mallin tarjoajan tai oman välityspalvelimesi osoite. Sen alussa on oltava `https`, sillä on oltava voimassa oleva varmenne ja sen on johdettava julkiseen IP-osoitteeseen: yksityisessä verkossa tai samalla koneella oleva osoite hylätään. obop lähettää kysymyksensä sen alle osoitteeseen `/v1/messages`. | Avustaja ilmoittaa _Tekoälyä ei ole otettu käyttöön_.                |
| `OBOP_AI_KEY`          | Avain tuohon osoitteeseen. obop ei koskaan näytä sitä eikä kirjoita sitä lokiin.                                                                                                                                                                                                                              | Avustaja ilmoittaa _Tekoälyä ei ole otettu käyttöön_.                |
| `OBOP_AI_EU`           | `1` ilmoittaa, että mallipalvelu ja kaikki sen takana olevat säilyttävät tiedot EU:ssa. obop ei voi tarkistaa sitä: se on oma ilmoituksesi. Sillä on merkitystä vain, kun _Vain EU_ on päällä _Liittimet_-sovelluksessa.                                                                                      | Kun _Vain EU_ on päällä, avustaja ei lähetä mitään.                  |
| `OBOP_AI_MODEL`        | Mallin nimi.                                                                                                                                                                                                                                                                                                  | Ensimmäinen muuttujasta `OBOP_AI_MODELS`, muuten `claude-sonnet-5-6` |
| `OBOP_AI_MODELS`       | Mallien nimet pilkuilla erotettuna, enintään 16. Ylläpitäjä voi silloin valita niistä yhden kohdassa _Mukauta, Tekoälyagentit_.                                                                                                                                                                               | Vain tuo yksi malli                                                  |
| `OBOP_AI_AUTONOMY`     | Taso, kunnes ylläpitäjä valitsee jonkin: `0` Vain luku, `1` Luku ja luonnokset, `2` Avustaja, `3` Täysi.                                                                                                                                                                                                      | `2`                                                                  |
| `OBOP_AI`              | `off` poistaa avustajan instanssista. Mikään näkymä ei voi ottaa sitä takaisin käyttöön.                                                                                                                                                                                                                      | Avustaja on käytössä.                                                |
| `OBOP_AI_TURNS`        | Kuinka monta vastausta koko instanssi työstää yhtä aikaa, 1–64. Kysymys, jolle ei ole vapaata paikkaa, odottaa sitä enintään 30 sekuntia.                                                                                                                                                                     | `32`                                                                 |
| `OBOP_AI_PROMPT_CACHE` | `off` jättää pois merkinnät, joiden avulla palveluntarjoaja säilyttää pyynnön toistuvan osan muutaman minuutin ja lukee sen halvemmalla. Osoitteelle, joka ei hyväksy merkintöjä.                                                                                                                             | Käytössä                                                             |

- **Aseta tarjoajan palvelussa kuluraja.** obop rajoittaa yhden vastauksen kokoa (katso alla), mutta ei rahaa, jonka käytät.
- **Salli osoite.** Jos ylläpitäjä pitää _Liittimet_-sovelluksessa luetteloa sallituista palvelimista, osoitteen palvelimen on oltava siinä. Jos tietovirrat on siellä kytketty pois, avustajakin on pois päältä.

## Kytke se pois

Ylläpitäjä kytkee sen kaikilta pois kohdassa _Mukauta, Tekoälyagentit_ kytkimellä _Ota tekoälyavustaja käyttöön_. Yläpalkin painike katoaa silloin. Palvelimella `OBOP_AI=off` tekee saman.

## Rajat

- Yksi vastaus saa kestää 120 sekuntia, kysyä mallilta 8 kertaa ja käyttää 80 000 tokenia. Se saa muuttaa heti 25 tietuetta.
- Yksi henkilö voi lähettää 20 viestiä minuutissa, ja 3 keskustelua voi vastata yhtä aikaa.
- Kysymyksen mukana avustaja saa keskustelun aiemmat viestit: enintään 30 viestiä ja enintään 24 000 merkkiä. Kun keskustelu kasvaa tätä pidemmäksi, vanhempi puolisko jätetään pois.
- Pyyntö, josta kukaan ei päätä, päättyy 7 päivän kuluttua.

## Mitä viestit tarkoittavat

Viestit ovat hallintanäkymän kielellä.

| Viesti                                                                           | Mitä se tarkoittaa                                                                                                                                                                                                 |
| -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Tekoälyä ei ole otettu käyttöön                                                  | Osoite tai avain puuttuu, tai osoitteen alusta puuttuu `https://`. Katso [Yhdistä malli](#yhdista-malli).                                                                                                          |
| Tekoälyavain hylättiin. Ylläpitäjän on tarkistettava se.                         | Tarjoaja ei hyväksy avainta `OBOP_AI_KEY`.                                                                                                                                                                         |
| Tekoälypalvelu ei tunne mallia ...                                               | `OBOP_AI_MODEL` nimeää mallin, jota tarjoajalla ei ole.                                                                                                                                                            |
| Tekoälypalvelu ei ole käytettävissä. Yritä myöhemmin uudelleen.                  | Tarjoaja on ruuhkautunut tai siihen ei saada yhteyttä, tai sen tili on saavuttanut rajan tai siltä on loppunut saldo. Tai obop hylkää osoitteen, koska sen alussa on `http://` tai se johtaa yksityiseen verkkoon. |
| Pysähdyin ennen loppua: ...                                                      | Vastaus saavutti jonkin yllä olevista rajoista. Viesti kertoo, mitä siihen mennessä muutettiin. Pyydä kerralla vähemmän.                                                                                           |
| Tietovirtaukset on poistettu käytöstä tässä instanssissa.                        | Ylläpitäjä on kytkenyt kaikki tietovirrat pois _Liittimet_-sovelluksessa.                                                                                                                                          |
| Tekoälypalvelun osoite ei ole tämän instanssin sallittujen isäntien luettelossa. | Lisää muuttujan `OBOP_AI_BASE_URL` palvelin _Liittimet_-sovelluksen luetteloon.                                                                                                                                    |
| Avustajaa käyttää juuri nyt moni, eikä se ehtinyt ottaa viestiäsi vastaan.       | Instanssi työsti koko sen ajan, jonka viestisi saattoi odottaa, jo niin monta vastausta kuin se ottaa kerralla (`OBOP_AI_TURNS`). Mitään ei tallennettu eikä muutettu: lähetä viesti hetken kuluttua uudelleen.    |
