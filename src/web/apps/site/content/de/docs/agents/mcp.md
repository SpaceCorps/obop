---
seoTitle: "Open-Source-CRM mit MCP-Server und Rechnungsfreigabe"
title: "CRM über MCP verbinden"
description: "Verbinden Sie Claude Code, Cursor, VS Code, Windsurf, Codex oder Gemini CLI per URL mit einer obop-Instanz, über den Remote-MCP-Server (Streamable HTTP, Bearer-Token), oder starten Sie obop mcp über stdio. Mit der genauen Konfiguration für jeden Client."
lead: "Jede obop-Instanz hat einen MCP-Server unter /mcp. Geben Sie einem Client diese URL und ein Agent-Token, und jeder Befehl, den das Token nutzen darf, wird zu einem MCP-Tool: Ein lokales Programm ist nicht nötig."
---

## Was passiert, wenn ich die Buchung ablehne?

Verbinden Sie einen MCP-Client mit eingerichtetem Modell und einem Token, das Leads lesen und Rechnungsbuchungen vorschlagen darf. Aktion und Rechte bestimmen, wann eine Freigabe nötig ist. Der MCP-Client stellt das Modell bereit. Für den [integrierten Assistenten](/assistant/) auf Ihrem Server richten Sie die URL und den API-Schlüssel des Modellanbieters separat ein.

1. Öffnen Sie das [CRM-Beispiel](/apps/crm/#lead-to-invoice). Der Agent sieht [maskierte Kontaktdaten](/docs/agents/masking/) wie `CONTACT_NAME_1` und `CONTACT_EMAIL_2`. Suchen Sie über den Auftrag den Entwurf über 800 €.
2. Bitten Sie den Agenten, die Rechnung zu buchen. `invoice__post` liefert `approval_required` und eine `plan_id`.
3. Lehnen Sie mit `invoicing.manager` den Antrag unter [Freigaben](/docs/agents/approvals/) ab. Die Rechnung bleibt ein Entwurf ohne Nummer. Der Agent kann den abgelehnten Plan mit `plan__get` prüfen.

[Rechnungen zur Freigabe vorbereiten](/docs/agents/workflows/#prepare-invoices-for-approval)

## Remote-MCP: per URL verbinden

Eine Instanz stellt das [Model Context Protocol](https://modelcontextprotocol.io/) über **Streamable HTTP** unter `https://YOUR-INSTANCE/mcp` bereit. Das gilt für eine Instanz auf einem Server (zum Beispiel auf Sliplane) ebenso wie für ein lokales `obop serve`; einschalten müssen Sie nichts.

- **Authentifizierung:** eine Anmeldung im Browser (OAuth, [siehe unten](#mit-einer-anmeldung-im-browser-verbinden-oauth); noch nicht mit den echten Claude-Apps ausprobiert) für Claude Desktop, claude.ai und Claude Code, oder `Authorization: Bearer <token>` bei jeder Anfrage mit einem Agent-Token. In beiden Fällen wird das Token wie bei REST geprüft. Fehlt es, antwortet der Server mit `401` und `WWW-Authenticate: Bearer resource_metadata="https://YOUR-INSTANCE/.well-known/oauth-protected-resource/mcp"`; ist es ungültig, enthält derselbe Header zusätzlich `error="invalid_token"` und eine `error_description`, wie es die Autorisierungsspezifikation von MCP verlangt. Das dort genannte Dokument gibt den Autorisierungsserver der Instanz an (`/.well-known/oauth-authorization-server`). Ein bei der Anmeldung ausgestelltes Token gilt nur für `/mcp`, nicht für `/api`.
- **Protokollversionen:** `2025-11-25`, `2025-06-18` und `2025-03-26`, ausgehandelt in `initialize`. Die neueste Version, `2026-07-28`, ist zustandslos und funktioniert anders; obop unterstützt sie noch nicht. Ein Client, der beides beherrscht, fällt auf `initialize` zurück, wenn er ein schlichtes `400` sieht; das sendet obop bei einem nicht unterstützten Versions-Header.
- **Sitzungen:** `initialize` liefert eine `Mcp-Session-Id`; senden Sie sie bei jeder weiteren Anfrage mit. Zur Sitzung gehört der Tresor der Maskierungs-Tokens: Ein Token wie `NAME_1` bedeutet in jedem Aufruf der Sitzung dasselbe, und Sie können es zurücksenden. Eine andere Sitzung beginnt mit einem neuen Tresor. `DELETE /mcp` beendet eine Sitzung; eine unbekannte oder abgelaufene Sitzung beantwortet der Server mit `404`, und der Client beginnt erneut mit `initialize`. Eine Sitzung gehört dem Token, das sie geöffnet hat, und läuft nach zwei Stunden ohne Anfrage ab.
- **Antworten sind schlichtes JSON.** Es gibt keinen SSE-Stream vom Server zum Client (`GET /mcp` antwortet mit `405`), und JSON-RPC-Batches werden nur in `2025-03-26` akzeptiert, der einzigen Version, die sie kennt.
- **Grenzen:** Anfragen bis zu 1 MiB (`413`), 600 Anfragen pro Minute und Token (`429` mit `Retry-After`, einstellbar mit `OBOP_MCP_RATE_PER_MINUTE`), 25 offene Sitzungen pro Token (eine 26. beendet die am längsten nicht benutzte, die danach mit `404` antwortet).
- **Wenn die Datenbank ausgelastet ist:** Ein `tools/call`, den die Datenbank abweist, wird mit HTTP `503`, `Retry-After` und dem JSON-RPC-Fehler `-32000` beantwortet. Dessen Feld `data.applied` sagt, was aus dem Aufruf geworden ist (`none`: nichts wurde geändert, wiederholen Sie ihn; `unknown`: nach `storage_unavailable`, sehen Sie nach, bevor Sie einen Schreibvorgang wiederholen; `partial`: ein Teil des Aufrufs wurde ausgeführt und ein nötiger Schritt abgewiesen, wiederholen Sie ihn nicht blind, sondern lesen Sie die betroffenen Datensätze). Das ist nie ein Tool-Fehler mit HTTP 200; ein Client, der nur bei 503 wiederholt, wiederholt also das Richtige. Der lokale stdio-Server (`obop mcp`) hat keinen HTTP-Status: Er beantwortet dieselbe Abweisung mit einem Tool-Fehler, dessen strukturierter Inhalt `code` (`storage_busy`, `storage_unavailable` oder `storage_timeout`), `applied` (`none`, `unknown` oder `partial`, mit derselben Bedeutung), `hint` und `retry_after` (Sekunden) enthält.
- **Browser:** Eine Anfrage mit einem `Origin`-Header wird mit `403` abgelehnt, es sei denn, der Origin ist die eigene öffentliche URL der Instanz (`OBOP_PUBLIC_URL`), derselbe Origin auf einem Loopback-Host oder in `OBOP_ALLOWED_ORIGINS` aufgeführt (kommagetrennt). Das schützt lokale Instanzen vor DNS-Rebinding. Clients, die keine Browser sind, senden keinen `Origin`. Setzen Sie hinter einem Proxy `OBOP_PUBLIC_URL` (zum Beispiel `https://acme.example.com`), damit die Discovery-Dokumente die öffentliche Adresse nennen.

### Mit einer Anmeldung im Browser verbinden (OAuth)

Claude Desktop, claude.ai und Claude Code sollen sich ohne eingefügtes Token mit einer Instanz verbinden können; mit den echten Apps haben wir das noch nicht ausprobiert. Fügen Sie in der App einen Custom Connector mit der Adresse `https://YOUR-INSTANCE/mcp` hinzu (Claude Code: `claude mcp add --transport http obop https://YOUR-INSTANCE/mcp`, dann `/mcp` und die Authentifizierung wählen). Die App sollte die Anmeldung selbst finden und im Browser eine Seite **Ihrer Instanz** öffnen. Dort:

1. melden Sie sich mit Ihrem obop-Konto an und geben Ihren Zwei-Faktor-Code ein, falls das Konto einen verlangt (ein Passkey geht auch, als zweiter Schritt oder allein, wenn Sie das unter „Sicherheit“ erlaubt haben);
2. sehen Sie, welche Anwendung anfragt und zu welcher Adresse der Browser zurückkehrt;
3. kreuzen Sie die Berechtigungsgruppen an, die Sie weitergeben, wählen, wie lange der Zugriff gilt (1, 7, 30 oder 90 Tage), und drücken **Erlauben**.

Was das bedeutet:

- **Die App darf nie mehr als Sie.** Angeboten werden die Gruppen, die Sie selbst haben; die App handelt in Ihrem Namen mit den angekreuzten, nie mit mehr ([Agent-Tokens](/docs/agents/tokens/) funktionieren genauso). Was sie tut, wird als Aktion Ihres Agenten aufgezeichnet.
- **Genehmigen muss weiterhin eine Person.** Ein genehmigungspflichtiger Schritt wartet in obop auf einen Menschen; die App kann ihre eigenen Vorschläge nicht genehmigen.
- **Kurzlebige Tokens.** Die App erhält ein Zugriffstoken, das eine Stunde gilt, und ein Refresh-Token, das nur einmal verwendet und jedes Mal ersetzt wird. Wird ein Refresh-Token doch ein zweites Mal verwendet, endet die ganze Verbindung. Ein Zugriffstoken aus dieser Anmeldung gilt nur für `/mcp`.
- **Sie behalten die Kontrolle.** Unter _Anpassen, Sicherheit, Verbundene Apps_ steht jede Verbindung mit ihren Gruppen und ihrem Enddatum; **Widerrufen** beendet sie sofort. Verbinden, Ablehnen, Widerrufen und ein doppelt verwendetes Token stehen im Sicherheitsprotokoll.
- **Kein Vertrauen im Voraus.** Jede Anwendung darf sich selbst registrieren. Die Seite zeigt daher den Namen, den sie sich gegeben hat, und die Adresse, zu der sie zurückkehrt, und sagt, dass obop nicht prüfen kann, wer sie betreibt. Rücksprungadressen müssen mit `https` beginnen (oder mit `http` auf `localhost`, `127.0.0.1` oder `[::1]`), Registrierungen sind begrenzt, und ungenutzte laufen ab.

Protokoll, für Client-Entwickler: Metadaten nach RFC 9728 und RFC 8414, dynamische Client-Registrierung (RFC 7591, öffentliche Clients), Authorization Code mit PKCE **S256** (Pflicht), der Parameter `resource` (RFC 8707, er muss die `/mcp`-Adresse der Instanz sein), Rotation der Refresh-Tokens mit Erkennung von Wiederverwendung, Widerruf (RFC 7009) und der Parameter `iss` bei der Weiterleitung (RFC 9207). Endpunkte: `/oauth/register`, `/oauth/authorize`, `/oauth/token`, `/oauth/revoke`. Eine Loopback-Weiterleitung (`http://127.0.0.1:PORT/...`) darf jeden Port nutzen (RFC 8252); jede andere muss genau übereinstimmen. Eine Instanz hinter einem Proxy braucht `OBOP_PUBLIC_URL`, damit die Adressen in diesen Dokumenten die öffentlichen sind. Wir haben das nach der Spezifikation gebaut und mit einem eigenen Client in automatisierten Tests geprüft; die echten Claude-Apps haben wir damit **noch nicht verbunden**.

### Tools

`tools/list` zeigt für jeden Befehl, den das Token nutzen darf, ein Tool mit dem Namen `<model>__<command>`: `party__search`, `lead__create`, `invoice__post`. Jedes hat ein aus dem Modell erzeugtes JSON-Schema `inputSchema`: Geld- und Zahlenfelder sind Ganzzahlen, Datumsfelder haben `format: date`, Auswahlfelder sind ein `enum` ihrer Optionen, ein Verweisfeld ist ein String, der sein Zielmodell nennt, und Pflichtfelder stehen in `required`. `list` und `search` nehmen `filter`, `order`, `limit` und `offset`; `get`, `delete` und Aktionen nehmen eine `id`. Annotationen kennzeichnen Lesezugriffe (`readOnlyHint`) und das Löschen (`destructiveHint`). Ein zusätzliches Tool, das nur liest, `obop__meta`, liefert dasselbe wie `GET /api/meta`: Beginnen Sie dort. Ein Tool, das das Token nicht nutzen darf, wird nicht aufgelistet und antwortet wie ein Tool, das es nicht gibt.

Ergebnisse haben `structuredContent` und dasselbe JSON als Text:

```json
{ "status": "ok", "value": [{ "id": "...", "name": "NAME_1" }], "denied": ["party.tax_id"] }
```

- Ein Schritt, der einen Menschen braucht (jedes Löschen, das Buchen einer Rechnung), wird für einen Agenten nicht ausgeführt. Das Ergebnis ist ein normales mit `"status": "approval_required"`, einer `plan_id` und der Anweisung, einen Menschen zu fragen, der den Schritt im Backoffice oder mit `POST /api/approve/<plan_id>` genehmigt. Siehe [Der Genehmigungsablauf](/docs/agents/approvals/).
- Eine abgelehnte Eingabe (ein ungültiger Wert, ein fehlendes Feld) ist ein Tool-Fehler: `isError: true` und die Meldung des Servers in `structuredContent.error`.
- `initialize` liefert außerdem `instructions`, einen kurzen Text, der dem Modell sagt, wie es die Instanz verwendet.

`tools/list` wird nur dann mit einem `cursor` seitenweise ausgeliefert, wenn ein Token mehr als 200 Tools sieht. Die Liste meldet keine Änderungen (`listChanged` ist `false`): Beginnen Sie nach der Installation eines Moduls eine neue Sitzung.

### Mit curl prüfen

```bash
export OBOP_URL=https://YOUR-INSTANCE
export OBOP_TOKEN=obop_...
curl -si -X POST "$OBOP_URL/mcp" \
  -H "Authorization: Bearer $OBOP_TOKEN" \
  -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'
```

Kopieren Sie den Header `mcp-session-id` der Antwort, senden Sie dann `{"jsonrpc":"2.0","method":"notifications/initialized"}` (Antwort `202`) und danach `{"jsonrpc":"2.0","id":2,"method":"tools/list"}`, beides mit `-H "Mcp-Session-Id: <id>"`.

### Clients für den Remote-Server einrichten

Ersetzen Sie `https://YOUR-INSTANCE/mcp` und legen Sie das Token in einer Umgebungsvariablen oder einem Secret-Store ab. Die Formate unten wurden am 17. Oktober 2026 der Dokumentation des jeweiligen Clients entnommen. Der Remote-Endpunkt ist durch unsere eigenen automatisierten Tests abgedeckt (Rust über HTTP und Playwright). Diese Clients haben wir nicht gestartet; jeder Ausschnitt ist daher **dokumentiert, nicht ausprobiert**.

#### Claude Code

```bash
claude mcp add --transport http obop https://YOUR-INSTANCE/mcp \
  --header "Authorization: Bearer $OBOP_TOKEN"
```

Mit `--scope project` schreiben Sie eine gemeinsame `.mcp.json`, mit `--scope user` nutzen Sie es in allen Projekten. Lesen Sie in einer gemeinsamen Datei das Token aus der Umgebung, damit es nicht eingecheckt wird:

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

Lehnt der Server den Header ab, meldet Claude Code eine fehlgeschlagene Verbindung, statt OAuth zu starten. Prüfen Sie es mit `/mcp`. Ohne Header bietet `/mcp` die oben beschriebene Anmeldung im Browser an.

#### Claude Desktop und claude.ai

Die Apps fügen Remote-Server als _Custom Connectors_ hinzu (Settings, Connectors, Add custom connector) und authentifizieren sie mit OAuth. Geben Sie `https://YOUR-INSTANCE/mcp` ein und folgen Sie der [oben](#mit-einer-anmeldung-im-browser-verbinden-oauth) beschriebenen Anmeldung im Browser; es wird kein Token eingefügt. Für claude.ai muss die Instanz per `https` aus dem Internet erreichbar sein, weil die Server von Anthropic die Anfragen stellen. Die Einrichtung über stdio [unten](#claude-desktop-stdio) funktioniert in Claude Desktop mit einem lokalen Programm. Eine Brücke wie das Community-Paket `mcp-remote` kann einem Remote-Server für Clients, die nur stdio beherrschen, einen Header hinzufügen; mit obop haben wir sie nicht getestet.

#### Cursor

`.cursor/mcp.json` (Projekt) oder `~/.cursor/mcp.json` (alle Projekte):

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

`.vscode/mcp.json`. Der Schlüssel auf oberster Ebene heißt `servers`, und eine Eingabe fragt nach dem Token, sodass es nicht auf die Festplatte geschrieben wird:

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

Die Dokumentation von VS Code zeigte kein vollständiges Beispiel mit Headern und einer Eingabe; dieser Ausschnitt ist daher aus den Feldtabellen zusammengesetzt.

#### Windsurf

Die Dokumentation von Windsurf liegt jetzt auf der Website von Devin Desktop. Sie nennt `~/.config/devin/mcp_config.json` (macOS und Linux) und `%APPDATA%\devin\mcp_config.json` (Windows); ältere Windsurf-Installationen verwendeten `~/.codeium/windsurf/mcp_config.json`. Prüfen Sie, welche Datei Ihre Version liest. Remote-Server verwenden `serverUrl` (oder `url`) und `headers`, und `${env:NAME}` wird aufgelöst:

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

In `~/.codex/config.toml`. `bearer_token_env_var` nennt die Umgebungsvariable, die das Token enthält; Codex sendet es als Bearer-Token im Header `Authorization`:

```toml
[mcp_servers.obop]
url = "https://YOUR-INSTANCE/mcp"
bearer_token_env_var = "OBOP_TOKEN"
```

`codex mcp add` dokumentiert `--url` nur mit OAuth-Optionen; nutzen Sie daher für ein Bearer-Token die Datei.

#### Gemini CLI

Laut der Dokumentation, die wir gelesen haben, wurde Gemini CLI am 18. Juni 2026 durch Antigravity CLI ersetzt; sehen Sie auf der Seite des Werkzeugs nach, das Sie verwenden. Das Format von Gemini CLI ist `httpUrl` für Streamable HTTP (`url` gilt für den älteren SSE-Transport), in `~/.gemini/settings.json`:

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

oder `gemini mcp add --transport http --header "Authorization: Bearer $OBOP_TOKEN" obop https://YOUR-INSTANCE/mcp`. Wir konnten nicht bestätigen, dass diese Datei Umgebungsvariablen in `headers` auflöst, deshalb steht das Token hier im Klartext.

### Discovery

Eine Instanz veröffentlicht Folgendes ohne Token, außer `/api/meta`:

| URL                                       | Was                                                                                                                                                                                                                                              |
| ----------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `/.well-known/oauth-protected-resource`   | Metadaten der OAuth-geschützten Ressource (RFC 9728) für `/mcp`; nennen den Autorisierungsserver. Auch unter `/.well-known/oauth-protected-resource/mcp`, worauf die `401`-Antwort verweist.                                                     |
| `/.well-known/oauth-authorization-server` | Metadaten des OAuth-Autorisierungsservers (RFC 8414): die Endpunkte, nur PKCE `S256`, nur öffentliche Clients.                                                                                                                                   |
| `/.well-known/mcp/server-card.json`       | MCP-Server-Card: Name, Version, der Endpunkt `streamable-http`, Protokollversionen, der Header `Authorization`. Auch unter `/mcp/server-card`.                                                                                                   |
| `/.well-known/ai-catalog.json`            | Ein AI Catalog mit einem Eintrag, der auf die Server-Card verweist.                                                                                                                                                                              |
| `/api/openapi.json`, `/api/meta`          | Das OpenAPI-Dokument hat ein Feld `x-mcp` mit Endpunkt, Transport und Protokollversionen (ohne Token listet es nur die Anmeldung und die Discovery). `GET /api/meta` braucht ein Token; seine Antwort trägt einen `Link`-Header mit `rel="mcp"`. |

Die Server-Card ist eine Erweiterung der MCP-Spezifikation, die noch entwickelt wird (SEP-2127, in einem Inkubations-Repository geführt); ihre Form kann sich daher ändern, was die Datei in ihrem `$comment` selbst sagt. Sie enthält außerdem die schlichten Felder `serverInfo`, `transport`, `endpoint` und `capabilities` aus einem früheren Entwurf, für Scanner, die danach suchen.

## MCP über stdio (lokale Binärdatei)

Nutzen Sie diesen Weg, wenn der Client nur ein lokales Programm starten kann oder wenn Sie obop auf demselben Rechner betreiben. Für den Remote-Server oben brauchen Sie nichts davon.

### So funktioniert es

`obop mcp` ist ein MCP-Server, der JSON-RPC über Standardeingabe und Standardausgabe spricht. Ein MCP-Client startet ihn als Kindprozess. Er:

- öffnet die Datenbank der Instanz selbst und muss deshalb auf einem Rechner laufen, der die Datenbank erreicht (SQLite-Datei oder PostgreSQL-URL);
- identifiziert den Agenten über ein Agent-Token;
- listet dieselben Tools mit denselben Schemas auf wie der Remote-Server (beide Wege nutzen denselben Code): ein Tool für jeden Befehl, den das Token nutzen darf, mit dem Namen `<model>__<command>`. Der doppelte Unterstrich steht dort, wo der REST-Pfad einen Schrägstrich hat;
- beantwortet `tools/call` über denselben Dispatcher wie REST, sodass Maskierung und Genehmigungen gelten. Die Maskierungs-Tokens bleiben gleich, solange der Prozess läuft.

### Bevor Sie beginnen

1. Die Datenbank einer Instanz in Betrieb und die `obop`-Binärdatei auf dem Rechner, auf dem der MCP-Client läuft (oder deren absoluter Pfad).
2. Ein [Agent-Token](/docs/agents/tokens/) mit den gewünschten Scopes.
3. Die Datenbankadresse, als `OBOP_DATABASE_URL` oder `--db`. Der Standard ist `sqlite://obop.db` im aktuellen Verzeichnis, geben Sie also einen absoluten Pfad an: `sqlite:///home/me/obop.db`.

Der Befehl, den jeder Client ausführt, lautet:

```bash
obop mcp --db sqlite:///home/me/obop.db --token obop_...
```

Fehlen die Optionen, liest er `OBOP_TOKEN` und `OBOP_DATABASE_URL` aus der Umgebung. Nutzen Sie besser die Umgebung: So taucht das Token nicht in Prozesslisten auf.

Prüfen Sie es zuerst von Hand. Das sendet eine `initialize`- und eine `tools/list`-Anfrage und gibt die Antworten aus:

```bash
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' \
  | OBOP_TOKEN=obop_... OBOP_DATABASE_URL=sqlite:///home/me/obop.db obop mcp
```

Der Server antwortet mit der Version, die der Client anfordert, sofern sie `2025-11-25`, `2025-06-18` oder `2025-03-26` ist, und unterstützt `initialize`, `ping`, `tools/list` und `tools/call`. Die Argumente eines Tools sind dasselbe JSON wie im [REST-Body](/docs/reference/rest-api/).

Die Ausschnitte unten verwenden `/usr/local/bin/obop` und ein Platzhalter-Token. Ersetzen Sie beides. Die Formate wurden am 16. Oktober 2026 mit der Dokumentation des jeweiligen Clients abgeglichen; wo sich etwas nicht bestätigen ließ, steht es dabei.

### Claude Desktop (stdio)

Öffnen Sie _Settings_, dann _Developer_, dann _Edit Config_. Die Datei ist unter macOS `~/Library/Application Support/Claude/claude_desktop_config.json` und unter Windows `%APPDATA%\Claude\claude_desktop_config.json`. Fügen Sie hinzu:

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

Beenden Sie Claude Desktop und starten Sie es neu. Claude bittet um Ihre Zustimmung, bevor es ein Tool verwendet.

### Claude Code (stdio)

Nutzen Sie die Kommandozeile. Alles nach `--` ist der Serverbefehl:

```bash
claude mcp add --transport stdio \
  --env OBOP_TOKEN=obop_your_agent_token \
  --env OBOP_DATABASE_URL=sqlite:///home/me/obop.db \
  obop -- /usr/local/bin/obop mcp
```

Setzen Sie mindestens eine weitere Option (hier `--transport stdio`) zwischen das letzte `--env` und den Servernamen. Mit `--scope project` schreiben Sie stattdessen eine gemeinsame `.mcp.json`, mit `--scope user` nutzen Sie es in allen Projekten. Eine Projektdatei sieht so aus; die Form `${...}` liest den Wert aus Ihrer Umgebung, sodass das Token nicht eingecheckt wird:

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

Prüfen Sie es mit `claude mcp get obop` oder `/mcp` in Claude Code.

### Cursor (stdio)

Legen Sie `.cursor/mcp.json` in einem Projekt an, oder `~/.cursor/mcp.json` für alle Projekte:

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

In den eigenen Beispielen von Cursor fehlt `type` bei stdio-Servern; seine Feldtabelle führt es auf. `${env:NAME}` liest aus der Umgebung, in der Cursor gestartet wurde.

### VS Code (stdio)

Legen Sie `.vscode/mcp.json` an. Der Schlüssel auf oberster Ebene heißt in VS Code `servers`, nicht `mcpServers`, und VS Code kann nach dem Token fragen, sodass es nie auf die Festplatte geschrieben wird:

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

Der geführte Befehl _MCP: Add Server_ von VS Code schlägt möglicherweise stattdessen eine portable `.mcp.json` im Format `mcpServers` vor; laut Dokumentation werden beide akzeptiert.

### Windsurf (stdio)

Die Dokumentation von Windsurf ist auf die Devin-Desktop-Website umgezogen und beschreibt die Datei als `mcp_config.json`. Den aktuellen Speicherort für Windsurf selbst konnten wir nicht bestätigen. Windsurf verwendete früher `~/.codeium/windsurf/mcp_config.json`; die Devin-Desktop-Seite nennt `~/.config/devin/mcp_config.json` (macOS und Linux) und `%APPDATA%\devin\mcp_config.json` (Windows). Prüfen Sie den Speicherort in den Einstellungen Ihrer Version. Das Format ist dieselbe Struktur mit `mcpServers`:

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

Fügen Sie `~/.codex/config.toml` (oder `.codex/config.toml` in einem vertrauenswürdigen Projekt) eine Tabelle hinzu oder führen Sie `codex mcp add` aus:

```toml
[mcp_servers.obop]
command = "/usr/local/bin/obop"
args = ["mcp"]
env_vars = ["OBOP_TOKEN"]

[mcp_servers.obop.env]
OBOP_DATABASE_URL = "sqlite:///home/me/obop.db"
```

`env_vars` reicht `OBOP_TOKEN` aus Ihrer Shell weiter, statt es in die Datei zu schreiben.

### Gemini CLI (stdio)

Ergänzen Sie `~/.gemini/settings.json`:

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

Laut der Dokumentation von Gemini CLI wurde es 2026 durch ein anderes Werkzeug ersetzt; sehen Sie auf dieser Seite nach, was für Ihre Version gilt. Wir haben obop nicht damit ausgeführt.

### Jeder andere MCP-Client

obop ist ein einfacher stdio-Server. Wie die Datei des Clients auch aussieht, sie braucht einen `command` (`obop`), `args` (`["mcp"]`) und zwei Umgebungsvariablen. Unterstützt der Client nur Remote-Server, nutzen Sie den Remote-Server oben.

## Was der Agent sieht

Bitten Sie den Agenten nach dem Verbinden, seine Tools aufzulisten. Sie sollten nur die Befehle sehen, die seine Scopes erlauben, mit einem Hinweis bei denen, die eine Genehmigung brauchen. Probieren Sie zuerst einen Lesezugriff, zum Beispiel _„Zeige mir die drei neuesten Leads“_, und lesen Sie dann [Der Genehmigungsablauf](/docs/agents/approvals/).

Zeigt der Client keine Tools oder einen Fehler, hilft die [Fehlerbehebung](/docs/agents/troubleshooting/).

Zu jedem Modell, in dem der Agent Datensätze anlegen darf, gibt es außerdem ein Tool `<model>__bulk_create`: bis zu 1.000 Zeilen in einem Aufruf (`rows` oder `csv`-Text), standardmäßig ganz oder gar nicht; mit `mode: "partial"` werden die richtigen Zeilen angelegt und die fehlerhaften aufgelistet, `dry_run: true` prüft zuerst, und ein `idempotency_key` macht eine Wiederholung sicher. Maskierung, Scopes und Genehmigung sind dieselben wie bei `create`. `<model>__bulk_upsert` legt in einem Aufruf bis zu 1.000 Datensätze an oder aktualisiert sie, anhand der `id` oder einer Eindeutigkeitsregel des Modells, und `<model>__bulk_delete` löscht bis zu 1.000; ein Agent kann `bulk_delete` ebenso wie `delete` nur vorschlagen. Den Aufbau der Anfragen beschreibt die REST-Referenz unter „Update or delete many records“.

Ein Agent, dessen Eigentümer Administrator ist, sieht auch die `user_account`-Tools (`user_account__list`, `__get`, `__add`, `__set_groups`, `__offboard`, `__disable`, `__enable`, `__bind_sso`, `__unbind_sso`, `__set_sso_only`). Diejenigen, die ein Konto ändern, liefern immer `approval_required`: Ein Administrator genehmigt den Plan, und dieser wird im Namen des Eigentümers des Agenten ausgeführt, dessen Administratorrechte in diesem Moment erneut geprüft werden. `__add` braucht ein Passwort, das ein Mensch gewählt hat; der Server gibt einem Agenten nie ein erzeugtes Passwort.

## Geprüft und nicht geprüft

| Punkt                                                                                                            | Status                                                                                          |
| ---------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------- |
| `obop mcp`-Handshake, `tools/list`, `tools/call`, Antwort „Genehmigung erforderlich“                             | Gegen eine echte lokale Instanz ausgeführt.                                                     |
| Remote-`/mcp`: Handshake, Tools, Maskierung, Genehmigungsablauf, Sitzungen, 401, Origin-Prüfung, Grenzen         | Automatisierte Tests (Rust über HTTP, Playwright) gegen eine echte Instanz.                     |
| Remote-`/mcp` mit einem echten MCP-Client                                                                        | Nicht festgehalten; nur durch unsere eigenen automatisierten Tests abgedeckt.                   |
| Offizielle MCP-Konformitätssuite                                                                                 | Nicht aussagekräftig: Sie braucht einen Server ohne Authentifizierung und eigene Fixture-Tools. |
| Remote-Konfiguration von Claude Code, Cursor, VS Code, Windsurf, Codex CLI, Gemini CLI                           | Der Dokumentation des jeweiligen Clients entnommen; die Clients wurden nicht gestartet.         |
| Konfigurationsformate für stdio                                                                                  | Der Dokumentation des jeweiligen Clients entnommen. Wir haben nicht jeden Client gestartet.     |
| Speicherort der Windsurf-Datei                                                                                   | Unbestätigt, siehe oben.                                                                        |
| Anmeldung im Browser (OAuth): Registrierung, PKCE, Zustimmung, Tokens, wiederverwendetes Refresh-Token, Widerruf | Automatisierte Tests (Rust und Playwright in einem echten Browser) mit unserem eigenen Client.  |
| Connectors in Claude Desktop und claude.ai, Anmeldung in Claude Code                                             | **Nicht** mit den echten Apps **ausprobiert**; nach der Spezifikation gebaut.                   |
