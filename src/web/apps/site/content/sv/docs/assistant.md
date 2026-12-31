---
title: "Använd AI-assistenten"
description: "Så använder du AI-assistenten i obops back office och så ställer du in den: fråga, godkänn det den föreslår, välj dess nivå, anslut en modell med egen nyckel, och vad meddelandena betyder."
lead: "För alla som arbetar med assistenten, och för den som ställer in den."
---

Vad assistenten kan, vad den inte når och vad som lämnar din instans står på sidan [AI-assistenten](/assistant/). Den här sidan är bruksanvisningen.

## Fråga den något

1. Välj _AI-assistent_ i den övre raden, eller tryck Ctrl+J (Cmd+J på en Mac). En panel öppnas bredvid sidan du är på. På en mycket smal telefon finns knappen i kontomenyn.
2. Skriv en fråga eller en uppgift och tryck Enter. Skift+Enter börjar en ny rad.
3. Läs svaret. Raden _Använde 1 verktyg_ går att öppna och visar vilket kommando som kördes, vad det fick och vad det returnerade.

Medan assistenten arbetar står det _Stoppa_ på skickaknappen. Välj den för att stoppa svaret: assistenten påbörjar inget mer. Det som redan har ändrats förblir ändrat, och chatten säger att du stoppade svaret och vad som hade gjorts dittills.

I det den läser från dina poster ser assistenten namn, e-postadresser och andra fält som är markerade som personuppgifter bara som platshållare. Den kan alltså inte söka efter en kontakt på namn: ge den något annat att gå på, till exempel titeln på ett lead eller numret på en order. I svaret ser du de riktiga namnen igen. Det du skriver, och fri text som titlar och beskrivningar, ser den som det står: se [Vad som lämnar din instans](/assistant/#vad-som-lamnar-din-instans-och-vart-det-gar).

_Öppna som hel sida_ visar samma chatt på en egen sida, med dina tidigare chattar bredvid.

## Avgör det den föreslår

På nivån _Assistent_ blir varje ändring en begäran.

1. I chatten står det _Väntar på ditt godkännande_ på ett kort. Välj _Granska_.
2. Begäran visar vad som skulle ändras. _Godkänn och skapa_ (eller _Godkänn och spara_, _Godkänn och ta bort_) genomför det. _Avvisa_ förkastar det, med en anledning om du vill ge en; assistenten kan läsa anledningen.

Samma begäranden finns på sidan _Godkännanden_, bakom knappen med bocken i den övre raden. Siffran på den är antalet begäranden som väntar på dig. Se [Godkännandeflödet](/docs/agents/approvals/).

## Dina chattar

Öppna _Chattar_ högst upp i panelen för att söka, byta namn på eller arkivera chattar. Om du vill ta bort en chatt väljer du papperskorgen bredvid den och bekräftar.

- I obop kan bara du öppna dina chattar.
- _Ta bort_ tar bort en chatt och dess meddelanden ur databasen för gott. En säkerhetskopia som gjordes tidigare innehåller dem fortfarande.
- obop tar inte bort chattar av sig självt. Det finns ännu ingen lagringstid för dem.

## Välj hur mycket den får göra själv

Du behöver en administratörs behörighet (`platform.admin`). Öppna _Anpassa, AI-agenter_, flytta reglaget och välj _Spara_. Knappen bredvid meddelandefältet öppnar samma reglage; ett val där gäller först när du väljer _Ange för alla_. Innan nivån _Fullständig_ får du bekräfta på båda ställena.

Det finns en nivå för hela instansen, så den gäller för alla. En ändring som görs med reglaget skrivs till säkerhetsloggen.

## Anslut en modell

Assistenten behöver adressen och nyckeln till en tjänst som förstår Anthropics Messages-API. Ange båda på servern och starta om obop; [Kör den med din egen nyckel](/assistant/#kor-den-med-din-egen-nyckel) visar hur med Docker:

```bash
OBOP_AI_BASE_URL=https://api.anthropic.com
OBOP_AI_KEY=your-key
```

| Variabel               | Vad den gör                                                                                                                                                                                                                                                              | När den inte är satt                                      |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------- |
| `OBOP_AI_BASE_URL`     | Adressen till modelleverantören, eller till en egen proxy. Den måste börja med `https`, ha ett giltigt certifikat och leda till en publik IP-adress: en adress i ett privat nätverk eller på samma maskin nekas. obop skickar sina frågor till `/v1/messages` under den. | Assistenten säger _AI är inte konfigurerat_.              |
| `OBOP_AI_KEY`          | Nyckeln till den adressen. obop visar den aldrig och skriver den inte till någon logg.                                                                                                                                                                                   | Assistenten säger _AI är inte konfigurerat_.              |
| `OBOP_AI_EU`           | `1` säger att modelltjänsten och allt bakom den behåller uppgifterna i EU. obop kan inte kontrollera det: det är ditt eget påstående. Det spelar bara roll när _Endast EU_ är påslaget i appen _Kopplingar_.                                                             | Med _Endast EU_ skickar assistenten ingenting.            |
| `OBOP_AI_MODEL`        | Namnet på modellen.                                                                                                                                                                                                                                                      | Den första i `OBOP_AI_MODELS`, annars `claude-sonnet-5-6` |
| `OBOP_AI_MODELS`       | En lista med modellnamn, åtskilda med kommatecken, högst 16. En administratör kan då välja ett av dem under _Anpassa, AI-agenter_.                                                                                                                                       | Bara den enda modellen                                    |
| `OBOP_AI_AUTONOMY`     | Nivån tills en administratör väljer en: `0` Endast läsning, `1` Läsning och utkast, `2` Assistent, `3` Fullständig.                                                                                                                                                      | `2`                                                       |
| `OBOP_AI`              | `off` tar bort assistenten ur instansen. Ingen sida i back office kan slå på den igen.                                                                                                                                                                                   | Assistenten finns.                                        |
| `OBOP_AI_TURNS`        | Hur många svar hela instansen arbetar med samtidigt, från 1 till 64. En fråga utan ledig plats väntar högst 30 sekunder på en.                                                                                                                                           | `32`                                                      |
| `OBOP_AI_PROMPT_CACHE` | `off` utelämnar märkningarna som låter leverantören behålla den upprepade delen av en förfrågan i några minuter och läsa den billigare. För en adress som vägrar märkningarna.                                                                                           | På                                                        |

- **Sätt en utgiftsgräns hos leverantören.** obop begränsar storleken på ett svar (se nedan), men inte pengarna du gör av med.
- **Tillåt adressen.** Om en administratör för en lista över tillåtna värdar i appen _Kopplingar_ måste adressens värd finnas på den. Om dataflödena är avstängda där är assistenten också avstängd.

## Stäng av den

En administratör stänger av den för alla under _Anpassa, AI-agenter_ med _Slå på AI-assistenten_. Knappen i den övre raden försvinner då. På servern gör `OBOP_AI=off` samma sak.

## Gränser

- Ett svar får ta 120 sekunder, 8 frågor till modellen och 80 000 tokens. Det får ändra 25 poster direkt.
- En person kan skicka 20 meddelanden i minuten, och 3 chattar kan svara samtidigt.
- Med en fråga får assistenten chattens tidigare meddelanden: högst 30 stycken och högst 24 000 tecken. I en chatt som blir längre än så utelämnas den äldre hälften.
- En begäran som ingen avgör upphör efter 7 dagar.

## Vad meddelandena betyder

Meddelandena är på samma språk som back office.

| Meddelande                                                                       | Vad det betyder                                                                                                                                                                                                      |
| -------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| AI är inte konfigurerat                                                          | Adressen eller nyckeln saknas, eller så saknas `https://` framför adressen. Se [Anslut en modell](#anslut-en-modell).                                                                                                |
| AI-nyckeln godtogs inte. En administratör måste kontrollera den.                 | Leverantören godtar inte `OBOP_AI_KEY`.                                                                                                                                                                              |
| AI-tjänsten känner inte till modellen ...                                        | `OBOP_AI_MODEL` anger en modell som leverantören inte har.                                                                                                                                                           |
| AI-tjänsten är inte tillgänglig. Försök igen senare.                             | Leverantören är överbelastad eller går inte att nå, eller så har kontot där nått en gräns eller slut på kredit. Eller så nekar obop adressen, eftersom den börjar med `http://` eller leder till ett privat nätverk. |
| Jag stannade innan jag var klar: ...                                             | Svaret nådde en av gränserna ovan. Meddelandet säger vad som hade ändrats fram till dess. Be om mindre åt gången.                                                                                                    |
| Dataflödena är avstängda i den här instansen.                                    | En administratör har stängt av alla dataflöden i _Kopplingar_.                                                                                                                                                       |
| AI-tjänstens adress finns inte på den här instansens lista över tillåtna värdar. | Lägg till värden i `OBOP_AI_BASE_URL` i listan i _Kopplingar_.                                                                                                                                                       |
| Många använder assistenten just nu, och den hann inte ta emot ditt meddelande.   | Under hela den tid ditt meddelande kunde vänta arbetade instansen redan med så många svar som den tar emot samtidigt (`OBOP_AI_TURNS`). Inget sparades eller ändrades: skicka det igen om en stund.                  |
