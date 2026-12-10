// Lyrics of a song from all of Riff's providers (riff.ts), ranked: word sync before line sync before
// plain text; within a tier Riff's score (title, artist, duration, length), then Riff's provider order.

import { type Cand, cleanLyricsSearchMetadata, fingerprint, isInstrumental, isLooseMatch, isRtlText, PROVIDER_ORDER, PROVIDERS, type Query, rankScore } from "./riff";

const TIER = { word: 2, line: 1, none: 0 };

/**
 * Ranked candidates, different lyrics texts only; [] for instrumentals.
 * About 20 subrequests in all (Cloudflare allows 50): providers run in parallel, each fetch gives up after 6 s.
 */
export async function lyricsCandidates(q: Query): Promise<Cand[]> {
  if (!q.title || isInstrumental(q.title, q.artist)) return [];
  const { cleanTitle, cleanArtist } = cleanLyricsSearchMetadata(q.title, q.artist);
  const all = (await Promise.all(PROVIDERS.map((p) => p(q, cleanTitle, cleanArtist).catch(() => [])))).flat();
  if (all.some((c) => c.instrumental)) return [];
  return rank(all, q.dur, cleanTitle, cleanArtist);
}

export function rank(all: Cand[], dur: number, cleanTitle: string, cleanArtist: string): Cand[] {
  const order = (p: string) => (PROVIDER_ORDER.indexOf(p) + 1 || 99);
  const scored = all
    .filter((c) => isLooseMatch(cleanTitle, cleanArtist, c.title, c.artist))
    .map((c) => ({ c, score: rankScore(c, dur, cleanTitle, cleanArtist) }))
    .sort((a, b) => TIER[b.c.sync] - TIER[a.c.sync] || b.score - a.score || order(a.c.provider) - order(b.c.provider));
  const seen = new Set<string>();
  return scored.map((s) => s.c).filter((c) => {
    const fp = fingerprint(c);
    return fp && !seen.has(fp) && seen.add(fp);
  });
}

const ms = (s: number) => Math.round(s * 1000);
const CJK = /[぀-ヿ㐀-鿿가-힯]$/;

/** API answer (SOURCE-API.md, `lyrics`): times in ms; word texts carry their trailing space, so they add up to the line. */
export function lyricsAnswer(c: Cand, n: number, count: number) {
  const base = { provider: c.provider, sync: c.sync, candidates: count, n };
  if (c.sync === "none") return { ...base, plain: c.plain, rtl: isRtlText(c.plain ?? "") };
  const lines = c.lines.map((l) => {
    if (c.sync !== "word" || !l.words) return { t: ms(l.start), end: ms(l.end), text: l.text };
    const words = l.words.map((w, i, ws) => ({ t: ms(w.start), end: ms(w.end), text: w.text + (i < ws.length - 1 && !CJK.test(w.text) ? " " : "") }));
    return { t: ms(l.start), end: ms(l.end), text: words.map((w) => w.text).join(""), words };
  });
  return { ...base, lines, rtl: isRtlText(lines.map((l) => l.text).join(" ")) };
}

/** Whether `LYRICS_BLOCK` lists the song (`artist - title`; case, accents, spacing and punctuation ignored). */
export function lyricsBlocked(list: string | undefined, q: { title: string; artist: string }): boolean {
  if (!list) return false;
  const song = norm(`${q.artist} - ${q.title}`);
  return list.split(/[;\n]/).some((e) => e.trim() !== "" && norm(e) === song);
}

/** Text for comparing names: lower case, no accents, letters and digits only. */
export const norm = (s: string) =>
  s.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

// shortcut: memory of one process (one isolate on Cloudflare), lost on restart; enough for one person's player.
const MAX = 5000;
const store = new Map<string, { until: number; value: Promise<unknown> }>();

/**
 * `fn()` once per `key` for `ttl(result)` seconds (60 s while pending). Concurrent callers share one request;
 * failures are not kept.
 */
export function cached<T>(key: string, ttl: (v: T) => number, fn: () => Promise<T>): Promise<T> {
  const now = Date.now();
  const hit = store.get(key);
  if (hit && hit.until > now) return hit.value as Promise<T>;
  if (store.size >= MAX) store.delete(store.keys().next().value!);
  const value = fn();
  const entry = { until: now + 60_000, value };
  store.set(key, entry);
  value.then(
    (v) => (entry.until = Date.now() + ttl(v) * 1000),
    () => store.get(key) === entry && store.delete(key),
  );
  return value;
}
