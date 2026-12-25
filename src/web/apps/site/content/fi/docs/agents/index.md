---
title: "Agentit"
description: "Näin tekoälyagentit otetaan käyttöön obopissa: agenttimalli, rajatut tunnisteet, peitetyt henkilötiedot ja hyväksynnät, joiden ansiosta ihminen päättää hyväksyntää vaativiksi merkityistä vaiheista."
lead: "obop kohtelee tekoälyagentteja täysivaltaisina käyttäjinä, joita rajoitetaan tarkoituksella. Tällä sivulla kuvataan malli; seuraavilla sivuilla näytetään, miten agentti otetaan käyttöön."
---

Tämä osio kertoo agenteista, jotka yhdistät ulkopuolelta. obopissa on myös oma avustaja hallintanäkymässä, eikä se tarvitse tunnistetta: katso [Tekoälyavustajan käyttö](/docs/assistant/).

## Agenttimalli

**Agentti** on mikä tahansa, joka käyttää obopia agenttitunnisteella: MCP-asiakasohjelma, kuten Claude Desktop tai Cursor, REST-rajapintaa kutsuva skripti tai komentorivi. Agentit käsittelevät samoja tietueita ja käyttävät samoja komentoja kuin ihmiset. Neljä sääntöä tekee siitä turvallista.

1. **Rajattu.** Agenttitunnisteessa on luettelo käyttöoikeusryhmistä (rajapinnassa _scopes_). Tunniste voi vain kaventaa omistajansa oikeuksia, ei koskaan laajentaa niitä. Jos tunnisteelle pyydetään ryhmää, jota omistajalla ei ole, pyyntö hylätään.
2. **Peitetty.** Henkilötiedot palautetaan peitetunnisteina, kuten `EMAIL_1`. Talous- ja henkilöstötietojen sekä erityisten henkilötietoryhmien kenttiä ei näytetä lainkaan. Agentti voi silti tehdä tietueista päätelmiä ja lähettää peitetunnisteita takaisin, mutta se ei koskaan näe oikeita arvoja. Katso [Peitetunnisteet](/docs/agents/masking/).
3. **Ehdota, älä toteuta.** Agentti voi suorittaa tavallisia toimintoja ryhmiensä rajoissa, mutta hyväksyntää vaativiksi merkittyjä komentoja (esimerkiksi laskun kirjaaminen, hyvittäminen, julkaiseminen ja tietueen poistaminen) se voi vain _ehdottaa_. Palvelin palauttaa hyväksyntäpyynnön tunnuksen eikä muuta mitään. Ihminen hyväksyy. Katso [Hyväksynnän kulku](/docs/agents/approvals/).
4. **Sama ovi.** REST, MCP ja CLI kulkevat saman komentojen käsittelijän kautta, joten agentilla on täsmälleen samat käyttöoikeudet, peittäminen ja hyväksynnät, yhdistipä se miten tahansa.

## Kolme tapaa yhdistää

| Käyttötapa | Käytä, kun                                                                                                           | Sivu                                        |
| ---------- | -------------------------------------------------------------------------------------------------------------------- | ------------------------------------------- |
| MCP        | MCP-asiakasohjelman (Claude Desktop, Claude Code, Cursor, VS Code, Windsurf ja muut) pitää kutsua obopia työkaluina. | [Yhdistä MCP:n kautta](/docs/agents/mcp/)   |
| REST       | Skripti tai palvelu kutsuu HTTP-päätepisteitä.                                                                       | [Käytä REST-rajapintaa](/docs/agents/rest/) |
| CLI        | Komentorivi tai cron-ajo kutsuu komentoa `obop call`.                                                                | [Käytä CLI:tä](/docs/agents/cli/)           |

## Käyttöönotto viidessä vaiheessa

1. Päätä, mitä agentin pitää tehdä ja mitä ryhmiä se siihen tarvitsee. Mitä vähemmän, sitä parempi.
2. [Luo agenttitunniste](/docs/agents/tokens/), jossa on vain nuo ryhmät.
3. Yhdistä agentti [MCP:n](/docs/agents/mcp/), [REST-rajapinnan](/docs/agents/rest/) tai [CLI:n](/docs/agents/cli/) kautta.
4. Kokeile ensin vaaratonta lukutoimintoa ja sitten hyväksyntää vaativaa muutosta, ja hyväksy muutos ihmisenä.
5. Lue [Turvallisuuden parhaat käytännöt](/docs/agents/safety/) ennen kuin annat tunnisteen millekään, mitä kukaan ei valvo.

## Mikä on valmista ja mikä ei

- Valmista: rajatut tunnisteet ja näkymä niiden luomiseen ja mitätöintiin, henkilötietojen peittäminen ja palauttaminen, hyväksyntäpyynnöt ja _Hyväksynnät_-sivu, MCP stdio-yhteydellä ja HTTP-yhteydellä osoitteessa `/mcp`, REST ja CLI.
- Valmista, mutta kokeiltu vain omalla testiohjelmallamme ja automaattisilla testeillä, ei Claude Desktopilla, claude.ai:lla eikä Claude Codella: selainkirjautuminen (OAuth) MCP-asiakasohjelmille.
- Ei vielä tehty: päättymispäivä, jonka voi asettaa agenttitunnisteelle, ja keino, jolla ylläpitäjä mitätöi toisen henkilön tunnisteen. Jokainen mitätöi omansa kohdassa _Mukauta, Tietoturva, Agenttitunnisteet_; selainkirjautumisella yhdistetyn sovelluksen voi mitätöidä kohdassa _Mukauta, Tietoturva, Yhdistetyt sovellukset_.

Sivulla [Esimerkkityönkulut](/docs/agents/workflows/) on kehotteita ja työnkulkuja, joista voi lähteä liikkeelle, ja sivulta [Vianmääritys](/docs/agents/troubleshooting/) saat apua, kun jokin ei toimi.
