// MuzicStream lyrics source (https://github.com/eierman324/MuzicStream, docs/SOURCE-API.md): plays nothing,
// only answers `/lyrics` from Riff's providers. Runs as a Cloudflare Worker and with Bun (src/server.ts).

import type { Cand, Query } from "./riff";
import { cached, lyricsAnswer, lyricsBlocked, lyricsCandidates } from "./lyrics";

export interface Env {
  SOURCE_CONTACT?: string;
  SOURCE_PASSWORD?: string;
  LYRICS_BLOCK?: string;
  MUSIXMATCH_TOKEN?: string;
}

const DAY = 86400;
const CORS = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Headers": "Authorization, Content-Type",
  "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
};

const json = (value: unknown, status = 200, maxAge = 0) =>
  new Response(JSON.stringify(value), {
    status,
    headers: { ...CORS, "Content-Type": "application/json; charset=utf-8", "Cache-Control": maxAge ? `public, max-age=${maxAge}` : "no-store" },
  });
const error = (status: number, message: string) => json({ error: message }, status);

/** Password check without an early exit on the first wrong character. */
function sameText(a: string, b: string): boolean {
  const x = new TextEncoder().encode(a), y = new TextEncoder().encode(b);
  let diff = x.length ^ y.length;
  for (let i = 0; i < Math.max(x.length, y.length); i++) diff |= (x[i] ?? 0) ^ (y[i] ?? 0);
  return diff === 0;
}

export function manifest(env: Env) {
  return {
    muzic: 1,
    name: "Lyrics",
    short: "LYR",
    description: "Lyrics from LRCLIB, Musixmatch, Genius, LyricsPlus and more (Riff's providers). Plays no music.",
    auth: env.SOURCE_PASSWORD ? "password" : "none",
    features: ["lyrics"],
    play: false,
    formats: [],
    ...(env.SOURCE_CONTACT ? { contact: env.SOURCE_CONTACT } : {}),
  };
}

async function lyrics(params: URLSearchParams, env: Env): Promise<Response> {
  const s = (k: string) => (params.get(k) ?? "").trim().slice(0, 200);
  const q: Query = { title: s("title"), artist: s("artist"), album: s("album") || undefined, dur: Math.max(Number(params.get("dur")) || 0, 0) };
  if (!q.title) return error(400, "title is missing");
  if (lyricsBlocked(env.LYRICS_BLOCK, q)) return error(404, "not found");
  const key = `${q.title}|${q.artist}|${q.album ?? ""}|${Math.round(q.dur)}`.toLowerCase();
  // The ranked list is kept, so `n` pages through it without asking the providers again
  const list = await cached(key, (v: Cand[]) => (v.length ? 7 * DAY : DAY), () => lyricsCandidates({ ...q, mxmToken: env.MUSIXMATCH_TOKEN }));
  const n = Math.max(Math.floor(Number(params.get("n")) || 0), 0);
  if (n >= list.length) return error(404, "not found");
  return json(lyricsAnswer(list[n], n, list.length), 200, DAY);
}

export default {
  async fetch(req: Request, env: Env = {}): Promise<Response> {
    if (req.method === "OPTIONS") return new Response(null, { status: 204, headers: CORS });
    if (req.method !== "GET" && req.method !== "HEAD") return error(405, "method not allowed");
    const url = new URL(req.url);
    const path = url.pathname.replace(/\/+$/, "");
    if (path === "/muzic.json") return json(manifest(env), 200, 300);
    if (env.SOURCE_PASSWORD && !sameText(req.headers.get("Authorization") ?? "", `Bearer ${env.SOURCE_PASSWORD}`)) {
      return error(401, "password missing or wrong");
    }
    if (path === "/lyrics") {
      try {
        return await lyrics(url.searchParams, env);
      } catch (e) {
        console.error("lyrics:", e);
        return error(502, "lyrics providers failed");
      }
    }
    return error(404, "not found");
  },
};
