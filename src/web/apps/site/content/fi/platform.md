---
title: "Alusta"
description: "Näin obop toimii: instanssit ja jokaisen yrityksen oma tietokanta, moduulit ja moduulikauppa, käyttöoikeusryhmät, tietoluokat ja tietojen peittäminen, hyväksynnät sekä MCP, REST ja CLI."
lead: "Yksi ohjelma, yksi tietomalli, neljä käyttötapaa. Tällä sivulla kerrotaan, miten osat liittyvät toisiinsa."
eyebrow: "Näin se toimii"
---

## Jokaiselle yritykselle oma instanssi

Jokainen yritys toimii omassa **instanssissaan**, jolla on oma tietokanta, omat käyttäjät ja oma osoite. Ylläpidät ohjelmaa itse: yksi `obop serve` on yksi instanssi. Samalla ohjelmalla on toinenkin toimintatila, hallintapalvelu (`obop platform serve`), jossa ihmiset rekisteröityvät ja luovat omia instanssejaan; instanssin luojasta tulee sen ensimmäinen ylläpitäjä. SpaceCorps ylläpitää tällaista palvelua ilmaista kokeilua varten (valitse sivun yläreunasta ”Kokeile ilmaiseksi”); maksullista ylläpitopalvelua ei vielä tarjota. Katso [Instanssit](/docs/concepts/instances/).

Tietokantana on kokeilussa SQLite ja varsinaisessa käytössä PostgreSQL. Tietueet tallennetaan toistaiseksi JSON-dokumentteina; komentokerros tarkistaa kenttien tyypit, ja skeemanhallinta on suunnitteilla.

## Moduulit ovat sovelluksia

Sovellus on **moduuli**: kuvaus tietuetyypeistä, kentistä, käyttöoikeusryhmistä ja työnkulun toiminnoista. Kuudella sisäänrakennetulla sovelluksella on oma sivu tällä sivustolla (Yhteystiedot, Tuotteet, CRM, Myynti, Laskutus, Liittimet). Lisäksi mukana toimitetaan 24 pakettia, joista 22:lla on myös oma sivu. Voit lisätä sovelluksia moduulikaupasta yhdellä napsautuksella tai ladata palveluun oman tiedostosi.

Koska jokainen moduuli kulkee saman rekisterin kautta, yhteystieto on sama CRM:ssä, myynnissä ja laskutuksessa, ja jokainen moduuli saa saman rajapinnan ja samat näkymät, käyttöoikeudet ja tietosuojasäännöt. Katso [Sovellukset ja moduulit](/docs/concepts/apps-and-modules/) ja [sovellusluettelo](/apps/).

## Moduulikauppa

Moduulikauppa on staattinen palvelin, joka tarjoaa tiedoston `index.json` ja jokaisesta paketista yhden `obop.toml`-tiedoston. Mukana tuleva luettelo toimitetaan ohjelman sisällä; instanssin voi asettaa käyttämään myös omaa palvelintasi. Jokainen moduulikaupasta haettu paketti tarkistetaan samalla tavalla kuin itse palveluun ladattu paketti. Katso [Moduulikauppa](/marketplace/).

## Käyttöoikeudet

Tietuetyypit, kentät ja toiminnot kertovat, minkä käyttöoikeusryhmän ne vaativat, esimerkiksi `crm.user` tai `invoicing.manager`. Ihmiset kuuluvat ryhmiin; agenttitunnisteella on osa omistajansa ryhmistä. Katso [Käyttöoikeusryhmät](/docs/concepts/permission-groups/).

## Tietoluokat ja tietojen peittäminen

Jokaisella kentällä on tietoluokka (ei luokkaa, julkinen hakemisto, sisäinen, luottamuksellinen henkilöstötieto, erityinen henkilötietoryhmä, taloustieto, salaisuus) ja merkintä siitä, onko se henkilötieto. Ihmiset näkevät arvot käyttöoikeuksiensa mukaan, paitsi salaisuuksiksi luokiteltuja kenttiä, joita ei palauteta koskaan. Agentit näkevät henkilötiedot peitetunnisteina eivätkä näe arkaluonteisia luokkia lainkaan, ja ne voivat viitata arvoon lähettämällä peitetunnisteen takaisin näkemättä itse arvoa. Katso [Tietoluokat ja peittäminen](/docs/concepts/data-classes-and-masking/).

## Työnkulut ja hyväksynnät

Tilamuutokset ovat nimettyjä toimintoja. Toiminto voi vaatia tiukemman ryhmän ja hyväksynnän. Agentti voi vain ehdottaa toimintoa, joka vaatii hyväksynnän: palvelin palauttaa hyväksyntäpyynnön eikä muuta mitään, ennen kuin ihminen hyväksyy sen. Myös tietueiden poistamista agentit voivat vain ehdottaa. Katso [Työnkulut ja hyväksynnät](/docs/concepts/workflows-and-approvals/).

## Neljä käyttötapaa, samat komennot

| Käyttötapa     | Kenelle                              | Miten                                                                                                                          |
| -------------- | ------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------ |
| Verkkosovellus | Ihmisille                            | Luodaan moduulien kuvauksista: luettelot, taulut, lomakkeet.                                                                   |
| REST           | Skripteille, palveluille, agenteille | `POST /api/{model}/{command}` Bearer-tunnisteella. [REST-viiteopas](/docs/reference/rest-api/)                                 |
| MCP            | Tekoälyagenteille                    | `obop mcp` stdio-yhteydellä tai `/mcp` HTTP-yhteydellä, yksi työkalu komentoa kohti. [Yhdistä MCP:n kautta](/docs/agents/mcp/) |
| CLI            | Komentoriville ja cronille           | `obop call model command key=value`. [CLI-viiteopas](/docs/reference/cli/)                                                     |

Kaikki käyttävät samaa komentojen käsittelijää, joten käyttöoikeuksien tarkistus, tietojen peittäminen ja hyväksynnät toimivat täsmälleen samalla tavalla.

## Mitä obop ei (vielä) ole

Tämä kannattaa tietää ennen kuin sitoudut:

- Paketit ovat pelkkiä kuvauksia, eikä omaa koodia sisältäviä laajennuksia ole (ei WebAssembly-komponentteja eikä etäsovelluksia). Sovelluspaketti ei siis suorita omaa koodia eikä voi määritellä kutsuja muihin järjestelmiin, mutta se voi määritellä laskettuja summia ja toimintoja, jotka muuttavat muita tietueita samassa tietokannassa.
- Vain osa sovelluksista (esimerkiksi Kulut, Tuntiseuranta, Henkilöstön poissaolopyynnöt, Asiakirjat ja Koontinäytöt) rajaa, mitkä tietueet käyttäjä näkee. CRM, Myynti ja Laskutus eivät rajaa.
- Tietoturvaloki kirjaa esimerkiksi tileihin, kirjautumisiin, tietoturva-asetuksiin, moduuleihin ja allekirjoituksiin liittyvät tapahtumat, mutta se ei ole liiketoimintatietueiden muutoshistoria.
- Suunniteltua koko yrityksen tietojen vientiä ei ole vielä tehty. Luettelon voi viedä CSV-tiedostona verkkosovelluksesta (enintään 20 000 tietuetta), ja `obop backup --plain` kirjoittaa tietokannan tietueet ja ladatut tiedostot salaamattomaan tiedostoon (lyhytikäiset arvot, kuten istunnot, jäävät pois; salaisuudet pysyvät salattuina, mutta jos et ole asettanut avainta `OBOP_SECRET_KEY`, obopin niille luoma avain on tiedostossa).
- Hallintapalvelu ei ota käyttöön luomiensa instanssien ajastettuja varmuuskopioita (jos ylläpidät instanssia itse, voit ottaa ne käyttöön).

[Tiekartta](/roadmap/) kertoo, mikä on valmista ja mikä ei.
