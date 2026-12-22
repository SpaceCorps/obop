---
title: "Alusta"
description: "Näin obop-alusta toimii: instanssit ja yksi tietokanta yritystä kohti, moduulit ja markkinapaikka, käyttöoikeusryhmät, tietoluokat ja maskaus, hyväksynnät sekä MCP-, REST- ja CLI-rajapinnat."
lead: "Yksi ohjelma, yksi tietomalli, neljä tapaa käyttää. Tällä sivulla kerrotaan, miten osat liittyvät toisiinsa."
eyebrow: "Näin se toimii"
---

## Yksi instanssi yritystä kohti

Jokainen yritys toimii omassa **instanssissaan**, jolla on oma tietokanta, omat käyttäjät ja oma osoite. Ajat ohjelmaa itse: yksi `obop serve` on yksi instanssi. Samalla ohjelmalla on toinen tila, ohjaustaso (`obop platform serve`), jossa ihmiset rekisteröityvät ja luovat omia instanssejaan; instanssin luojasta tulee sen ensimmäinen ylläpitäjä. SpaceCorps ajaa sellaista ilmaista kokeilua varten (”Kokeile ilmaiseksi” sivun yläreunassa); maksullista palvelinhotellointia ei vielä tarjota. Katso [Instanssit](/docs/concepts/instances/).

Tallennuksena on SQLite kokeiluun ja PostgreSQL oikeaan käyttöön. Tietueet tallennetaan toistaiseksi JSON-dokumentteina; komentokerros tarkistaa kenttien tyypit, ja skeemanhallinta on suunnitteilla.

## Moduulit ovat sovelluksia

Sovellus on **moduuli**: kuvaus malleista, kentistä, käyttöoikeusryhmistä ja työnkulun toiminnoista. Kuudella sisäänrakennetulla sovelluksella on oma sivunsa tällä sivustolla (Contacts, Products, CRM, Sales, Invoicing, Connectors). 24 muuta toimitetaan paketteina, ja 22:lla niistä on myös oma sivu. Sovelluksia lisätään markkinapaikalta yhdellä napsautuksella, tai voit ladata oman tiedostosi.

Koska jokainen moduuli kulkee saman rekisterin kautta, yhteystieto on sama yhteystieto CRM:ssä, Salesissa ja Invoicingissa, ja jokainen moduuli saa samat rajapinnat, näkymät, käyttöoikeudet ja tietosuojasäännöt. Katso [Sovellukset ja moduulit](/docs/concepts/apps-and-modules/) ja [sovellusluettelo](/apps/).

## Markkinapaikka

Markkinapaikka on staattinen palvelin, joka tarjoaa tiedoston `index.json` ja yhden `obop.toml`-tiedoston pakettia kohti. Mukana tuleva luettelo toimitetaan ohjelman sisällä; instanssin voi osoittaa myös omalle palvelimellesi. Jokainen lataus validoidaan kuten oma latauksesi. Katso [Markkinapaikka](/marketplace/).

## Käyttöoikeudet

Käyttöoikeusryhmät, kuten `crm.user` tai `invoicing.manager`, nimetään mallien, kenttien ja toimintojen mukaan. Ihmisillä on ryhmiä; agenttitunnisteilla on osajoukko omistajansa ryhmistä. Katso [Käyttöoikeusryhmät](/docs/concepts/permission-groups/).

## Tietoluokat ja maskaus

Jokainen kenttä ilmoittaa tietoluokkansa (ei mikään, julkinen hakemisto, sisäinen, luottamuksellinen henkilöstötieto, erityisryhmä, talous, salaisuus) ja sen, onko se henkilötieto. Ihmiset näkevät arvot käyttöoikeuksiensa mukaan, paitsi salaisuus-luokan kenttiä, joita ei palauteta koskaan. Agentit näkevät henkilötiedot paikkamerkkeinä ja arkaluonteiset luokat eivät lainkaan, ja ne voivat välittää paikkamerkkejä takaisin viitatakseen arvoon näkemättä sitä. Katso [Tietoluokat ja maskaus](/docs/concepts/data-classes-and-masking/).

## Työnkulut ja hyväksynnät

Tilamuutokset ovat nimettyjä toimintoja. Toiminto voi vaatia tiukemman ryhmän ja hyväksynnän. Agentti voi vain ehdottaa toimintoa, joka vaatii hyväksynnän: palvelin palauttaa suunnitelman eikä muuta mitään, ennen kuin ihminen hyväksyy sen. Myös tietueiden poistamisen agentit vain ehdottavat. Katso [Työnkulut ja hyväksynnät](/docs/concepts/workflows-and-approvals/).

## Neljä tapaa käyttää, yksi komentojen joukko

| Rajapinta      | Kenelle                              | Miten                                                                                                                        |
| -------------- | ------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------- |
| Verkkosovellus | Ihmisille                            | Muodostetaan moduulien kuvauksista: luettelot, taulut, lomakkeet.                                                            |
| REST           | Skripteille, palveluille, agenteille | `POST /api/{model}/{command}` Bearer-tunnisteella. [REST-viite](/docs/reference/rest-api/)                                   |
| MCP            | Tekoälyagenteille                    | `obop mcp` stdio-yhteydellä tai `/mcp` HTTP:n kautta, yksi työkalu komentoa kohti. [Yhdistä MCP:n kautta](/docs/agents/mcp/) |
| CLI            | Komentoriville ja cronille           | `obop call model command key=value`. [CLI-viite](/docs/reference/cli/)                                                       |

Kaikki kutsuvat samaa jakelijaa, joten käyttöoikeustarkistukset, maskaus ja hyväksynnät ovat täsmälleen samat.

## Mitä se ei ole (vielä)

Tämä kannattaa tietää ennen sitoutumista:

- Deklaratiivisten pakettien lisäksi koodiportaita ei ole (ei WebAssembly-komponentteja eikä etäsovelluksia), joten sovelluspaketti ei suorita omaa koodia eikä voi määritellä kutsuja muihin järjestelmiin, mutta se voi määritellä lasketut summat ja toiminnot, jotka muuttavat muita tietueita samassa tietokannassa.
- Vain osa sovelluksista (esimerkiksi Expenses, Timesheets, HR:n lomapyynnöt, Documents ja Dashboards) rajaa, mitkä tietueet henkilö näkee. CRM, Sales ja Invoicing eivät tee niin.
- Tietoturvaloki kirjaa esimerkiksi tili-, kirjautumis-, tietoturva-asetus-, moduuli- ja allekirjoitustapahtumat, mutta se ei ole historia liiketoimintatietueiden muutoksista.
- Suunniteltua koko yrityksen tietojen vientitoimintoa ei ole rakennettu. Listan voi viedä CSV-tiedostona verkkosovelluksesta (enintään 20 000 tietuetta), ja `obop backup --plain` kirjoittaa tietokannan tietueet ja ladatut tiedostot salaamattomaan tiedostoon (lyhytikäiset arvot, kuten istunnot, jäävät pois; salaisuudet pysyvät sinetöityinä, mutta jos et asettanut `OBOP_SECRET_KEY`-avainta, obopin niille luoma avain on tiedostossa).
- Ohjaustaso ei ota käyttöön luomiensa instanssien ajastettuja varmuuskopioita (jos ajat instanssia itse, voit ottaa ne käyttöön).

[Tiekartta](/roadmap/) kertoo, mikä on valmista ja mikä ei.
