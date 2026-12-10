// Lyrics providers, parsers, matching and ranking, taken from Riff
// (https://github.com/rootscripts/riff, src/server/server.js: fetchLyricsDirect, handleLyricsCandidates,
// fetchGeniusCandidates, extractGeniusLyrics, fetchMusixmatchLyrics, fetchMusixmatchRichsyncWords,
// fetchLyricsPlusWords, fetchAmllTtmlWords, fetchQQMusicWords, fetchKugouWords, fetchKugouLyrics,
// fetchNeteaseLyrics, fetchNetEaseWords and their parsers; src/renderer/modules/lyrics.js:
// cleanLyricsSearchMetadata, rankCandidate, parseEnhancedLrcWords; src/renderer/lyrics-rtl.js: isRtlText).
//
// MIT License, Copyright (c) 2026 rootscripts. Full text: LICENSE-riff in this folder.
//
// Changes: TypeScript, plain fetch with one timeout, no logger, disk cache or curl; each provider returns
// candidates in one shape (lines in seconds) instead of LRC text; Netease and Kugou fetch word and line
// lyrics in one go; the line-level LRC of QQ Music is used when it has no word timing; Musixmatch is
// skipped while it hands out its all-zero decoy token, and takes an optional user token.
// Not in Riff: lrclib's `lyricsfile` (word timing, YAML) is read and lrclib ranks before the Chinese providers;
// credit lines are dropped (dropCredits); the " - " artist swap of cleanLyricsSearchMetadata is left out
// (the player sends the first artist on its own). Spotify's own lyrics need a logged-in sp_dc cookie: like Riff,
// they only come through LyricsPlus.
//
// These are unofficial endpoints of Musixmatch, Netease, QQ Music, Kugou, Genius, Apple and LyricsPlus;
// any of them can change or block at any time.

export interface Word { text: string; start: number; end: number }
export interface Line { start: number; end: number; text: string; words?: Word[] }
export type Sync = "word" | "line" | "none";
export interface Cand {
  provider: string;
  title: string;
  artist: string;
  /** seconds, 0 = unknown */
  dur: number;
  sync: Sync;
  lines: Line[];
  plain?: string;
  instrumental?: boolean;
}
export interface Query { title: string; artist: string; album?: string; dur: number; mxmToken?: string }

const TIMEOUT = 6000;
const UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

async function get(url: string, headers: Record<string, string> = {}): Promise<Response | null> {
  try {
    const res = await fetch(url, { headers: { "User-Agent": UA, ...headers }, signal: AbortSignal.timeout(TIMEOUT) });
    return res.ok ? res : null;
  } catch {
    return null;
  }
}
const json = async (url: string, headers?: Record<string, string>): Promise<any> => (await get(url, headers))?.json().catch(() => null) ?? null;

// ---- metadata cleanup and matching ----

export function sanitizeForLyrics(title: string, artist: string) {
  const cleanTitle = (title || "")
    .replace(/\[.*?\]|\(.*?\)/g, "")
    .replace(/official\s*(music)?\s*video|official\s*audio|lyrics|hd|4k|remastered|visualizer|clip\s*officiel|video\s*clip/gi, "")
    .replace(/ft\.?|feat\.?/gi, "")
    .replace(/[^\w\sЀ-ӿ]/gi, " ")
    .replace(/\s+/g, " ")
    .trim();
  const cleanArtist = (artist || "")
    .replace(/\[.*?\]|\(.*?\)/g, "")
    .replace(/- topic|vevo|records|official/gi, "")
    .replace(/[^\w\sЀ-ӿ]/gi, " ")
    .replace(/\s+/g, " ")
    .trim();
  return { cleanTitle, cleanArtist };
}

export const isInstrumental = (title: string, artist: string) =>
  /\b(?:instrumental|breakcore|type\s+beat|backing\s+track|minus\s+one|minusovka|минусовка|karaoke\s+version|karaoke\s+mix)\b/i.test(`${title || ""} ${artist || ""}`);

export function normalizeLyricMeta(str: string) {
  return String(str || "")
    .toLowerCase()
    .replace(/\s*-\s*topic$/i, "")
    .replace(/\s*[\(\[][^)\]]*(?:official\s*(?:music\s*)?(?:audio|video)|lyric\s*video|lyrics?|visualizer|hd|hq|4k)[^)\]]*[\)\]]/gi, "")
    .replace(/[^\p{L}\p{N}]+/gu, " ")
    .replace(/\s+/g, " ")
    .trim();
}

/** Same title and artist after normalising (isStrictLyricMatch). */
export function isStrictMatch(reqTitle: string, reqArtist: string, candTitle?: string, candArtist?: string) {
  if (isInstrumental(reqTitle, reqArtist) || isInstrumental(candTitle ?? "", candArtist ?? "")) return false;
  const t1 = normalizeLyricMeta(reqTitle), t2 = normalizeLyricMeta(candTitle ?? "");
  if (!t1 || !t2 || t1 !== t2) return false;
  const a1 = normalizeLyricMeta(reqArtist), a2 = normalizeLyricMeta(candArtist ?? "");
  return !!a1 && !!a2 && a1 === a2;
}

/** One title contains the other and so do the artists (isGeniusLyricMatch). */
export function isLooseMatch(reqTitle: string, reqArtist: string, candTitle?: string, candArtist?: string) {
  if (isInstrumental(reqTitle, reqArtist) || isInstrumental(candTitle ?? "", candArtist ?? "")) return false;
  const t1 = normalizeLyricMeta(reqTitle), t2 = normalizeLyricMeta(candTitle ?? "");
  if (!t1 || !t2) return false;
  const a1 = normalizeLyricMeta(reqArtist), a2 = normalizeLyricMeta(candArtist ?? "");
  if (a1 && a2 && !(a1.includes(a2) || a2.includes(a1))) return false;
  return t2.includes(t1) || t1.includes(t2);
}

/** Removes "(feat. …)", "(Official Video)", "slowed + reverb" and the like (cleanLyricsSearchMetadata). */
export function cleanLyricsSearchMetadata(rawTitle: string, rawArtist: string) {
  let title = String(rawTitle || "").trim().replace(/\s*-\s*topic$/i, "").replace(/vevo$/i, "").trim();
  let artist = String(rawArtist || "").trim().replace(/\s*-\s*topic$/i, "").replace(/vevo$/i, "").trim();
  const noise =
    /\s*[\(\[]\s*(?:prod\.?[^()\[\]]*|feat\.?[^()\[\]]*|ft\.?[^()\[\]]*|slowed(?:\s*[\+&]\s*reverb)?|reverb|sped\s*up|speed\s*up|nightcore|official\s*(?:music\s*)?(?:video|audio|lyric\s*video|visualizer)|lyrics?|lyric\s*video|audio|video|hd|hq|4k|remastered|explicit|clean|visualizer|mv|clip\s*officiel|reupload|full(?:\s*(?:song|track|version))?|bass\s*boosted|edit)\s*[\)\]]/gi;
  title = title.replace(noise, "").replace(/\b(?:VEVO|- Topic)\b/gi, "").trim();
  artist = artist.replace(noise, "").replace(/\b(?:VEVO|- Topic)\b/gi, "").trim();
  // Spotify's version suffixes ("Song - Remastered 2011", "Song - Live at …"), instead of Riff's " - " artist swap
  title = title.replace(/\s+-\s+[^-]*\b(?:remaster(?:ed)?|version|edit|live|mix|mono|stereo|from|feat\.?|acoustic|demo|single)\b.*$/i, "");
  title = title.replace(/\s*\b(?:feat\.?|ft\.?)\s+[^()\[\]\-–—]+/gi, "").replace(/\s*[\(\[]\s*[\)\]]/g, "");
  title = title.replace(/^[\s\-–—:._,]+|[\s\-–—:._,]+$/g, "").replace(/\s+/g, " ").trim();
  artist = artist.replace(/^[\s\-–—:._,]+|[\s\-–—:._,]+$/g, "").replace(/\s+/g, " ").trim();
  return { cleanTitle: title || rawTitle, cleanArtist: artist || rawArtist };
}

const normalizeLine = (line: string) =>
  String(line || "").toLowerCase().replace(/\[\d+:\d+(?:\.\d+)?\]/g, "").replace(/<[^>]+>/g, "").replace(/[^\p{L}\p{N}]+/gu, " ").replace(/\s+/g, " ").trim();

/** Normalised text lines, to spot the same lyrics from two providers (getLyricsLinesNormalized). */
export const fingerprint = (c: Cand) => (c.plain ? c.plain.split("\n") : c.lines.map((l) => l.text)).map(normalizeLine).filter(Boolean).join("\n");

/** Riff's rankCandidate without its sync bonus: the sync tier is ranked before this score. */
export function rankScore(c: Cand, targetDur: number, cleanTitle: string, cleanArtist: string) {
  let score = 0;
  if (targetDur > 0 && c.dur > 0) {
    const diff = Math.abs(c.dur - targetDur);
    if (diff <= 2) score += 300;
    else if (diff <= 5) score += 200;
    else if (diff <= 15) score += 100;
    else if (diff > 45) score -= 200;
  }
  const t1 = normalizeLyricMeta(c.title), t2 = normalizeLyricMeta(cleanTitle);
  if (t1 && t2) {
    if (t1 === t2) score += 250;
    else if (t1.startsWith(t2) || t2.startsWith(t1)) score += 180;
    else if (t1.includes(t2) || t2.includes(t1)) score += 120;
  }
  const a1 = normalizeLyricMeta(c.artist), a2 = normalizeLyricMeta(cleanArtist);
  if (a1 && a2) {
    if (a1 === a2) score += 150;
    else if (a1.includes(a2) || a2.includes(a1)) score += 80;
  }
  const n = fingerprint(c).split("\n").length;
  if (n >= 8) score += Math.min(n, 50);
  return score;
}

const RTL = /[֐-׿؀-ۿݐ-ݿࢠ-ࣿﭐ-﷿ﹰ-﻿]/;
/** Direction of the first letter (isRtlText). */
export function isRtlText(text: string) {
  for (const ch of text) if (/\p{L}/u.test(ch)) return RTL.test(ch);
  return RTL.test(text);
}

// ---- parsers (times in seconds) ----

const CJK = /[぀-ヿ㐀-鿿가-힯]/;
interface Token { text: string; start: number; end: number; hasSpaceAfter?: boolean }

/** Joins syllables into words: a word ends at a space or after a CJK character (mergeSyllableTokens). */
export function mergeSyllableTokens(tokens: Token[]): Word[] {
  const words: Word[] = [];
  let cur: Word | null = null;
  for (const tk of tokens) {
    if (!tk || typeof tk.text !== "string") continue;
    const raw = tk.text, trimmed = raw.trim();
    const start = Number(tk.start);
    const end = Math.max(start + 0.05, Number(tk.end) || start + 0.25);
    if (!trimmed) {
      if (cur) words.push(cur), (cur = null);
      continue;
    }
    const isCjk = CJK.test(trimmed);
    if (cur && (/^\s/.test(raw) || isCjk || CJK.test(cur.text))) words.push(cur), (cur = null);
    if (!cur) cur = { text: trimmed, start, end };
    else (cur.text += trimmed), (cur.end = Math.max(cur.end, end));
    if (/\s$/.test(raw) || tk.hasSpaceAfter || isCjk) words.push(cur), (cur = null);
  }
  if (cur) words.push(cur);
  return words;
}

const lineOf = (words: Word[], start: number, end: number): Line | null => {
  const text = words.map((w) => w.text).join(" ").trim();
  return words.length && text ? { start, end, text, words } : null;
};
const atLeast3 = (lines: (Line | null)[]) => {
  const out = lines.filter((l): l is Line => !!l);
  return out.length >= 3 ? out : [];
};

const ts = (m: string, s: string) => parseInt(m, 10) * 60 + parseFloat(s);

/** Word tags `<mm:ss.xx>` inside an LRC line (parseEnhancedLrcWords). */
export function parseEnhancedLrcWords(lineStr: string, lineEnd: number): Word[] | null {
  const tags = [...lineStr.matchAll(/<(\d+):(\d+(?:\.\d+)?)>/g)].map((m) => ({ time: ts(m[1], m[2]), startIdx: m.index!, endIdx: m.index! + m[0].length }));
  const words: Word[] = [];
  tags.forEach((cur, i) => {
    const nxt = tags[i + 1];
    const text = lineStr.substring(cur.endIdx, nxt ? nxt.startIdx : lineStr.length).trim();
    if (text) words.push({ text, start: cur.time, end: nxt ? nxt.time : lineEnd > cur.time ? lineEnd : cur.time + 0.5 });
  });
  return words.length ? words : null;
}

/** LRC (also several stamps per line and enhanced word tags); a line ends where the next one starts. */
export function parseLrc(lrc: string, dur = 0): Line[] {
  const raw: { start: number; body: string }[] = [];
  for (const l of lrc.split(/\r?\n/)) {
    const stamps = [...l.matchAll(/\[(\d+):(\d+(?:\.\d+)?)\]/g)];
    if (!stamps.length) continue;
    const body = l.slice(stamps.at(-1)!.index! + stamps.at(-1)![0].length);
    for (const s of stamps) raw.push({ start: ts(s[1], s[2]), body });
  }
  raw.sort((a, b) => a.start - b.start);
  const lines: Line[] = [];
  raw.forEach((r, i) => {
    const end = raw[i + 1]?.start ?? (dur > r.start ? dur : r.start + 5);
    const words = parseEnhancedLrcWords(r.body, end);
    const text = words ? words.map((w) => w.text).join(" ") : r.body.trim();
    if (text) lines.push({ start: r.start, end, text, ...(words ? { words } : {}) });
  });
  return lines;
}

const decodeXmlEntities = (s: string) =>
  String(s || "")
    .replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&apos;|&#0?39;/g, "'").replace(/&nbsp;/g, " ")
    .replace(/&#x([0-9a-f]+);/gi, (_, h) => String.fromCodePoint(parseInt(h, 16)))
    .replace(/&#(\d+);/g, (_, d) => String.fromCodePoint(parseInt(d, 10)))
    .replace(/&amp;/g, "&");

function parseTtmlTime(t: string) {
  const s = String(t || "").trim();
  if (!s) return NaN;
  if (/^\d+(?:\.\d+)?ms$/i.test(s)) return parseFloat(s) / 1000;
  if (/^\d+(?:\.\d+)?s$/i.test(s)) return parseFloat(s);
  const p = s.split(":").map(parseFloat);
  return p.length === 3 ? p[0] * 3600 + p[1] * 60 + p[2] : p.length === 2 ? p[0] * 60 + p[1] : parseFloat(s);
}

/** Drops translation, romanisation and background-vocal spans (stripTtmlRoleSpans). */
function stripTtmlRoleSpans(xml: string) {
  let out = xml;
  const re = /<span\b[^>]*\bttm:role=["']x-(?:translation|roman|bg)["'][^>]*>/i;
  for (let guard = 0, m; guard < 500 && (m = re.exec(out)); guard++) {
    let depth = 1, cur = m.index + m[0].length;
    while (depth > 0 && cur < out.length) {
      const open = out.indexOf("<span", cur), close = out.indexOf("</span>", cur);
      if (close === -1) cur = out.length;
      else if (open !== -1 && open < close) depth++, (cur = open + 5);
      else depth--, (cur = close + 7);
    }
    out = out.slice(0, m.index) + out.slice(cur);
  }
  return out;
}

/** Apple Music TTML with syllable spans (parseTtmlLyrics). */
export function parseTtml(xml: string): Line[] {
  const cleaned = stripTtmlRoleSpans(xml || "").replace(/<br\s*\/?>/gi, " ");
  const attr = (attrs: string, name: string) => new RegExp(`\\b${name}\\s*=\\s*["']([^"']+)["']`, "i").exec(attrs)?.[1] ?? "";
  const lines: (Line | null)[] = [];
  for (const pm of cleaned.matchAll(/<p\b([^>]*)>([\s\S]*?)<\/p>/gi)) {
    const pBegin = parseTtmlTime(attr(pm[1], "begin"));
    const inner = pm[2];
    const tokens: Token[] = [];
    let lastEnd = 0;
    for (const sm of inner.matchAll(/<span\b([^>]*)>([\s\S]*?)<\/span>/gi)) {
      const between = inner.slice(lastEnd, sm.index).replace(/<[^>]+>/g, "");
      lastEnd = sm.index! + sm[0].length;
      if (/x-(?:translation|roman|bg)/i.test(sm[1])) continue;
      if (tokens.length && /\s/.test(between)) tokens.at(-1)!.hasSpaceAfter = true;
      const b = parseTtmlTime(attr(sm[1], "begin")), e = parseTtmlTime(attr(sm[1], "end"));
      const text = decodeXmlEntities(sm[2].replace(/<[^>]+>/g, ""));
      if (!isNaN(b) && text) tokens.push({ text, start: b, end: !isNaN(e) && e > b ? e : b + 0.25, hasSpaceAfter: /\s$/.test(text) });
    }
    const words = mergeSyllableTokens(tokens);
    if (words.length) {
      const s = words[0].start;
      lines.push(lineOf(words, !isNaN(pBegin) ? Math.min(pBegin, s) : s, Math.max(s + 0.05, words.at(-1)!.end)));
    }
  }
  return atLeast3(lines);
}

/** QQ Music QRC: `[start,dur]word(start,dur)…`, absolute times (parseQrcWordLines). */
export function parseQrc(text: string): Line[] {
  return atLeast3(
    text.split(/\r?\n/).map((raw) => {
      const lm = /^\[(\d+),(\d+)\](.*)$/.exec(raw.trim());
      if (!lm) return null;
      const tokens = [...lm[3].matchAll(/([^\(\r\n]+?)\((\d+),(\d+)\)/g)].map((m) => ({
        text: m[1], start: +m[2] / 1000, end: +m[2] / 1000 + Math.max(0.05, +m[3] / 1000), hasSpaceAfter: /\s$/.test(m[1]),
      }));
      const s = +lm[1] / 1000;
      return lineOf(mergeSyllableTokens(tokens), s, s + Math.max(0.1, +lm[2] / 1000));
    }),
  );
}

/** Kugou KRC: `[start,dur]<offset,dur,0>word…`, word times relative to the line (parseKrcWordLines). */
export function parseKrc(text: string): Line[] {
  return atLeast3(
    text.split(/\r?\n/).map((raw) => {
      const lm = /^\[(\d+),(\d+)\](.*)$/.exec(raw.trim());
      if (!lm) return null;
      const s = +lm[1] / 1000;
      const tokens = [...lm[3].matchAll(/<(\d+),(\d+),\d+>([^<]*)/g)].map((m) => ({
        text: m[3], start: s + +m[1] / 1000, end: s + +m[1] / 1000 + Math.max(0.05, +m[2] / 1000), hasSpaceAfter: /\s$/.test(m[3]),
      }));
      return lineOf(mergeSyllableTokens(tokens), s, s + Math.max(0.1, +lm[2] / 1000));
    }),
  );
}

/** Netease YRC: `[start,dur](start,dur,0)word…` (parseYrc). */
export function parseYrc(text: string): Line[] {
  return atLeast3(
    text.split("\n").map((raw) => {
      const lm = /^\[(\d+),(\d+)\](.*)$/.exec(raw.trim());
      if (!lm) return null;
      const tokens = [...lm[3].matchAll(/\((\d+),(\d+)(?:,\d+)?\)([^\(]*)/g)].map((m) => ({ text: m[3], start: +m[1] / 1000, end: (+m[1] + +m[2]) / 1000 }));
      const line = lineOf(mergeSyllableTokens(tokens), +lm[1] / 1000, (+lm[1] + +lm[2]) / 1000);
      return line && !/^(作词|作曲|制作人)/.test(line.text) ? line : null;
    }),
  );
}

/** Musixmatch richsync: `[{ts, te, l: [{c, o}]}]` (fetchMusixmatchRichsyncWords). */
export function parseRichsync(body: string): Line[] {
  const rows = JSON.parse(body);
  if (!Array.isArray(rows)) return [];
  return atLeast3(
    rows.map((row: any) => {
      if (!row || !Array.isArray(row.l) || isNaN(Number(row.ts))) return null;
      const s = Number(row.ts), e = Number(row.te);
      const tokens = row.l
        .filter((seg: any) => seg && typeof seg.c === "string")
        .map((seg: any, i: number, all: any[]) => {
          const ws = s + (Number(seg.o) || 0);
          const tail = e > ws ? e - ws : 0.35;
          const we = all[i + 1] ? s + (Number(all[i + 1].o) || 0) : ws + (tail > 2.2 ? Math.max(0.45, Math.min(2.2, seg.c.trim().length * 0.22)) : tail);
          return { text: seg.c, start: ws, end: Math.max(ws + 0.05, we), hasSpaceAfter: /\s$/.test(seg.c) };
        });
      const words = mergeSyllableTokens(tokens);
      return words.length ? lineOf(words, s, Math.max(e || s + 0.5, words.at(-1)!.end)) : null;
    }),
  );
}

/** lrclib's `lyricsfile` (YAML: lines with text/start_ms/end_ms and words). Not in Riff. */
export function parseLyricsfile(yaml: string): Line[] {
  const lines: { start: number; end: number; tokens: Token[] }[] = [];
  let cur: { start: number; end: number } | undefined;
  const str = (v: string) => {
    v = v.trim();
    if (v.startsWith('"')) try { return JSON.parse(v) as string; } catch { return v.slice(1, -1); }
    return v.startsWith("'") ? v.slice(1, -1).replace(/''/g, "'") : v;
  };
  for (const raw of yaml.split(/\r?\n/)) {
    const m = /^(\s*)(- )?(\w+):\s*(.*)$/.exec(raw);
    if (!m) continue;
    const [, indent, dash, key, val] = m;
    if (dash && key === "text" && !indent) lines.push({ start: 0, end: 0, tokens: [] }), (cur = lines.at(-1));
    else if (dash && key === "text" && lines.length) lines.at(-1)!.tokens.push({ text: str(val), start: 0, end: 0 }), (cur = lines.at(-1)!.tokens.at(-1));
    else if (cur && (key === "start_ms" || key === "end_ms")) cur[key === "start_ms" ? "start" : "end"] = Number(val) / 1000;
  }
  return atLeast3(lines.map((l) => lineOf(mergeSyllableTokens(l.tokens), l.start, Math.max(l.end, l.start + 0.05))));
}

/** Lyrics text of a Genius song page (extractGeniusLyrics). */
export function extractGeniusLyrics(html: string): string {
  let lyrics = "";
  const marker = 'data-lyrics-container="true"';
  for (let pos = 0; ; ) {
    const idx = html.indexOf(marker, pos);
    if (idx === -1) break;
    const start = html.indexOf(">", idx) + 1;
    let depth = 1, cur = start;
    while (depth > 0 && cur < html.length) {
      const open = html.indexOf("<div", cur), close = html.indexOf("</div>", cur);
      if (close === -1) break;
      if (open !== -1 && open < close) depth++, (cur = open + 4);
      else if (--depth === 0) (lyrics += (lyrics ? "\n" : "") + html.substring(start, close)), (pos = close + 6);
      else cur = close + 6;
    }
    if (depth > 0) break;
  }
  lyrics = lyrics.replace(/<div[^>]*data-exclude-from-selection="true"[^>]*>[\s\S]*?<\/div>/gi, "");
  let text = decodeXmlEntities(lyrics.replace(/<br\s*\/?>/gi, "\n").replace(/<[^>]+>/g, ""));
  text = text.replace(/\[(?!(?:instrumental|music|intro|outro|solo)\b)[^\]]*\]/gi, "").replace(/\n{3,}/g, "\n\n");
  const kept = text.split("\n").map((l) => l.trim()).filter((l) =>
    l &&
    !/Read More/i.test(l) &&
    !/\b(?:Contributors|Translations|Romanization)\b/i.test(l) &&
    !/(?:Lyrics|Текст песни)\s*$/i.test(l) &&
    !(/\b(?:Lyrics|Текст песни)\b/i.test(l) && l.length > 40) &&
    !/^You might also like$/i.test(l) &&
    !/^\d*\s*Embed$/i.test(l),
  );
  let clean = kept.join("\n").trim().replace(/^[^\n]*\b(?:Lyrics|Текст песни)\b[^\n]*\n+/i, "").trim();
  const split = clean.split("\n");
  if (split.length >= 8) {
    const half = Math.floor(split.length / 2);
    if (split.slice(0, half).join("\n").trim() === split.slice(half).join("\n").trim()) clean = split.slice(0, half).join("\n").trim();
  }
  return clean;
}

// ---- providers: each returns its candidates, [] on any failure ----

const CREDIT =
  /^\s*(?:作词|作曲|编曲|制作人|监制|混音|母带|和声|词|曲|lyrics?(?: by)?|lyricist|composed(?: by)?|composer|written(?: by)?|writers?|produced(?: by)?|producers?|arranged(?: by)?|arranger|mix(?:ed|ing)?(?: by)?|master(?:ed|ing)?(?: by)?|publisher|op|sp)\s*[：:]/i;

/** Drops credit lines ("Lyrics by：…", "作词 : …") and a leading "Title - Artist" line, as Kugou, QQ and Netease send them (Riff drops only 作词/作曲/制作人). */
export function dropCredits(lines: Line[], title: string): Line[] {
  const t = normalizeLyricMeta(title);
  return lines.filter((l, i) => !CREDIT.test(l.text) && !(i < 2 && l.text.includes(" - ") && t && normalizeLyricMeta(l.text).includes(t)));
}

/** Candidate from LRC or plain text, whichever exists. */
function fromText(base: Omit<Cand, "sync" | "lines">, synced?: string, plain?: string): Cand | null {
  const lines = synced && /\[\d+:\d+/.test(synced) ? dropCredits(parseLrc(synced, base.dur), base.title) : [];
  if (lines.length >= 3) return { ...base, sync: lines.every((l) => l.words) ? "word" : "line", lines: lines.every((l) => l.words) ? lines : lines.map(({ words, ...l }) => l) };
  plain = (plain || "").replace(/\n?\*{7}.*$/s, "").trim(); // Musixmatch's "******* This Lyrics is NOT for Commercial use" footer
  return plain ? { ...base, sync: "none", lines: [], plain } : null;
}
const wordCand = (base: Omit<Cand, "sync" | "lines">, lines: Line[]): Cand | null => {
  lines = dropCredits(lines, base.title);
  return lines.length >= 3 ? { ...base, sync: "word", lines } : null;
};
const nonNull = (cs: (Cand | null)[]) => cs.filter((c): c is Cand => !!c);

const LRCLIB = "https://lrclib.net/api";
const LRCLIB_UA = { "User-Agent": "MuzicStream lyrics source (https://github.com/eierman324/MuzicStream)" };

function lrclibCand(item: any): Cand | null {
  const base = { provider: "lrclib", title: item.trackName || item.name || "", artist: item.artistName || "", dur: Number(item.duration) || 0 };
  if (item.instrumental) return { ...base, sync: "none", lines: [], instrumental: true };
  let words: Line[] = [];
  try { words = item.lyricsfile ? parseLyricsfile(item.lyricsfile) : []; } catch {}
  return wordCand(base, words) ?? fromText(base, item.syncedLyrics, item.plainLyrics);
}

/** lrclib: exact lookup (strict match, also tells instrumental) and searches (handleLyricsCandidates). */
export async function lrclib(q: Query, clean: string, cleanArtist: string): Promise<Cand[]> {
  const [exact, ...lists] = await Promise.all([
    json(`${LRCLIB}/get?track_name=${encodeURIComponent(clean)}&artist_name=${encodeURIComponent(cleanArtist)}`, LRCLIB_UA),
    json(`${LRCLIB}/search?track_name=${encodeURIComponent(clean)}&artist_name=${encodeURIComponent(cleanArtist)}`, LRCLIB_UA),
    json(`${LRCLIB}/search?q=${encodeURIComponent(`${cleanArtist} ${clean}`.trim())}`, LRCLIB_UA),
  ]);
  const out: (Cand | null)[] = [];
  if (exact && isStrictMatch(clean, cleanArtist, exact.trackName || exact.name, exact.artistName)) out.push(lrclibCand(exact));
  const seen = new Set(exact?.id ? [exact.id] : []);
  // Parsing costs CPU time (Cloudflare: 10 ms on the free plan): only matching songs, 8 per search (Riff takes all)
  for (const item of lists.flatMap((l) => (Array.isArray(l) ? l.slice(0, 8) : [])))
    if (item && !item.instrumental && !seen.has(item.id) && isLooseMatch(clean, cleanArtist, item.trackName, item.artistName)) seen.add(item.id), out.push(lrclibCand(item));
  return nonNull(out);
}

const MXM = "https://apic-desktop.musixmatch.com/ws/1.1";
let mxmToken: { value: string; until: number } | undefined;

async function musixmatchToken(): Promise<string> {
  if (mxmToken && mxmToken.until > Date.now()) return mxmToken.value;
  const t: string = (await json(`${MXM}/token.get?app_id=web-desktop-app-v1.0`))?.message?.body?.user_token ?? "";
  // Musixmatch answers blocked clients with an all-zero token and made-up lyrics: ask again in an hour
  mxmToken = { value: /^0*$/.test(t) ? "" : t, until: Date.now() + (/^0*$/.test(t) ? 3600_000 : 24 * 3600_000) };
  return mxmToken.value;
}

/** Musixmatch: one macro call for word (richsync), line (subtitles) and plain lyrics. */
export async function musixmatch(q: Query, clean: string, cleanArtist: string): Promise<Cand[]> {
  const token = q.mxmToken || (await musixmatchToken());
  if (!token) return [];
  const auth = `app_id=web-desktop-app-v1.0&usertoken=${encodeURIComponent(token)}`;
  const data = await json(
    `${MXM}/macro.subtitles.get?format=json&namespace=lyrics_richsynched&subtitle_format=lrc&${auth}&q_track=${encodeURIComponent(clean)}&q_artist=${encodeURIComponent(cleanArtist)}${q.dur ? `&q_duration=${q.dur}` : ""}`,
  );
  const macro = data?.message?.body?.macro_calls;
  const track = macro?.["matcher.track.get"]?.message?.body?.track;
  if (!track || !isStrictMatch(clean, cleanArtist, track.track_name, track.artist_name)) return [];
  if (q.dur > 0 && track.track_length && Math.abs(Number(track.track_length) - q.dur) > 8) return [];
  const base = { provider: "musixmatch", title: track.track_name, artist: track.artist_name, dur: Number(track.track_length) || 0 };
  let rich: string = macro["track.richsync.get"]?.message?.body?.richsync?.richsync_body ?? "";
  if (!rich && track.has_richsync && track.commontrack_id)
    rich = (await json(`${MXM}/track.richsync.get?format=json&${auth}&commontrack_id=${encodeURIComponent(track.commontrack_id)}`))?.message?.body?.richsync?.richsync_body ?? "";
  let words: Line[] = [];
  try { words = rich ? parseRichsync(rich) : []; } catch {}
  return nonNull([
    wordCand(base, words) ??
      fromText(base, macro["track.subtitles.get"]?.message?.body?.subtitle_list?.[0]?.subtitle?.subtitle_body, macro["track.lyrics.get"]?.message?.body?.lyrics?.lyrics_body),
  ]);
}

const providerName = (raw: string) => {
  const v = String(raw || "").toLowerCase();
  if (v.includes("apple")) return "apple-music";
  if (v.includes("musixmatch")) return "musixmatch";
  if (v.includes("spotify")) return "spotify";
  return "lyricsplus";
};

/** LyricsPlus (Apple, Musixmatch and Spotify word lyrics behind a public proxy): TTML or syllable JSON (fetchLyricsPlusWords). */
export async function lyricsPlus(q: Query, clean: string, cleanArtist: string): Promise<Cand[]> {
  const query = `title=${encodeURIComponent(clean)}&artist=${encodeURIComponent(cleanArtist)}${q.album ? `&album=${encodeURIComponent(q.album)}` : ""}${q.dur > 0 ? `&duration=${Math.round(q.dur)}` : ""}&source=apple,lyricsplus,musixmatch,spotify,musixmatch-word`;
  for (const host of ["https://lyricsplus.prjktla.workers.dev", "https://lyrics-plus-backend.vercel.app"]) {
    const data = await json(`${host}/v2/lyrics/get?${query}`);
    if (!data) continue;
    const meta = data.metadata || {};
    if (meta.title && meta.artist && !isLooseMatch(clean, cleanArtist, meta.title, meta.artist)) continue;
    const base = { provider: providerName(meta.source || data.source), title: meta.title || clean, artist: meta.artist || cleanArtist, dur: q.dur };
    if (typeof data.ttml === "string" && data.ttml.includes("<p")) {
      const c = wordCand(base, parseTtml(data.ttml));
      if (c) return [c];
    }
    if (Array.isArray(data.lyrics)) {
      const lines = data.lyrics.map((item: any) => {
        const s = Number(item?.time) / 1000, d = Number(item?.duration) / 1000;
        if (isNaN(s) || !Array.isArray(item.syllabus) || !item.syllabus.length) return null;
        const tokens = item.syllabus
          .filter((x: any) => x && !x.isBackground && typeof x.text === "string")
          .map((x: any) => {
            const st = isNaN(Number(x.time)) ? s : Number(x.time) / 1000, sd = Number(x.duration) / 1000;
            return { text: x.text, start: st, end: sd > 0 ? st + sd : st + 0.25, hasSpaceAfter: /\s$/.test(x.text) };
          });
        const words = mergeSyllableTokens(tokens);
        return words.length ? lineOf(words, s, Math.max(d > 0 ? s + d : s + 3, words.at(-1)!.end)) : null;
      });
      const c = wordCand(base, atLeast3(lines));
      if (c) return [c];
    }
  }
  return [];
}

/** Apple Music TTML from the AMLL TTML database, found through the iTunes search (fetchAmllTtmlWords). */
export async function amll(q: Query, clean: string, cleanArtist: string): Promise<Cand[]> {
  const res = await json(`https://itunes.apple.com/search?term=${encodeURIComponent(`${cleanArtist} ${clean}`.trim())}&entity=song&limit=6`);
  const m = (res?.results ?? []).find(
    (i: any) => i?.trackId && isLooseMatch(clean, cleanArtist, i.trackName, i.artistName) && !(q.dur > 0 && i.trackTimeMillis && Math.abs(i.trackTimeMillis / 1000 - q.dur) > 8),
  );
  if (!m) return [];
  for (const url of [`https://cdn.jsdelivr.net/gh/Steve-xmh/amll-ttml-db@main/am-lyrics/${m.trackId}.ttml`, `https://raw.githubusercontent.com/Steve-xmh/amll-ttml-db/main/am-lyrics/${m.trackId}.ttml`]) {
    const xml = await (await get(url))?.text().catch(() => "");
    if (xml === undefined) continue;
    const c = wordCand({ provider: "apple-music", title: m.trackName, artist: m.artistName, dur: m.trackTimeMillis / 1000 || 0 }, parseTtml(xml ?? ""));
    return c ? [c] : [];
  }
  return [];
}

const QQ = { Referer: "https://y.qq.com/" };

/** QQ Music: QRC/YRC word lyrics, else its LRC (fetchQQMusicWords). */
export async function qqMusic(q: Query, clean: string, cleanArtist: string): Promise<Cand[]> {
  const sj = await json(`https://c.y.qq.com/soso/fcgi-bin/client_search_cp?w=${encodeURIComponent(`${cleanArtist} ${clean}`.trim())}&format=json&n=6`, QQ);
  const song = (sj?.data?.song?.list ?? []).find((s: any) => {
    if (!s?.songmid) return false;
    const singers = Array.isArray(s.singer) ? s.singer.map((x: any) => x.name).join(" ") : "";
    return isStrictMatch(clean, cleanArtist, s.songname, singers) && !(q.dur > 0 && s.interval && Math.abs(Number(s.interval) - q.dur) > 6);
  });
  if (!song) return [];
  const lj = await json(`https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid=${encodeURIComponent(song.songmid)}&format=json&nobase64=1`, QQ);
  let raw: string = lj?.lyric ?? "";
  if (raw && !/[\[\(]\d+/.test(raw)) try { raw = new TextDecoder().decode(Uint8Array.from(atob(raw), (c) => c.charCodeAt(0))); } catch {}
  raw = decodeXmlEntities(raw);
  const base = { provider: "qqmusic", title: song.songname, artist: song.singer?.[0]?.name ?? cleanArtist, dur: Number(song.interval) || 0 };
  const words = parseQrc(raw);
  return nonNull([wordCand(base, words.length ? words : parseYrc(raw)) ?? fromText(base, raw)]);
}

const KRC_KEY = [64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105];

/** Kugou KRC: base64, 4 header bytes, XOR key, zlib (fetchKugouWords). */
export async function decodeKrc(content: string): Promise<string> {
  const enc = Uint8Array.from(atob(content), (c) => c.charCodeAt(0)).subarray(4);
  for (let i = 0; i < enc.length; i++) enc[i] ^= KRC_KEY[i % 16];
  return new Response(new Blob([enc]).stream().pipeThrough(new DecompressionStream("deflate"))).text();
}

/** Kugou: word lyrics (KRC), else its LRC (fetchKugouWords, fetchKugouLyrics). */
export async function kugou(q: Query, clean: string, cleanArtist: string): Promise<Cand[]> {
  const res = await json(`https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword=${encodeURIComponent(`${cleanArtist} - ${clean}`)}&duration=${Math.round(q.dur * 1000)}&hash=`);
  const c = (res?.candidates ?? []).find(
    (c: any) => c?.id && c.accesskey && isStrictMatch(clean, cleanArtist, c.song || c.songname || c.filename?.split("-")[1], c.singer || c.singername || c.filename?.split("-")[0]),
  );
  if (!c) return [];
  const base = { provider: "kugou", title: clean, artist: cleanArtist, dur: Number(c.duration) / 1000 || 0 };
  const dl = (fmt: string) => json(`https://lyrics.kugou.com/download?ver=1&client=pc&id=${c.id}&accesskey=${c.accesskey}&fmt=${fmt}&charset=utf8`);
  let words: Line[] = [];
  try { words = parseKrc(await decodeKrc((await dl("krc"))?.content ?? "")); } catch {}
  if (words.length) return nonNull([wordCand(base, words)]);
  const lrc = (await dl("lrc"))?.content;
  return lrc ? nonNull([fromText(base, new TextDecoder().decode(Uint8Array.from(atob(lrc), (ch) => ch.charCodeAt(0))))]) : [];
}

const NETEASE = { Referer: "https://music.163.com" };

/** Netease: YRC word lyrics, else its LRC, in one lyric request (fetchNetEaseWords, fetchNeteaseLyrics). */
export async function netease(q: Query, clean: string, cleanArtist: string): Promise<Cand[]> {
  const query = `${q.title} ${q.artist}`
    .replace(/\s*[\(\[]feat(?:\.|uring)[^)\]]*[\)\]]/gi, "").replace(/\s*feat\.[^\s]+/gi, "")
    .replace(/\s*-\s*remaster(ed)?(\s*\d+)?/gi, "").replace(/\s*[\(\[]live[^)\]]*[\)\]]/gi, "").replace(/\s+/g, " ").trim();
  const sj = await json(`https://music.163.com/api/search/get?s=${encodeURIComponent(query)}&type=1&limit=5`, NETEASE);
  const song = (sj?.result?.songs ?? []).find(
    (s: any) =>
      s && isStrictMatch(clean, cleanArtist, s.name, (s.artists || s.ar || []).map((a: any) => a.name).join(" ")) &&
      !(q.dur > 0 && Math.abs((s.dt || s.duration || 0) / 1000 - q.dur) > 4),
  );
  if (!song?.id) return [];
  const lj = await json(`https://music.163.com/api/song/lyric?id=${song.id}&lv=1&kv=1&tv=-1&yv=1`, NETEASE);
  const base = { provider: "netease", title: song.name, artist: cleanArtist, dur: (song.dt || song.duration || 0) / 1000 };
  return nonNull([wordCand(base, parseYrc(lj?.yrc?.lyric ?? "")) ?? fromText(base, lj?.lrc?.lyric, lj?.lrc?.lyric)]);
}

const GENIUS = { Accept: "application/json, text/plain, */*", Referer: "https://genius.com/", "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36" };

/** Genius: plain lyrics of the first 2 matching songs (fetchGeniusCandidates; Riff takes 3). */
export async function genius(q: Query, clean: string, cleanArtist: string): Promise<Cand[]> {
  const data = await json(`https://genius.com/api/search/multi?q=${encodeURIComponent(`${clean} ${cleanArtist}`.trim())}`, GENIUS);
  const hits: any[] = [];
  for (const h of (data?.response?.sections ?? []).flatMap((s: any) => s?.hits ?? [])) {
    const r = h?.result;
    if (hits.length >= 2 || !r?.url?.endsWith?.("-lyrics") || r.instrumental || hits.some((x) => x.url === r.url)) continue;
    if (isLooseMatch(clean, cleanArtist, r.title, r.primary_artist?.name || r.artist_names)) hits.push(r);
  }
  return nonNull(
    await Promise.all(
      hits.map(async (r) => {
        const html = await (await get(r.url, { ...GENIUS, Accept: "text/html" }))?.text().catch(() => "");
        const plain = html ? extractGeniusLyrics(html) : "";
        return plain ? ({ provider: "genius", title: r.title, artist: r.primary_artist?.name || r.artist_names || "", dur: 0, sync: "none", lines: [], plain } as Cand) : null;
      }),
    ),
  );
}

/**
 * Riff's provider order (word tier 1, word tier 2, line, plain), used when the scores are equal; lrclib moved up
 * before the Chinese providers, as it now has word timing too and its metadata is exact.
 */
export const PROVIDER_ORDER = ["lyricsplus", "apple-music", "spotify", "musixmatch", "lrclib", "qqmusic", "kugou", "netease", "genius"];
export const PROVIDERS = [lyricsPlus, amll, musixmatch, qqMusic, kugou, netease, lrclib, genius];
