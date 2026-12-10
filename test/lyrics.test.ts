// bun test – lyrics parsers, matching and ranking (riff.ts, lyrics.ts) and the handler (index.ts) with small hand-made answers, no network.
import { expect, test } from "bun:test";
import { deflateSync } from "node:zlib";
import worker from "../src/index";
import { lyricsAnswer, lyricsBlocked, rank } from "../src/lyrics";
import {
  type Cand, cleanLyricsSearchMetadata, decodeKrc, extractGeniusLyrics, isLooseMatch, isStrictMatch, parseKrc, parseLrc,
  parseLyricsfile, parseQrc, parseRichsync, parseTtml, parseYrc,
} from "../src/riff";

const texts = (lines: { text: string }[]) => lines.map((l) => l.text);

test("LRC: line ends, several stamps, enhanced word tags", () => {
  const lines = parseLrc("[ar:X]\n[00:01.00][00:09.00]Hello\n[00:05.50]\n[00:03.00]<00:03.00>Good <00:03.40>bye", 12);
  expect(lines.map((l) => [l.start, l.end, l.text])).toEqual([[1, 3, "Hello"], [3, 5.5, "Good bye"], [9, 12, "Hello"]]);
  expect(lines[1].words).toEqual([{ text: "Good", start: 3, end: 3.4 }, { text: "bye", start: 3.4, end: 5.5 }]);
});

test("word formats: lrclib lyricsfile, QRC, KRC, YRC, richsync, TTML", async () => {
  const three = (s: string) => [s, s, s].join("\n");
  const yaml = `version: "1.0"\nlines:\n${three(`- text: "I been "\n  start_ms: 1000\n  end_ms: 2000\n  words:\n  - text: "I "\n    start_ms: 1000\n    end_ms: 1200\n  - text: e\n    start_ms: 1200\n    end_ms: 1500\n  - text: "nough "\n    start_ms: 1500\n    end_ms: 2000`)}`;
  expect(parseLyricsfile(yaml)[0]).toEqual({ start: 1, end: 2, text: "I enough", words: [{ text: "I", start: 1, end: 1.2 }, { text: "enough", start: 1.2, end: 2 }] });
  expect(texts(parseQrc(three("[1000,800]Hel(1000,200)lo (1200,100)world(1300,500)")))).toEqual(["Hello world", "Hello world", "Hello world"]);
  const krc = three("[1000,800]<0,200,0>Hel<200,100,0>lo <300,500,0>world");
  expect(parseKrc(krc)[0].words).toEqual([{ text: "Hello", start: 1, end: 1.3 }, { text: "world", start: 1.3, end: 1.8 }]);
  const packed = deflateSync(Buffer.from(krc));
  const key = [64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105];
  expect(await decodeKrc(Buffer.concat([Buffer.from("krc1"), packed.map((b, i) => b ^ key[i % 16])]).toString("base64"))).toBe(krc);
  expect(texts(parseYrc(`[0,500](0,500,0)作词：某人\n${three("[1000,800](1000,300,0)Hi (1300,500,0)there")}`))).toEqual(["Hi there", "Hi there", "Hi there"]);
  const rich = JSON.stringify([1, 2, 3].map((ts) => ({ ts, te: ts + 1, l: [{ c: "Hi", o: 0 }, { c: " ", o: 0.3 }, { c: "you", o: 0.4 }] })));
  expect(parseRichsync(rich)[1].words).toEqual([{ text: "Hi", start: 2, end: 2.3 }, { text: "you", start: 2.4, end: 3 }]);
  const p = `<p begin="1.0"><span begin="1.0" end="1.2">Hel</span><span begin="1.2" end="1.5">lo</span> <span begin="00:01.6" end="2s">you</span><span ttm:role="x-bg"><span begin="2" end="3">(ooh)</span></span></p>`;
  expect(parseTtml(`<tt><body>${p}${p}${p}</body></tt>`)[0]).toEqual({ start: 1, end: 2, text: "Hello you", words: [{ text: "Hello", start: 1, end: 1.5 }, { text: "you", start: 1.6, end: 2 }] });
});

test("Genius page", () => {
  const html = `<div data-lyrics-container="true"><div data-exclude-from-selection="true">12 Contributors</div>[Verse 1]<br/>Line &amp; one<br><i>Line two</i></div><div>x</div><div data-lyrics-container="true">[Chorus]<br>Line three</div>`;
  expect(extractGeniusLyrics(html)).toBe("Line & one\nLine two\nLine three");
});

test("matching and cleanup as in Riff", () => {
  expect(isStrictMatch("Blinding Lights", "The Weeknd", "blinding lights", "THE WEEKND")).toBe(true);
  expect(isStrictMatch("Blinding Lights", "The Weeknd", "NOKIA", "Drake")).toBe(false);
  expect(isLooseMatch("Blinding Lights", "The Weeknd", "Blinding Lights (Remix)", "The Weeknd & ROSALÍA")).toBe(true);
  expect(isLooseMatch("Song (Instrumental)", "A", "Song (Instrumental)", "A")).toBe(false);
  expect(cleanLyricsSearchMetadata("Bohemian Rhapsody - Remastered 2011", "Queen")).toEqual({ cleanTitle: "Bohemian Rhapsody", cleanArtist: "Queen" });
  expect(cleanLyricsSearchMetadata("Song (feat. B) [Official Video]", "A").cleanTitle).toBe("Song");
});

const cand = (provider: string, sync: Cand["sync"], text: string, extra: Partial<Cand> = {}): Cand => ({
  provider, title: "Song", artist: "A", dur: 200, sync,
  lines: sync === "none" ? [] : [0, 1, 2].map((i) => ({ start: i, end: i + 1, text: `${text} ${i}`, ...(sync === "word" ? { words: [{ text, start: i, end: i + 0.5 }, { text: String(i), start: i + 0.5, end: i + 1 }] } : {}) })),
  ...(sync === "none" ? { plain: `${text} 0\n${text} 1\n${text} 2` } : {}),
  ...extra,
});

test("ranking: word before line before plain, then score, then provider; same text once; mismatches out", () => {
  const all = [
    cand("genius", "none", "a"),
    cand("lrclib", "line", "b"),
    cand("netease", "word", "c", { dur: 260 }),
    cand("kugou", "word", "d"),
    cand("lrclib", "word", "e"),
    cand("qqmusic", "line", "b"),
    cand("lrclib", "line", "f", { title: "Other", artist: "B" }),
  ];
  expect(rank(all, 200, "Song", "A").map((c) => `${c.provider}:${c.sync}`)).toEqual(["lrclib:word", "kugou:word", "netease:word", "lrclib:line", "genius:none"]);
});

test("answer: times in ms, words add up to the line, plain only without sync", () => {
  const a = lyricsAnswer(cand("kugou", "word", "Hi"), 0, 2) as any;
  expect(a).toMatchObject({ provider: "kugou", sync: "word", candidates: 2, n: 0, rtl: false });
  expect(a.lines[1]).toEqual({ t: 1000, end: 2000, text: "Hi 1", words: [{ t: 1000, end: 1500, text: "Hi " }, { t: 1500, end: 2000, text: "1" }] });
  expect(lyricsAnswer(cand("genius", "none", "مرحبا"), 1, 2)).toEqual({ provider: "genius", sync: "none", candidates: 2, n: 1, plain: "مرحبا 0\nمرحبا 1\nمرحبا 2", rtl: true });
});

const get = (path: string, env = {}, headers: Record<string, string> = {}) => worker.fetch(new Request(`http://x${path}`, { headers }), env);

test("manifest: lyrics only, plays nothing, password flag, CORS", async () => {
  const res = await get("/muzic.json", { SOURCE_CONTACT: "https://example.org/contact", SOURCE_PASSWORD: "pw" });
  expect(res.status).toBe(200);
  expect(res.headers.get("Access-Control-Allow-Origin")).toBe("*");
  expect(await res.json()).toEqual({
    muzic: 1, name: "Lyrics", short: "LYR", description: expect.any(String), auth: "password",
    features: ["lyrics"], play: false, formats: [], contact: "https://example.org/contact",
  });
  expect(((await (await get("/muzic.json")).json()) as any).auth).toBe("none");
  const pre = await worker.fetch(new Request("http://x/lyrics", { method: "OPTIONS" }), {});
  expect(pre.status).toBe(204);
  expect(pre.headers.get("Access-Control-Allow-Headers")).toBe("Authorization, Content-Type");
});

test("lyrics route: instrumentals are not found, title is required, password as Bearer", async () => {
  expect((await get("/lyrics?title=Song%20(Instrumental)&artist=A")).status).toBe(404);
  expect((await get("/lyrics")).status).toBe(400);
  expect((await get("/lyrics?title=x", { SOURCE_PASSWORD: "pw" })).status).toBe(401);
  expect((await get("/lyrics?title=x", { SOURCE_PASSWORD: "pw" }, { Authorization: "Bearer nope" })).status).toBe(401);
  expect((await get("/lyrics", { SOURCE_PASSWORD: "pw" }, { Authorization: "Bearer pw" })).status).toBe(400);
});

test("lyrics route: providers are asked once, n pages, cache header (mocked fetch)", async () => {
  const real = globalThis.fetch;
  let calls = 0;
  const synced = "[00:01.00]Hello there\n[00:03.00]General Kenobi\n[00:05.00]You are a bold one";
  globalThis.fetch = (async (input: RequestInfo | URL) => {
    calls++;
    const url = String(input);
    const item = { id: 1, trackName: "Mock Song", artistName: "Mock Band", duration: 200, syncedLyrics: synced, plainLyrics: "x" };
    const body = url.includes("lrclib.net/api/get") ? item : url.includes("lrclib.net") ? [item] : null;
    return body ? Response.json(body) : new Response("", { status: 404 });
  }) as typeof fetch;
  try {
    const res = await get("/lyrics?title=Mock%20Song&artist=Mock%20Band&dur=200");
    expect(res.status).toBe(200);
    expect(res.headers.get("Cache-Control")).toBe("public, max-age=86400");
    const a = (await res.json()) as any;
    expect(a).toMatchObject({ provider: "lrclib", sync: "line", n: 0 });
    expect(a.lines[0]).toEqual({ t: 1000, end: 3000, text: "Hello there" });
    const before = calls;
    expect((await get(`/lyrics?title=Mock%20Song&artist=Mock%20Band&dur=200&n=${a.candidates}`)).status).toBe(404);
    expect(calls).toBe(before);
  } finally {
    globalThis.fetch = real;
  }
});

test("reported lyrics are blocked", async () => {
  const list = "Daft Punk - One More Time;\n  queen -  bohemian   rhapsody ";
  expect(lyricsBlocked(list, { title: "One More Time", artist: "Daft Punk" })).toBe(true);
  expect(lyricsBlocked(list, { title: "Bohemian Rhapsody", artist: "Queen" })).toBe(true);
  expect(lyricsBlocked(list, { title: "Aerodynamic", artist: "Daft Punk" })).toBe(false);
  expect(lyricsBlocked(undefined, { title: "x", artist: "y" })).toBe(false);
  const env = { LYRICS_BLOCK: "Daft Punk - One More Time" };
  const res = await get("/lyrics?title=One%20More%20Time&artist=Daft%20Punk", env);
  expect(res.status).toBe(404);
  expect(await res.json()).toEqual({ error: "not found" });
});
