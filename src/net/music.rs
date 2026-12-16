//! Work music for the title page: the soundtrack / opening / ending of
//! THIS work only, matched precisely by original name + year + type.
//! No trusted match -> no rows -> the section stays hidden; generic
//! music is never shown. Method carried from the previous build,
//! re-verified live 2026-12-16:
//! - Anime: AnimeThemes (free, no key). Its REST API is deprecated and
//!   answered 503; the GraphQL endpoint answered live (search matched
//!   «One Piece» 1999 TV exactly, 73 themes with video+audio links).
//! - Movie/series: Tunefind's public page first (its API is paid; the
//!   page itself refused the probe connection, so it is best-effort),
//!   then iTunes Search (free, no key; verified live: the exact
//!   «Inception (Music from the Motion Picture)» album + track list).
//! Playback: AnimeThemes files play directly in libmpv; soundtrack
//! rows resolve through the ad-free YouTube path (title-verified),
//! with the iTunes 30s preview as an honest labelled fallback.

use super::{enc, get_json, get_text};
use crate::data::Title;
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Track {
    pub label: String,
    pub detail: String,
    /// Direct media URL, or `ytq:<query>` to resolve via YouTube.
    pub url: String,
    /// iTunes 30s preview URL when known (fallback, labelled as such).
    pub preview: String,
    pub artwork: String,
    pub source: String,
}

/// Lowercase alphanumerics only, for exact-name comparison.
pub fn norm(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

fn year_of(title: &Title) -> i32 {
    title
        .year
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

fn mostly_latin(s: &str) -> bool {
    let letters: Vec<char> = s.chars().filter(|c| c.is_alphabetic()).collect();
    !letters.is_empty()
        && letters.iter().filter(|c| c.is_ascii()).count() * 2 >= letters.len()
}

fn anime_like(title: &Title) -> bool {
    title.typ == "anime"
        || title.genres.iter().any(|g| {
            let g = g.to_lowercase();
            g.contains("anime") || g == "animation" || g.contains("أنمي")
        })
}

/// Resolve (original name, year, is_anime) for precise matching.
/// TMDB details with the owner's in-app key give the true original
/// title; otherwise the carried original / Latin name is used. An
/// Arabic-only name with no original cannot match precisely -> None.
fn identity(title: &Title, tmdb_key: &str) -> Option<(String, i32, bool)> {
    let mut name = String::new();
    let mut year = year_of(title);
    let mut anime = anime_like(title);
    if !tmdb_key.trim().is_empty() {
        if let Some((orig, y, is_anime)) = super::tmdb::original_info(tmdb_key, title) {
            name = orig;
            if y != 0 {
                year = y;
            }
            anime = anime || is_anime;
        }
    }
    if name.is_empty() {
        name = if !title.original.trim().is_empty() {
            title.original.trim().to_string()
        } else if mostly_latin(&title.name) {
            title.name.trim().to_string()
        } else {
            return None;
        };
    }
    if norm(&name).len() < 2 {
        return None;
    }
    Some((name, year, anime))
}

/// Fetch this work's music. Empty vec = no trusted match (hide the
/// section); the note names the source and match basis when rows exist.
pub fn work_music(title: &Title, tmdb_key: &str) -> (Vec<Track>, String) {
    let Some((name, year, anime)) = identity(title, tmdb_key) else {
        return (Vec::new(), String::new());
    };
    if anime {
        match anime_themes(&name, year, &title.typ) {
            Ok(rows) if !rows.is_empty() => {
                let note = format!(
                    "أوپنينق وإندينق «{name}» ({year}) من AnimeThemes — مطابقة بالاسم الأصلي والسنة والنوع، يُنقر للتشغيل"
                );
                return (rows, note);
            }
            Ok(_) => {}
            Err(e) => crate::log_stage(&format!("animethemes: {e}")),
        }
        // Western animation / no AnimeThemes entry: soundtrack path.
    }
    match soundtrack(&name, year, &title.typ) {
        Ok(rows) if !rows.is_empty() => {
            let source = rows[0].source.clone();
            let note = format!(
                "ساوند تراك «{name}» ({year}) من {source} — مطابقة بالاسم الأصلي والسنة والنوع، يُنقر للتشغيل بلا إعلانات"
            );
            (rows, note)
        }
        Ok(_) => (Vec::new(), String::new()),
        Err(e) => {
            crate::log_stage(&format!("soundtrack: {e}"));
            (Vec::new(), String::new())
        }
    }
}

// ---------------- AnimeThemes (GraphQL) ----------------

fn graphql(query: &str, variables: Value) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .http_status_as_error(false)
        .user_agent(super::UA)
        .build()
        .into();
    let mut r = agent
        .post("https://graphql.animethemes.moe/")
        .header("Content-Type", "application/json")
        .send_json(json!({"query": query, "variables": variables}))
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if status >= 400 || !v["errors"].is_null() {
        return Err(format!("AnimeThemes GraphQL {status}"));
    }
    Ok(v)
}

/// Exact match only: romaji/english/native/synonym equals the original
/// name (normalized), year agrees when both known, and the format
/// agrees with the work type (movie vs TV/ONA/OVA). Returns the slug.
pub fn pick_anime(search: &Value, name: &str, year: i32, typ: &str) -> Option<String> {
    let want = norm(name);
    search["data"]["search"]["anime"]
        .as_array()?
        .iter()
        .find(|r| {
            let names = [
                r["title"]["romaji"].as_str().unwrap_or(""),
                r["title"]["english"].as_str().unwrap_or(""),
                r["title"]["native"].as_str().unwrap_or(""),
            ];
            let name_ok = names.iter().any(|n| norm(n) == want)
                || r["synonyms"].as_array().is_some_and(|syns| {
                    syns.iter()
                        .any(|s| norm(s["text"].as_str().unwrap_or("")) == want)
                });
            let y = r["year"].as_i64().unwrap_or(0) as i32;
            let year_ok = year == 0 || y == 0 || y == year;
            let format = r["format"].as_str().unwrap_or("");
            let format_ok = if typ == "movie" {
                format == "MOVIE"
            } else {
                matches!(format, "TV" | "ONA" | "OVA" | "TV_SHORT")
            };
            name_ok && year_ok && format_ok
        })
        .and_then(|r| r["slug"].as_str().map(|s| s.to_string()))
}

/// Parse themes into playable rows: one video row per theme (best
/// resolution, creditless preferred), then its audio-only twin.
pub fn parse_themes(v: &Value) -> Vec<Track> {
    let mut themes: Vec<&Value> = v["data"]["anime"]["animethemes"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    // Openings first, then endings, each by sequence.
    themes.sort_by_key(|t| {
        (
            if t["type"].as_str() == Some("OP") { 0 } else { 1 },
            t["sequence"].as_i64().unwrap_or(0),
        )
    });
    let mut out = Vec::new();
    for th in themes {
        let kind = match th["type"].as_str().unwrap_or("") {
            "OP" => "أوپنينق",
            "ED" => "إندينق",
            _ => continue,
        };
        let seq = th["sequence"].as_i64().unwrap_or(1);
        let song = th["song"]["title"]["romaji"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| th["song"]["title"]["native"].as_str())
            .unwrap_or("");
        if song.is_empty() {
            continue;
        }
        let artists = th["song"]["performances"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| p["artist"]["name"]["main"].as_str())
                    .collect::<Vec<_>>()
                    .join("، ")
            })
            .unwrap_or_default();
        // First entry that has videos; best = creditless, then resolution.
        let mut best: Option<&Value> = None;
        let mut episodes = String::new();
        if let Some(entries) = th["animethemeentries"].as_array() {
            for e in entries {
                if let Some(videos) = e["videos"]["nodes"].as_array() {
                    for vid in videos {
                        let score = (
                            vid["nc"].as_bool().unwrap_or(false),
                            vid["resolution"].as_i64().unwrap_or(0),
                        );
                        let cur = best.map(|b| {
                            (
                                b["nc"].as_bool().unwrap_or(false),
                                b["resolution"].as_i64().unwrap_or(0),
                            )
                        });
                        if cur.is_none_or(|c| score > c) {
                            best = Some(vid);
                            episodes = e["episodes"].as_str().unwrap_or("").to_string();
                        }
                    }
                }
            }
        }
        let Some(vid) = best else { continue };
        let label = format!("{kind} {seq} — {song}");
        let mut detail_parts: Vec<String> = Vec::new();
        if !artists.is_empty() {
            detail_parts.push(artists.clone());
        }
        if !episodes.is_empty() {
            detail_parts.push(format!("الحلقات {episodes}"));
        }
        if let Some(link) = vid["link"].as_str().filter(|s| !s.is_empty()) {
            let mut d = detail_parts.clone();
            d.push("فيديو".to_string());
            out.push(Track {
                label: label.clone(),
                detail: d.join(" · "),
                url: link.to_string(),
                source: "AnimeThemes".to_string(),
                ..Default::default()
            });
        }
        if let Some(link) = vid["audio"]["link"].as_str().filter(|s| !s.is_empty()) {
            let mut d = detail_parts;
            d.push("صوت فقط".to_string());
            out.push(Track {
                label,
                detail: d.join(" · "),
                url: link.to_string(),
                source: "AnimeThemes".to_string(),
                ..Default::default()
            });
        }
        if out.len() >= 120 {
            break;
        }
    }
    out
}

fn anime_themes(name: &str, year: i32, typ: &str) -> Result<Vec<Track>, String> {
    let search = graphql(
        "query($s:String!){ search(search:$s){ anime { \
         title { romaji english native } slug year format synonyms { text } } } }",
        json!({"s": name}),
    )?;
    let Some(slug) = pick_anime(&search, name, year, typ) else {
        return Ok(Vec::new());
    };
    let v = graphql(
        "query($slug:String!){ anime(slug:$slug){ \
         animethemes { type sequence \
         song { title { romaji native } performances { artist { name { main } } } } \
         animethemeentries { episodes videos { nodes { link resolution nc audio { link } } } } } } }",
        json!({"slug": slug}),
    )?;
    Ok(parse_themes(&v))
}

// ---------------- Soundtrack: Tunefind, then iTunes ----------------

fn soundtrack(name: &str, year: i32, typ: &str) -> Result<Vec<Track>, String> {
    if let Ok(rows) = tunefind_page(name, year, typ) {
        if !rows.is_empty() {
            return Ok(rows);
        }
    }
    itunes_soundtrack(name, year, typ)
}

fn slugify(name: &str) -> String {
    let mut slug = String::new();
    let mut dash = false;
    for c in name.to_lowercase().chars() {
        if c.is_alphanumeric() {
            slug.push(c);
            dash = false;
        } else if !dash && !slug.is_empty() {
            slug.push('-');
            dash = true;
        }
    }
    slug.trim_matches('-').to_string()
}

fn decode_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// Tunefind's public page (paid API not used). The page must name the
/// work (and the year for movies) or its songs are not trusted.
fn tunefind_page(name: &str, year: i32, typ: &str) -> Result<Vec<Track>, String> {
    let slug = slugify(name);
    if slug.is_empty() {
        return Err("no slug".into());
    }
    let url = if typ == "movie" && year != 0 {
        format!("https://www.tunefind.com/movie/{slug}-{year}")
    } else if typ == "movie" {
        format!("https://www.tunefind.com/movie/{slug}")
    } else {
        format!("https://www.tunefind.com/show/{slug}")
    };
    let html = get_text(&url)?;
    let lower = html.to_lowercase();
    if !lower.contains(&name.to_lowercase()) {
        return Err("tunefind page does not name the work".into());
    }
    if typ == "movie" && year != 0 && !lower.contains(&year.to_string()) {
        return Err("tunefind page year mismatch".into());
    }
    let mut out: Vec<Track> = Vec::new();
    for part in html.split("href=\"/song/").skip(1).take(80) {
        let Some(end) = part.find("</a>") else { continue };
        let text = decode_entities(part[..end].rsplit('>').next().unwrap_or("").trim());
        if text.is_empty() || text.len() > 120 {
            continue;
        }
        if out.iter().any(|t: &Track| norm(&t.label) == norm(&text)) {
            continue;
        }
        out.push(Track {
            url: format!("ytq:{text} {name} soundtrack"),
            label: text,
            detail: format!("من ساوند تراك «{name}»"),
            source: "Tunefind".to_string(),
            ..Default::default()
        });
        if out.len() >= 30 {
            break;
        }
    }
    Ok(out)
}

/// Precise album match: the album names this work and declares itself
/// its soundtrack/score, is not a remix/cover/tribute, and its year
/// agrees (movies ±2; series from a year before to 20 after, since
/// season albums trail the premiere — closest albums win).
pub fn album_matches(album: &str, name: &str, year: i32, typ: &str, release: i32) -> bool {
    let a = norm(album);
    let n = norm(name);
    if n.is_empty() || !a.contains(&n) {
        return false;
    }
    let is_ost = [
        "soundtrack",
        "motionpicture",
        "originalscore",
        "musicscore",
        "musicfromthe",
        "originaltelevision",
        "originaltv",
        "scorefromthe",
        "themesong",
    ]
    .iter()
    .any(|m| a.contains(m));
    if !is_ost {
        return false;
    }
    if ["remix", "lofi", "cover", "tribute", "karaoke", "instrumentalversion"]
        .iter()
        .any(|m| a.contains(m))
    {
        return false;
    }
    if year == 0 || release == 0 {
        return true;
    }
    if typ == "movie" {
        (release - year).abs() <= 2
    } else {
        release >= year - 1 && release <= year + 20
    }
}

fn itunes_soundtrack(name: &str, year: i32, typ: &str) -> Result<Vec<Track>, String> {
    let q = enc(&format!("{name} soundtrack"));
    let v = get_json(&format!(
        "https://itunes.apple.com/search?term={q}&media=music&entity=album&limit=25&country=SA"
    ))?;
    let mut albums: Vec<(i32, i64, String, String)> = Vec::new(); // |year diff|, id, album, artist
    if let Some(rows) = v["results"].as_array() {
        for r in rows {
            let album = r["collectionName"].as_str().unwrap_or("");
            let release = r["releaseDate"]
                .as_str()
                .unwrap_or("")
                .get(..4)
                .and_then(|y| y.parse::<i32>().ok())
                .unwrap_or(0);
            if !album_matches(album, name, year, typ, release) {
                continue;
            }
            let Some(id) = r["collectionId"].as_i64() else {
                continue;
            };
            if albums.iter().any(|a| a.1 == id) {
                continue;
            }
            let diff = if year == 0 || release == 0 {
                99
            } else {
                (release - year).abs()
            };
            albums.push((
                diff,
                id,
                album.to_string(),
                r["artistName"].as_str().unwrap_or("").to_string(),
            ));
        }
    }
    albums.sort_by_key(|a| a.0);
    albums.truncate(2);
    let mut out: Vec<Track> = Vec::new();
    for (_, id, album, _) in albums {
        let v = get_json(&format!(
            "https://itunes.apple.com/lookup?id={id}&entity=song&country=SA"
        ))?;
        if let Some(rows) = v["results"].as_array() {
            for r in rows {
                if r["wrapperType"].as_str() != Some("track") {
                    continue;
                }
                let track = r["trackName"].as_str().unwrap_or("");
                if track.is_empty() {
                    continue;
                }
                let artist = r["artistName"].as_str().unwrap_or("");
                if out
                    .iter()
                    .any(|t: &Track| norm(&t.label) == norm(track) && t.detail.contains(artist))
                {
                    continue;
                }
                out.push(Track {
                    label: track.to_string(),
                    detail: format!("{artist} · {album}"),
                    url: format!("ytq:{track} {artist} {name} soundtrack"),
                    preview: r["previewUrl"].as_str().unwrap_or("").to_string(),
                    artwork: r["artworkUrl100"].as_str().unwrap_or("").to_string(),
                    source: "iTunes".to_string(),
                });
                if out.len() >= 30 {
                    return Ok(out);
                }
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anime_exact_match_only() {
        // Shape verified live 2026-12-16 (One Piece search).
        let v = json!({"data": {"search": {"anime": [
            {"title": {"romaji": "One Piece", "english": "ONE PIECE", "native": null},
             "slug": "one_piece", "year": 1999, "format": "TV", "synonyms": []},
            {"title": {"romaji": "One Piece Movie 7", "english": null, "native": null},
             "slug": "op7", "year": 2006, "format": "MOVIE", "synonyms": []},
            {"title": {"romaji": "One Piece: Gyojin Tou-hen", "english": "One Piece Log", "native": null},
             "slug": "op_log", "year": 2024, "format": "TV", "synonyms": []}
        ]}}});
        assert_eq!(
            pick_anime(&v, "One Piece", 1999, "anime").as_deref(),
            Some("one_piece")
        );
        // Wrong year or movie type: no trusted match.
        assert_eq!(pick_anime(&v, "One Piece", 2023, "series"), None);
        assert_eq!(pick_anime(&v, "One Piece", 1999, "movie"), None);
        assert_eq!(pick_anime(&v, "One Piece Log", 2024, "anime").as_deref(), Some("op_log"));
    }

    #[test]
    fn themes_parse_op_ed_video_audio() {
        // Shape verified live 2026-12-16 (One Piece themes).
        let v = json!({"data": {"anime": {"animethemes": [
            {"type": "ED", "sequence": 1,
             "song": {"title": {"romaji": "Memories", "native": null},
                      "performances": [{"artist": {"name": {"main": "Maki Otsuki"}}}]},
             "animethemeentries": [{"episodes": "1-30", "videos": {"nodes": [
                 {"link": "https://v.example/ed1.webm", "resolution": 480, "nc": true,
                  "audio": {"link": "https://a.example/ed1.ogg"}}]}}]},
            {"type": "OP", "sequence": 1,
             "song": {"title": {"romaji": "We Are!", "native": null},
                      "performances": [{"artist": {"name": {"main": "Hiroshi Kitadani"}}}]},
             "animethemeentries": [{"episodes": "1-47", "videos": {"nodes": [
                 {"link": "https://v.example/op1-720.webm", "resolution": 720, "nc": false,
                  "audio": {"link": "https://a.example/op1.ogg"}},
                 {"link": "https://v.example/op1-nc.webm", "resolution": 480, "nc": true,
                  "audio": {"link": "https://a.example/op1nc.ogg"}}]}}]}
        ]}}});
        let rows = parse_themes(&v);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].label, "أوپنينق 1 — We Are!");
        assert_eq!(rows[0].url, "https://v.example/op1-nc.webm"); // creditless wins
        assert!(rows[0].detail.contains("Hiroshi Kitadani"));
        assert!(rows[1].detail.contains("صوت فقط"));
        assert_eq!(rows[2].label, "إندينق 1 — Memories");
    }

    #[test]
    fn album_match_is_precise() {
        // Albums verified live 2026-12-16 via iTunes Search.
        assert!(album_matches(
            "Inception (Music from the Motion Picture)",
            "Inception", 2010, "movie", 2010
        ));
        assert!(!album_matches(
            "Inception (Junkie XL Remix) - Single",
            "Inception", 2010, "movie", 2010
        ));
        assert!(!album_matches(
            "Interstellar (Original Motion Picture Soundtrack)",
            "Inception", 2010, "movie", 2014
        ));
        assert!(album_matches(
            "Breaking Bad (Music from the Original TV Series)",
            "Breaking Bad", 2008, "series", 2010
        ));
        assert!(album_matches(
            "Breaking Bad (Original Score from the Television Series)",
            "Breaking Bad", 2008, "series", 2012
        ));
        // The 2023 live-action One Piece album must not match the 1999 anime.
        assert!(!album_matches(
            "One Piece (Soundtrack from the Netflix Series)",
            "One Piece", 1999, "anime", 2023
        ));
        assert!(!album_matches("Inception", "Inception", 2010, "movie", 2015));
    }
}
