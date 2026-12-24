---
title: "Aloitusopas"
description: "Ota käyttöön ensimmäinen obop-instanssisi: asenna se itse Dockerilla ja PostgreSQL:llä tai käytä sitä paikallisesti SQLitellä. Asenna sen jälkeen sovellus, luo tietueita ja kutsu agentti mukaan."
lead: "obopin voi ottaa käyttöön kahdella tavalla: Dockerilla ja PostgreSQL:llä tai paikallisesti kehityskäyttöön. Jos haluat ensin katsella ympärillesi, aloita ilmainen kokeilu."
---

Voit asentaa obopin itse alla kuvatulla tavalla tai katsella ensin ympärillesi ilmaisessa kokeilussa SpaceCorpsin palvelimella: valitse tämän sivun yläreunasta ”Kokeile ilmaiseksi”. Kokeiluun ei tarvita maksukorttia. Se on tarkoitettu obopin kokeiluun, ei oikeille tiedoille, ja se poistetaan kokeilun päätyttyä. Maksullinen ylläpitopalvelu, jossa yrityksellä on oma palvelin, on suunnitteilla; sitä ei ole vielä avattu, eikä aikataulua luvata. Katso [Hinnoittelu](/pricing/) ja [tiekartta](/roadmap/).

## Vaihtoehto 1: oma asennus Dockerilla ja PostgreSQL:llä

Tarvitset Dockerin. Repositoriossa on Compose-tiedosto paikallista kokeilua varten; se käynnistää PostgreSQL:n ja obopin yhdessä, ja niihin pääsee vain samalta koneelta (localhost):

```bash
git clone https://github.com/SpaceCorps/obop.git
cd obop
docker compose up --build
```

Ensimmäinen koonti kääntää Rust-työtilan ja kestää jonkin aikaa. Kun palvelu on käynnissä, avaa `http://127.0.0.1:8080/admin/`. Compose-tiedosto käynnistää obopin esimerkkitiedoilla (`--demo`) ja ilman käyttäjiä, joten luo ensimmäinen ylläpitäjä:

```bash
docker compose exec obop obop admin create alice --all-groups
```

obop lukee salasanan vakiosyötteestä, joten sitä kysytään sinulta (vähintään 12 merkkiä). Kirjaudu sisään käyttäjätunnuksella `alice`.

Jos haluat käyttää Docker-levykuvaa oman PostgreSQL-tietokantasi kanssa, aseta `OBOP_DATABASE_URL`:

```bash
docker build -t obop .
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://user:password@host:5432/obop \
  obop
```

Levykuva käynnistää oletuksena yhden instanssin. Sen komento on `obop serve --addr 0.0.0.0:8080 --static /srv/backoffice --public-site --trust-proxy`: julkinen sivusto on osoitteessa `/` ja hallinta osoitteessa `/admin/`. `--trust-proxy` lukee yhteyden ottajan osoitteen otsakkeesta `X-Forwarded-For`, joten käytä levykuvaa sellaisen välityspalvelimen takana, jota hallitset itse. Luo ensimmäinen ylläpitäjä komennolla `docker exec -i obop obop admin create alice --all-groups`. Hallintapalvelu, varmuuskopiot ja puuttuvat ominaisuudet on kuvattu sivulla [Ylläpito omalla palvelimella](/docs/reference/self-hosting/).

## Vaihtoehto 2: paikallinen kehitys SQLitellä

Tarvitset tiedoston `src/rust-toolchain.toml` mukaiset Rust-työkalut, pnpm:n ja Vite+:n (`vp`). Oletustietokanta on SQLite, joten tietokantapalvelinta ei tarvita.

```bash
git clone https://github.com/SpaceCorps/obop.git
cd obop/src
cargo build
vp install
(cd web/apps/backoffice && vp build)
echo "a password of 12+ characters" | cargo run -- admin create alice --all-groups
cargo run -- serve --static web/apps/backoffice/dist
```

Avaa `http://127.0.0.1:8080` ja kirjaudu sisään käyttäjätunnuksella `alice`. Tiedot ovat nykyisen hakemiston tiedostossa `obop.db`; toisen tiedoston voi valita valitsimella `--db sqlite:///path/to/file.db`. SQLite-tietokanta, jossa ei vielä ole yhtään yhteystietoa, täytetään automaattisesti keksityillä esimerkkitiedoilla; PostgreSQL-tietokannassa saman tekee `--demo`.

`--dev-auth` korvaa oikean kirjautumisen kiinteillä tunnisteilla `dev-admin`, `dev-sales` ja `dev-agent`. Silloin palvelin suostuu kuuntelemaan vain localhost-osoitetta.

## Kun olet kirjautunut sisään

1. **Asenna sovellus.** Avaa _Mukauta_, sitten _Moduulit_ ja sieltä välilehti _Moduulikauppa_, ja asenna sovellus, esimerkiksi Asiakastuki tai Projektit. Sovellusten asentamiseen ja poistamiseen tarvitaan ylläpitäjän ryhmä. Sisäänrakennetut sovellukset ovat jo valmiina, muun muassa Yhteystiedot, Tuotteet, CRM, Myynti, Laskutus ja Liittimet (ne kuusi, joilla on oma sovellussivu).
2. **Luo tietueita.** Avaa sovellus, valitse _Uusi_ ja täytä lomake. Luettelot, taulut ja sivupaneeli luodaan sovelluksen kuvauksesta.
3. **Kutsu agentti mukaan.** Avaa _Mukauta_, sitten _Tietoturva_, ja [luo agenttitunniste](/docs/agents/tokens/). Sen jälkeen voit [yhdistää agentin MCP:n kautta](/docs/agents/mcp/) tai käyttää [REST-rajapintaa](/docs/agents/rest/).

## Mitä seuraavaksi

- Tutustu rakennuspalikoihin sivulla [Peruskäsitteet](/docs/concepts/).
- Selaa [sovelluksia](/apps/) ja asenna tarvitsemasi _Mukauta_-sovelluksessa tai komentoriviltä komennolla `obop modules install-from helpdesk`.
- Ota agentti käyttöön: [Agenttien yleiskatsaus](/docs/agents/).
- Kysy hallintanäkymän avustajalta: [Tekoälyavustajan käyttö](/docs/assistant/).
- Kirjoita oma sovellus: [moduulin manifestin viiteopas](/docs/reference/module-manifest/).
