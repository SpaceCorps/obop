---
title: "AI-agenter"
description: "Så ställer du in AI-agenter som arbetar med obop: agentmodellen, tokens med begränsad behörighet, maskerade personuppgifter och godkännanden som låter en person bestämma över de steg som är markerade som godkännandepliktiga."
lead: "I obop är AI-agenter fullvärdiga användare med avsiktliga begränsningar. Den här sidan förklarar modellen; de följande sidorna visar hur du ställer in en agent."
---

Det här avsnittet handlar om agenter som du ansluter utifrån. obop har också en egen assistent i back office, som inte behöver någon token: se [Använd AI-assistenten](/docs/assistant/).

## Agentmodellen

En **agent** är allt som agerar i obop med en agenttoken: en MCP-klient som Claude Desktop eller Cursor, ett skript som anropar REST-API:et, eller kommandoraden. Agenter arbetar med samma poster och genom samma kommandon som människor. Fyra regler gör det säkert.

1. **Begränsad.** En agenttoken har en lista med behörighetsgrupper (dess _scope_). Den kan bara begränsa vad ägaren får göra, aldrig utöka det. Om du ber om en grupp som ägaren inte har, avvisas begäran.
2. **Maskerad.** Personuppgifter kommer tillbaka som platshållare, till exempel `EMAIL_1`. Finansiella uppgifter, HR-uppgifter och särskilda kategorier av uppgifter undanhålls. En agent kan ändå resonera om poster och skicka tillbaka platshållare, men ser aldrig de verkliga värdena. Se [Platshållare vid maskering](/docs/agents/masking/).
3. **Föreslå, genomför inte.** En agent kan köra vanliga åtgärder inom sina scope, men för de kommandon som är markerade som godkännandepliktiga (till exempel utfärda en faktura, göra en återbetalning, publicera och ta bort en post) kan den bara _föreslå_. Servern returnerar ett plan-id och ändrar ingenting. En person godkänner. Se [Godkännandeflödet](/docs/agents/approvals/).
4. **Samma ingång.** REST, MCP och CLI går genom en och samma dispatcher, så en agent har exakt samma behörigheter, maskering och godkännanden oavsett hur den ansluter.

## Tre sätt att ansluta

| Gränssnitt | Använd det när                                                                                                | Sida                                     |
| ---------- | ------------------------------------------------------------------------------------------------------------- | ---------------------------------------- |
| MCP        | En MCP-klient (Claude Desktop, Claude Code, Cursor, VS Code, Windsurf och andra) ska anropa obop som verktyg. | [Anslut via MCP](/docs/agents/mcp/)      |
| REST       | Ett skript eller en tjänst anropar HTTP-slutpunkter.                                                          | [Använd REST-API:et](/docs/agents/rest/) |
| CLI        | Ett skal eller ett cron-jobb anropar `obop call`.                                                             | [Använd CLI](/docs/agents/cli/)          |

## Ställ in en agent i fem steg

1. Bestäm vad agenten ska göra och vilka grupper det kräver. Färre är bättre.
2. [Skapa en agenttoken](/docs/agents/tokens/) med bara de grupperna.
3. Anslut agenten via [MCP](/docs/agents/mcp/), [REST](/docs/agents/rest/) eller [CLI](/docs/agents/cli/).
4. Prova en ofarlig läsning, sedan en ändring som kräver godkännande, och godkänn den som person.
5. Läs [Säkerhetsråd](/docs/agents/safety/) innan du ger en token till något som körs obevakat.

## Vad som finns i dag och vad som inte finns

- Byggt: tokens med begränsad behörighet och sidan för att skapa och återkalla dem, maskering och återställning, godkännandeplaner och sidan _Godkännanden_, MCP över stdio och över HTTP på `/mcp`, REST och CLI.
- Byggt, men bara prövat mot vår egen testklient och automatiska tester, inte mot Claude Desktop, claude.ai eller Claude Code: inloggningen i webbläsaren (OAuth) för MCP-klienter.
- Inte byggt ännu: ett slutdatum som du kan sätta på en agenttoken, och ett sätt för en administratör att återkalla någon annans token. Var och en återkallar sina egna under _Anpassa, Säkerhet, Agenttokens_; en app som anslutits via inloggningen i webbläsaren återkallas under _Anpassa, Säkerhet, Anslutna appar_.

Se [Exempel på arbetsflöden](/docs/agents/workflows/) för prompter och arbetsflöden att utgå från, och [Felsökning](/docs/agents/troubleshooting/) när något inte fungerar.
