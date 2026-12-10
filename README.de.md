# MuzicStream-Quelle für Songtexte

[English](README.md) | Deutsch

Eine Songtext-Quelle für [MuzicStream](https://github.com/eierman324/MuzicStream). Sie beantwortet `GET /lyrics` mit synchronisierten (wort- oder zeilengenauen) oder einfachen Songtexten aus den Songtext-Anbietern von [Riff](https://github.com/rootscripts/riff): LRCLIB, Musixmatch, Genius, LyricsPlus, Apple Music (AMLL), QQ Music, Kugou und NetEase. Die Antworten aller Anbieter werden gereiht: wortgenau vor zeilengenau vor reinem Text, dann nach Passgenauigkeit von Titel, Künstler und Dauer.

Sie **spielt keine Musik** (`"play": false` im Manifest). Füge sie in MuzicStream unter „Quellen“ neben deinen anderen Quellen hinzu; der Player zeigt dann ihre Songtexte zu den Songs, die diese Quellen spielen.

## Nur zum privaten Selbsthosten

Das Projekt ist dafür gedacht, eine eigene private Kopie für dich selbst zu betreiben. Es gibt **keine öffentliche Instanz**, und bitte betreibe auch keine.

Die Songtexte kommen von inoffiziellen Schnittstellen Dritter. Wer eine Kopie betreibt, ist selbst dafür verantwortlich, die Nutzungsbedingungen der Anbieter und die Urheberrechte an den Songtexten zu beachten. Bittet ein Rechteinhaber darum, Songtexte zu entfernen, trage den Song in `LYRICS_BLOCK` ein (siehe unten); die Quelle antwortet für ihn dann mit 404.

## Starten

### Als Cloudflare Worker (im eigenen Konto)

```sh
npm install
npx wrangler login
npm run deploy
```

Einstellungen als Secrets setzen, z. B. `npx wrangler secret put SOURCE_PASSWORD`, oder im Cloudflare-Dashboard. Dann die Adresse des Workers (`https://muzic-lyrics.<deine-subdomain>.workers.dev/`) in MuzicStream eintragen.

### Lokal mit Bun

```sh
npm install
npm start          # http://localhost:8788, PORT ändert den Port
```

Einstellungen kommen aus Umgebungsvariablen. MuzicStream braucht HTTPS, also vor eine lokale Kopie einen Reverse Proxy oder Tunnel setzen.

### Entwicklung

```sh
npm test           # Offline-Tests (bun test)
npm run check      # tsc --noEmit
npm run dev        # startet bei Änderungen neu
```

## Einstellungen

Alle optional.

| Name | Bedeutung |
|---|---|
| `SOURCE_PASSWORD` | Passwort der Quelle. MuzicStream schickt es als `Authorization: Bearer <Passwort>` bei jeder Anfrage außer `/muzic.json`. Ohne Passwort kann jeder die Quelle nutzen, der ihre Adresse kennt. |
| `SOURCE_CONTACT` | Link zu deinem Impressum oder deiner Kontaktseite, wird in MuzicStream angezeigt. |
| `LYRICS_BLOCK` | Songs, die nie Songtexte bekommen (Entfernungen): Einträge `Künstler - Titel`, getrennt durch `;` oder Zeilenumbrüche. Groß-/Kleinschreibung, Akzente, Leerzeichen und Satzzeichen zählen nicht. |
| `MUSIXMATCH_TOKEN` | Eigenes Musixmatch-Benutzertoken. Ohne wird automatisch eines geholt. |
| `PORT` | Port des lokalen Servers (Standard 8788). |

## Endpunkte

Nach dem [MuzicStream-Quellen-Standard](https://github.com/eierman324/MuzicStream):

- `GET /muzic.json`: Manifest (`features: ["lyrics"]`, `play: false`).
- `GET /lyrics?title=…&artist=…&album=…&dur=…&n=…`: `{provider, sync, candidates, n, lines | plain, rtl}`, Zeiten in Millisekunden; `n` wählt den n-besten von `candidates` verschiedenen Songtexten. 404, wenn es keine gibt (auch bei Instrumentals und gesperrten Songs). Erfolgreiche Antworten dürfen einen Tag gecacht werden (`Cache-Control: max-age=86400`); die gereihte Liste bleibt außerdem im Speicher, damit `n` die Anbieter nicht erneut fragt.

## Lizenz

Der Anbieter-Code in `src/riff.ts` stammt aus Riff, MIT-Lizenz, Copyright (c) 2026 rootscripts: siehe [src/LICENSE-riff](src/LICENSE-riff).
