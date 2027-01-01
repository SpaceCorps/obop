---
title: "Plattformen"
description: "Så fungerar obop-plattformen: instanser med en databas per företag, moduler och marknadsplatsen, behörighetsgrupper, dataklasser och maskering, godkännanden samt gränssnitten MCP, REST och CLI."
lead: "Ett program, en datamodell, fyra vägar in. Den här sidan förklarar hur delarna hänger ihop."
eyebrow: "Så fungerar det"
---

## En instans per företag

Varje företag körs i sin egen **instans** med egen databas, egna användare och egen adress. Du kör programmet själv: en `obop serve` är en instans. Samma program har ett andra läge, ett kontrollplan (`obop platform serve`), där man registrerar sig och skapar egna instanser; den som skapar en instans blir dess första administratör. SpaceCorps kör ett sådant för den kostnadsfria provperioden (välj ”Prova gratis” högst upp på sidan); betald hosting erbjuds inte ännu. Se [Instanser](/docs/concepts/instances/).

Lagringen är SQLite för att prova och PostgreSQL för skarp användning. Poster lagras tills vidare som JSON-dokument; kommandolagret kontrollerar fälttyperna, och en schemahanterare är planerad.

## Moduler är appar

En app är en **modul**: en beskrivning av modeller, fält, behörighetsgrupper och arbetsflödesåtgärder. Sex inbyggda appar har en egen sida på webbplatsen (Kontakter, Produkter, CRM, Försäljning, Fakturering, Kopplingar). 24 till medföljer som paket, och 22 av dem har också en egen sida. Du lägger till appar från marknadsplatsen med ett klick, eller laddar upp din egen fil.

Eftersom alla moduler går genom ett gemensamt register är en kontakt samma kontakt i CRM, Försäljning och Fakturering, och varje modul får samma API, vyer, behörigheter och integritetsregler. Se [Appar och moduler](/docs/concepts/apps-and-modules/) och [listan över appar](/apps/).

## Marknadsplats

Marknadsplatsen är en statisk webbserver som levererar `index.json` och en `obop.toml` per paket. Den medföljande katalogen ligger i själva programmet; du kan också låta en instans hämta från din egen server. Varje nedladdning kontrolleras på samma sätt som en uppladdning. Se [Marknadsplats](/marketplace/).

## Behörigheter

Behörighetsgrupper som `crm.user` eller `invoicing.manager` anges av modeller, fält och åtgärder. Personer har grupper; agenttokens har en delmängd av ägarens grupper. Se [Behörighetsgrupper](/docs/concepts/permission-groups/).

## Dataklasser och maskering

Varje fält deklarerar en dataklass (ingen, offentlig katalog, intern, konfidentiella HR-uppgifter, särskild kategori, finansiella uppgifter, hemlighet) och om det är en personuppgift. Människor ser värden enligt sina behörigheter, utom fält i klassen hemlighet, som aldrig returneras. Agenter ser personuppgifter som platshållare och känsliga klasser inte alls, och kan skicka tillbaka platshållare för att hänvisa till ett värde utan att se det. Se [Dataklasser och maskering](/docs/concepts/data-classes-and-masking/).

## Arbetsflöden och godkännanden

Statusändringar är namngivna åtgärder. En åtgärd kan kräva en strängare grupp och kan kräva godkännande. En agent kan bara föreslå en åtgärd som kräver godkännande: servern returnerar en plan och ändrar ingenting förrän en person godkänner den. Även borttagning av poster kan en agent bara föreslå. Se [Arbetsflöden och godkännanden](/docs/concepts/workflows-and-approvals/).

## Fyra vägar in, en uppsättning kommandon

| Gränssnitt | För                       | Hur                                                                                                         |
| ---------- | ------------------------- | ----------------------------------------------------------------------------------------------------------- |
| Webbapp    | Människor                 | Genereras från modulbeskrivningarna: listor, tavlor, formulär.                                              |
| REST       | Skript, tjänster, agenter | `POST /api/{model}/{command}` med en bärartoken. [REST-referens](/docs/reference/rest-api/)                 |
| MCP        | AI-agenter                | `obop mcp` över stdio eller `/mcp` över HTTP, ett verktyg per kommando. [Anslut via MCP](/docs/agents/mcp/) |
| CLI        | Skal och cron             | `obop call model command key=value`. [CLI-referens](/docs/reference/cli/)                                   |

Alla anropar samma dispatcher, så behörighetskontroller, maskering och godkännanden är identiska.

## Innan du tar obop i drift

Kontrollera behörigheter, lagring och inställningar för din installation.

- Paket kan begära att en WebAssembly-komponent kontrollerar ett heltal eller skicka valda fält till en extern app via en signerad HTTPS-webhook. Driftansvarig måste godkänna varje kommando för den aktuella paketversionen. Komponenten kräver en isolerad körmiljö.
- I CRM, Försäljning och Fakturering styr ägare och chefsroller vem som ser posterna. Rader följer sin order eller faktura. Register och bokföring delas inom respektive roll. Tilldela äldre poster en ägare vid uppgraderingen.
- Ändringshistoriken visar vem som ändrade vilka fält och när. Du behöver aktuell läsbehörighet för både posten och fältet. Historiken sparar och visar gamla och nya värden endast för lagrade valfält, ja/nej-fält och heltalsfält i klassen `none` utan personuppgifter. För övriga fält visas bara namnet. Agenter ser inga värden i historiken. Vanliga läsningar registreras inte. Kontohändelser visas separat i säkerhetsloggen.
- En ägare med `api.export_owner` kan exportera poster och filer efter ny inloggning. Skydda arkivet. En lista kan exporteras som CSV med upp till 20 000 rader. Använd krypterade säkerhetskopior för återställning. `obop backup --plain` kan innehålla den genererade nyckeln om `OBOP_SECRET_KEY` saknas.
- Kontrollplanet schemalägger dagliga säkerhetskopior när driftansvarig anger `OBOP_INSTANCE_BACKUP_DIR`. Använd beständig lagring, spara nycklarna separat och testa återställningen.

[Färdplanen](/roadmap/) listar vad som är byggt och vad som inte är det.
