//! MuzicStream source "Lyrics": lyrics from the providers of rootscripts/riff (LRCLIB, Musixmatch, Genius,
//! LyricsPlus, Apple Music via AMLL, QQ Music, Kugou, NetEase), ranked: word sync before line sync before
//! plain text, then how well title, artist and length fit. Plays nothing (`"play": false`), it only answers
//! `/lyrics`. Runs on: Cloudflare Workers and locally (desktop app, `cargo run`). Standard: docs/SOURCE-API.md.
//!
//! Settings: PORT (default 8788), LYRICS_BLOCK, MUSIXMATCH_TOKEN and the shared ones.
//! The providers are unofficial endpoints; their terms and the lyrics' copyrights are the operator's business.

// ==== 1. MANIFEST ====

pub mod manifest {
    pub const NAME: &str = "Lyrics";
    pub const SHORT: &str = "LYR";
    pub const DESCRIPTION: &str = "Lyrics from LRCLIB, Musixmatch, Genius, LyricsPlus and more (Riff's providers). Plays no music.";
    pub const FEATURES: &[&str] = &["lyrics"];
    /// (codec, bitrate in kbps)
    pub const FORMATS: &[(&str, Option<u32>)] = &[];
    /// Whether this source can run as a Cloudflare Worker.
    pub const CLOUDFLARE: bool = true;
    /// Whether this source serves files from a folder the operator picks. It reads the folder from `FOLDER`.
    pub const FOLDER: bool = false;
    /// Environment variables this source reads in addition to the shared ones.
    /// `LYRICS_BLOCK`: lyrics a rights holder reported, `artist - title` entries separated by `;` or new lines.
    /// `MUSIXMATCH_TOKEN`: own Musixmatch user token (otherwise one is fetched).
    pub const VARS: &[&str] = &["LYRICS_BLOCK", "MUSIXMATCH_TOKEN"];
    /// Default port when started on its own.
    pub const PORT: u16 = 8788;
}

// ==== 2. CATALOG ====

/// Providers, parsers, matching and ranking ported from Riff (https://github.com/rootscripts/riff,
/// src/server/server.js: fetchLyricsDirect, handleLyricsCandidates, fetchGeniusCandidates, extractGeniusLyrics,
/// fetchMusixmatchLyrics, fetchMusixmatchRichsyncWords, fetchLyricsPlusWords, fetchAmllTtmlWords,
/// fetchQQMusicWords, fetchKugouWords, fetchKugouLyrics, fetchNeteaseLyrics, fetchNetEaseWords and their parsers;
/// src/renderer/modules/lyrics.js: cleanLyricsSearchMetadata, rankCandidate, parseEnhancedLrcWords;
/// src/renderer/lyrics-rtl.js: isRtlText). MIT License, Copyright (c) 2026 rootscripts: THIRD_PARTY_LICENSES.md.
///
/// Changes: Rust; one timeout per request, no logger, disk cache or curl; each provider returns candidates in
/// one shape (lines in seconds) instead of LRC text; Netease and Kugou fetch word and line lyrics in one go;
/// the line LRC of QQ Music is used when it has no word timing; Musixmatch is skipped while it hands out its
/// all-zero decoy token, and takes an optional user token.
/// Not in Riff: lrclib's `lyricsfile` (word timing, YAML) is read and lrclib ranks before the Chinese providers;
/// credit lines are dropped (`drop_credits`); the " - " artist swap of cleanLyricsSearchMetadata is left out
/// (the player sends the first artist on its own). Spotify's own lyrics need a logged-in cookie: like Riff,
/// they only come through LyricsPlus.
pub mod catalog {
    use crate::shared::*;
    use regex::{Captures, Regex};
    use serde_json::{Value, json};
    use std::cmp::Ordering;

    /// A regex compiled once per call site.
    macro_rules! re {
        ($s:expr) => {{
            static R: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
            R.get_or_init(|| Regex::new($s).expect("valid regex"))
        }};
    }

    const DAY: u64 = 86400;

    #[derive(Debug, Clone, PartialEq)]
    pub struct Word {
        pub text: String,
        pub start: f64,
        pub end: f64,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct Line {
        pub start: f64,
        pub end: f64,
        pub text: String,
        pub words: Option<Vec<Word>>,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum Timing {
        Word,
        Line,
        None,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub struct Cand {
        pub provider: String,
        pub title: String,
        pub artist: String,
        /// Seconds, 0 = unknown.
        pub dur: f64,
        pub sync: Timing,
        pub lines: Vec<Line>,
        pub plain: Option<String>,
        pub instrumental: bool,
    }

    impl Cand {
        fn new(provider: &str, title: &str, artist: &str, dur: f64) -> Cand {
            Cand { provider: provider.into(), title: title.into(), artist: artist.into(), dur, sync: Timing::None, lines: vec![], plain: None, instrumental: false }
        }
    }

    #[derive(Debug, Clone, Default)]
    pub struct Query {
        pub title: String,
        pub artist: String,
        pub album: Option<String>,
        pub dur: f64,
        pub mxm_token: Option<String>,
    }

    // ---------- JSON values as JavaScript reads them ----------

    fn s(v: &Value) -> &str {
        v.as_str().unwrap_or("")
    }

    /// `Number(v)`; NaN when missing.
    fn num(v: &Value) -> f64 {
        match v {
            Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
            Value::String(x) if x.trim().is_empty() => 0.0,
            Value::String(x) => x.trim().parse().unwrap_or(f64::NAN),
            Value::Bool(b) => *b as u8 as f64,
            _ => f64::NAN,
        }
    }

    /// `x || 0`
    fn or0(x: f64) -> f64 {
        if x.is_nan() { 0.0 } else { x }
    }

    /// `Number(v) || 0`
    fn num0(v: &Value) -> f64 {
        or0(num(v))
    }

    fn truthy(v: &Value) -> bool {
        match v {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
            Value::String(x) => !x.is_empty(),
            _ => true,
        }
    }

    /// `a || b`
    fn or<'a>(a: &'a Value, b: &'a Value) -> &'a Value {
        if truthy(a) { a } else { b }
    }

    /// A value inside a URL, as JavaScript's template strings print it.
    fn vs(v: &Value) -> String {
        match v {
            Value::String(x) => x.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }

    fn arr(v: &Value) -> &[Value] {
        v.as_array().map(Vec::as_slice).unwrap_or(&[])
    }

    // ---------- Upstream requests: text with headers, null on any failure ----------

    const TIMEOUT_SECS: u64 = 6;
    const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64)";

    #[cfg(not(target_arch = "wasm32"))]
    async fn fetch_text(url: &str, headers: &[(&str, &str)]) -> Option<String> {
        let ua = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("user-agent")).map_or(UA, |h| h.1);
        let mut rb = client().get(url).timeout(std::time::Duration::from_secs(TIMEOUT_SECS)).header("User-Agent", ua);
        for (k, v) in headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("user-agent")) {
            rb = rb.header(*k, *v);
        }
        let res = rb.send().await.ok()?;
        if !res.status().is_success() {
            return None;
        }
        res.text().await.ok()
    }

    #[cfg(target_arch = "wasm32")]
    async fn fetch_text(url: &str, headers: &[(&str, &str)]) -> Option<String> {
        use futures_util::future::{Either, select};
        let h = worker::Headers::new();
        h.set("User-Agent", UA).ok()?;
        for (k, v) in headers {
            h.set(k, v).ok()?;
        }
        let mut init = worker::RequestInit::new();
        init.with_method(worker::Method::Get).with_headers(h);
        let req = worker::Request::new_with_init(url, &init).ok()?;
        let fetch = Box::pin(async move {
            let mut res = worker::Fetch::Request(req).send().await.ok()?;
            if !(200..300).contains(&res.status_code()) {
                return None;
            }
            res.text().await.ok()
        });
        match select(fetch, Box::pin(worker::Delay::from(std::time::Duration::from_secs(TIMEOUT_SECS)))).await {
            Either::Left((v, _)) => v,
            Either::Right(_) => None,
        }
    }

    async fn fetch_value(url: &str, headers: &[(&str, &str)]) -> Value {
        fetch_text(url, headers).await.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)
    }

    // ---------- Metadata cleanup and matching ----------

    pub fn is_instrumental(title: &str, artist: &str) -> bool {
        re!(r"(?i)\b(?:instrumental|breakcore|type\s+beat|backing\s+track|minus\s+one|minusovka|минусовка|karaoke\s+version|karaoke\s+mix)\b").is_match(&format!("{title} {artist}"))
    }

    pub fn normalize_lyric_meta(text: &str) -> String {
        let t = text.to_lowercase();
        let t = re!(r"(?i)\s*-\s*topic$").replace(&t, "");
        let t = re!(r"(?i)\s*[\(\[][^)\]]*(?:official\s*(?:music\s*)?(?:audio|video)|lyric\s*video|lyrics?|visualizer|hd|hq|4k)[^)\]]*[\)\]]").replace_all(&t, "");
        collapse(&re!(r"[^\p{L}\p{N}]+").replace_all(&t, " "))
    }

    /// Same title and artist after normalising (isStrictLyricMatch).
    pub fn is_strict_match(req_title: &str, req_artist: &str, cand_title: &str, cand_artist: &str) -> bool {
        if is_instrumental(req_title, req_artist) || is_instrumental(cand_title, cand_artist) {
            return false;
        }
        let (t1, t2) = (normalize_lyric_meta(req_title), normalize_lyric_meta(cand_title));
        if t1.is_empty() || t1 != t2 {
            return false;
        }
        let (a1, a2) = (normalize_lyric_meta(req_artist), normalize_lyric_meta(cand_artist));
        !a1.is_empty() && a1 == a2
    }

    /// One title contains the other and so do the artists (isGeniusLyricMatch).
    pub fn is_loose_match(req_title: &str, req_artist: &str, cand_title: &str, cand_artist: &str) -> bool {
        if is_instrumental(req_title, req_artist) || is_instrumental(cand_title, cand_artist) {
            return false;
        }
        let (t1, t2) = (normalize_lyric_meta(req_title), normalize_lyric_meta(cand_title));
        if t1.is_empty() || t2.is_empty() {
            return false;
        }
        let (a1, a2) = (normalize_lyric_meta(req_artist), normalize_lyric_meta(cand_artist));
        if !a1.is_empty() && !a2.is_empty() && !(a1.contains(&a2) || a2.contains(&a1)) {
            return false;
        }
        t2.contains(&t1) || t1.contains(&t2)
    }

    /// Removes "(feat. …)", "(Official Video)", "slowed + reverb" and the like (cleanLyricsSearchMetadata).
    pub fn clean_lyrics_search_metadata(raw_title: &str, raw_artist: &str) -> (String, String) {
        let base = |x: &str| {
            let x = re!(r"(?i)\s*-\s*topic$").replace(x.trim(), "").into_owned();
            re!(r"(?i)vevo$").replace(&x, "").trim().to_string()
        };
        let noise = |x: &str| {
            let x = re!(r"(?i)\s*[\(\[]\s*(?:prod\.?[^()\[\]]*|feat\.?[^()\[\]]*|ft\.?[^()\[\]]*|slowed(?:\s*[\+&]\s*reverb)?|reverb|sped\s*up|speed\s*up|nightcore|official\s*(?:music\s*)?(?:video|audio|lyric\s*video|visualizer)|lyrics?|lyric\s*video|audio|video|hd|hq|4k|remastered|explicit|clean|visualizer|mv|clip\s*officiel|reupload|full(?:\s*(?:song|track|version))?|bass\s*boosted|edit)\s*[\)\]]").replace_all(x, "").into_owned();
            re!(r"(?i)\b(?:VEVO|- Topic)\b").replace_all(&x, "").trim().to_string()
        };
        let edges = |x: &str| collapse(&re!(r"^[\s\-–—:._,]+|[\s\-–—:._,]+$").replace_all(x, ""));
        let title = noise(&base(raw_title));
        let artist = noise(&base(raw_artist));
        // Spotify's version suffixes ("Song - Remastered 2011", "Song - Live at …"), instead of Riff's " - " artist swap
        let title = re!(r"(?i)\s+-\s+[^-]*\b(?:remaster(?:ed)?|version|edit|live|mix|mono|stereo|from|feat\.?|acoustic|demo|single)\b.*$").replace(&title, "").into_owned();
        let title = re!(r"(?i)\s*\b(?:feat\.?|ft\.?)\s+[^()\[\]\-–—]+").replace_all(&title, "").into_owned();
        let title = edges(&re!(r"\s*[\(\[]\s*[\)\]]").replace_all(&title, ""));
        let artist = edges(&artist);
        (if title.is_empty() { raw_title.into() } else { title }, if artist.is_empty() { raw_artist.into() } else { artist })
    }

    fn normalize_line(line: &str) -> String {
        let t = line.to_lowercase();
        let t = re!(r"\[\d+:\d+(?:\.\d+)?\]").replace_all(&t, "");
        let t = re!(r"<[^>]+>").replace_all(&t, "");
        collapse(&re!(r"[^\p{L}\p{N}]+").replace_all(&t, " "))
    }

    /// Normalised text lines, to spot the same lyrics from two providers (getLyricsLinesNormalized).
    pub fn fingerprint(c: &Cand) -> String {
        let lines: Vec<String> = match c.plain.as_deref().filter(|p| !p.is_empty()) {
            Some(p) => p.split('\n').map(normalize_line).collect(),
            None => c.lines.iter().map(|l| normalize_line(&l.text)).collect(),
        };
        lines.into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
    }

    /// Riff's rankCandidate without its sync bonus: the sync tier is ranked before this score.
    pub fn rank_score(c: &Cand, target_dur: f64, clean_title: &str, clean_artist: &str) -> i64 {
        let mut score = 0;
        if target_dur > 0.0 && c.dur > 0.0 {
            let diff = (c.dur - target_dur).abs();
            score += if diff <= 2.0 { 300 } else if diff <= 5.0 { 200 } else if diff <= 15.0 { 100 } else if diff > 45.0 { -200 } else { 0 };
        }
        let (t1, t2) = (normalize_lyric_meta(&c.title), normalize_lyric_meta(clean_title));
        if !t1.is_empty() && !t2.is_empty() {
            score += if t1 == t2 { 250 } else if t1.starts_with(&t2) || t2.starts_with(&t1) { 180 } else if t1.contains(&t2) || t2.contains(&t1) { 120 } else { 0 };
        }
        let (a1, a2) = (normalize_lyric_meta(&c.artist), normalize_lyric_meta(clean_artist));
        if !a1.is_empty() && !a2.is_empty() {
            score += if a1 == a2 { 150 } else if a1.contains(&a2) || a2.contains(&a1) { 80 } else { 0 };
        }
        let n = fingerprint(c).split('\n').count() as i64;
        if n >= 8 {
            score += n.min(50);
        }
        score
    }

    fn is_rtl_char(c: char) -> bool {
        matches!(c as u32, 0x0590..=0x05FF | 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF)
    }

    fn is_cjk_char(c: char) -> bool {
        matches!(c as u32, 0x3040..=0x30FF | 0x3400..=0x9FFF | 0xAC00..=0xD7AF)
    }

    fn has_cjk(s: &str) -> bool {
        s.chars().any(is_cjk_char)
    }

    /// Direction of the first letter (isRtlText).
    pub fn is_rtl_text(text: &str) -> bool {
        match text.chars().find(|c| c.is_alphabetic()) {
            Some(c) => is_rtl_char(c),
            None => text.chars().any(is_rtl_char),
        }
    }

    // ---------- Parsers (times in seconds) ----------

    #[derive(Debug, Clone)]
    struct Token {
        text: String,
        start: f64,
        end: f64,
        space_after: bool,
    }

    fn token(text: &str, start: f64, end: f64) -> Token {
        Token { text: text.into(), start, end, space_after: text.ends_with(char::is_whitespace) }
    }

    /// Joins syllables into words: a word ends at a space or after a CJK character (mergeSyllableTokens).
    fn merge_syllable_tokens(tokens: Vec<Token>) -> Vec<Word> {
        let mut words = Vec::new();
        let mut cur: Option<Word> = None;
        for tk in tokens {
            let raw = tk.text.as_str();
            let trimmed = raw.trim();
            let start = tk.start;
            let end = (start + 0.05).max(if tk.end.is_nan() || tk.end == 0.0 { start + 0.25 } else { tk.end });
            if trimmed.is_empty() {
                words.extend(cur.take());
                continue;
            }
            let cjk = has_cjk(trimmed);
            if cur.as_ref().is_some_and(|c| raw.starts_with(char::is_whitespace) || cjk || has_cjk(&c.text)) {
                words.extend(cur.take());
            }
            match cur.as_mut() {
                None => cur = Some(Word { text: trimmed.into(), start, end }),
                Some(c) => {
                    c.text.push_str(trimmed);
                    c.end = c.end.max(end);
                }
            }
            if raw.ends_with(char::is_whitespace) || tk.space_after || cjk {
                words.extend(cur.take());
            }
        }
        words.extend(cur);
        words
    }

    fn line_of(words: Vec<Word>, start: f64, end: f64) -> Option<Line> {
        let text = words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ").trim().to_string();
        (!words.is_empty() && !text.is_empty()).then_some(Line { start, end, text, words: Some(words) })
    }

    fn at_least3(lines: impl IntoIterator<Item = Option<Line>>) -> Vec<Line> {
        let out: Vec<Line> = lines.into_iter().flatten().collect();
        if out.len() >= 3 { out } else { vec![] }
    }

    fn ts(m: &str, s: &str) -> f64 {
        m.parse::<f64>().unwrap_or(0.0) * 60.0 + s.parse::<f64>().unwrap_or(0.0)
    }

    fn ms_num(v: &str) -> f64 {
        v.parse().unwrap_or(0.0)
    }

    /// JavaScript's `parseFloat`: the number at the start, NaN if none.
    fn js_parse_float(v: &str) -> f64 {
        re!(r"^[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?").find(v.trim_start()).and_then(|m| m.as_str().parse().ok()).unwrap_or(f64::NAN)
    }

    fn lines_of(text: &str) -> impl Iterator<Item = &str> {
        text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l))
    }

    /// Word tags `<mm:ss.xx>` inside an LRC line (parseEnhancedLrcWords).
    fn parse_enhanced_lrc_words(line: &str, line_end: f64) -> Option<Vec<Word>> {
        let tags: Vec<(f64, usize, usize)> = re!(r"<(\d+):(\d+(?:\.\d+)?)>")
            .captures_iter(line)
            .map(|m| {
                let all = m.get(0).expect("whole match");
                (ts(&m[1], &m[2]), all.start(), all.end())
            })
            .collect();
        let mut words = Vec::new();
        for (i, cur) in tags.iter().enumerate() {
            let nxt = tags.get(i + 1);
            let text = line[cur.2..nxt.map_or(line.len(), |n| n.1)].trim();
            if !text.is_empty() {
                let end = match nxt {
                    Some(n) => n.0,
                    None if line_end > cur.0 => line_end,
                    None => cur.0 + 0.5,
                };
                words.push(Word { text: text.into(), start: cur.0, end });
            }
        }
        (!words.is_empty()).then_some(words)
    }

    /// LRC (also several stamps per line and enhanced word tags); a line ends where the next one starts.
    pub fn parse_lrc(lrc: &str, dur: f64) -> Vec<Line> {
        let mut raw: Vec<(f64, &str)> = Vec::new();
        for l in lines_of(lrc) {
            let stamps: Vec<Captures> = re!(r"\[(\d+):(\d+(?:\.\d+)?)\]").captures_iter(l).collect();
            let Some(last) = stamps.last() else { continue };
            let body = &l[last.get(0).expect("whole match").end()..];
            raw.extend(stamps.iter().map(|s| (ts(&s[1], &s[2]), body)));
        }
        raw.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
        let mut lines = Vec::new();
        for (i, (start, body)) in raw.iter().enumerate() {
            let end = raw.get(i + 1).map_or(if dur > *start { dur } else { start + 5.0 }, |n| n.0);
            let words = parse_enhanced_lrc_words(body, end);
            let text = match &words {
                Some(w) => w.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "),
                None => body.trim().to_string(),
            };
            if !text.is_empty() {
                lines.push(Line { start: *start, end, text, words });
            }
        }
        lines
    }

    fn decode_xml_entities(text: &str) -> String {
        let t = text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"");
        let t = re!(r"&apos;|&#0?39;").replace_all(&t, "'").replace("&nbsp;", " ");
        let code = |c: &Captures, radix: u32| u32::from_str_radix(&c[1], radix).ok().and_then(char::from_u32).map(String::from).unwrap_or_default();
        let t = re!(r"(?i)&#x([0-9a-f]+);").replace_all(&t, |c: &Captures| code(c, 16));
        let t = re!(r"&#(\d+);").replace_all(&t, |c: &Captures| code(c, 10));
        t.replace("&amp;", "&")
    }

    fn parse_ttml_time(t: &str) -> f64 {
        let v = t.trim();
        if v.is_empty() {
            return f64::NAN;
        }
        if re!(r"(?i)^\d+(?:\.\d+)?ms$").is_match(v) {
            return js_parse_float(v) / 1000.0;
        }
        if re!(r"(?i)^\d+(?:\.\d+)?s$").is_match(v) {
            return js_parse_float(v);
        }
        let p: Vec<f64> = v.split(':').map(js_parse_float).collect();
        match p.len() {
            3 => p[0] * 3600.0 + p[1] * 60.0 + p[2],
            2 => p[0] * 60.0 + p[1],
            _ => js_parse_float(v),
        }
    }

    /// Drops translation, romanisation and background-vocal spans (stripTtmlRoleSpans).
    fn strip_ttml_role_spans(xml: &str) -> String {
        let mut out = xml.to_string();
        for _ in 0..500 {
            let Some(m) = re!(r#"(?i)<span\b[^>]*\bttm:role=["']x-(?:translation|roman|bg)["'][^>]*>"#).find(&out) else { break };
            let (start, mut cur, mut depth) = (m.start(), m.end(), 1);
            while depth > 0 && cur < out.len() {
                let open = out[cur..].find("<span").map(|i| i + cur);
                match (open, out[cur..].find("</span>").map(|i| i + cur)) {
                    (_, None) => cur = out.len(),
                    (Some(o), Some(c)) if o < c => {
                        depth += 1;
                        cur = o + 5;
                    }
                    (_, Some(c)) => {
                        depth -= 1;
                        cur = c + 7;
                    }
                }
            }
            out.replace_range(start..cur, "");
        }
        out
    }

    /// Apple Music TTML with syllable spans (parseTtmlLyrics).
    pub fn parse_ttml(xml: &str) -> Vec<Line> {
        let cleaned = strip_ttml_role_spans(xml);
        let cleaned = re!(r"(?i)<br\s*/?>").replace_all(&cleaned, " ");
        let begin = |attrs: &str| re!(r#"(?i)\bbegin\s*=\s*["']([^"']+)["']"#).captures(attrs).map_or(f64::NAN, |c| parse_ttml_time(&c[1]));
        let end = |attrs: &str| re!(r#"(?i)\bend\s*=\s*["']([^"']+)["']"#).captures(attrs).map_or(f64::NAN, |c| parse_ttml_time(&c[1]));
        let tags = re!(r"<[^>]+>");
        let mut lines = Vec::new();
        for pm in re!(r"(?is)<p\b([^>]*)>(.*?)</p>").captures_iter(&cleaned) {
            let p_begin = begin(&pm[1]);
            let inner = &pm[2];
            let mut tokens: Vec<Token> = Vec::new();
            let mut last_end = 0;
            for sm in re!(r"(?is)<span\b([^>]*)>(.*?)</span>").captures_iter(inner) {
                let whole = sm.get(0).expect("whole match");
                let between = tags.replace_all(&inner[last_end..whole.start()], "").into_owned();
                last_end = whole.end();
                if re!(r"(?i)x-(?:translation|roman|bg)").is_match(&sm[1]) {
                    continue;
                }
                if let Some(last) = tokens.last_mut().filter(|_| between.contains(char::is_whitespace)) {
                    last.space_after = true;
                }
                let (b, e) = (begin(&sm[1]), end(&sm[1]));
                let text = decode_xml_entities(&tags.replace_all(&sm[2], ""));
                if !b.is_nan() && !text.is_empty() {
                    tokens.push(token(&text, b, if !e.is_nan() && e > b { e } else { b + 0.25 }));
                }
            }
            let words = merge_syllable_tokens(tokens);
            if let (Some(first), Some(last)) = (words.first(), words.last()) {
                let s = first.start;
                let line_end = (s + 0.05).max(last.end);
                lines.push(line_of(words, if p_begin.is_nan() { s } else { p_begin.min(s) }, line_end));
            }
        }
        at_least3(lines)
    }

    /// `[start,dur]…` lines of QRC, KRC and YRC: (start, dur, rest).
    fn bracket_line(raw: &str) -> Option<(f64, f64, &str)> {
        let lm = re!(r"^\[(\d+),(\d+)\](.*)$").captures(raw.trim())?;
        Some((ms_num(&lm[1]), ms_num(&lm[2]), lm.get(3).expect("group").as_str()))
    }

    /// QQ Music QRC: `[start,dur]word(start,dur)…`, absolute times (parseQrcWordLines).
    pub fn parse_qrc(text: &str) -> Vec<Line> {
        at_least3(lines_of(text).map(|raw| {
            let (ls, ld, rest) = bracket_line(raw)?;
            let tokens = re!(r"([^\(\r\n]+?)\((\d+),(\d+)\)")
                .captures_iter(rest)
                .map(|m| token(&m[1], ms_num(&m[2]) / 1000.0, ms_num(&m[2]) / 1000.0 + (ms_num(&m[3]) / 1000.0).max(0.05)))
                .collect();
            let s = ls / 1000.0;
            line_of(merge_syllable_tokens(tokens), s, s + (ld / 1000.0).max(0.1))
        }))
    }

    /// Kugou KRC: `[start,dur]<offset,dur,0>word…`, word times relative to the line (parseKrcWordLines).
    pub fn parse_krc(text: &str) -> Vec<Line> {
        at_least3(lines_of(text).map(|raw| {
            let (ls, ld, rest) = bracket_line(raw)?;
            let s = ls / 1000.0;
            let tokens = re!(r"<(\d+),(\d+),\d+>([^<]*)")
                .captures_iter(rest)
                .map(|m| token(&m[3], s + ms_num(&m[1]) / 1000.0, s + ms_num(&m[1]) / 1000.0 + (ms_num(&m[2]) / 1000.0).max(0.05)))
                .collect();
            line_of(merge_syllable_tokens(tokens), s, s + (ld / 1000.0).max(0.1))
        }))
    }

    /// Netease YRC: `[start,dur](start,dur,0)word…` (parseYrc).
    pub fn parse_yrc(text: &str) -> Vec<Line> {
        at_least3(text.split('\n').map(|raw| {
            let (ls, ld, rest) = bracket_line(raw)?;
            let tokens = re!(r"\((\d+),(\d+)(?:,\d+)?\)([^\(]*)")
                .captures_iter(rest)
                .map(|m| Token { text: m[3].into(), start: ms_num(&m[1]) / 1000.0, end: (ms_num(&m[1]) + ms_num(&m[2])) / 1000.0, space_after: false })
                .collect();
            line_of(merge_syllable_tokens(tokens), ls / 1000.0, (ls + ld) / 1000.0).filter(|l| !re!(r"^(作词|作曲|制作人)").is_match(&l.text))
        }))
    }

    /// Musixmatch richsync: `[{ts, te, l: [{c, o}]}]` (fetchMusixmatchRichsyncWords).
    pub fn parse_richsync(body: &str) -> Vec<Line> {
        let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(body) else { return vec![] };
        at_least3(rows.iter().map(|row| {
            if !row.is_object() || !row["l"].is_array() || num(&row["ts"]).is_nan() {
                return None;
            }
            let (s, e) = (num(&row["ts"]), num(&row["te"]));
            let segs: Vec<&Value> = arr(&row["l"]).iter().filter(|seg| seg["c"].is_string()).collect();
            let tokens = segs
                .iter()
                .enumerate()
                .map(|(i, seg)| {
                    let c = seg["c"].as_str().unwrap_or("");
                    let ws = s + num0(&seg["o"]);
                    let tail = if e > ws { e - ws } else { 0.35 };
                    let we = match segs.get(i + 1) {
                        Some(next) => s + num0(&next["o"]),
                        None => ws + if tail > 2.2 { 0.45f64.max(2.2f64.min(c.trim().chars().count() as f64 * 0.22)) } else { tail },
                    };
                    token(c, ws, (ws + 0.05).max(we))
                })
                .collect();
            let words = merge_syllable_tokens(tokens);
            let last = words.last()?.end;
            line_of(words, s, (if e.is_nan() || e == 0.0 { s + 0.5 } else { e }).max(last))
        }))
    }

    /// lrclib's `lyricsfile` (YAML: lines with text/start_ms/end_ms and words). Not in Riff.
    pub fn parse_lyricsfile(yaml: &str) -> Vec<Line> {
        struct Raw {
            start: f64,
            end: f64,
            tokens: Vec<Token>,
        }
        let unquote = |v: &str| -> String {
            let v = v.trim();
            let inner = || v.get(1..v.len().saturating_sub(1).max(1)).unwrap_or("").to_string();
            if v.starts_with('"') {
                serde_json::from_str::<String>(v).unwrap_or_else(|_| inner())
            } else if v.starts_with('\'') {
                inner().replace("''", "'")
            } else {
                v.to_string()
            }
        };
        let mut lines: Vec<Raw> = Vec::new();
        // Where start_ms/end_ms go: the last line (false) or its last word (true)
        let mut cur: Option<bool> = None;
        for raw in lines_of(yaml) {
            let Some(m) = re!(r"^(\s*)(- )?(\w+):\s*(.*)$").captures(raw) else { continue };
            let (indent, dash, key, val) = (&m[1], m.get(2).is_some(), &m[3], &m[4]);
            if dash && key == "text" && indent.is_empty() {
                lines.push(Raw { start: 0.0, end: 0.0, tokens: vec![] });
                cur = Some(false);
            } else if dash && key == "text" && !lines.is_empty() {
                lines.last_mut().expect("a line").tokens.push(Token { text: unquote(val), start: 0.0, end: 0.0, space_after: false });
                cur = Some(true);
            } else if let (Some(at), "start_ms" | "end_ms") = (cur, key) {
                let Some(line) = lines.last_mut() else { continue };
                let (start, end) = match at {
                    false => (&mut line.start, &mut line.end),
                    true => {
                        let Some(t) = line.tokens.last_mut() else { continue };
                        (&mut t.start, &mut t.end)
                    }
                };
                *(if key == "start_ms" { start } else { end }) = num(&Value::from(val)) / 1000.0;
            }
        }
        at_least3(lines.into_iter().map(|l| line_of(merge_syllable_tokens(l.tokens), l.start, l.end.max(l.start + 0.05))))
    }

    /// Lyrics text of a Genius song page (extractGeniusLyrics).
    pub fn extract_genius_lyrics(html: &str) -> String {
        let mut lyrics = String::new();
        let marker = "data-lyrics-container=\"true\"";
        let find = |pat: &str, from: usize| html.get(from..).and_then(|h| h.find(pat)).map(|i| i + from);
        let mut pos = 0;
        while let Some(idx) = find(marker, pos) {
            let start = find(">", idx).map_or(0, |i| i + 1);
            let (mut depth, mut cur) = (1, start);
            while depth > 0 && cur < html.len() {
                let Some(close) = find("</div>", cur) else { break };
                match find("<div", cur) {
                    Some(open) if open < close => {
                        depth += 1;
                        cur = open + 4;
                    }
                    _ => {
                        depth -= 1;
                        if depth == 0 {
                            if !lyrics.is_empty() {
                                lyrics.push('\n');
                            }
                            lyrics.push_str(&html[start..close]);
                            pos = close + 6;
                        } else {
                            cur = close + 6;
                        }
                    }
                }
            }
            if depth > 0 {
                break;
            }
        }
        let lyrics = re!(r#"(?is)<div[^>]*data-exclude-from-selection="true"[^>]*>.*?</div>"#).replace_all(&lyrics, "");
        let lyrics = re!(r"(?i)<br\s*/?>").replace_all(&lyrics, "\n");
        let text = decode_xml_entities(&re!(r"<[^>]+>").replace_all(&lyrics, ""));
        // Section headers like [Verse 1] go; [Instrumental], [Intro] and the like stay
        let text = re!(r"\[[^\]]*\]").replace_all(&text, |c: &Captures| {
            let inner = c[0][1..].to_lowercase();
            let keep = ["instrumental", "music", "intro", "outro", "solo"].iter().any(|w| inner.strip_prefix(w).is_some_and(|r| !r.starts_with(|ch: char| ch.is_ascii_alphanumeric() || ch == '_')));
            if keep { c[0].to_string() } else { String::new() }
        });
        let text = re!(r"\n{3,}").replace_all(&text, "\n\n");
        let kept: Vec<&str> = text
            .split('\n')
            .map(str::trim)
            .filter(|l| {
                !l.is_empty()
                    && !re!(r"(?i)Read More").is_match(l)
                    && !re!(r"(?i)\b(?:Contributors|Translations|Romanization)\b").is_match(l)
                    && !re!(r"(?i)(?:Lyrics|Текст песни)\s*$").is_match(l)
                    && !(re!(r"(?i)\b(?:Lyrics|Текст песни)\b").is_match(l) && l.chars().count() > 40)
                    && !re!(r"(?i)^You might also like$").is_match(l)
                    && !re!(r"(?i)^\d*\s*Embed$").is_match(l)
            })
            .collect();
        let joined = kept.join("\n");
        let mut clean = re!(r"(?i)^[^\n]*\b(?:Lyrics|Текст песни)\b[^\n]*\n+").replace(joined.trim(), "").trim().to_string();
        let split: Vec<&str> = clean.split('\n').collect();
        if split.len() >= 8 {
            let half = split.len() / 2;
            let (a, b) = (split[..half].join("\n"), split[half..].join("\n"));
            if a.trim() == b.trim() {
                clean = a.trim().to_string();
            }
        }
        clean
    }

    // ---------- Providers: each returns its candidates, none on any failure ----------

    /// Drops credit lines ("Lyrics by：…", "作词 : …") and a leading "Title - Artist" line, as Kugou, QQ and
    /// Netease send them (Riff drops only 作词/作曲/制作人).
    pub fn drop_credits(lines: Vec<Line>, title: &str) -> Vec<Line> {
        let credit = re!(r"(?i)^\s*(?:作词|作曲|编曲|制作人|监制|混音|母带|和声|词|曲|lyrics?(?: by)?|lyricist|composed(?: by)?|composer|written(?: by)?|writers?|produced(?: by)?|producers?|arranged(?: by)?|arranger|mix(?:ed|ing)?(?: by)?|master(?:ed|ing)?(?: by)?|publisher|op|sp)\s*[：:]");
        let t = normalize_lyric_meta(title);
        lines
            .into_iter()
            .enumerate()
            .filter(|(i, l)| !credit.is_match(&l.text) && !(*i < 2 && l.text.contains(" - ") && !t.is_empty() && normalize_lyric_meta(&l.text).contains(&t)))
            .map(|(_, l)| l)
            .collect()
    }

    /// Candidate from LRC or plain text, whichever exists.
    fn from_text(base: &Cand, synced: &str, plain: &str) -> Option<Cand> {
        let lines = if re!(r"\[\d+:\d+").is_match(synced) { drop_credits(parse_lrc(synced, base.dur), &base.title) } else { vec![] };
        if lines.len() >= 3 {
            let all_words = lines.iter().all(|l| l.words.is_some());
            let lines = if all_words { lines } else { lines.into_iter().map(|l| Line { words: None, ..l }).collect() };
            return Some(Cand { sync: if all_words { Timing::Word } else { Timing::Line }, lines, ..base.clone() });
        }
        // Musixmatch's "******* This Lyrics is NOT for Commercial use" footer
        let plain = re!(r"(?s)\n?\*{7}.*$").replace(plain, "").trim().to_string();
        (!plain.is_empty()).then(|| Cand { sync: Timing::None, lines: vec![], plain: Some(plain), ..base.clone() })
    }

    fn word_cand(base: &Cand, lines: Vec<Line>) -> Option<Cand> {
        let lines = drop_credits(lines, &base.title);
        (lines.len() >= 3).then(|| Cand { sync: Timing::Word, lines, ..base.clone() })
    }

    const LRCLIB: &str = "https://lrclib.net/api";
    const LRCLIB_HEADERS: &[(&str, &str)] = &[("User-Agent", "MuzicStream lyrics source (https://github.com/eierman324/MuzicStream)")];

    fn lrclib_cand(item: &Value) -> Option<Cand> {
        let title = s(or(&item["trackName"], &item["name"]));
        let base = Cand::new("lrclib", title, s(&item["artistName"]), num0(&item["duration"]));
        if truthy(&item["instrumental"]) {
            return Some(Cand { instrumental: true, ..base });
        }
        let words = item["lyricsfile"].as_str().map(parse_lyricsfile).unwrap_or_default();
        word_cand(&base, words).or_else(|| from_text(&base, s(&item["syncedLyrics"]), s(&item["plainLyrics"])))
    }

    /// lrclib: exact lookup (strict match, also tells instrumental) and searches (handleLyricsCandidates).
    async fn lrclib(_q: &Query, clean: &str, clean_artist: &str) -> Vec<Cand> {
        let (t, a) = (enc(clean), enc(clean_artist));
        let urls = [
            format!("{LRCLIB}/get?track_name={t}&artist_name={a}"),
            format!("{LRCLIB}/search?track_name={t}&artist_name={a}"),
            format!("{LRCLIB}/search?q={}", enc(format!("{clean_artist} {clean}").trim())),
        ];
        let (exact, l1, l2) = futures_util::join!(fetch_value(&urls[0], LRCLIB_HEADERS), fetch_value(&urls[1], LRCLIB_HEADERS), fetch_value(&urls[2], LRCLIB_HEADERS));
        let mut out = Vec::new();
        if exact.is_object() && is_strict_match(clean, clean_artist, s(or(&exact["trackName"], &exact["name"])), s(&exact["artistName"])) {
            out.extend(lrclib_cand(&exact));
        }
        let mut seen: Vec<Value> = if truthy(&exact["id"]) { vec![exact["id"].clone()] } else { vec![] };
        // Parsing costs CPU time (Cloudflare: 10 ms on the free plan): only matching songs, 8 per search (Riff takes all)
        for item in [&l1, &l2].into_iter().flat_map(|l| arr(l).iter().take(8)) {
            if truthy(item) && !truthy(&item["instrumental"]) && !seen.contains(&item["id"]) && is_loose_match(clean, clean_artist, s(&item["trackName"]), s(&item["artistName"])) {
                seen.push(item["id"].clone());
                out.extend(lrclib_cand(item));
            }
        }
        out
    }

    const MXM: &str = "https://apic-desktop.musixmatch.com/ws/1.1";
    static MXM_TOKEN: std::sync::Mutex<Option<(String, u64)>> = std::sync::Mutex::new(None);

    async fn musixmatch_token() -> String {
        if let Some((v, until)) = MXM_TOKEN.lock().unwrap().clone() {
            if until > now() {
                return v;
            }
        }
        let t = s(&fetch_value(&format!("{MXM}/token.get?app_id=web-desktop-app-v1.0"), &[]).await["message"]["body"]["user_token"]).to_string();
        // Musixmatch answers blocked clients with an all-zero token and made-up lyrics: ask again in an hour
        let decoy = t.chars().all(|c| c == '0');
        let value = if decoy { String::new() } else { t };
        *MXM_TOKEN.lock().unwrap() = Some((value.clone(), now() + if decoy { 3600 } else { DAY }));
        value
    }

    /// Musixmatch: one macro call for word (richsync), line (subtitles) and plain lyrics.
    async fn musixmatch(q: &Query, clean: &str, clean_artist: &str) -> Vec<Cand> {
        let token = match &q.mxm_token {
            Some(t) => t.clone(),
            None => musixmatch_token().await,
        };
        if token.is_empty() {
            return vec![];
        }
        let auth = format!("app_id=web-desktop-app-v1.0&usertoken={}", enc(&token));
        let dur = if q.dur > 0.0 { format!("&q_duration={}", q.dur) } else { String::new() };
        let data = fetch_value(&format!("{MXM}/macro.subtitles.get?format=json&namespace=lyrics_richsynched&subtitle_format=lrc&{auth}&q_track={}&q_artist={}{dur}", enc(clean), enc(clean_artist)), &[]).await;
        let mac = &data["message"]["body"]["macro_calls"];
        let track = &mac["matcher.track.get"]["message"]["body"]["track"];
        if !track.is_object() || !is_strict_match(clean, clean_artist, s(&track["track_name"]), s(&track["artist_name"])) {
            return vec![];
        }
        if q.dur > 0.0 && truthy(&track["track_length"]) && (num(&track["track_length"]) - q.dur).abs() > 8.0 {
            return vec![];
        }
        let base = Cand::new("musixmatch", s(&track["track_name"]), s(&track["artist_name"]), num0(&track["track_length"]));
        let mut rich = s(&mac["track.richsync.get"]["message"]["body"]["richsync"]["richsync_body"]).to_string();
        if rich.is_empty() && truthy(&track["has_richsync"]) && truthy(&track["commontrack_id"]) {
            let url = format!("{MXM}/track.richsync.get?format=json&{auth}&commontrack_id={}", enc(&vs(&track["commontrack_id"])));
            rich = s(&fetch_value(&url, &[]).await["message"]["body"]["richsync"]["richsync_body"]).to_string();
        }
        let synced = s(&mac["track.subtitles.get"]["message"]["body"]["subtitle_list"][0]["subtitle"]["subtitle_body"]);
        let plain = s(&mac["track.lyrics.get"]["message"]["body"]["lyrics"]["lyrics_body"]);
        word_cand(&base, parse_richsync(&rich)).or_else(|| from_text(&base, synced, plain)).into_iter().collect()
    }

    fn provider_name(raw: &str) -> &'static str {
        let v = raw.to_lowercase();
        if v.contains("apple") {
            "apple-music"
        } else if v.contains("musixmatch") {
            "musixmatch"
        } else if v.contains("spotify") {
            "spotify"
        } else {
            "lyricsplus"
        }
    }

    /// LyricsPlus (Apple, Musixmatch and Spotify word lyrics behind a public proxy): TTML or syllable JSON (fetchLyricsPlusWords).
    async fn lyrics_plus(q: &Query, clean: &str, clean_artist: &str) -> Vec<Cand> {
        let album = q.album.as_deref().map(|a| format!("&album={}", enc(a))).unwrap_or_default();
        let dur = if q.dur > 0.0 { format!("&duration={}", q.dur.round()) } else { String::new() };
        let query = format!("title={}&artist={}{album}{dur}&source=apple,lyricsplus,musixmatch,spotify,musixmatch-word", enc(clean), enc(clean_artist));
        for host in ["https://lyricsplus.prjktla.workers.dev", "https://lyrics-plus-backend.vercel.app"] {
            let data = fetch_value(&format!("{host}/v2/lyrics/get?{query}"), &[]).await;
            if !truthy(&data) {
                continue;
            }
            let meta = &data["metadata"];
            if truthy(&meta["title"]) && truthy(&meta["artist"]) && !is_loose_match(clean, clean_artist, s(&meta["title"]), s(&meta["artist"])) {
                continue;
            }
            let title = if truthy(&meta["title"]) { s(&meta["title"]) } else { clean };
            let artist = if truthy(&meta["artist"]) { s(&meta["artist"]) } else { clean_artist };
            let base = Cand::new(provider_name(s(or(&meta["source"], &data["source"]))), title, artist, q.dur);
            if let Some(ttml) = data["ttml"].as_str().filter(|t| t.contains("<p")) {
                if let Some(c) = word_cand(&base, parse_ttml(ttml)) {
                    return vec![c];
                }
            }
            if let Some(items) = data["lyrics"].as_array() {
                let lines = items.iter().map(|item| {
                    let (st, d) = (num(&item["time"]) / 1000.0, num(&item["duration"]) / 1000.0);
                    if st.is_nan() || arr(&item["syllabus"]).is_empty() {
                        return None;
                    }
                    let tokens = arr(&item["syllabus"])
                        .iter()
                        .filter(|x| truthy(x) && !truthy(&x["isBackground"]) && x["text"].is_string())
                        .map(|x| {
                            let ts = if num(&x["time"]).is_nan() { st } else { num(&x["time"]) / 1000.0 };
                            let sd = num(&x["duration"]) / 1000.0;
                            token(s(&x["text"]), ts, if sd > 0.0 { ts + sd } else { ts + 0.25 })
                        })
                        .collect();
                    let words = merge_syllable_tokens(tokens);
                    let last = words.last()?.end;
                    line_of(words, st, (if d > 0.0 { st + d } else { st + 3.0 }).max(last))
                });
                if let Some(c) = word_cand(&base, at_least3(lines)) {
                    return vec![c];
                }
            }
        }
        vec![]
    }

    /// Apple Music TTML from the AMLL TTML database, found through the iTunes search (fetchAmllTtmlWords).
    async fn amll(q: &Query, clean: &str, clean_artist: &str) -> Vec<Cand> {
        let res = fetch_value(&format!("https://itunes.apple.com/search?term={}&entity=song&limit=6", enc(format!("{clean_artist} {clean}").trim())), &[]).await;
        let Some(m) = arr(&res["results"]).iter().find(|i| {
            truthy(&i["trackId"])
                && is_loose_match(clean, clean_artist, s(&i["trackName"]), s(&i["artistName"]))
                && !(q.dur > 0.0 && truthy(&i["trackTimeMillis"]) && (num(&i["trackTimeMillis"]) / 1000.0 - q.dur).abs() > 8.0)
        }) else {
            return vec![];
        };
        let id = vs(&m["trackId"]);
        for url in [format!("https://cdn.jsdelivr.net/gh/Steve-xmh/amll-ttml-db@main/am-lyrics/{id}.ttml"), format!("https://raw.githubusercontent.com/Steve-xmh/amll-ttml-db/main/am-lyrics/{id}.ttml")] {
            let Some(xml) = fetch_text(&url, &[]).await else { continue };
            let base = Cand::new("apple-music", s(&m["trackName"]), s(&m["artistName"]), or0(num(&m["trackTimeMillis"]) / 1000.0));
            return word_cand(&base, parse_ttml(&xml)).into_iter().collect();
        }
        vec![]
    }

    const QQ: &[(&str, &str)] = &[("Referer", "https://y.qq.com/")];

    fn b64(text: &str) -> Option<String> {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD.decode(text.trim()).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// QQ Music: QRC/YRC word lyrics, else its LRC (fetchQQMusicWords).
    async fn qq_music(q: &Query, clean: &str, clean_artist: &str) -> Vec<Cand> {
        let sj = fetch_value(&format!("https://c.y.qq.com/soso/fcgi-bin/client_search_cp?w={}&format=json&n=6", enc(format!("{clean_artist} {clean}").trim())), QQ).await;
        let Some(song) = arr(&sj["data"]["song"]["list"]).iter().find(|x| {
            let singers = arr(&x["singer"]).iter().map(|a| s(&a["name"])).collect::<Vec<_>>().join(" ");
            truthy(&x["songmid"])
                && is_strict_match(clean, clean_artist, s(&x["songname"]), &singers)
                && !(q.dur > 0.0 && truthy(&x["interval"]) && (num(&x["interval"]) - q.dur).abs() > 6.0)
        }) else {
            return vec![];
        };
        let lj = fetch_value(&format!("https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={}&format=json&nobase64=1", enc(&vs(&song["songmid"]))), QQ).await;
        let mut raw = s(&lj["lyric"]).to_string();
        if !raw.is_empty() && !re!(r"[\[\(]\d+").is_match(&raw) {
            raw = b64(&raw).unwrap_or(raw);
        }
        let raw = decode_xml_entities(&raw);
        let artist = song["singer"][0]["name"].as_str().unwrap_or(clean_artist);
        let base = Cand::new("qqmusic", s(&song["songname"]), artist, num0(&song["interval"]));
        let words = parse_qrc(&raw);
        let words = if words.is_empty() { parse_yrc(&raw) } else { words };
        word_cand(&base, words).or_else(|| from_text(&base, &raw, "")).into_iter().collect()
    }

    const KRC_KEY: [u8; 16] = [64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105];

    /// Kugou KRC: base64, 4 header bytes, XOR key, zlib (fetchKugouWords).
    pub fn decode_krc(content: &str) -> Option<String> {
        use base64::Engine;
        let mut enc = base64::engine::general_purpose::STANDARD.decode(content.trim()).ok()?;
        let body = enc.get_mut(4..)?;
        for (i, b) in body.iter_mut().enumerate() {
            *b ^= KRC_KEY[i % 16];
        }
        let out = miniz_oxide::inflate::decompress_to_vec_zlib(body).ok()?;
        let text = String::from_utf8_lossy(&out);
        Some(text.strip_prefix('\u{FEFF}').unwrap_or(&text).to_string())
    }

    /// Kugou: word lyrics (KRC), else its LRC (fetchKugouWords, fetchKugouLyrics).
    async fn kugou(q: &Query, clean: &str, clean_artist: &str) -> Vec<Cand> {
        let url = format!("https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword={}&duration={}&hash=", enc(&format!("{clean_artist} - {clean}")), (q.dur * 1000.0).round());
        let res = fetch_value(&url, &[]).await;
        let part = |c: &Value, i: usize| s(&c["filename"]).split('-').nth(i).unwrap_or("").to_string();
        let Some(c) = arr(&res["candidates"]).iter().find(|c| {
            let title = if truthy(&c["song"]) { s(&c["song"]).to_string() } else if truthy(&c["songname"]) { s(&c["songname"]).to_string() } else { part(c, 1) };
            let artist = if truthy(&c["singer"]) { s(&c["singer"]).to_string() } else if truthy(&c["singername"]) { s(&c["singername"]).to_string() } else { part(c, 0) };
            truthy(&c["id"]) && truthy(&c["accesskey"]) && is_strict_match(clean, clean_artist, &title, &artist)
        }) else {
            return vec![];
        };
        let base = Cand::new("kugou", clean, clean_artist, or0(num(&c["duration"]) / 1000.0));
        let (id, key) = (vs(&c["id"]), vs(&c["accesskey"]));
        let dl = |fmt: &'static str| fetch_value_owned(format!("https://lyrics.kugou.com/download?ver=1&client=pc&id={id}&accesskey={key}&fmt={fmt}&charset=utf8"));
        let words = decode_krc(s(&dl("krc").await["content"])).map(|t| parse_krc(&t)).unwrap_or_default();
        if !words.is_empty() {
            return word_cand(&base, words).into_iter().collect();
        }
        let lrc = dl("lrc").await;
        match s(&lrc["content"]) {
            "" => vec![],
            content => b64(content).and_then(|t| from_text(&base, &t, "")).into_iter().collect(),
        }
    }

    async fn fetch_value_owned(url: String) -> Value {
        fetch_value(&url, &[]).await
    }

    const NETEASE: &[(&str, &str)] = &[("Referer", "https://music.163.com")];

    /// Netease: YRC word lyrics, else its LRC, in one lyric request (fetchNetEaseWords, fetchNeteaseLyrics).
    async fn netease(q: &Query, clean: &str, clean_artist: &str) -> Vec<Cand> {
        let query = format!("{} {}", q.title, q.artist);
        let query = re!(r"(?i)\s*[\(\[]feat(?:\.|uring)[^)\]]*[\)\]]").replace_all(&query, "");
        let query = re!(r"(?i)\s*feat\.[^\s]+").replace_all(&query, "");
        let query = re!(r"(?i)\s*-\s*remaster(ed)?(\s*\d+)?").replace_all(&query, "");
        let query = collapse(&re!(r"(?i)\s*[\(\[]live[^)\]]*[\)\]]").replace_all(&query, ""));
        let sj = fetch_value(&format!("https://music.163.com/api/search/get?s={}&type=1&limit=5", enc(&query)), NETEASE).await;
        let length = |x: &Value| num0(or(&x["dt"], &x["duration"])) / 1000.0;
        let Some(song) = arr(&sj["result"]["songs"]).iter().find(|x| {
            let artists = arr(or(&x["artists"], &x["ar"])).iter().map(|a| s(&a["name"])).collect::<Vec<_>>().join(" ");
            truthy(x) && is_strict_match(clean, clean_artist, s(&x["name"]), &artists) && !(q.dur > 0.0 && (length(x) - q.dur).abs() > 4.0)
        }) else {
            return vec![];
        };
        if !truthy(&song["id"]) {
            return vec![];
        }
        let lj = fetch_value(&format!("https://music.163.com/api/song/lyric?id={}&lv=1&kv=1&tv=-1&yv=1", vs(&song["id"])), NETEASE).await;
        let base = Cand::new("netease", s(&song["name"]), clean_artist, length(song));
        let lrc = s(&lj["lrc"]["lyric"]);
        word_cand(&base, parse_yrc(s(&lj["yrc"]["lyric"]))).or_else(|| from_text(&base, lrc, lrc)).into_iter().collect()
    }

    const GENIUS: &[(&str, &str)] = &[
        ("Accept", "application/json, text/plain, */*"),
        ("Referer", "https://genius.com/"),
        ("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"),
    ];

    /// Genius: plain lyrics of the first 2 matching songs (fetchGeniusCandidates; Riff takes 3).
    async fn genius(_q: &Query, clean: &str, clean_artist: &str) -> Vec<Cand> {
        let data = fetch_value(&format!("https://genius.com/api/search/multi?q={}", enc(format!("{clean} {clean_artist}").trim())), GENIUS).await;
        let mut hits: Vec<&Value> = Vec::new();
        for h in arr(&data["response"]["sections"]).iter().flat_map(|sec| arr(&sec["hits"])) {
            let r = &h["result"];
            if hits.len() >= 2 || !s(&r["url"]).ends_with("-lyrics") || truthy(&r["instrumental"]) || hits.iter().any(|x| x["url"] == r["url"]) {
                continue;
            }
            if is_loose_match(clean, clean_artist, s(&r["title"]), s(or(&r["primary_artist"]["name"], &r["artist_names"]))) {
                hits.push(r);
            }
        }
        let html_headers = [GENIUS[1], GENIUS[2], ("Accept", "text/html")];
        let pages = futures_util::future::join_all(hits.iter().map(|r| fetch_text(s(&r["url"]), &html_headers))).await;
        hits.iter()
            .zip(pages)
            .filter_map(|(r, html)| {
                let plain = extract_genius_lyrics(&html?);
                (!plain.is_empty()).then(|| Cand { plain: Some(plain), ..Cand::new("genius", s(&r["title"]), s(or(&r["primary_artist"]["name"], &r["artist_names"])), 0.0) })
            })
            .collect()
    }

    // ---------- Ranking and answer ----------

    /// Riff's provider order (word tier 1, word tier 2, line, plain), used when the scores are equal; lrclib moved
    /// up before the Chinese providers, as it now has word timing too and its metadata is exact.
    pub const PROVIDER_ORDER: &[&str] = &["lyricsplus", "apple-music", "spotify", "musixmatch", "lrclib", "qqmusic", "kugou", "netease", "genius"];

    /// Ranked candidates, different lyrics texts only; none for instrumentals.
    /// About 20 subrequests in all (Cloudflare allows 50): providers run in parallel, each request gives up after 6 s.
    pub async fn lyrics_candidates(q: &Query) -> Vec<Cand> {
        if q.title.is_empty() || is_instrumental(&q.title, &q.artist) {
            return vec![];
        }
        let (t, a) = clean_lyrics_search_metadata(&q.title, &q.artist);
        let (t, a) = (t.as_str(), a.as_str());
        let found = futures_util::join!(lyrics_plus(q, t, a), amll(q, t, a), musixmatch(q, t, a), qq_music(q, t, a), kugou(q, t, a), netease(q, t, a), lrclib(q, t, a), genius(q, t, a));
        let all = [found.0, found.1, found.2, found.3, found.4, found.5, found.6, found.7].concat();
        if all.iter().any(|c| c.instrumental) {
            return vec![];
        }
        rank(all, q.dur, t, a)
    }

    fn tier(t: Timing) -> u8 {
        match t {
            Timing::Word => 2,
            Timing::Line => 1,
            Timing::None => 0,
        }
    }

    /// Word sync before line sync before plain; within a tier the score, then the provider order. Same text once.
    pub fn rank(all: Vec<Cand>, dur: f64, clean_title: &str, clean_artist: &str) -> Vec<Cand> {
        let order = |p: &str| PROVIDER_ORDER.iter().position(|x| *x == p).map_or(99, |i| i + 1);
        let mut scored: Vec<(i64, Cand)> = all.into_iter().filter(|c| is_loose_match(clean_title, clean_artist, &c.title, &c.artist)).map(|c| (rank_score(&c, dur, clean_title, clean_artist), c)).collect();
        scored.sort_by(|(sa, a), (sb, b)| tier(b.sync).cmp(&tier(a.sync)).then(sb.cmp(sa)).then(order(&a.provider).cmp(&order(&b.provider))));
        let mut seen = std::collections::HashSet::new();
        scored.into_iter().map(|x| x.1).filter(|c| {
            let fp = fingerprint(c);
            !fp.is_empty() && seen.insert(fp)
        }).collect()
    }

    fn ms(secs: f64) -> i64 {
        (secs * 1000.0).round() as i64
    }

    /// API answer (SOURCE-API.md, `lyrics`): times in ms; word texts carry their trailing space, so they add up to the line.
    pub fn lyrics_answer(c: &Cand, n: usize, count: usize) -> Value {
        let sync = match c.sync {
            Timing::Word => "word",
            Timing::Line => "line",
            Timing::None => "none",
        };
        let mut out = json!({ "provider": c.provider, "sync": sync, "candidates": count, "n": n });
        if c.sync == Timing::None {
            let plain = c.plain.clone().unwrap_or_default();
            out["rtl"] = is_rtl_text(&plain).into();
            out["plain"] = plain.into();
            return out;
        }
        let lines: Vec<Value> = c
            .lines
            .iter()
            .map(|l| match l.words.as_ref().filter(|_| c.sync == Timing::Word) {
                None => json!({ "t": ms(l.start), "end": ms(l.end), "text": l.text }),
                Some(ws) => {
                    let words: Vec<Value> = ws
                        .iter()
                        .enumerate()
                        .map(|(i, w)| {
                            let gap = i < ws.len() - 1 && !w.text.chars().last().is_some_and(is_cjk_char);
                            json!({ "t": ms(w.start), "end": ms(w.end), "text": format!("{}{}", w.text, if gap { " " } else { "" }) })
                        })
                        .collect();
                    let text: String = words.iter().map(|w| s(&w["text"])).collect();
                    json!({ "t": ms(l.start), "end": ms(l.end), "text": text, "words": words })
                }
            })
            .collect();
        out["rtl"] = is_rtl_text(&lines.iter().map(|l| s(&l["text"])).collect::<Vec<_>>().join(" ")).into();
        out["lines"] = lines.into();
        out
    }

    /// Text for comparing names: lower case, no accents, letters and digits only.
    fn block_norm(text: &str) -> String {
        use unicode_normalization::UnicodeNormalization;
        let t: String = text.nfkd().collect();
        let t = re!(r"\p{M}").replace_all(&t, "").to_lowercase();
        re!(r"[^\p{L}\p{N}]").replace_all(&t, "").into_owned()
    }

    /// Whether `LYRICS_BLOCK` lists the song (`artist - title`; case, accents, spacing and punctuation ignored).
    pub fn lyrics_blocked(list: &str, title: &str, artist: &str) -> bool {
        let song = block_norm(&format!("{artist} - {title}"));
        list.split([';', '\n']).any(|e| !e.trim().is_empty() && block_norm(e) == song)
    }

    fn query_of(cx: &Ctx, want: &Value) -> Query {
        Query {
            title: s(&want["title"]).trim().to_string(),
            artist: primary_artist(want).trim().to_string(),
            album: Some(s(&want["album"]).trim().to_string()).filter(|a| !a.is_empty()),
            dur: want["duration"].as_f64().filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0),
            mxm_token: cx.var("MUSIXMATCH_TOKEN").map(String::from),
        }
    }

    fn cache_key(q: &Query) -> String {
        format!("lyrics:{}|{}|{}|{}", q.title, q.artist, q.album.as_deref().unwrap_or(""), q.dur.round()).to_lowercase()
    }

    fn not_found() -> Error {
        Error::new(404, "not found")
    }

    /// Answers of all candidates, best first. Found lyrics are kept a week, "none" a day; the list is kept so
    /// `n` pages through it without asking the providers again.
    /// shortcut: two requests for the same song at once both ask the providers; fine for one person's player.
    async fn answers(q: &Query) -> Result<Value> {
        let key = cache_key(q);
        memo(&key, DAY, || async {
            let found = memo(&format!("{key}|found"), 7 * DAY, || async {
                let list: Vec<Value> = lyrics_candidates(q).await.iter().map(|c| lyrics_answer(c, 0, 0)).collect();
                if list.is_empty() { Err(not_found()) } else { Ok(Value::Array(list)) }
            })
            .await;
            found.or_else(|e| if e.status == 404 { Ok(json!([])) } else { Err(e) })
        })
        .await
    }

    /// The `n`-th answer of the list.
    fn page(list: &[Value], n: usize) -> Result<Value> {
        let mut a = list.get(n).cloned().ok_or_else(not_found)?;
        a["candidates"] = list.len().into();
        a["n"] = n.into();
        Ok(a)
    }

    pub async fn lyrics(cx: &Ctx<'_>, want: &Value, n: usize) -> Result<Value> {
        let q = query_of(cx, want);
        if cx.var("LYRICS_BLOCK").is_some_and(|l| lyrics_blocked(l, &q.title, &q.artist)) {
            return Err(not_found());
        }
        page(arr(&answers(&q).await?), n)
    }

    // ---------- Catalog functions ----------

    pub fn manifest_extra(_cx: &Ctx) -> Value {
        json!({ "play": false })
    }

    pub async fn extra(_cx: &Ctx<'_>) -> Option<Result<Resp>> {
        None
    }

    pub async fn search(_cx: &Ctx<'_>, _q: &str) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn suggest(_cx: &Ctx<'_>, _q: &str) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn home(_cx: &Ctx<'_>) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn track(_cx: &Ctx<'_>, _id: &str) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn stream(_cx: &Ctx<'_>, _id: &str, _format: usize) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn album(_cx: &Ctx<'_>, _id: &str) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn artist(_cx: &Ctx<'_>, _id: &str) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn playlist(_cx: &Ctx<'_>, _id: &str) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn radio(_cx: &Ctx<'_>, _id: &str) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn import(_cx: &Ctx<'_>, _link: &str) -> Result<Value> {
        Err(Error::unsupported())
    }

    pub async fn lookup(_cx: &Ctx<'_>, _want: &Value) -> Result<Option<Value>> {
        Err(Error::unsupported())
    }

    // Lyrics parsers, matching and ranking and the handler with small hand-made answers, no network.
    #[cfg(test)]
    mod tests {
        use super::*;
        use std::collections::HashMap;

        fn texts(lines: &[Line]) -> Vec<&str> {
            lines.iter().map(|l| l.text.as_str()).collect()
        }

        fn w(text: &str, start: f64, end: f64) -> Word {
            Word { text: text.into(), start, end }
        }

        #[test]
        fn lrc_line_ends_several_stamps_enhanced_word_tags() {
            let lines = parse_lrc("[ar:X]\n[00:01.00][00:09.00]Hello\n[00:05.50]\n[00:03.00]<00:03.00>Good <00:03.40>bye", 12.0);
            let got: Vec<(f64, f64, &str)> = lines.iter().map(|l| (l.start, l.end, l.text.as_str())).collect();
            assert_eq!(got, vec![(1.0, 3.0, "Hello"), (3.0, 5.5, "Good bye"), (9.0, 12.0, "Hello")]);
            assert_eq!(lines[1].words, Some(vec![w("Good", 3.0, 3.4), w("bye", 3.4, 5.5)]));
        }

        #[test]
        fn word_formats() {
            let three = |x: &str| [x, x, x].join("\n");
            let yaml = format!(
                "version: \"1.0\"\nlines:\n{}",
                three("- text: \"I been \"\n  start_ms: 1000\n  end_ms: 2000\n  words:\n  - text: \"I \"\n    start_ms: 1000\n    end_ms: 1200\n  - text: e\n    start_ms: 1200\n    end_ms: 1500\n  - text: \"nough \"\n    start_ms: 1500\n    end_ms: 2000")
            );
            assert_eq!(parse_lyricsfile(&yaml)[0], Line { start: 1.0, end: 2.0, text: "I enough".into(), words: Some(vec![w("I", 1.0, 1.2), w("enough", 1.2, 2.0)]) });
            assert_eq!(texts(&parse_qrc(&three("[1000,800]Hel(1000,200)lo (1200,100)world(1300,500)"))), ["Hello world"; 3]);
            let krc = three("[1000,800]<0,200,0>Hel<200,100,0>lo <300,500,0>world");
            assert_eq!(parse_krc(&krc)[0].words, Some(vec![w("Hello", 1.0, 1.3), w("world", 1.3, 1.8)]));
            let mut packed = miniz_oxide::deflate::compress_to_vec_zlib(krc.as_bytes(), 6);
            for (i, b) in packed.iter_mut().enumerate() {
                *b ^= KRC_KEY[i % 16];
            }
            use base64::Engine;
            let content = base64::engine::general_purpose::STANDARD.encode([b"krc1".to_vec(), packed].concat());
            assert_eq!(decode_krc(&content).as_deref(), Some(krc.as_str()));
            assert_eq!(texts(&parse_yrc(&format!("[0,500](0,500,0)作词：某人\n{}", three("[1000,800](1000,300,0)Hi (1300,500,0)there")))), ["Hi there"; 3]);
            let rich = serde_json::to_string(&[1, 2, 3].map(|ts| json!({ "ts": ts, "te": ts + 1, "l": [{ "c": "Hi", "o": 0 }, { "c": " ", "o": 0.3 }, { "c": "you", "o": 0.4 }] }))).unwrap();
            assert_eq!(parse_richsync(&rich)[1].words, Some(vec![w("Hi", 2.0, 2.3), w("you", 2.4, 3.0)]));
            let p = r#"<p begin="1.0"><span begin="1.0" end="1.2">Hel</span><span begin="1.2" end="1.5">lo</span> <span begin="00:01.6" end="2s">you</span><span ttm:role="x-bg"><span begin="2" end="3">(ooh)</span></span></p>"#;
            assert_eq!(
                parse_ttml(&format!("<tt><body>{p}{p}{p}</body></tt>"))[0],
                Line { start: 1.0, end: 2.0, text: "Hello you".into(), words: Some(vec![w("Hello", 1.0, 1.5), w("you", 1.6, 2.0)]) }
            );
        }

        #[test]
        fn genius_page() {
            let html = r#"<div data-lyrics-container="true"><div data-exclude-from-selection="true">12 Contributors</div>[Verse 1]<br/>Line &amp; one<br><i>Line two</i></div><div>x</div><div data-lyrics-container="true">[Chorus]<br>Line three</div>"#;
            assert_eq!(extract_genius_lyrics(html), "Line & one\nLine two\nLine three");
        }

        #[test]
        fn matching_and_cleanup_as_in_riff() {
            assert!(is_strict_match("Blinding Lights", "The Weeknd", "blinding lights", "THE WEEKND"));
            assert!(!is_strict_match("Blinding Lights", "The Weeknd", "NOKIA", "Drake"));
            assert!(is_loose_match("Blinding Lights", "The Weeknd", "Blinding Lights (Remix)", "The Weeknd & ROSALÍA"));
            assert!(!is_loose_match("Song (Instrumental)", "A", "Song (Instrumental)", "A"));
            assert_eq!(clean_lyrics_search_metadata("Bohemian Rhapsody - Remastered 2011", "Queen"), ("Bohemian Rhapsody".into(), "Queen".into()));
            assert_eq!(clean_lyrics_search_metadata("Song (feat. B) [Official Video]", "A").0, "Song");
        }

        fn cand(provider: &str, sync: Timing, text: &str, dur: f64, title: &str, artist: &str) -> Cand {
            let lines = if sync == Timing::None {
                vec![]
            } else {
                (0..3)
                    .map(|i| {
                        let i = i as f64;
                        let words = (sync == Timing::Word).then(|| vec![w(text, i, i + 0.5), w(&i.to_string(), i + 0.5, i + 1.0)]);
                        Line { start: i, end: i + 1.0, text: format!("{text} {i}"), words }
                    })
                    .collect()
            };
            let plain = (sync == Timing::None).then(|| format!("{text} 0\n{text} 1\n{text} 2"));
            Cand { lines, plain, sync, ..Cand::new(provider, title, artist, dur) }
        }

        fn c(provider: &str, sync: Timing, text: &str) -> Cand {
            cand(provider, sync, text, 200.0, "Song", "A")
        }

        #[test]
        fn ranking_word_line_plain_then_score_then_provider() {
            let all = vec![
                c("genius", Timing::None, "a"),
                c("lrclib", Timing::Line, "b"),
                cand("netease", Timing::Word, "c", 260.0, "Song", "A"),
                c("kugou", Timing::Word, "d"),
                c("lrclib", Timing::Word, "e"),
                c("qqmusic", Timing::Line, "b"),
                cand("lrclib", Timing::Line, "f", 200.0, "Other", "B"),
            ];
            let got: Vec<String> = rank(all, 200.0, "Song", "A").iter().map(|c| format!("{}:{}", c.provider, s(&lyrics_answer(c, 0, 0)["sync"]))).collect();
            assert_eq!(got, ["lrclib:word", "kugou:word", "netease:word", "lrclib:line", "genius:none"]);
        }

        #[test]
        fn answer_times_in_ms_words_add_up_plain_only_without_sync() {
            let a = lyrics_answer(&c("kugou", Timing::Word, "Hi"), 0, 2);
            assert_eq!((&a["provider"], &a["sync"], &a["candidates"], &a["n"], &a["rtl"]), (&json!("kugou"), &json!("word"), &json!(2), &json!(0), &json!(false)));
            assert_eq!(a["lines"][1], json!({ "t": 1000, "end": 2000, "text": "Hi 1", "words": [{ "t": 1000, "end": 1500, "text": "Hi " }, { "t": 1500, "end": 2000, "text": "1" }] }));
            assert_eq!(
                lyrics_answer(&c("genius", Timing::None, "مرحبا"), 1, 2),
                json!({ "provider": "genius", "sync": "none", "candidates": 2, "n": 1, "rtl": true, "plain": "مرحبا 0\nمرحبا 1\nمرحبا 2" })
            );
        }

        async fn get(path_query: &str, env: &[(&str, &str)], headers: &[(&str, &str)]) -> (Resp, Value) {
            let (path, query) = path_query.split_once('?').unwrap_or((path_query, ""));
            let req = Req {
                method: "GET".into(),
                path: path.into(),
                query: query.into(),
                headers: headers.iter().map(|(k, v)| (k.to_lowercase(), v.to_string())).collect(),
                origin: "http://x".into(),
                ..Default::default()
            };
            let env = Env::new(env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<HashMap<_, _>>());
            let resp = handle(req, &env).await;
            let body = match &resp.body {
                Body::Bytes(b) => serde_json::from_slice(b).unwrap_or(Value::Null),
                _ => Value::Null,
            };
            (resp, body)
        }

        fn header<'a>(r: &'a Resp, name: &str) -> Option<&'a str> {
            r.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
        }

        #[tokio::test]
        async fn manifest_lyrics_only_plays_nothing_password_flag_cors() {
            let (r, m) = get("/muzic.json", &[("SOURCE_CONTACT", "https://example.org/contact"), ("SOURCE_PASSWORD", "pw")], &[]).await;
            assert_eq!(r.status, 200);
            assert_eq!(header(&r, "Access-Control-Allow-Origin"), Some("*"));
            assert_eq!(
                m,
                json!({ "muzic": 1, "name": "Lyrics", "short": "LYR", "description": crate::manifest::DESCRIPTION, "auth": "password",
                    "features": ["lyrics"], "play": false, "contact": "https://example.org/contact" })
            );
            assert_eq!(get("/muzic.json", &[], &[]).await.1["auth"], "none");
            let pre = handle(Req { method: "OPTIONS".into(), path: "/lyrics".into(), ..Default::default() }, &Env::default()).await;
            assert_eq!(pre.status, 204);
            assert!(header(&pre, "Access-Control-Allow-Headers").is_some_and(|h| h.contains("Authorization")));
        }

        #[tokio::test]
        async fn lyrics_route_instrumentals_title_password() {
            assert_eq!(get("/lyrics?title=Song%20(Instrumental)&artist=A", &[], &[]).await.0.status, 404);
            assert_eq!(get("/lyrics", &[], &[]).await.0.status, 400);
            let pw = [("SOURCE_PASSWORD", "pw")];
            assert_eq!(get("/lyrics?title=x", &pw, &[]).await.0.status, 401);
            assert_eq!(get("/lyrics?title=x", &pw, &[("Authorization", "Bearer nope")]).await.0.status, 401);
            assert_eq!(get("/lyrics", &pw, &[("Authorization", "Bearer pw")]).await.0.status, 400);
        }

        #[tokio::test]
        async fn lyrics_route_pages_the_kept_list_with_cache_header() {
            let synced = "[00:01.00]Hello there\n[00:03.00]General Kenobi\n[00:05.00]You are a bold one";
            let item = json!({ "id": 1, "trackName": "Mock Song", "artistName": "Mock Band", "duration": 200, "syncedLyrics": synced, "plainLyrics": "x" });
            let list: Vec<Value> = rank(lrclib_cand(&item).into_iter().collect(), 200.0, "Mock Song", "Mock Band").iter().map(|c| lyrics_answer(c, 0, 0)).collect();
            // The kept list as the providers would have filled it, so no request leaves the test
            let q = Query { title: "Mock Song".into(), artist: "Mock Band".into(), dur: 200.0, ..Default::default() };
            memo(&cache_key(&q), DAY, || async { Ok(Value::Array(list)) }).await.unwrap();
            let (r, a) = get("/lyrics?title=Mock%20Song&artist=Mock%20Band&dur=200", &[], &[]).await;
            assert_eq!(r.status, 200);
            assert_eq!(header(&r, "Cache-Control"), Some("public, max-age=86400"));
            assert_eq!((&a["provider"], &a["sync"], &a["n"]), (&json!("lrclib"), &json!("line"), &json!(0)));
            assert_eq!(a["lines"][0], json!({ "t": 1000, "end": 3000, "text": "Hello there" }));
            let n = a["candidates"].as_u64().unwrap();
            assert_eq!(get(&format!("/lyrics?title=Mock%20Song&artist=Mock%20Band&dur=200&n={n}"), &[], &[]).await.0.status, 404);
        }

        #[tokio::test]
        async fn reported_lyrics_are_blocked() {
            let list = "Daft Punk - One More Time;\n  queen -  bohemian   rhapsody ";
            assert!(lyrics_blocked(list, "One More Time", "Daft Punk"));
            assert!(lyrics_blocked(list, "Bohemian Rhapsody", "Queen"));
            assert!(!lyrics_blocked(list, "Aerodynamic", "Daft Punk"));
            let (r, body) = get("/lyrics?title=One%20More%20Time&artist=Daft%20Punk", &[("LYRICS_BLOCK", "Daft Punk - One More Time")], &[]).await;
            assert_eq!(r.status, 404);
            assert_eq!(body, json!({ "error": "not found" }));
        }
    }
}

// ==== SHARED ====
// Everything from here to the end of the file is identical in every source.
// Edit it in sources/commons/commons.rs, then run `node sources/sync-shared.mjs`.

pub mod shared {
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::sync::Mutex;

    use crate::{catalog, manifest};

    // ---------- Errors ----------

    #[derive(Debug, Clone, PartialEq)]
    pub struct Error {
        pub status: u16,
        pub message: String,
    }

    impl Error {
        pub fn new(status: u16, message: impl Into<String>) -> Self {
            Error { status, message: message.into() }
        }
        pub fn not_found(what: &str) -> Self {
            Error::new(404, format!("{what} not found"))
        }
        pub fn bad_request(message: impl Into<String>) -> Self {
            Error::new(400, message)
        }
        pub fn upstream(message: impl Into<String>) -> Self {
            Error::new(502, message)
        }
        /// Endpoint or feature this source does not offer.
        pub fn unsupported() -> Self {
            Error::new(404, "unknown endpoint")
        }
    }

    impl std::fmt::Display for Error {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "{} {}", self.status, self.message)
        }
    }

    pub type Result<T> = std::result::Result<T, Error>;

    // ---------- Configuration ----------

    /// Environment variables every source understands.
    /// Every manifest says whether the source serves a folder; such a source reads it from `FOLDER`
    /// and cannot run as a Cloudflare Worker.
    const _: () = assert!(!(manifest::FOLDER && manifest::CLOUDFLARE), "a FOLDER source cannot run on Cloudflare");

    pub const SHARED_VARS: &[&str] = &["SOURCE_NAME", "SOURCE_SHORT", "SOURCE_CONTACT", "SOURCE_PASSWORD", "SIGNING_SECRET", "PUBLIC_URL"];

    #[derive(Debug, Clone, Default)]
    pub struct Env {
        vars: HashMap<String, String>,
    }

    impl Env {
        pub fn new(vars: HashMap<String, String>) -> Self {
            Env { vars }
        }
        /// A variable, `None` if unset or empty.
        pub fn var(&self, key: &str) -> Option<&str> {
            self.vars.get(key).map(String::as_str).filter(|v| !v.is_empty())
        }
        #[cfg(not(target_arch = "wasm32"))]
        pub fn from_process() -> Self {
            Env::new(std::env::vars().collect())
        }
    }

    // ---------- Request and response ----------

    #[derive(Debug, Clone, Default)]
    pub struct Req {
        /// Upper case, e.g. `GET`.
        pub method: String,
        pub path: String,
        /// Raw query string without `?`.
        pub query: String,
        /// Names in lower case.
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
        /// Scheme and host the request reached, e.g. `http://127.0.0.1:8080`.
        pub origin: String,
    }

    impl Req {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
        }
        pub fn param(&self, key: &str) -> Option<String> {
            self.query.split('&').filter_map(|p| p.split_once('=').or(Some((p, "")))).find(|(k, _)| pct_decode(k) == key).map(|(_, v)| pct_decode(&v.replace('+', " ")))
        }
        /// Decoded path segments without empty ones.
        pub fn segments(&self) -> Vec<String> {
            self.path.split('/').filter(|s| !s.is_empty()).map(pct_decode).collect()
        }
        /// Body as JSON, `{}` if empty or invalid.
        pub fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap_or_else(|_| json!({}))
        }
    }

    pub enum Body {
        Empty,
        Bytes(Vec<u8>),
        #[cfg(not(target_arch = "wasm32"))]
        Stream(axum::body::Body),
    }

    pub struct Resp {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: Body,
    }

    const CORS: &[(&str, &str)] = &[
        ("Access-Control-Allow-Origin", "*"),
        ("Access-Control-Allow-Headers", "Authorization, Content-Type, Range"),
        ("Access-Control-Allow-Methods", "GET, HEAD, POST, OPTIONS"),
        ("Access-Control-Expose-Headers", "Content-Length, Content-Range, Accept-Ranges"),
        ("Access-Control-Max-Age", "86400"),
    ];

    impl Resp {
        /// Empty response with CORS headers.
        pub fn new(status: u16) -> Self {
            Resp { status, headers: CORS.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), body: Body::Empty }
        }
        pub fn json(value: &Value) -> Self {
            Resp::json_status(200, value)
        }
        pub fn json_status(status: u16, value: &Value) -> Self {
            Resp::new(status)
                .header("Content-Type", "application/json; charset=utf-8")
                .header("Cache-Control", "no-store")
                .bytes(serde_json::to_vec(value).unwrap_or_default())
        }
        pub fn html(html: String) -> Self {
            Resp::new(200).header("Content-Type", "text/html; charset=utf-8").bytes(html.into_bytes())
        }
        pub fn error(e: &Error) -> Self {
            Resp::json_status(e.status, &json!({ "error": e.message }))
        }
        /// Sets a header, replacing one with the same name.
        pub fn header(mut self, name: &str, value: &str) -> Self {
            self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
            self.headers.push((name.to_string(), value.to_string()));
            self
        }
        pub fn bytes(mut self, body: Vec<u8>) -> Self {
            self.body = Body::Bytes(body);
            self
        }
        /// Lets clients cache the response for `secs` seconds.
        pub fn max_age(self, secs: u64) -> Self {
            self.header("Cache-Control", &format!("public, max-age={secs}"))
        }
    }

    /// Everything a catalog function may need about the current request.
    pub struct Ctx<'a> {
        pub env: &'a Env,
        pub req: &'a Req,
    }

    impl Ctx<'_> {
        pub fn var(&self, key: &str) -> Option<&str> {
            self.env.var(key)
        }
        pub fn password(&self) -> Option<&str> {
            self.var("SOURCE_PASSWORD")
        }
        /// Public base URL of this source (behind a proxy or tunnel: its HTTPS address).
        pub fn base_url(&self) -> String {
            if let Some(url) = self.var("PUBLIC_URL") {
                return url.trim_end_matches('/').to_string();
            }
            let first = |name: &str| self.req.header(name).and_then(|v| v.split(',').next()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
            // Cloudflare (also Quick Tunnels) sends the scheme but no X-Forwarded-Host: keep the Host then
            let proto = first("x-forwarded-proto").or_else(|| self.req.header("cf-visitor").filter(|v| v.contains("\"https\"")).map(|_| "https".into()));
            match (first("x-forwarded-host"), proto) {
                (Some(host), proto) => format!("{}://{host}", proto.unwrap_or_else(|| "https".into())),
                (None, Some(proto)) => {
                    let origin = self.req.origin.trim_end_matches('/');
                    origin.split_once("://").map_or_else(|| origin.to_string(), |(_, rest)| format!("{proto}://{rest}"))
                }
                (None, None) => self.req.origin.trim_end_matches('/').to_string(),
            }
        }
    }

    // ---------- Time ----------

    /// Seconds since the Unix epoch.
    pub fn now() -> u64 {
        #[cfg(target_arch = "wasm32")]
        {
            worker::Date::now().as_millis() / 1000
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
        }
    }

    // ---------- Password and signed links ----------

    /// Comparison in constant time.
    pub fn safe_eq(a: &str, b: &str) -> bool {
        a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }

    pub fn authorized(cx: &Ctx) -> bool {
        match cx.password() {
            None => true,
            Some(pw) => safe_eq(cx.req.header("authorization").unwrap_or("").strip_prefix("Bearer ").unwrap_or(""), pw),
        }
    }

    fn secret(cx: &Ctx) -> Vec<u8> {
        if let Some(s) = cx.var("SIGNING_SECRET") {
            return s.as_bytes().to_vec();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            static RANDOM: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
            RANDOM
                .get_or_init(|| {
                    let mut b = [0u8; 32];
                    getrandom::fill(&mut b).expect("random secret");
                    b
                })
                .to_vec()
        }
        #[cfg(target_arch = "wasm32")]
        {
            format!("muzic-link:{}", cx.password().unwrap_or("")).into_bytes()
        }
    }

    pub fn sign(cx: &Ctx, subject: &str, exp: u64) -> String {
        use base64::Engine;
        use hmac::{Hmac, Mac};
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(&secret(cx)).expect("HMAC accepts any key length");
        mac.update(format!("{subject}.{exp}").as_bytes());
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    }

    /// Query string (`?exp=…&sig=…`) for a link to `subject` valid for `ttl` seconds.
    /// Empty without a password: then links need no signature.
    pub fn signed_query(cx: &Ctx, subject: &str, ttl: u64) -> String {
        if cx.password().is_none() {
            return String::new();
        }
        let exp = now() + ttl;
        format!("?exp={exp}&sig={}", sign(cx, subject, exp))
    }

    /// Checks `exp` and `sig` of the current request for `subject`. Always true without a password.
    pub fn check_signature(cx: &Ctx, subject: &str) -> bool {
        if cx.password().is_none() {
            return true;
        }
        let exp = cx.req.param("exp").and_then(|e| e.parse::<u64>().ok()).unwrap_or(0);
        exp >= now() && safe_eq(&sign(cx, subject, exp), &cx.req.param("sig").unwrap_or_default())
    }

    // ---------- Cache ----------

    static CACHE: Mutex<Vec<(String, u64, Value)>> = Mutex::new(Vec::new());
    const CACHE_SIZE: usize = 1000;

    /// Result of `produce` for `key`, kept in memory for `ttl` seconds.
    pub async fn memo<F, Fut>(key: &str, ttl: u64, produce: F) -> Result<Value>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Value>>,
    {
        let t = now();
        if let Some((_, _, v)) = CACHE.lock().unwrap().iter().find(|(k, exp, _)| k == key && *exp > t) {
            return Ok(v.clone());
        }
        let value = produce().await?;
        let mut cache = CACHE.lock().unwrap();
        cache.retain(|(k, exp, _)| k != key && *exp > t);
        if cache.len() >= CACHE_SIZE {
            cache.remove(0);
        }
        cache.push((key.to_string(), t + ttl, value.clone()));
        Ok(value)
    }

    // ---------- Upstream requests ----------

    pub const USER_AGENT: &str = "MuzicStream-Source/1.0";

    fn host_of(url: &str) -> &str {
        url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or(url)
    }

    /// GET JSON from an upstream API, cached for an hour.
    pub async fn get_json(url: &str) -> Result<Value> {
        memo(url, 3600, || fetch_json("GET", url, &[], None)).await
    }

    /// POST JSON to an upstream API (not cached).
    pub async fn post_json(url: &str, headers: &[(&str, &str)], body: &Value) -> Result<Value> {
        fetch_json("POST", url, headers, Some(body)).await
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn client() -> &'static reqwest::Client {
        static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
        CLIENT.get_or_init(|| reqwest::Client::builder().user_agent(USER_AGENT).build().expect("HTTP client"))
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn fetch_json(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<Value> {
        let fail = |e: reqwest::Error| Error::upstream(format!("upstream {}: {e}", host_of(url)));
        let mut rb = if method == "POST" { client().post(url) } else { client().get(url) };
        rb = rb.header("Accept", "application/json");
        for (k, v) in headers {
            rb = rb.header(*k, *v);
        }
        if let Some(b) = body {
            rb = rb.header("Content-Type", "application/json").body(serde_json::to_vec(b).unwrap_or_default());
        }
        let res = rb.send().await.map_err(fail)?;
        if !res.status().is_success() {
            return Err(Error::upstream(format!("upstream {}: {}", res.status().as_u16(), host_of(url))));
        }
        let bytes = res.bytes().await.map_err(fail)?;
        serde_json::from_slice(&bytes).map_err(|e| Error::upstream(format!("upstream {}: {e}", host_of(url))))
    }

    #[cfg(target_arch = "wasm32")]
    async fn fetch_json(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<Value> {
        let fail = |e: worker::Error| Error::upstream(format!("upstream {}: {e}", host_of(url)));
        let h = worker::Headers::new();
        h.set("User-Agent", USER_AGENT).map_err(fail)?;
        h.set("Accept", "application/json").map_err(fail)?;
        for (k, v) in headers {
            h.set(k, v).map_err(fail)?;
        }
        let mut init = worker::RequestInit::new();
        if let Some(b) = body {
            h.set("Content-Type", "application/json").map_err(fail)?;
            init.with_method(worker::Method::Post).with_body(Some(serde_json::to_string(b).unwrap_or_default().into()));
        } else {
            init.with_method(worker::Method::Get).with_cf_properties(worker::CfProperties { cache_ttl: Some(3600), cache_everything: Some(true), ..Default::default() });
        }
        init.with_headers(h);
        let req = worker::Request::new_with_init(url, &init).map_err(fail)?;
        let mut res = worker::Fetch::Request(req).send().await.map_err(fail)?;
        if !(200..300).contains(&res.status_code()) {
            return Err(Error::upstream(format!("upstream {}: {}", res.status_code(), host_of(url))));
        }
        let _ = method;
        res.json::<Value>().await.map_err(fail)
    }

    // ---------- Text ----------

    /// Like JavaScript's `encodeURIComponent`.
    pub fn enc(s: &str) -> String {
        s.bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect()
    }

    /// Percent-decoding; invalid sequences stay as they are.
    pub fn pct_decode(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if b[i] == b'%' && i + 2 < b.len() {
                if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
            }
            out.push(b[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// HTML snippet (e.g. Commons metadata) to plain text.
    pub fn plain(html: &str) -> String {
        let mut s = String::with_capacity(html.len());
        let mut in_tag = false;
        for c in html.chars() {
            match c {
                '<' => in_tag = true,
                '>' if in_tag => {
                    in_tag = false;
                    s.push(' ');
                }
                _ if !in_tag => s.push(c),
                _ => {}
            }
        }
        if in_tag {
            // A lone "<" is text, not a tag.
            return collapse(&html.replace("&amp;", "&"));
        }
        let s = s.replace("&amp;", "&").replace("&quot;", "\"").replace("&#039;", "'").replace("&#39;", "'").replace("&nbsp;", " ");
        collapse(&s)
    }

    /// Collapses whitespace to single spaces and trims.
    pub fn collapse(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// "123.4", "2:03" or "1:02:03" in seconds.
    pub fn seconds(v: &str) -> Option<u64> {
        let v = v.trim();
        if v.is_empty() {
            return None;
        }
        let mut acc = 0.0f64;
        for part in v.split(':') {
            acc = acc * 60.0 + part.trim().parse::<f64>().ok()?;
        }
        acc.is_finite().then(|| acc.round() as u64)
    }

    /// Public domain (incl. PD mark) or CC0 only. Anything else, including a missing license, is not free.
    pub fn is_free(license: &str) -> bool {
        let s = license.trim().to_lowercase();
        s.contains("creativecommons.org/publicdomain/zero/")
            || s.contains("creativecommons.org/publicdomain/mark/")
            || ["cc0", "cc-zero", "public domain", "pd-"].iter().any(|p| s.starts_with(p))
            || s == "pd"
    }

    /// Codec name of the standard for a MIME type, `None` if the standard does not know it.
    pub fn codec_of(mime: &str) -> Option<&'static str> {
        Some(match mime.to_lowercase().as_str() {
            "audio/mpeg" | "audio/mp3" => "mp3",
            "audio/ogg" | "application/ogg" => "vorbis",
            "audio/opus" => "opus",
            "audio/flac" | "audio/x-flac" => "flac",
            "audio/mp4" | "audio/aac" => "aac",
            _ => return None,
        })
    }

    // ---------- Matching (docs/SOURCE-API.md, section 7; same rules as web/match.js) ----------

    const DROP: &[&str] = &["feat", "ft", "with", "official", "video", "audio", "lyric", "lyrics", "visualiser", "visualizer", "hd", "4k", "remaster", "remastered"];
    const KEEP: &[&str] = &["live", "remix", "mix", "edit", "acoustic", "instrumental", "version", "sped up", "slowed", "cover", "karaoke"];

    /// Whether `s` contains one of `words` as a whole word (ASCII word boundaries like JavaScript's `\b`).
    fn has_word(s: &str, words: &[&str]) -> bool {
        let is_word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        words.iter().any(|w| {
            s.match_indices(w).any(|(i, _)| !is_word(s[..i].chars().next_back()) && !is_word(s[i + w.len()..].chars().next()))
        })
    }

    /// Normalizes titles and artist names for comparison.
    pub fn norm(text: &str) -> String {
        use unicode_normalization::UnicodeNormalization;
        let s: String = text.to_lowercase().nfkd().filter(|c| !('\u{0300}'..='\u{036f}').contains(c)).collect();
        // Bracketed additions: keep versions, drop fluff, otherwise keep the content.
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some(open) = rest.find(['(', '[']) {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            match after.find([')', ']']) {
                Some(close) => {
                    let inner = &after[..close];
                    if has_word(inner, KEEP) || !has_word(inner, DROP) {
                        out.push_str(&format!(" {inner} "));
                    } else {
                        out.push(' ');
                    }
                    rest = &after[close + 1..];
                }
                None => {
                    out.push_str(&rest[open..open + 1]);
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        // " feat. …" up to the end goes.
        let cut = out.char_indices().filter(|(_, c)| c.is_whitespace()).map(|(i, c)| (i, i + c.len_utf8())).find(|&(_, after)| {
            let tail = &out[after..];
            ["featuring", "feat.", "feat", "ft.", "ft"].iter().any(|w| tail.starts_with(w) && tail[w.len()..].chars().next().is_some_and(char::is_whitespace))
        });
        if let Some((i, _)) = cut {
            out.truncate(i);
        }
        let out = out.replace('&', " and ");
        let out: String = out.chars().map(|c| if c.is_alphanumeric() || c == ' ' { c } else { ' ' }).collect();
        collapse(&out)
    }

    /// Name of the first artist of a track object (`artists` as objects or strings, or `artist`).
    pub fn primary_artist(t: &Value) -> String {
        let a = &t["artists"][0];
        a["name"].as_str().or(a.as_str()).or(t["artist"].as_str()).unwrap_or("").to_string()
    }

    /// Are `a` and `b` the same song?
    pub fn same_track(a: &Value, b: &Value) -> bool {
        let s = |v: &Value, k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        if let (Some(x), Some(y)) = (s(a, "isrc"), s(b, "isrc")) {
            return x.eq_ignore_ascii_case(&y);
        }
        if let (Some(x), Some(y)) = (s(a, "ytId"), s(b, "ytId")) {
            return x == y;
        }
        if norm(a["title"].as_str().unwrap_or("")) != norm(b["title"].as_str().unwrap_or("")) {
            return false;
        }
        if norm(&primary_artist(a)) != norm(&primary_artist(b)) {
            return false;
        }
        match (a["duration"].as_f64().filter(|d| *d > 0.0), b["duration"].as_f64().filter(|d| *d > 0.0)) {
            (Some(x), Some(y)) => (x - y).abs() <= 3.0,
            _ => true,
        }
    }

    // ---------- Routing ----------

    fn has(feature: &str) -> bool {
        manifest::FEATURES.contains(&feature)
    }

    fn manifest_json(cx: &Ctx) -> Value {
        let extra = catalog::manifest_extra(cx);
        let pick = |var: &str, key: &str, default: &str| -> Value {
            cx.var(var).map(Value::from).or_else(|| extra[key].as_str().map(Value::from)).unwrap_or_else(|| if default.is_empty() { Value::Null } else { default.into() })
        };
        let formats: Vec<Value> = manifest::FORMATS
            .iter()
            .map(|(codec, bitrate)| match bitrate {
                Some(b) => json!({ "codec": codec, "bitrate": b }),
                None => json!({ "codec": codec }),
            })
            .collect();
        let mut m = json!({
            "muzic": 1,
            "name": pick("SOURCE_NAME", "name", manifest::NAME),
            "short": pick("SOURCE_SHORT", "short", manifest::SHORT),
            "description": pick("", "description", manifest::DESCRIPTION),
            "auth": if cx.password().is_some() { "password" } else { "none" },
            "features": manifest::FEATURES,
            // `false`: the source only provides data (docs/SOURCE-API.md, section 4); may change at run time
            "play": extra["play"],
            "formats": formats,
            "contact": pick("SOURCE_CONTACT", "contact", ""),
        });
        if let Some(o) = m.as_object_mut() {
            o.retain(|_, v| !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty()));
        }
        m
    }

    fn info_page(cx: &Ctx) -> String {
        let m = manifest_json(cx);
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let name = esc(m["name"].as_str().unwrap_or(""));
        format!(
            "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{name} – MuzicStream source</title><style>body{{margin:0;min-height:100vh;display:grid;place-items:center;background:#192332;color:#e7eef6;font:18px/1.5 system-ui,sans-serif}}\
main{{max-width:560px;padding:32px;background:#243650;border-radius:13.5px;margin:16px}}h1{{color:#f0484e;font-size:24px;margin:0 0 8px}}\
code{{background:#121a26;padding:3px 8px;border-radius:6px;word-break:break-all}}p{{color:#c8d2df}}</style></head>\
<body><main><h1>{name}</h1><p>This is a <b>MuzicStream source</b>, not a website to browse.</p>\
<p>Add this address in MuzicStream under “Sources”:</p><p><code>{}</code></p>{}</main></body></html>",
            esc(&cx.base_url()),
            if cx.password().is_some() { "<p>This source is password protected.</p>" } else { "" }
        )
    }

    /// Answers one request according to docs/SOURCE-API.md.
    pub async fn handle(req: Req, env: &Env) -> Resp {
        if req.method == "OPTIONS" {
            return Resp::new(204);
        }
        if !matches!(req.method.as_str(), "GET" | "HEAD" | "POST") {
            return Resp::error(&Error::new(405, "method not allowed"));
        }
        let cx = Ctx { env, req: &req };
        match route(&cx).await {
            Ok(r) => r,
            Err(e) => {
                if e.status >= 500 {
                    eprintln!("{} {}: {}", req.method, req.path, e.message);
                }
                Resp::error(&e)
            }
        }
    }

    async fn route(cx: &Ctx<'_>) -> Result<Resp> {
        let path = cx.req.path.trim_end_matches('/');
        if path.is_empty() {
            return Ok(Resp::html(info_page(cx)));
        }
        if path == "/muzic.json" {
            return Ok(Resp::json(&manifest_json(cx)).max_age(300));
        }
        if let Some(r) = catalog::extra(cx).await {
            return r;
        }
        if !authorized(cx) {
            return Err(Error::new(401, "password missing or wrong"));
        }
        let seg = cx.req.segments();
        let id = seg.get(1).map(String::as_str).unwrap_or("");
        let post = cx.req.method == "POST";
        let need_post = || if post { Ok(()) } else { Err(Error::new(405, "use POST")) };
        let first = seg.first().map(String::as_str).unwrap_or("");
        if !has(first) && !matches!(first, "track" | "stream") {
            return Err(Error::unsupported());
        }
        let value = match first {
            "search" => {
                let q: String = cx.req.param("q").unwrap_or_default().trim().chars().take(200).collect();
                if q.is_empty() { json!({ "tracks": [], "albums": [], "artists": [], "playlists": [] }) } else { catalog::search(cx, &q).await? }
            }
            "suggest" => {
                let q: String = cx.req.param("q").unwrap_or_default().trim().chars().take(100).collect();
                return Ok(Resp::json(&json!({ "suggestions": catalog::suggest(cx, &q).await? })).max_age(3600));
            }
            "home" => return Ok(Resp::json(&json!({ "sections": catalog::home(cx).await? })).max_age(300)),
            "track" => catalog::track(cx, id).await?,
            "stream" => {
                need_post()?;
                let format = cx.req.json()["format"].as_u64().unwrap_or(0) as usize;
                catalog::stream(cx, id, format).await?
            }
            "album" => catalog::album(cx, id).await?,
            "artist" => catalog::artist(cx, id).await?,
            "playlist" => catalog::playlist(cx, id).await?,
            "radio" => json!({ "tracks": catalog::radio(cx, id).await? }),
            "lookup" => {
                need_post()?;
                json!({ "results": lookup(cx).await })
            }
            "lyrics" => {
                let p = |k: &str| cx.req.param(k).unwrap_or_default().trim().chars().take(200).collect::<String>();
                let want = json!({ "title": p("title"), "artists": [{ "name": p("artist") }], "album": p("album"),
                    "duration": p("dur").parse::<f64>().ok(), "isrc": p("isrc"), "link": p("link") });
                if p("title").is_empty() {
                    return Err(Error::bad_request("title is missing"));
                }
                return Ok(Resp::json(&catalog::lyrics(cx, &want, p("n").parse().unwrap_or(0)).await?).max_age(86400));
            }
            "import" => {
                let link = cx.req.param("link").unwrap_or_default();
                if link.is_empty() {
                    return Err(Error::bad_request("link is missing"));
                }
                catalog::import(cx, link.trim()).await?
            }
            _ => return Err(Error::unsupported()),
        };
        Ok(Resp::json(&value))
    }

    async fn lookup(cx: &Ctx<'_>) -> Vec<Value> {
        use futures_util::StreamExt;
        let body = cx.req.json();
        let wanted: Vec<Value> = body["tracks"].as_array().map(|a| a.iter().take(25).cloned().collect()).unwrap_or_default();
        futures_util::stream::iter(wanted)
            .map(|mut want| async move {
                if let Some(list) = want["artists"].as_array() {
                    want["artists"] = list.iter().map(|a| if a.is_string() { json!({ "name": a }) } else { a.clone() }).collect();
                }
                catalog::lookup(cx, &want).await.ok().flatten().unwrap_or(Value::Null)
            })
            .buffered(6)
            .collect()
            .await
    }

    // ---------- Start: Cloudflare Worker ----------

    #[cfg(target_arch = "wasm32")]
    const _: () = assert!(manifest::CLOUDFLARE, "this source cannot run as a Cloudflare Worker");

    #[cfg(target_arch = "wasm32")]
    pub async fn worker_fetch(mut req: worker::Request, env: worker::Env) -> worker::Result<worker::Response> {
        let url = req.url()?;
        let headers: Vec<(String, String)> = req.headers().entries().map(|(k, v)| (k.to_lowercase(), v)).collect();
        let method = req.method().to_string().to_uppercase();
        let body = if method == "POST" { req.bytes().await.unwrap_or_default() } else { Vec::new() };
        let mut vars = HashMap::new();
        for key in SHARED_VARS.iter().chain(manifest::VARS) {
            let value = env.var(key).map(|v| v.to_string()).or_else(|_| env.secret(key).map(|v| v.to_string()));
            if let Ok(v) = value {
                vars.insert(key.to_string(), v);
            }
        }
        let r = Req { method, path: url.path().to_string(), query: url.query().unwrap_or("").to_string(), headers, body, origin: url.origin().ascii_serialization() };
        let resp = handle(r, &Env::new(vars)).await;
        let out = match resp.body {
            Body::Empty => worker::Response::empty()?,
            Body::Bytes(b) => worker::Response::from_bytes(b)?,
        };
        let h = worker::Headers::new();
        for (k, v) in &resp.headers {
            h.set(k, v)?;
        }
        Ok(out.with_status(resp.status).with_headers(h))
    }

    // ---------- Start: local server ----------

    /// Serves this source on `listener` until the task is dropped.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn serve(listener: tokio::net::TcpListener, env: Env) -> std::io::Result<()> {
        use axum::body::to_bytes;
        let env = std::sync::Arc::new(env);
        let app = axum::Router::new().fallback(move |req: axum::extract::Request| {
            let env = env.clone();
            async move {
                let (parts, body) = req.into_parts();
                let headers: Vec<(String, String)> = parts.headers.iter().filter_map(|(k, v)| Some((k.as_str().to_lowercase(), v.to_str().ok()?.to_string()))).collect();
                let host = parts.headers.get("host").and_then(|h| h.to_str().ok()).unwrap_or("localhost").to_string();
                let r = Req {
                    method: parts.method.as_str().to_uppercase(),
                    path: parts.uri.path().to_string(),
                    query: parts.uri.query().unwrap_or("").to_string(),
                    headers,
                    body: to_bytes(body, 1 << 20).await.map(|b| b.to_vec()).unwrap_or_default(),
                    origin: format!("http://{host}"),
                };
                let resp = handle(r, &env).await;
                let mut b = axum::http::Response::builder().status(resp.status);
                for (k, v) in &resp.headers {
                    b = b.header(k, v);
                }
                let body = match resp.body {
                    Body::Empty => axum::body::Body::empty(),
                    Body::Bytes(v) => axum::body::Body::from(v),
                    Body::Stream(s) => s,
                };
                b.body(body).unwrap_or_default()
            }
        });
        axum::serve(listener, app).await
    }

    /// Standalone start: `PORT` (default `manifest::PORT`), `HOST` (default all interfaces; the desktop
    /// app sets 127.0.0.1) and all variables from the environment.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run() {
        let port: u16 = std::env::var("PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(manifest::PORT);
        let host = std::env::var("HOST").ok().filter(|h| !h.is_empty()).unwrap_or_else(|| "0.0.0.0".into());
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::bind((host.as_str(), port)).await.expect("bind port");
            eprintln!("MuzicStream source \"{}\" listening on port {port}", manifest::NAME);
            serve(listener, Env::from_process()).await.expect("server");
        });
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn is_free_accepts_pd_and_cc0_only() {
            for ok in ["Public domain", "CC0", "CC0 1.0", "PD-old", "pd", "http://creativecommons.org/publicdomain/zero/1.0/", "https://creativecommons.org/publicdomain/mark/1.0/"] {
                assert!(is_free(ok), "{ok}");
            }
            for no in ["CC BY 3.0", "CC BY-SA 4.0", "http://creativecommons.org/licenses/by/3.0/", "", "GFDL", "Copyrighted"] {
                assert!(!is_free(no), "{no}");
            }
        }

        #[test]
        fn seconds_parses_numbers_and_clock_times() {
            assert_eq!(seconds("123.6"), Some(124));
            assert_eq!(seconds("2:03"), Some(123));
            assert_eq!(seconds("1:02:03"), Some(3723));
            assert_eq!(seconds(""), None);
            assert_eq!(seconds("abc"), None);
        }

        #[test]
        fn plain_strips_html() {
            assert_eq!(plain("<bdi><a href=\"x\">Fr&eacute; Chopin</a></bdi> &amp; Co"), "Fr&eacute; Chopin & Co");
        }

        #[test]
        fn norm_and_same_track() {
            assert_eq!(norm("Café (Remastered 2011)"), "cafe");
            assert_eq!(norm("Song (Live) [Official Video]"), "song live");
            assert_eq!(norm("Song feat. Someone"), "song");
            assert_eq!(norm("Rock & Roll!"), "rock and roll");
            let a = json!({ "title": "Hello (Remastered)", "artists": [{ "name": "Adele" }], "duration": 295 });
            let b = json!({ "title": "Hello", "artists": ["ADELE"], "duration": 297 });
            let c = json!({ "title": "Hello", "artists": ["Adele"], "duration": 320 });
            assert!(same_track(&a, &b));
            assert!(!same_track(&a, &c));
            assert!(same_track(&json!({ "isrc": "gbbkS1500214" }), &json!({ "isrc": "GBBKS1500214", "title": "x" })));
        }

        #[test]
        fn encoding_round_trip() {
            assert_eq!(enc("a b/ü"), "a%20b%2F%C3%BC");
            assert_eq!(pct_decode("a%20b%2F%C3%BC"), "a b/ü");
            assert_eq!(pct_decode("100%"), "100%");
            let r = Req { query: "q=a+b%26c&x".into(), ..Default::default() };
            assert_eq!(r.param("q").as_deref(), Some("a b&c"));
            assert_eq!(r.param("x").as_deref(), Some(""));
        }

        #[test]
        fn signed_links() {
            let env = Env::new(HashMap::from([("SOURCE_PASSWORD".into(), "pw".into()), ("SIGNING_SECRET".into(), "s".into())]));
            let req = Req::default();
            let cx = Ctx { env: &env, req: &req };
            let q = signed_query(&cx, "song", 60);
            let req2 = Req { query: q.trim_start_matches('?').into(), ..Default::default() };
            let cx2 = Ctx { env: &env, req: &req2 };
            assert!(check_signature(&cx2, "song"));
            assert!(!check_signature(&cx2, "other"));
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[worker::event(fetch)]
pub async fn fetch(req: worker::Request, env: worker::Env, _ctx: worker::Context) -> worker::Result<worker::Response> {
    shared::worker_fetch(req, env).await
}

#[cfg(not(target_arch = "wasm32"))]
pub use shared::{Env, serve};

/// Entry point of the binary; unused in the library.
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub fn main() {
    shared::run();
}
