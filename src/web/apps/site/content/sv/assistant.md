---
title: "AI-assistenten"
description: "AI-assistenten i obops back office: vad den kan, de fyra nivåerna för hur mycket den får göra själv, vad den inte når, vad som lämnar din instans och hur du kör den med din egen nyckel."
lead: "Fråga om dina egna poster med vanliga ord, eller säg vad som ska ändras. Du väljer hur mycket den får göra själv, och bara en människa kan godkänna."
eyebrow: "I back office"
---

obops back office har en AI-assistent. Den ingår i den kostnadsfria AGPL-3.0-only-versionen, precis som allt annat i obop. Den svarar när den som driver instansen har anslutit en AI-modell till den: se [Kör den med din egen nyckel](#kor-den-med-din-egen-nyckel).

## Läget i dag

- Assistenten är ny. Vi har testat den med ett skript som ersätter AI-modellen, ännu inte med en riktig modell.
- I den kostnadsfria provperioden är ingen AI-modell ansluten, så där svarar assistenten inte.
- Hostingpaket med en AI-kvot är ett förslag. De är inte beslutade, erbjuds inte och debiteras inte; se [Priser](/pricing/).

## Vad den kan

Öppna den med knappen _AI-assistent_ i den övre raden, eller med Ctrl+J (Cmd+J på en Mac), och skriv vad du vill veta eller vad som ska hända.

<figure class="shot">
<img src="/pictures/assistant/chat.sv.png" alt="Assistenten i back office. En person frågar vilka leads som fortfarande är öppna och får en lista med fyra leads och deras summa. Sedan ber personen om ett nytt lead för ett kafé, och ett kort säger att ändringen väntar på godkännande." width="640" height="880" loading="lazy">
<figcaption>Det riktiga back office med exempeldata. Svaren i bilden kommer från ett skript, inte från en AI-modell.</figcaption>
</figure>

- **Den svarar utifrån dina poster.** Fråga vilka leads som fortfarande är öppna och vad de är värda tillsammans. Den ser namn och e-postadresser bara som platshållare och kan därför inte söka efter en kontakt på namn: fråga med titeln på ett lead eller numret på en order. En rad ovanför svaret går att öppna och visar vilka verktyg den använde.
- **Den skapar och ändrar poster.** En kontakt, en uppgift, en offert. Du bestämmer hur mycket av det som sker utan att den frågar dig, se nedan.
- **Den använder samma kommandon som du.** Varje app tar med sig sina kommandon, så assistenten kan arbeta med en ny app också.
- **Den har dina behörigheter och aldrig fler.** En app eller post som är stängd för dig är stängd för assistenten när den arbetar åt dig.

## Hur mycket den får göra själv

En administratör väljer en av fyra nivåer för hela instansen under _Anpassa, AI_. En ny instans börjar med _Assistent_.

<div class="levels">

| Nivå               | Sker direkt                     | Väntar på en människa                                                                                                        |
| ------------------ | ------------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| Endast läsning     | Läsa och svara                  | Ingenting. Den kan inte ändra något.                                                                                         |
| Läsning och utkast | Läsa, skapa och redigera poster | Ingenting. Den kan inte bekräfta, skicka, betala eller ta bort, och den kan inte ändra en status.                            |
| Assistent          | Läsa och svara                  | Varje ändring                                                                                                                |
| Fullständig        | Läsa, skapa och redigera poster | Varje annat steg [som den når](#vad-den-inte-nar), till exempel att bekräfta en order, ändra en status eller ta bort en post |

</div>

<figure class="shot">
<img src="/pictures/assistant/levels.sv.png" alt="AI-sidan i Anpassa: en brytare som slår på assistenten och ett reglage med de fyra lägena Endast läsa, Läsa och skissa, Assistent och Full. Det står på Assistent." width="672" height="256" loading="lazy">
<figcaption>De fyra nivåerna i Anpassa.</figcaption>
</figure>

## Den godkänner aldrig sina egna ändringar

En ändring som väntar finns under _Godkännanden_. Begäran visar vad som skulle ändras, vem som bad om det och när. Bara en människa kan godkänna eller avvisa den, och bara någon som har behörighet till just den ändringen. Assistenten har inget sätt att godkänna något, och den kan inte ändra sin egen nivå.

<figure class="shot">
<img src="/pictures/assistant/approval.sv.png" alt="En begäran under Godkännanden: en agent ber om att skapa ett lead med den förväntade intäkten 4800.00, fasen Ny och titeln Café Nordlicht: nya bord. Under finns knapparna Avvisa och Godkänn och skapa." width="448" height="420" loading="lazy">
<figcaption>Ändringen från den första bilden. Ingenting skapas förrän en människa trycker på knappen.</figcaption>
</figure>

En begäran som ingen avgör upphör efter 7 dagar, och ingenting har hänt.

## Vad den inte når

På alla nivåer, och vem som än frågar, finns det här inte bland dess verktyg:

- användare och deras behörigheter, lösenord, nycklar, token, inloggade enheter och sätten att logga in
- säkerhetsloggen, anslutningarna till andra system samt att installera eller uppdatera appar
- appen Personal, samt löner och kreditbedömning om någon app en dag lägger till dem
- varje steg som kräver behörighet som chef, godkännare eller administratör, till exempel att bokföra en faktura

Det gör du själv, i samma back office. Apparna Tidrapporter, Planering och Utlägg står inte på listan: där arbetar assistenten med dina behörigheter, som överallt annars.

## Vad som lämnar din instans, och vart det går

Ingen AI-modell körs inuti obop. För att svara dig skickar din instans text till den modell som har anslutits till den.

- **Det du skriver skickas ord för ord**, tillsammans med upp till 30 tidigare meddelanden i samma chatt och en beskrivning av assistentens verktyg.
- **Det ett verktyg returnerar skickas också, men personuppgifter är utbytta.** Ett fält som är markerat som personuppgift kommer fram som en platshållare, till exempel `CONTACT_NAME_1`. Fält som är markerade som känsliga, till exempel personal- och hälsouppgifter, utelämnas. Din instans sätter tillbaka de riktiga namnen innan den visar svaret för dig.
- **Fri text skickas som den är.** En titel eller en beskrivning är inte markerad som personuppgift, så ett namn som någon har skrivit där byts inte ut. Detsamma gäller dina egna meddelanden: skriv inte in något som modellen inte får se.
- **På din egen server väljer du vart texten går.** Den går till den enda adress du anger och inte till någon annan. SpaceCorps finns inte på den vägen.

obop sparar dina chattar i din instans databas. Hur länge leverantören sparar det den har tagit emot bestäms av leverantörens villkor. I obop kan bara du öppna dina chattar, inte ens en administratör kan det; den som driver själva databasen kan läsa dem. En administratör ser i säkerhetsloggen när och hur ofta du har använt assistenten, men inte vad du skrev. Du kan ta bort en chatt när som helst. obop tar ännu inte bort gamla chattar av sig självt.

## Kör den med din egen nyckel

På din egen server behöver assistenten två inställningar till: adressen och nyckeln till en modelleverantör. Med Docker tar du bort den gamla containern och startar den igen med samma kommando som tidigare, samma avbildning och alla inställningar den hade. Bara de två raderna med `OBOP_AI` är nya:

```bash
docker rm -f obop
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://user:password@host:5432/obop \
  -e OBOP_AI_BASE_URL=https://api.anthropic.com \
  -e OBOP_AI_KEY="$YOUR_KEY" \
  obop
```

`docker rm` tar bort containern, inte dina poster: de finns i PostgreSQL. Med Docker Compose lägger du till de två inställningarna i `docker-compose.yml`, under `environment` för tjänsten `obop`, och kör `docker compose up -d`.

Adressen måste förstå Anthropics Messages-API; det kan också vara en egen proxy. Den måste börja med `https://`, ha ett giltigt certifikat och leda till en publik IP-adress: obop nekar en adress i ett privat nätverk eller på samma maskin. Leverantören fakturerar dig direkt, och obop lägger inte på något. Alla inställningar finns i dokumentationen, under [Använd AI-assistenten](/docs/assistant/). Vill du inte ha den tar `OBOP_AI=off` bort den ur instansen.

Vill du hellre använda en agent som du redan har? Ge den en egen token: se [AI-agenter](/docs/agents/).
