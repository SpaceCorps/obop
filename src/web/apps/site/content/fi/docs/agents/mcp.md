---
seoTitle: "Avoimen lähdekoodin CRM, MCP-palvelin ja laskujen hyväksyntä"
title: "Yhdistä CRM MCP:n kautta"
description: "Yhdistä Claude Code, Cursor, VS Code, Windsurf, Codex tai Gemini CLI obop-instanssiin verkko-osoitteella MCP-etäpalvelimen kautta (Streamable HTTP, Bearer-tunniste) tai käytä komentoa obop mcp stdio-yhteydellä. Tarkat asetukset jokaiselle asiakasohjelmalle."
lead: "Jokaisella obop-instanssilla on MCP-palvelin osoitteessa /mcp. Anna asiakasohjelmalle osoite ja agenttitunniste, niin jokaisesta komennosta, jota tunniste saa käyttää, tulee MCP-työkalu: paikallista ohjelmaa ei tarvita."
---

## Mitä tapahtuu, jos hylkään laskun kirjauksen?

Yhdistä MCP-asiakas, jolle on määritetty malli ja tunniste, jolla saa lukea liidejä ja ehdottaa laskun kirjausta. Toiminto ja käyttöoikeudet ratkaisevat, tarvitaanko hyväksyntä. MCP-asiakas tarjoaa mallin. Jos käytät [sisäistä avustajaa](/assistant/) omalla palvelimellasi, määritä mallipalvelun URL-osoite ja API-avain erikseen.

1. Avaa [CRM-esimerkki](/apps/crm/#lead-to-invoice). Agentti näkee [peitetyt yhteystiedot](/docs/agents/masking/), kuten `CONTACT_NAME_1` ja `CONTACT_EMAIL_2`. Avaa 800 €:n luonnos tilauksen kautta.
2. Pyydä agenttia kirjaamaan lasku. `invoice__post` palauttaa tilan `approval_required` ja tunnisteen `plan_id`.
3. Hylkää pyyntö [hyväksynnöissä](/docs/agents/approvals/) oikeudella `invoicing.manager`. Lasku jää luonnokseksi ilman numeroa. Agentti voi tarkistaa hylkäyksen komennolla `plan__get`.

[Valmistele laskut hyväksyttäviksi](/docs/agents/workflows/#prepare-invoices-for-approval)

## MCP-etäpalvelin: yhdistä osoitteella

Instanssi tarjoaa [Model Context Protocolin](https://modelcontextprotocol.io/) **Streamable HTTP** -siirrolla osoitteessa `https://YOUR-INSTANCE/mcp`. Se on sekä palvelimella (esimerkiksi Sliplanessa) toimivassa instanssissa että paikallisessa `obop serve` -komennossa; mitään ei tarvitse ottaa erikseen käyttöön.

- **Todentaminen:** selainkirjautuminen (OAuth, [katso alla](#yhdista-selainkirjautumisella-oauth); ei vielä kokeiltu oikeilla Claude-sovelluksilla) Claude Desktopille, claude.ai:lle ja Claude Codelle tai agenttitunniste otsakkeessa `Authorization: Bearer <token>` jokaisessa pyynnössä. Kummassakin tapauksessa tunniste tarkistetaan kuten REST-rajapinnassa. Jos tunniste puuttuu, vastaus on `401` ja otsake `WWW-Authenticate: Bearer resource_metadata="https://YOUR-INSTANCE/.well-known/oauth-protected-resource/mcp"`; virheellinen tunniste saa saman otsakkeen, johon on lisätty `error="invalid_token"` ja `error_description`, kuten MCP:n valtuutusmäärittely edellyttää. Kyseisessä dokumentissa nimetään instanssin valtuutuspalvelin (`/.well-known/oauth-authorization-server`). Selainkirjautumisella saatu tunniste toimii vain osoitteessa `/mcp`, ei osoitteessa `/api`.
- **Protokollaversiot:** `2025-11-25`, `2025-06-18` ja `2025-03-26`; versiosta sovitaan `initialize`-kutsussa. Uusin versio, `2026-07-28`, on tilaton ja toimii eri tavalla; obop ei vielä tue sitä. Asiakasohjelma, joka osaa molemmat, palaa `initialize`-kutsuun, kun se saa pelkän `400`-vastauksen, ja sen obop lähettää, kun versio-otsakkeen versiota ei tueta.
- **Istunnot:** `initialize` palauttaa `Mcp-Session-Id`-arvon; lähetä se jokaisessa myöhemmässä pyynnössä. Istunto pitää peitetunnisteet ja niiden arvot tallessa, joten peitetunniste, kuten `NAME_1`, tarkoittaa samaa istunnon jokaisessa kutsussa ja voit lähettää sen takaisin. Toinen istunto aloittaa peitetunnisteet alusta. `DELETE /mcp` päättää istunnon; tuntemattomaan tai vanhentuneeseen istuntoon vastataan `404`, ja asiakasohjelma aloittaa uudelleen `initialize`-kutsulla. Istunto kuuluu tunnisteelle, joka sen avasi, ja vanhenee, kun pyyntöjä ei ole tullut kahteen tuntiin.
- **Vastaukset ovat pelkkää JSONia.** Palvelimelta asiakasohjelmalle ei ole SSE-virtaa (`GET /mcp` vastaa `405`), ja JSON-RPC-eräkutsut hyväksytään vain versiossa `2025-03-26`, joka on ainoa versio, jossa niitä on.
- **Rajat:** pyynnön runko enintään 1 MiB (`413`), 600 pyyntöä minuutissa tunnistetta kohti (`429` ja `Retry-After`, säädettävissä muuttujalla `OBOP_MCP_RATE_PER_MINUTE`), 25 avointa istuntoa tunnistetta kohti (26. istunnon avaaminen päättää pisimpään käyttämättä olleen istunnon, johon vastataan sen jälkeen `404`).
- **Kun tietokanta on kuormitettu:** jos tietokanta torjuu `tools/call`-kutsun, vastaus on HTTP `503`, jossa on `Retry-After`, ja JSON-RPC-virhe `-32000`, jonka `data.applied` kertoo, mitä kutsulle tapahtui (`none`: mitään ei muutettu, toista kutsu; `unknown`: virheen `storage_unavailable` jälkeen, lue tiedot ennen kuin toistat kirjoituksen; `partial`: osa kutsusta toteutettiin ja jokin sen tarvitsema vaihe torjuttiin, älä toista kutsua sokkona vaan lue tietueet, joita se koski). Se ei ole koskaan työkaluvirhe HTTP-tilakoodilla 200, joten asiakasohjelma, joka yrittää uudelleen vain 503-vastausten jälkeen, yrittää oikeita asioita. Paikallisella stdio-palvelimella (`obop mcp`) ei ole HTTP-tilakoodia: se vastaa samaan torjuntaan työkaluvirheellä, jonka rakenteisessa sisällössä ovat `code` (`storage_busy`, `storage_unavailable` tai `storage_timeout`), `applied` (`none`, `unknown` tai `partial`, samassa merkityksessä), `hint` ja `retry_after` (sekunteina).
- **Selaimet:** pyyntö, jossa on `Origin`-otsake, hylätään vastauksella `403`, ellei origin ole instanssin oma julkinen osoite (`OBOP_PUBLIC_URL`), sama origin loopback-osoitteessa tai lueteltu muuttujassa `OBOP_ALLOWED_ORIGINS` (pilkuilla erotettuna). Tämä suojaa paikallisia instansseja DNS rebinding -hyökkäyksiltä. Asiakasohjelmat, jotka eivät ole selaimia, eivät lähetä `Origin`-otsaketta. Jos instanssi on välityspalvelimen takana, aseta `OBOP_PUBLIC_URL` (esimerkiksi `https://acme.example.com`), jotta löydettävyysdokumenteissa on julkinen osoite.

### Yhdistä selainkirjautumisella (OAuth)

Claude Desktop, claude.ai ja Claude Code on tarkoitus yhdistää instanssiin ilman kopioitua tunnistetta; emme ole vielä kokeilleet sitä oikeilla sovelluksilla. Lisää sovelluksessa mukautettu liitin (custom connector), jonka osoite on `https://YOUR-INSTANCE/mcp` (Claude Code: `claude mcp add --transport http obop https://YOUR-INSTANCE/mcp`, sitten `/mcp` ja valitse todentaminen). Sovelluksen pitäisi löytää kirjautuminen itse ja avata selaimeen **oman instanssisi** sivu. Siellä:

1. kirjaudut sisään obop-tililläsi ja annat kaksivaiheisen tunnistautumisen koodin, jos se on tilillä käytössä (myös pääsyavain käy, toisena vaiheena tai yksinään, jos olet sallinut sen kohdassa Tietoturva);
2. näet, mikä sovellus pyytää lupaa ja mihin osoitteeseen selain palaa;
3. valitset, mitkä käyttöoikeusryhmät annat sovellukselle ja miten kauan lupa on voimassa (1, 7, 30 tai 90 päivää), ja valitset **Salli**.

Mitä tämä tarkoittaa:

- **Sovellus voi vain kaventaa oikeuksiasi.** Valittavissa ovat ryhmät, joihin itse kuulut; sovellus toimii puolestasi valitsemillasi ryhmillä, ei koskaan laajemmin ([agenttitunnisteet](/docs/agents/tokens/) toimivat samoin). Sen toimet kirjataan agenttisi toimina.
- **Hyväksyntään tarvitaan edelleen ihminen.** Hyväksyntää vaativa vaihe odottaa obopissa ihmistä; sovellus ei voi hyväksyä omia ehdotuksiaan.
- **Lyhytikäiset tunnisteet.** Sovellus saa pääsytunnisteen, joka on voimassa tunnin, ja päivitystunnisteen, jota käytetään kerran ja joka vaihtuu joka kerta. Jos samaa päivitystunnistetta käytetään kahdesti, koko yhteys päätetään. Tästä kirjautumisesta saatu pääsytunniste toimii vain osoitteessa `/mcp`.
- **Päätät itse.** Kohdassa _Mukauta, Tietoturva, Yhdistetyt sovellukset_ näkyvät kaikki yhteydet ryhmineen ja päättymispäivineen, ja **Mitätöi** päättää yhteyden heti. Yhdistäminen, kieltäytyminen, mitätöinti ja kahdesti käytetty tunniste kirjataan tietoturvalokiin.
- **Mihinkään ei luoteta etukäteen.** Mikä tahansa sovellus voi rekisteröityä itse, joten sivulla näkyvät sovelluksen itselleen valitsema nimi ja osoite, johon selain palaa, sekä huomautus siitä, ettei obop voi tarkistaa, kuka sovellusta ylläpitää. Paluuosoitteen on oltava `https` (tai `http` osoitteissa `localhost`, `127.0.0.1` tai `[::1]`), rekisteröintien määrää on rajoitettu, ja käyttämättömät rekisteröinnit vanhenevat.

Protokolla asiakasohjelmien tekijöille: RFC 9728- ja RFC 8414 -metatiedot, asiakasohjelman dynaaminen rekisteröinti (RFC 7591, julkiset asiakasohjelmat), valtuutuskoodi ja PKCE **S256** (pakollinen), `resource`-parametri (RFC 8707, sen on oltava instanssin `/mcp`-osoite), päivitystunnisteiden kierto ja uudelleenkäytön tunnistaminen, mitätöinti (RFC 7009) ja uudelleenohjauksen `iss`-parametri (RFC 9207). Päätepisteet: `/oauth/register`, `/oauth/authorize`, `/oauth/token`, `/oauth/revoke`. Loopback-uudelleenohjaus (`http://127.0.0.1:PORT/...`) saa käyttää mitä tahansa porttia, kuten RFC 8252 edellyttää; kaikkien muiden uudelleenohjausten on täsmättävä tarkasti. Jos instanssi on välityspalvelimen takana, `OBOP_PUBLIC_URL` on asetettava, jotta näiden dokumenttien osoitteet ovat julkisia. Toteutimme tämän määrittelyn mukaan ja testasimme sen omalla asiakasohjelmallamme automaattisissa testeissä; **oikeita Claude-sovelluksia emme ole vielä yhdistäneet** siihen.

### Työkalut

`tools/list` näyttää yhden työkalun jokaista komentoa kohti, jota tunniste saa käyttää, nimellä `<model>__<command>`: `party__search`, `lead__create`, `invoice__post`. Jokaisella on tietuetyypistä luotu JSON Schema -muotoinen `inputSchema`: raha- ja lukukentät ovat kokonaislukuja, päivämäärät ovat `format: date`, valintakentät ovat vaihtoehtojensa `enum`, viittauskenttä on merkkijono, joka nimeää kohteen tietuetyypin, ja pakolliset kentät ovat kohdassa `required`. `list` ja `search` ottavat parametrit `filter`, `order`, `limit` ja `offset`; `get`, `delete` ja toiminnot ottavat parametrin `id`. Merkinnät kertovat lukemisesta (`readOnlyHint`) ja poistamisesta (`destructiveHint`). Lisäksi on yksi vain lukeva työkalu, `obop__meta`, joka palauttaa saman kuin `GET /api/meta`: aloita siitä. Työkalua, jota tunniste ei saa käyttää, ei luetella, ja se vastaa kuin työkalu, jota ei ole olemassa.

Tuloksissa on `structuredContent` ja sama JSON tekstinä:

```json
{ "status": "ok", "value": [{ "id": "...", "name": "NAME_1" }], "denied": ["party.tax_id"] }
```

- Agentti ei voi suorittaa vaihetta, johon tarvitaan ihminen (jokainen poisto, laskun kirjaaminen). Tulos on tavallinen tulos, jossa ovat `"status": "approval_required"`, `plan_id` ja kehotus pyytää ihmistä, joka hyväksyy vaiheen hallinnassa tai pyynnöllä `POST /api/approve/<plan_id>`. Katso [Hyväksynnän kulku](/docs/agents/approvals/).
- Hylätty syöte (virheellinen arvo, puuttuva kenttä) on työkaluvirhe: `isError: true` ja palvelimen viesti kohdassa `structuredContent.error`.
- `initialize` palauttaa myös kentän `instructions`, lyhyen tekstin, joka kertoo mallille, miten instanssia käytetään.

`tools/list` jaetaan sivuihin `cursor`-arvolla vain, kun tunniste näkee yli 200 työkalua. Luettelo ei ilmoita muutoksista (`listChanged` on `false`): aloita moduulin asentamisen jälkeen uusi istunto.

### Kokeile curlilla

```bash
export OBOP_URL=https://YOUR-INSTANCE
export OBOP_TOKEN=obop_...
curl -si -X POST "$OBOP_URL/mcp" \
  -H "Authorization: Bearer $OBOP_TOKEN" \
  -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'
```

Kopioi vastauksen `mcp-session-id`-otsake, lähetä sitten `{"jsonrpc":"2.0","method":"notifications/initialized"}` (vastaus `202`) ja sen jälkeen `{"jsonrpc":"2.0","id":2,"method":"tools/list"}`, kummankin mukana `-H "Mcp-Session-Id: <id>"`.

### Asiakasohjelmien asetukset etäpalvelinta varten

Korvaa `https://YOUR-INSTANCE/mcp` ja säilytä tunniste ympäristömuuttujassa tai salaisuuksien hallinnassa. Alla olevat muodot on otettu kunkin asiakasohjelman dokumentaatiosta 17.10.2026. Etäpäätepiste on katettu omilla automaattisilla testeillämme (Rust HTTP:n yli ja Playwright). Emme käynnistäneet näitä asiakasohjelmia, joten jokainen esimerkki on **dokumentoitu, ei kokeiltu**.

#### Claude Code

```bash
claude mcp add --transport http obop https://YOUR-INSTANCE/mcp \
  --header "Authorization: Bearer $OBOP_TOKEN"
```

Lisää `--scope project`, jos haluat kirjoittaa jaetun `.mcp.json`-tiedoston, tai `--scope user`, jos haluat käyttää asetusta kaikissa projekteissa. Lue tunniste jaetussa tiedostossa ympäristömuuttujasta, jotta se ei päädy versionhallintaan:

```json
{
  "mcpServers": {
    "obop": {
      "type": "http",
      "url": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer ${OBOP_TOKEN}" }
    }
  }
}
```

Jos palvelin hylkää otsakkeen, Claude Code ilmoittaa epäonnistuneesta yhteydestä eikä aloita OAuth-kirjautumista. Tarkista komennolla `/mcp`. Ilman otsaketta `/mcp` tarjoaa yllä kuvattua selainkirjautumista.

#### Claude Desktop ja claude.ai

Näissä sovelluksissa etäpalvelin lisätään mukautettuna liittimenä, _custom connector_ (Settings, Connectors, Add custom connector), ja se todennetaan OAuthilla. Anna osoite `https://YOUR-INSTANCE/mcp` ja seuraa [yllä](#yhdista-selainkirjautumisella-oauth) kuvattua selainkirjautumista; tunnistetta ei tarvitse kopioida. claude.ai:ta varten instanssiin on päästävä internetistä `https`-yhteydellä, koska pyynnöt tekevät Anthropicin palvelimet. Stdio-asetus [alla](#claude-desktop-stdio) toimii Claude Desktopissa paikallisen ohjelman kanssa. Silta, kuten yhteisön `mcp-remote`-paketti, voi lisätä otsakkeen etäpalvelimelle lähteviin pyyntöihin, jos asiakasohjelma osaa vain stdio-yhteyden; emme ole testanneet sitä obopin kanssa.

#### Cursor

`.cursor/mcp.json` (projekti) tai `~/.cursor/mcp.json` (kaikki projektit):

```json
{
  "mcpServers": {
    "obop": {
      "url": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer ${env:OBOP_TOKEN}" }
    }
  }
}
```

#### VS Code

`.vscode/mcp.json`. Ylimmän tason avain on `servers`, ja tunniste kysytään erikseen, joten sitä ei kirjoiteta levylle:

```json
{
  "inputs": [
    {
      "type": "promptString",
      "id": "obop-token",
      "description": "obop agent token",
      "password": true
    }
  ],
  "servers": {
    "obop": {
      "type": "http",
      "url": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer ${input:obop-token}" }
    }
  }
}
```

VS Coden dokumentaatiossa ei ollut yhtä täydellistä esimerkkiä, jossa olisi sekä otsakkeet että kysyttävä syöte, joten tämä esimerkki on koottu sen kenttätaulukoista.

#### Windsurf

Windsurfin dokumentaatio on nykyisin Devin Desktopin sivustolla. Siinä mainitaan polut `~/.config/devin/mcp_config.json` (macOS ja Linux) ja `%APPDATA%\devin\mcp_config.json` (Windows); vanhemmat Windsurf-asennukset käyttivät polkua `~/.codeium/windsurf/mcp_config.json`. Tarkista, kumman tiedoston oma versiosi lukee. Etäpalvelimilla on kentät `serverUrl` (tai `url`) ja `headers`, ja `${env:NAME}` korvataan ympäristömuuttujan arvolla:

```json
{
  "mcpServers": {
    "obop": {
      "serverUrl": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer ${env:OBOP_TOKEN}" }
    }
  }
}
```

#### Codex CLI

Tiedostossa `~/.codex/config.toml`. `bearer_token_env_var` nimeää ympäristömuuttujan, jossa tunniste on; Codex lähettää sen Bearer-tunnisteena `Authorization`-otsakkeessa:

```toml
[mcp_servers.obop]
url = "https://YOUR-INSTANCE/mcp"
bearer_token_env_var = "OBOP_TOKEN"
```

Komennon `codex mcp add` dokumentaatiossa `--url` mainitaan vain OAuth-valitsimien kanssa, joten käytä Bearer-tunnisteelle tiedostoa.

#### Gemini CLI

Lukemamme dokumentaation mukaan Gemini CLI korvattiin Antigravity CLI:llä 18.6.2026; tarkista käyttämäsi työkalun sivu. Gemini CLI:n muodossa `httpUrl` on Streamable HTTP -siirtoa varten (`url` on vanhempaa SSE-siirtoa varten), ja tiedosto on `~/.gemini/settings.json`:

```json
{
  "mcpServers": {
    "obop": {
      "httpUrl": "https://YOUR-INSTANCE/mcp",
      "headers": { "Authorization": "Bearer your-agent-token" }
    }
  }
}
```

tai `gemini mcp add --transport http --header "Authorization: Bearer $OBOP_TOKEN" obop https://YOUR-INSTANCE/mcp`. Emme voineet varmistaa, että ympäristömuuttujat korvataan arvoillaan tämän tiedoston `headers`-kentässä, joten tunniste on kirjoitettu tähän näkyviin.

### Löydettävyys

Instanssi julkaisee nämä ilman tunnistetta, paitsi osoitteen `/api/meta`:

| Osoite                                    | Mitä siellä on                                                                                                                                                                                                                                                     |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `/.well-known/oauth-protected-resource`   | Osoitteen `/mcp` OAuth-suojatun resurssin metatiedot (RFC 9728), joissa nimetään valtuutuspalvelin. Sama on osoitteessa `/.well-known/oauth-protected-resource/mcp`, johon `401`-vastaus viittaa.                                                                  |
| `/.well-known/oauth-authorization-server` | OAuth-valtuutuspalvelimen metatiedot (RFC 8414): päätepisteet, vain PKCE `S256`, vain julkiset asiakasohjelmat.                                                                                                                                                    |
| `/.well-known/mcp/server-card.json`       | MCP-palvelinkortti: nimi, versio, `streamable-http`-päätepiste, protokollaversiot, `Authorization`-otsake. Sama on osoitteessa `/mcp/server-card`.                                                                                                                 |
| `/.well-known/ai-catalog.json`            | AI Catalog, jossa on yksi merkintä: se osoittaa palvelinkorttiin.                                                                                                                                                                                                  |
| `/api/openapi.json`, `/api/meta`          | OpenAPI-dokumentissa on kenttä `x-mcp`, jossa ovat päätepiste, siirtotapa ja protokollaversiot (ilman tunnistetta dokumentissa on vain kirjautuminen ja löydettävyys). `GET /api/meta` vaatii tunnisteen; sen vastauksessa on `Link`-otsake, jossa on `rel="mcp"`. |

Palvelinkortti on MCP-määrittelyn laajennus, jota vielä kehitetään (SEP-2127, kehitysvaiheen repositoriossa), joten sen muoto voi muuttua; tiedosto kertoo tämän kentässään `$comment`. Siinä on myös aiemman luonnoksen mukaiset kentät `serverInfo`, `transport`, `endpoint` ja `capabilities` niitä etsiviä ohjelmia varten.

## MCP stdio-yhteydellä (paikallinen ohjelma)

Käytä tätä, kun asiakasohjelma osaa vain käynnistää paikallisen ohjelman tai kun obop toimii samalla koneella. Yllä kuvattu etäpalvelin ei tarvitse mitään tästä.

### Näin se toimii

`obop mcp` on MCP-palvelin, joka käyttää JSON-RPC:tä vakiosyötteen ja vakiotulosteen kautta. MCP-asiakasohjelma käynnistää sen lapsiprosessina. Palvelin:

- avaa instanssin tietokannan itse, joten sen on toimittava koneella, jolta tietokantaan on yhteys (SQLite-tiedosto tai PostgreSQL-osoite);
- tunnistaa agentin agenttitunnisteesta;
- luettelee samat työkalut samoilla skeemoilla kuin etäpalvelin (molemmat siirtotavat käyttävät samaa koodia): yhden työkalun jokaista komentoa kohti, jota tunniste saa käyttää, nimellä `<model>__<command>`. Kaksoisalaviiva on siinä kohdassa, jossa REST-polussa on vinoviiva;
- vastaa `tools/call`-kutsuihin saman komentojen käsittelijän kautta kuin REST, joten tietojen peittäminen ja hyväksynnät ovat voimassa. Peitetunnisteet pysyvät samoina niin kauan kuin prosessi on käynnissä.

### Ennen aloittamista

1. Tarvitset toimivan instanssin tietokannan ja `obop`-ohjelman koneella, jolla MCP-asiakasohjelmaa käytetään (tai ohjelman absoluuttisen polun).
2. Tarvitset [agenttitunnisteen](/docs/agents/tokens/), jossa on haluamasi ryhmät.
3. Tarvitset tietokannan osoitteen muuttujassa `OBOP_DATABASE_URL` tai valitsimessa `--db`. Oletus on nykyisen hakemiston `sqlite://obop.db`, joten anna absoluuttinen polku: `sqlite:///home/me/obop.db`.

Jokainen asiakasohjelma suorittaa tämän komennon:

```bash
obop mcp --db sqlite:///home/me/obop.db --token obop_...
```

Se lukee muuttujat `OBOP_TOKEN` ja `OBOP_DATABASE_URL` ympäristöstä, jos valitsimia ei ole annettu. Käytä mieluummin ympäristömuuttujia: silloin tunniste ei näy prosessiluettelossa.

Kokeile ensin käsin. Tämä lähettää `initialize`- ja `tools/list`-pyynnön ja tulostaa vastaukset:

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  | OBOP_TOKEN=obop_... OBOP_DATABASE_URL=sqlite:///home/me/obop.db obop mcp
```

Palvelin vastaa asiakasohjelman pyytämällä versiolla, jos se on `2025-11-25`, `2025-06-18` tai `2025-03-26`, ja tukee kutsuja `initialize`, `ping`, `tools/list` ja `tools/call`. Työkalun argumentit ovat samaa JSONia kuin [REST-pyynnön runko](/docs/reference/rest-api/).

Alla olevissa esimerkeissä käytetään polkua `/usr/local/bin/obop` ja keksittyä tunnistetta. Korvaa molemmat. Muodot tarkistettiin kunkin asiakasohjelman dokumentaatiosta 16.10.2026; kohdat, joita ei voitu varmistaa, on merkitty.

### Claude Desktop (stdio)

Avaa _Settings_, sitten _Developer_ ja _Edit Config_. Tiedosto on macOS:ssä `~/Library/Application Support/Claude/claude_desktop_config.json` ja Windowsissa `%APPDATA%\Claude\claude_desktop_config.json`. Lisää:

```json
{
  "mcpServers": {
    "obop": {
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "obop_your_agent_token",
        "OBOP_DATABASE_URL": "sqlite:///Users/me/obop.db"
      }
    }
  }
}
```

Sulje Claude Desktop ja käynnistä se uudelleen. Claude pyytää hyväksyntääsi ennen kuin se käyttää työkalua.

### Claude Code (stdio)

Käytä komentoriviä. Kaikki merkinnän `--` jälkeen on palvelimen komentoa:

```bash
claude mcp add --transport stdio \
  --env OBOP_TOKEN=obop_your_agent_token \
  --env OBOP_DATABASE_URL=sqlite:///home/me/obop.db \
  obop -- /usr/local/bin/obop mcp
```

Laita viimeisen `--env`-valitsimen ja palvelimen nimen väliin vähintään yksi muu valitsin (tässä `--transport stdio`). Lisää `--scope project`, jos haluat sen sijaan kirjoittaa jaetun `.mcp.json`-tiedoston, tai `--scope user`, jos haluat käyttää asetusta kaikissa projekteissa. Projektitiedosto näyttää tältä; muoto `${...}` lukee arvon ympäristöstäsi, joten tunniste ei päädy versionhallintaan:

```json
{
  "mcpServers": {
    "obop": {
      "type": "stdio",
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "${OBOP_TOKEN}",
        "OBOP_DATABASE_URL": "sqlite:///home/me/obop.db"
      }
    }
  }
}
```

Tarkista asetus komennolla `claude mcp get obop` tai Claude Codessa komennolla `/mcp`.

### Cursor (stdio)

Luo projektiin tiedosto `.cursor/mcp.json` tai kaikkia projekteja varten tiedosto `~/.cursor/mcp.json`:

```json
{
  "mcpServers": {
    "obop": {
      "type": "stdio",
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "${env:OBOP_TOKEN}",
        "OBOP_DATABASE_URL": "sqlite:///Users/me/obop.db"
      }
    }
  }
}
```

Cursorin omissa esimerkeissä `type` on jätetty pois stdio-palvelimista, mutta sen kenttätaulukossa kenttä mainitaan. Muoto `${env:NAME}` lukee arvon ympäristöstä, jossa Cursor käynnistettiin.

### VS Code (stdio)

Luo tiedosto `.vscode/mcp.json`. VS Codessa ylimmän tason avain on `servers`, ei `mcpServers`, ja VS Code voi kysyä tunnisteen, jolloin sitä ei koskaan kirjoiteta levylle:

```json
{
  "inputs": [
    {
      "type": "promptString",
      "id": "obop-token",
      "description": "obop agent token",
      "password": true
    }
  ],
  "servers": {
    "obop": {
      "type": "stdio",
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "${input:obop-token}",
        "OBOP_DATABASE_URL": "sqlite:///Users/me/obop.db"
      }
    }
  }
}
```

VS Coden ohjattu komento _MCP: Add Server_ voi ehdottaa sen sijaan siirrettävää `.mcp.json`-tiedostoa, jossa on `mcpServers`-muoto; dokumentaation mukaan molemmat hyväksytään.

### Windsurf (stdio)

Windsurfin dokumentaatio on siirtynyt Devin Desktopin sivustolle, ja siinä tiedoston nimi on `mcp_config.json`. Emme voineet varmistaa, missä Windsurfin oma tiedosto nykyisin on. Windsurf on aiemmin käyttänyt polkua `~/.codeium/windsurf/mcp_config.json`; Devin Desktopin sivulla mainitaan polut `~/.config/devin/mcp_config.json` (macOS ja Linux) ja `%APPDATA%\devin\mcp_config.json` (Windows). Tarkista sijainti oman versiosi asetuksista. Muoto on sama `mcpServers`-rakenne:

```json
{
  "mcpServers": {
    "obop": {
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "${env:OBOP_TOKEN}",
        "OBOP_DATABASE_URL": "sqlite:///Users/me/obop.db"
      }
    }
  }
}
```

### Codex CLI (stdio)

Lisää taulu tiedostoon `~/.codex/config.toml` (tai luotetussa projektissa tiedostoon `.codex/config.toml`) tai suorita `codex mcp add`:

```toml
[mcp_servers.obop]
command = "/usr/local/bin/obop"
args = ["mcp"]
env_vars = ["OBOP_TOKEN"]

[mcp_servers.obop.env]
OBOP_DATABASE_URL = "sqlite:///home/me/obop.db"
```

`env_vars` välittää muuttujan `OBOP_TOKEN` komentotulkistasi, joten sitä ei kirjoiteta tiedostoon.

### Gemini CLI (stdio)

Lisää tiedostoon `~/.gemini/settings.json`:

```json
{
  "mcpServers": {
    "obop": {
      "command": "/usr/local/bin/obop",
      "args": ["mcp"],
      "env": {
        "OBOP_TOKEN": "$OBOP_TOKEN",
        "OBOP_DATABASE_URL": "sqlite:///home/me/obop.db"
      }
    }
  }
}
```

Gemini CLI:n dokumentaation mukaan se korvattiin toisella työkalulla vuonna 2026, joten tarkista kyseiseltä sivulta, mikä koskee omaa versiotasi. Emme ole kokeilleet obopia sen kanssa.

### Mikä tahansa muu MCP-asiakasohjelma

obop on tavallinen stdio-palvelin. Näyttipä asiakasohjelman tiedosto miltä tahansa, siinä tarvitaan `command` (`obop`), `args` (`["mcp"]`) ja kaksi ympäristömuuttujaa. Jos asiakasohjelma tukee vain etäpalvelimia, käytä yllä kuvattua etäpalvelinta.

## Mitä agentti näkee

Pyydä yhdistämisen jälkeen agenttia luettelemaan työkalunsa. Näkyvissä pitäisi olla vain ne komennot, jotka sen ryhmät sallivat, ja hyväksyntää vaativissa on siitä huomautus. Kokeile ensin lukemista, esimerkiksi _”Luettele kolme uusinta liidiä”_, ja katso sitten [Hyväksynnän kulku](/docs/agents/approvals/).

Jos asiakasohjelma ei näytä työkaluja tai näyttää virheen, siirry kohtaan [Vianmääritys](/docs/agents/troubleshooting/).

Jokaisella tietuetyypillä, jonka tietueita agentti saa luoda, on myös työkalu `<model>__bulk_create`: enintään 1 000 riviä yhdessä kutsussa (`rows` tai `csv`-teksti), oletuksena joko kaikki tai ei mitään. `mode: "partial"` säilyttää kelvolliset rivit ja luettelee virheelliset, `dry_run: true` tarkistaa rivit ensin, ja `idempotency_key` tekee uudesta yrityksestä turvallisen. Peittäminen, käyttöoikeudet ja hyväksyntä ovat samat kuin komennossa `create`. `<model>__bulk_upsert` luo tai päivittää yhdessä kutsussa enintään 1 000 tietuetta `id`:n tai tietuetyypin yksilöllisyyssäännön perusteella, ja `<model>__bulk_delete` poistaa enintään 1 000 tietuetta; komentoa `bulk_delete` agentti voi vain ehdottaa, kuten komentoa `delete`. Pyynnön muoto on REST-viiteoppaassa kohdassa ”Update or delete many records”.

Agentti, jonka omistaja on ylläpitäjä, näkee myös `user_account`-työkalut (`user_account__list`, `__get`, `__add`, `__set_groups`, `__offboard`, `__disable`, `__enable`, `__bind_sso`, `__unbind_sso`, `__set_sso_only`). Tiliä muuttavat työkalut palauttavat aina `approval_required`: ylläpitäjä hyväksyy pyynnön, ja se suoritetaan agentin omistajan nimissä, jolloin omistajan ylläpito-oikeudet tarkistetaan uudelleen. `__add` vaatii ihmisen valitseman salasanan; palvelin ei koskaan anna agentille luomaansa salasanaa.

## Mikä on varmistettu ja mikä ei

| Kohta                                                                                                                   | Tila                                                                                        |
| ----------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| `obop mcp`: kättely, `tools/list`, `tools/call`, hyväksynnän tulos                                                      | Ajettu oikeaa paikallista instanssia vasten.                                                |
| MCP-etäpalvelin `/mcp`: kättely, työkalut, peittäminen, hyväksynnän kulku, istunnot, 401, origin-tarkistus, rajat       | Automaattiset testit (Rust HTTP:n yli, Playwright) oikeaa instanssia vasten.                |
| MCP-etäpalvelin `/mcp` ja oikea MCP-asiakasohjelma                                                                      | Ei kirjattu; katettu vain omilla automaattisilla testeillämme.                              |
| MCP:n virallinen yhteensopivuustestisarja                                                                               | Ei mielekäs: se vaatii palvelimen ilman todentamista ja omat testityökalunsa.               |
| Claude Coden, Cursorin, VS Coden, Windsurfin, Codex CLI:n ja Gemini CLI:n etäasetukset                                  | Otettu kunkin asiakasohjelman dokumentaatiosta; asiakasohjelmia ei käynnistetty.            |
| Stdio-asetusten muodot                                                                                                  | Otettu kunkin asiakasohjelman dokumentaatiosta. Emme käynnistäneet kaikkia asiakasohjelmia. |
| Windsurfin tiedoston sijainti                                                                                           | Varmistamatta, katso yllä.                                                                  |
| Selainkirjautuminen (OAuth): rekisteröinti, PKCE, suostumus, tunnisteet, päivitystunnisteen uudelleenkäyttö, mitätöinti | Automaattiset testit (Rust ja Playwright oikeassa selaimessa) omalla asiakasohjelmallamme.  |
| Claude Desktopin ja claude.ai:n liittimet, Claude Coden kirjautuminen                                                   | **Ei kokeiltu** oikeilla sovelluksilla; toteutettu määrittelyn mukaan.                      |
