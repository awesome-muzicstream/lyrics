# MuzicStream Lyrics source

English | [Deutsch](README.de.md)

A lyrics source for [MuzicStream](https://github.com/eierman324/MuzicStream). It answers `GET /lyrics` with synced (word or line) or plain lyrics, taken from the lyrics providers of [Riff](https://github.com/rootscripts/riff): LRCLIB, Musixmatch, Genius, LyricsPlus, Apple Music (AMLL), QQ Music, Kugou and NetEase. The answers of all providers are ranked: word sync before line sync before plain text, then by how well title, artist and duration fit.

It **plays no music** (`"play": false` in its manifest). Add it in MuzicStream under "Sources" next to your other sources; the player then shows its lyrics for the songs those sources play.

## Private self-hosting only

This project is meant for running your own private copy for yourself. There is **no public instance**, and please do not run one.

The lyrics come from unofficial endpoints of third parties. Whoever runs a copy is responsible for respecting the providers' terms of use and the copyrights in the lyrics. If a rights holder asks you to take lyrics down, add the song to `LYRICS_BLOCK` (see below); it then answers 404 for that song.

## Run it

### As a Cloudflare Worker (in your own account)

```sh
npm install
npx wrangler login
npm run deploy
```

Set settings as secrets, e.g. `npx wrangler secret put SOURCE_PASSWORD`, or in the Cloudflare dashboard. Then add the Worker's address (`https://muzic-lyrics.<your-subdomain>.workers.dev/`) in MuzicStream.

### Locally with Bun

```sh
npm install
npm start          # http://localhost:8788, PORT changes the port
```

Settings come from environment variables. MuzicStream needs HTTPS, so put a reverse proxy or a tunnel in front of a local copy.

### Development

```sh
npm test           # offline tests (bun test)
npm run check      # tsc --noEmit
npm run dev        # restarts on changes
```

## Settings

All optional.

| Name | Meaning |
|---|---|
| `SOURCE_PASSWORD` | Password for the source. MuzicStream sends it as `Authorization: Bearer <password>` on every request except `/muzic.json`. Without it, the source is open to anyone who knows its address. |
| `SOURCE_CONTACT` | Link to your imprint or contact page, shown in MuzicStream. |
| `LYRICS_BLOCK` | Songs that never get lyrics (takedowns): `artist - title` entries separated by `;` or new lines. Case, accents, spacing and punctuation are ignored. |
| `MUSIXMATCH_TOKEN` | Your own Musixmatch user token. Without it, a token is fetched automatically. |
| `PORT` | Port of the local server (default 8788). |

## Endpoints

Per the [MuzicStream source standard](https://github.com/eierman324/MuzicStream):

- `GET /muzic.json`: manifest (`features: ["lyrics"]`, `play: false`).
- `GET /lyrics?title=…&artist=…&album=…&dur=…&n=…`: `{provider, sync, candidates, n, lines | plain, rtl}`, times in milliseconds; `n` picks the n-th best of `candidates` different lyrics. 404 when there are none (also for instrumentals and blocked songs). Successful answers are cached for a day (`Cache-Control: max-age=86400`); the ranked list is also kept in memory, so `n` does not ask the providers again.

## License

The provider code in `src/riff.ts` is taken from Riff, MIT License, Copyright (c) 2026 rootscripts: see [src/LICENSE-riff](src/LICENSE-riff).
