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

## Ennen käyttöönottoa

Tarkista käyttöoikeudet, tallennustila ja asetukset.

- Paketti voi tarkistaa kokonaisluvun WebAssembly-komponentilla tai lähettää valitut kentät ulkoiseen sovellukseen allekirjoitetulla HTTPS-webhookilla. Ylläpitäjä hyväksyy komennot erikseen kullekin pakettiversiolle. Komponentti vaatii eristetyn ympäristön.
- CRM:ssä, myynnissä ja laskutuksessa näkyvyys riippuu omistajasta ja esihenkilöroolista. Rivit noudattavat tilauksen tai laskun oikeuksia. Hakemistot ja kirjanpito jaetaan roolin mukaan. Määritä vanhoille tietueille omistajat päivityksen yhteydessä.
- Muutoshistoria kertoo, kuka muutti mitäkin kenttää ja milloin. Tarvitset voimassa olevan lukuoikeuden sekä tietueeseen että kyseiseen kenttään. Historia tallentaa ja näyttää vanhat ja uudet arvot vain tallennetuille luokan `none` valinta-, kyllä/ei- ja kokonaislukukentille, jotka eivät sisällä henkilötietoja. Muista kentistä näkyy vain nimi. Agentit eivät näe arvoja historiassa. Tavallisia lukutapahtumia ei kirjata. Tilitapahtumat kirjataan erilliseen turvallisuuslokiin.
- Omistaja, jolla on `api.export_owner`, voi viedä tietueet ja tiedostot kirjauduttuaan uudelleen. Suojaa arkisto. CSV-viennin raja on 20 000 riviä. Käytä palautukseen salattuja varmuuskopioita. Jos `OBOP_SECRET_KEY` puuttuu, `obop backup --plain` voi sisältää luodun avaimen.
- Hallintapalvelu ajoittaa päivittäiset varmuuskopiot, kun ylläpitäjä määrittää asetuksen `OBOP_INSTANCE_BACKUP_DIR`. Käytä pysyvää tallennustilaa, säilytä avaimet erillään ja testaa palautus.

[Tiekartta](/roadmap/) kertoo, mikä on valmista ja mikä ei.
