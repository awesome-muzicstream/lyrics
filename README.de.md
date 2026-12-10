[English](README.md) | **Deutsch**

# MuzicStream-Quelle „Lyrics“

Eine Songtext-Quelle für [MuzicStream](https://github.com/eierman324/MuzicStream). Sie beantwortet `GET /lyrics` mit synchronisierten (wort- oder zeilengenauen) oder einfachen Songtexten aus den Songtext-Anbietern von [Riff](https://github.com/rootscripts/riff): LRCLIB, Musixmatch, Genius, LyricsPlus, Apple Music (AMLL), QQ Music, Kugou und NetEase. Die Antworten aller Anbieter werden gereiht: wortgenau vor zeilengenau vor reinem Text, dann nach Passgenauigkeit von Titel, Künstler und Dauer. Der ganze Code steht in [`lyrics.rs`](lyrics.rs).

Sie **spielt keine Musik** (`"play": false` im Manifest). Füge sie in MuzicStream unter „Quellen“ neben deinen anderen Quellen hinzu; der Player zeigt dann ihre Songtexte zu den Songs, die diese Quellen spielen.

## Nur zum privaten Selbsthosten

Das Projekt ist dafür gedacht, eine eigene private Kopie für dich selbst zu betreiben. Es gibt **keine öffentliche Instanz**, und bitte betreibe auch keine.

Die Songtexte kommen von inoffiziellen Schnittstellen Dritter, die sich jederzeit ändern oder sperren können. Wer eine Kopie betreibt, ist selbst dafür verantwortlich, die Nutzungsbedingungen der Anbieter und die Urheberrechte an den Songtexten zu beachten. Bittet ein Rechteinhaber darum, Songtexte zu entfernen, trage den Song in `LYRICS_BLOCK` ein (siehe unten); die Quelle antwortet für ihn dann mit 404.

## Starten

### Lokal

Braucht [Rust](https://rustup.rs).

```bash
cargo run --release   # lauscht auf Port 8788
```

Oder die ausführbare Datei für dein System aus den Releases laden und starten. MuzicStream braucht HTTPS, also vor eine lokale Kopie einen Reverse Proxy oder Tunnel setzen und dann ihre Adresse in MuzicStream unter „Quellen“ eintragen.

Tests (offline): `cargo test`.

### Als Cloudflare Worker (im eigenen Konto)

Braucht Node.js; Rust installiert das Deploy-Skript, falls es fehlt.

```bash
npm install
npm run deploy        # wrangler fragt nach der Cloudflare-Anmeldung
```

Dann die Adresse des Workers (`https://muzic-lyrics.<deine-subdomain>.workers.dev/`) in MuzicStream eintragen. Einstellungen im Cloudflare-Dashboard unter Settings > Variables and Secrets setzen.

## Einstellungen

Als Umgebungsvariablen (bei Cloudflare: Variablen und Secrets), alle optional:

| Variable | Bedeutung |
|---|---|
| `SOURCE_NAME` | Anzeigename (Standard: „Lyrics“) |
| `SOURCE_SHORT` | Kurzname für das Badge, max. 6 Zeichen (Standard: „LYR“) |
| `SOURCE_CONTACT` | Link zum Impressum/Kontakt des Betreibers |
| `SOURCE_PASSWORD` | Passwort für die Quelle (leer = offen für jeden, der die Adresse kennt) |
| `LYRICS_BLOCK` | Songs, die nie Songtexte bekommen (Entfernungen): Einträge `Künstler - Titel`, getrennt durch `;` oder Zeilenumbrüche. Groß-/Kleinschreibung, Akzente, Leerzeichen und Satzzeichen zählen nicht. Bei Cloudflare als Secret setzen, damit ein neues Deploy es nicht zurücksetzt. |
| `MUSIXMATCH_TOKEN` | Eigenes Musixmatch-Benutzertoken. Ohne wird automatisch eines geholt. |
| `PORT` | Port des lokalen Servers (Standard: 8788) |

## Endpunkte

Nach dem [MuzicStream-Quellen-Standard](https://github.com/eierman324/MuzicStream) (`docs/SOURCE-API.md`):

- `GET /muzic.json`: Manifest (`features: ["lyrics"]`, `play: false`).
- `GET /lyrics?title=…&artist=…&album=…&dur=…&n=…`: `{provider, sync, candidates, n, lines | plain, rtl}`, Zeiten in Millisekunden; `n` wählt den n-besten von `candidates` verschiedenen Songtexten. 404, wenn es keine gibt (auch bei Instrumentals und gesperrten Songs). Antworten dürfen einen Tag gecacht werden; die gereihte Liste bleibt außerdem im Speicher (gefundene Texte eine Woche, „keine“ einen Tag), damit `n` die Anbieter nicht erneut fragt.

## Gemeinsamer Code

Alles nach der Zeile `// ==== SHARED ====` in `lyrics.rs` ist eine Kopie des Codes, den alle Quellen in [MuzicStream](https://github.com/eierman324/MuzicStream) (`sources/commons`) teilen. Nicht hier ändern, sondern von dort aktualisieren.

## Lizenz

MIT, siehe [`LICENSE`](LICENSE). Die Songtext-Anbieter sind aus Riff portiert (MIT, siehe [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md)).
