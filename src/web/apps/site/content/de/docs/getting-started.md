---
title: "Erste Schritte"
description: "Ihre erste obop-Instanz: mit Docker und PostgreSQL selbst hosten oder lokal mit SQLite betreiben. Danach eine App installieren, Datensätze anlegen und einen KI-Agenten einladen."
lead: "Zwei Wege, obop zu betreiben: mit Docker und PostgreSQL oder als lokaler Build für die Entwicklung. Wenn Sie sich erst umsehen möchten, starten Sie die kostenlose Testphase."
---

Sie können obop selbst betreiben, wie unten beschrieben, oder sich zuerst in einer kostenlosen Testphase auf einem Server von SpaceCorps umsehen: Wählen Sie oben auf dieser Seite „Kostenlos testen“. Dafür brauchen Sie keine Kreditkarte. Die Testinstanz ist zum Ausprobieren gedacht, nicht für echte Daten, und wird am Ende der Testphase gelöscht. Kostenpflichtiges Hosting auf dedizierten Servern ist geplant; es ist noch nicht verfügbar, und einen Termin sagen wir nicht zu. Siehe [Preise](/pricing/) und die [Roadmap](/roadmap/).

## Option 1: selbst hosten mit Docker und PostgreSQL

Sie brauchen Docker. Das Repository enthält eine Compose-Datei zum lokalen Ausprobieren, die PostgreSQL und obop gemeinsam startet und nur auf localhost erreichbar macht:

```bash
git clone https://github.com/SpaceCorps/obop.git
cd obop
docker compose up --build
```

Der erste Build kompiliert den Rust-Workspace und dauert eine Weile. Sobald alles läuft, öffnen Sie `http://127.0.0.1:8080/admin/`. Die Compose-Datei startet obop mit Demodaten (`--demo`) und ohne Benutzer, legen Sie also den ersten Administrator an:

```bash
docker compose exec obop obop admin create alice --all-groups
```

obop liest das Passwort von der Standardeingabe, Sie werden also danach gefragt (mindestens 12 Zeichen). Melden Sie sich als `alice` an.

Um das Image stattdessen mit Ihrer eigenen PostgreSQL-Datenbank zu betreiben, setzen Sie `OBOP_DATABASE_URL`:

```bash
docker build -t obop .
docker run -d --name obop -p 8080:8080 \
  -e OBOP_DATABASE_URL=postgres://user:password@host:5432/obop \
  obop
```

Das Image betreibt standardmäßig eine Instanz. Sein Befehl lautet `obop serve --addr 0.0.0.0:8080 --static /srv/backoffice --public-site --trust-proxy`: Die öffentliche Website liegt unter `/`, das Backoffice unter `/admin/`. `--trust-proxy` liest die Adresse des Clients aus `X-Forwarded-For`, betreiben Sie das Image also hinter einem Proxy, den Sie selbst kontrollieren. Den ersten Administrator legen Sie mit `docker exec -i obop obop admin create alice --all-groups` an. Unter [Selbst hosten und betreiben](/docs/reference/self-hosting/) lesen Sie mehr über die Steuerungsebene, über Backups und darüber, was noch fehlt.

## Option 2: lokale Entwicklung mit SQLite

Sie brauchen die Rust-Toolchain aus `src/rust-toolchain.toml`, pnpm und Vite+ (`vp`). SQLite ist der Standardspeicher, ein Datenbankserver ist also nicht nötig.

```bash
git clone https://github.com/SpaceCorps/obop.git
cd obop/src
cargo build
vp install
(cd web/apps/backoffice && vp build)
echo "a password of 12+ characters" | cargo run -- admin create alice --all-groups
cargo run -- serve --static web/apps/backoffice/dist
```

Öffnen Sie `http://127.0.0.1:8080` und melden Sie sich als `alice` an. Die Daten liegen in `obop.db` im aktuellen Verzeichnis; mit `--db sqlite:///path/to/file.db` verwenden Sie eine andere Datei. Eine SQLite-Datenbank, die noch keine Kontakte enthält, wird automatisch mit erfundenen Demodaten gefüllt; auf PostgreSQL tut `--demo` dasselbe.

`--dev-auth` ersetzt die echte Anmeldung durch feste Tokens namens `dev-admin`, `dev-sales` und `dev-agent`. Der Server lässt sich damit nur an localhost binden.

## Nach der Anmeldung

1. **Eine App installieren.** Öffnen Sie _Anpassen_, dann _Module_ und dort den Reiter _Marktplatz_, und installieren Sie eine App wie Helpdesk oder Projekte. Zum Installieren und Entfernen von Apps ist die Administratorgruppe nötig. Die integrierten Apps sind bereits vorhanden, darunter Kontakte, Produkte, CRM, Verkauf, Rechnungsstellung und Konnektoren (die sechs mit einer App-Seite).
2. **Datensätze anlegen.** Öffnen Sie eine App, wählen Sie _Neu_ und füllen Sie das Formular aus. Listen, Boards und der Seitenbereich mit den Einzelheiten werden aus der Beschreibung der App erzeugt.
3. **Einen Agenten einladen.** Öffnen Sie _Anpassen_, dann _Sicherheit_, und [erstellen Sie ein Agent-Token](/docs/agents/tokens/); danach [verbinden Sie sich über MCP](/docs/agents/mcp/) oder nutzen Sie [REST](/docs/agents/rest/).

## Wie es weitergeht

- Lernen Sie die Bausteine unter [Konzepte](/docs/concepts/) kennen.
- Stöbern Sie in den [Apps](/apps/) und installieren Sie, was Sie brauchen, über _Anpassen_ oder auf der Kommandozeile mit `obop modules install-from helpdesk`.
- Richten Sie einen Agenten ein: [Überblick über KI-Agenten](/docs/agents/).
- Fragen Sie den Assistenten im Backoffice: [Den KI-Assistenten benutzen](/docs/assistant/).
- Schreiben Sie Ihre eigene App: [Referenz zum Modul-Manifest](/docs/reference/module-manifest/).
