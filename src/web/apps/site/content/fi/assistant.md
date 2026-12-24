---
title: "Tekoälyavustaja"
description: "obopin hallintanäkymän tekoälyavustaja: mitä se osaa, neljä tasoa sille, mitä se saa tehdä yksin, mihin se ei pääse, mitä instanssistasi lähtee ulos ja miten käytät sitä omalla avaimellasi."
lead: "Kysy omista tietueistasi tavallisin sanoin tai kerro, minkä pitää muuttua. Sinä päätät, mitä se saa tehdä yksin, ja vain ihminen voi hyväksyä."
eyebrow: "Hallintanäkymässä"
---

obopin hallintanäkymässä on tekoälyavustaja. Se kuuluu maksuttomaan Apache-2.0-versioon, kuten kaikki muukin obopissa. Se vastaa, kun instanssin palvelinta hoitava henkilö on yhdistänyt siihen tekoälymallin: katso [Käytä omalla avaimellasi](#kayta-omalla-avaimellasi).

## Missä mennään nyt

- Avustaja on uusi. Olemme testanneet sitä skriptillä, joka esittää tekoälymallia, mutta emme vielä oikealla mallilla.
- Ilmaisessa kokeilussa ei ole yhdistettyä tekoälymallia, joten avustaja ei vastaa siellä.
- Hosting-paketit, joihin kuuluu tekoälykiintiö, ovat ehdotus. Niistä ei ole päätetty, niitä ei tarjota eikä niistä veloiteta; katso [Hinnoittelu](/pricing/).

## Mitä se osaa

Avaa se yläpalkin painikkeesta _Tekoälyavustaja_ tai näppäimillä Ctrl+J (Macilla Cmd+J) ja kirjoita, mitä haluat tietää tai mitä pitää tapahtua.

<figure class="shot">
<img src="/pictures/assistant/chat.fi.png" alt="Avustaja hallintanäkymässä. Henkilö kysyy, mitkä liidit ovat vielä avoinna, ja saa neljän liidin luettelon ja niiden summan. Sitten hän pyytää uutta liidiä kahvilalle, ja kortti kertoo, että muutos odottaa hyväksyntää." width="640" height="760" loading="lazy">
<figcaption>Oikea hallintanäkymä esimerkkitiedoilla. Kuvan vastaukset tulevat skriptistä, eivät tekoälymallista.</figcaption>
</figure>

- **Se vastaa tietueidesi perusteella.** Kysy, mitkä liidit ovat vielä avoinna ja minkä arvoisia ne ovat yhteensä. Se näkee nimet ja sähköpostiosoitteet vain paikkamerkkeinä, joten se ei voi etsiä yhteystietoa nimellä: kysy liidin otsikolla tai tilauksen numerolla. Vastauksen yläpuolella on rivi, jonka voi avata: se näyttää, mitä työkaluja avustaja käytti.
- **Se luo ja muuttaa tietueita.** Yhteystiedon, tehtävän, tarjouksen. Sinä päätät, kuinka paljon siitä tapahtuu kysymättä sinulta, katso alla.
- **Se käyttää samoja komentoja kuin sinä.** Jokainen sovellus tuo komentonsa mukanaan, joten avustaja voi työskennellä myös uuden sovelluksen kanssa.
- **Sillä on sinun käyttöoikeutesi eikä koskaan enempää.** Sovellus tai tietue, johon sinä et pääse, on suljettu myös avustajalta, kun se työskentelee puolestasi.

## Mitä se saa tehdä yksin

Ylläpitäjä valitsee yhden neljästä tasosta koko instanssille kohdassa _Mukauta, Tekoäly_. Uusi instanssi alkaa tasolta _Avustaja_.

<div class="levels">

| Taso               | Tapahtuu heti                              | Odottaa ihmistä                                                                                                                            |
| ------------------ | ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------ |
| Vain luku          | Lukeminen ja vastaaminen                   | Ei mitään. Se ei voi muuttaa mitään.                                                                                                       |
| Lue ja luonnostele | Lukeminen, tietueiden luominen ja muokkaus | Ei mitään. Se ei voi vahvistaa, lähettää, maksaa eikä poistaa eikä vaihtaa tilaa.                                                          |
| Avustaja           | Lukeminen ja vastaaminen                   | Jokainen muutos                                                                                                                            |
| Täysi              | Lukeminen, tietueiden luominen ja muokkaus | Jokainen muu vaihe, [johon se pääsee](#mihin-se-ei-paase), esimerkiksi tilauksen vahvistaminen, tilan vaihtaminen tai tietueen poistaminen |

</div>

<figure class="shot">
<img src="/pictures/assistant/levels.fi.png" alt="Mukauta-sovelluksen tekoälysivu: kytkin, joka ottaa avustajan käyttöön, ja liukusäädin, jossa on neljä kohtaa: Vain luku, Lue ja luonnostele, Avustaja ja Täysi. Se on kohdassa Avustaja." width="688" height="442" loading="lazy">
<figcaption>Neljä tasoa Mukauta-sovelluksessa.</figcaption>
</figure>

## Se ei koskaan hyväksy omia muutoksiaan

Odottava muutos on hyväksyntäpostilaatikossasi. Pyyntö näyttää, mikä muuttuisi, kuka pyysi ja milloin. Vain ihminen voi hyväksyä tai hylätä sen, ja vain sellainen, jolla on käyttöoikeus kyseiseen muutokseen. Avustaja ei voi hyväksyä mitään, eikä se voi vaihtaa omaa tasoaan.

<figure class="shot">
<img src="/pictures/assistant/approval.fi.png" alt="Pyyntö hyväksyntäpostilaatikossa: agentti pyytää luomaan liidin, jonka odotettu tuotto on 4800.00, vaihe Uusi ja otsikko Café Nordlicht: uudet pöydät. Alla ovat painikkeet Hylkää ja Hyväksy ja luo." width="448" height="420" loading="lazy">
<figcaption>Ensimmäisen kuvan muutos. Mitään ei luoda ennen kuin ihminen painaa painiketta.</figcaption>
</figure>

Pyyntö, josta kukaan ei päätä, päättyy 7 päivän kuluttua, eikä mitään ole tapahtunut.

## Mihin se ei pääse

Millään tasolla, kuka tahansa pyytääkin, nämä eivät kuulu sen työkaluihin:

- käyttäjät ja heidän käyttöoikeutensa, salasanat, avaimet, tunnisteet, kirjautuneet laitteet ja kirjautumistavat
- tietoturvaloki, yhteydet muihin järjestelmiin sekä sovellusten asentaminen ja päivittäminen
- Henkilöstö-sovellus sekä palkanlaskenta ja luottokelpoisuuden arviointi, jos jokin sovellus joskus tuo ne
- mikään vaihe, joka vaatii esihenkilön, hyväksyjän tai ylläpitäjän käyttöoikeuden, esimerkiksi laskun kirjaaminen

Ne teet itse samassa hallintanäkymässä. Sovellukset Tuntiseuranta, Suunnittelu ja Kulut eivät ole tässä luettelossa: niissä avustaja työskentelee sinun käyttöoikeuksillasi, kuten kaikkialla muuallakin.

## Mitä instanssistasi lähtee ulos ja minne

obopin sisällä ei toimi tekoälymallia. Vastatakseen sinulle instanssisi lähettää tekstiä mallille, joka siihen on yhdistetty.

- **Kirjoittamasi teksti lähetetään sanasta sanaan** yhdessä saman keskustelun enintään 30 aiemman viestin ja avustajan työkalujen kuvauksen kanssa.
- **Myös työkalun palauttama tieto lähetetään, mutta henkilötiedot on korvattu.** Henkilötiedoksi merkitty kenttä lähtee paikkamerkkinä, kuten `CONTACT_NAME_1`. Arkaluonteisiksi merkityt kentät, kuten henkilöstö- ja terveystiedot, jätetään pois. Instanssisi palauttaa oikeat nimet, ennen kuin se näyttää sinulle vastauksen.
- **Vapaa teksti lähetetään sellaisenaan.** Otsikkoa tai kuvausta ei ole merkitty henkilötiedoksi, joten nimeä, jonka joku on kirjoittanut siihen, ei korvata. Sama koskee omia viestejäsi: älä kirjoita niihin mitään, mitä malli ei saa nähdä.
- **Omalla palvelimellasi sinä päätät, minne teksti menee.** Se menee siihen yhteen osoitteeseen, jonka annat, eikä mihinkään muualle. SpaceCorps ei ole sillä reitillä.

obop säilyttää keskustelusi instanssisi tietokannassa. Tarjoajan ehdot määräävät, kuinka kauan tarjoaja säilyttää saamansa tiedot. obopissa vain sinä voit avata keskustelusi, ei edes ylläpitäjä; tietokantaa itseään hoitava henkilö voi lukea ne. Ylläpitäjä näkee tietoturvalokista, milloin ja kuinka usein olet käyttänyt avustajaa, mutta ei sitä, mitä kirjoitit. Voit poistaa keskustelun milloin tahansa. obop ei vielä poista vanhoja keskusteluja itse.

## Käytä omalla avaimellasi

Omalla palvelimellasi avustaja tarvitsee kaksi lisäasetusta: mallin tarjoajan osoitteen ja avaimen. Dockerissa poista vanha kontti ja käynnistä se uudelleen samalla komennolla kuin ennen, samasta levykuvasta ja kaikilla aiemmilla asetuksilla. Vain kaksi `OBOP_AI`-riviä ovat uusia:

```bash
docker rm -f obop
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://user:password@host:5432/obop \
  -e OBOP_AI_BASE_URL=https://api.anthropic.com \
  -e OBOP_AI_KEY="$YOUR_KEY" \
  obop
```

`docker rm` poistaa kontin, ei tietueitasi: ne ovat PostgreSQL-tietokannassa. Jos käytät Docker Composea, lisää molemmat asetukset tiedostoon `docker-compose.yml` palvelun `obop` kohtaan `environment` ja suorita `docker compose up -d`.

Osoitteen on ymmärrettävä Anthropicin Messages-rajapintaa; se voi olla myös oma välityspalvelimesi. Sen alussa on oltava `https://`, sillä on oltava voimassa oleva varmenne ja sen on johdettava julkiseen IP-osoitteeseen: obop hylkää yksityisessä verkossa tai samalla koneella olevan osoitteen. Tarjoaja laskuttaa sinua suoraan, eikä obop lisää siihen mitään. Kaikki asetukset ovat dokumentaation sivulla [Tekoälyavustajan käyttö](/docs/assistant/). Jos et halua avustajaa, `OBOP_AI=off` poistaa sen instanssista.

Käytätkö mieluummin agenttia, joka sinulla jo on? Anna sille oma tunniste: katso [Agentit](/docs/agents/).
