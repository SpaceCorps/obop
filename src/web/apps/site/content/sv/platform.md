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

## Vad obop inte är (ännu)

Tänk på det här innan du binder dig:

- Det finns inga kodnivåer utöver deklarativa paket (inga WebAssembly-komponenter och inga fjärrappar), så ett paket kör ingen egen kod och kan inte deklarera anrop till andra system, men det kan deklarera beräknade summor och åtgärder som ändrar andra poster i samma databas.
- Bara vissa appar (till exempel Utlägg, Tidrapporter, ledighetsansökningar i Personal, Dokument och Instrumentpaneler) begränsar vilka poster en person ser. CRM, Försäljning och Fakturering gör det inte.
- Säkerhetsloggen registrerar till exempel händelser för konton, inloggning, säkerhetsinställningar, moduler och signering, men är ingen historik över ändringar av affärsposter.
- Det planerade exportjobbet för ett helt företags data är inte byggt. En lista kan exporteras som CSV från webbappen (upp till 20 000 poster), och `obop backup --plain` skriver databasens poster och uppladdade filer till en okrypterad fil (kortlivade värden som sessioner utelämnas; hemligheter förblir förseglade, men om du inte har satt `OBOP_SECRET_KEY` finns nyckeln som obop skapade för dem i filen).
- Ett kontrollplan slår inte på schemalagda säkerhetskopior av de instanser det skapar (den som kör en instans själv kan slå på dem).

[Färdplanen](/roadmap/) listar vad som är byggt och vad som inte är det.
