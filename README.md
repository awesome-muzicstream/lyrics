**English** | [Deutsch](README.de.md)

# MuzicStream source “Lyrics”

A lyrics source for [MuzicStream](https://github.com/eierman324/MuzicStream). It answers `GET /lyrics` with synced (word or line) or plain lyrics from the lyrics providers of [Riff](https://github.com/rootscripts/riff): LRCLIB, Musixmatch, Genius, LyricsPlus, Apple Music (AMLL), QQ Music, Kugou and NetEase. The answers of all providers are ranked: word sync before line sync before plain text, then by how well title, artist and length fit. All the code is in [`lyrics.rs`](lyrics.rs).

It **plays no music** (`"play": false` in its manifest). Add it in MuzicStream under “Sources” next to your other sources; the player then shows its lyrics for the songs those sources play.

## Private self-hosting only

This project is meant for running your own private copy for yourself. There is **no public instance**, and please do not run one.

The lyrics come from unofficial endpoints of third parties, which can change or block at any time. Whoever runs a copy is responsible for respecting the providers' terms of use and the copyrights in the lyrics. If a rights holder asks you to take lyrics down, add the song to `LYRICS_BLOCK` (see below); the source then answers 404 for that song.

## Run it

### Locally

Needs [Rust](https://rustup.rs).

```bash
cargo run --release   # listens on port 8788
```

Or download the executable for your system from the releases and start it. MuzicStream needs HTTPS, so put a reverse proxy or a tunnel in front of a local copy, then add its address in MuzicStream under “Sources”.

Tests (offline): `cargo test`.

### As a Cloudflare Worker (in your own account)

Needs Node.js; Rust is installed by the deploy script if it is missing.

```bash
npm install
npm run deploy        # wrangler asks you to log in to Cloudflare
```

Then add the Worker's address (`https://muzic-lyrics.<your-subdomain>.workers.dev/`) in MuzicStream. Set the settings in the Cloudflare dashboard under Settings > Variables and Secrets.

## Settings

As environment variables (on Cloudflare: variables and secrets), all optional:

| Variable | Meaning |
|---|---|
| `SOURCE_NAME` | Display name (default: “Lyrics”) |
| `SOURCE_SHORT` | Short name for the badge, max. 6 characters (default: “LYR”) |
| `SOURCE_CONTACT` | Link to the operator's legal notice/contact |
| `SOURCE_PASSWORD` | Password for the source (empty = open to anyone who knows the address) |
| `LYRICS_BLOCK` | Songs that never get lyrics (takedowns): `artist - title` entries separated by `;` or new lines. Case, accents, spacing and punctuation are ignored. On Cloudflare set it as a secret, so a new deploy does not reset it. |
| `MUSIXMATCH_TOKEN` | Your own Musixmatch user token. Without it, a token is fetched automatically. |
| `PORT` | Port of the local server (default: 8788) |

## Endpoints

Per the [MuzicStream source standard](https://github.com/eierman324/MuzicStream) (`docs/SOURCE-API.md`):

- `GET /muzic.json`: manifest (`features: ["lyrics"]`, `play: false`).
- `GET /lyrics?title=…&artist=…&album=…&dur=…&n=…`: `{provider, sync, candidates, n, lines | plain, rtl}`, times in milliseconds; `n` picks the n-th best of `candidates` different lyrics. 404 when there are none (also for instrumentals and blocked songs). Answers may be cached for a day; the ranked list is also kept in memory (found lyrics a week, “none” a day), so `n` does not ask the providers again.

## Shared code

Everything after the line `// ==== SHARED ====` in `lyrics.rs` is a copy of the code shared by all sources in [MuzicStream](https://github.com/eierman324/MuzicStream) (`sources/commons`). Don't edit it here; update it from there.

## License

MIT, see [`LICENSE`](LICENSE). The lyrics providers are ported from Riff (MIT, see [`THIRD_PARTY_LICENSES.md`](THIRD_PARTY_LICENSES.md)).
