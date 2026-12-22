//! Stremio-protocol addon engine (addons arrive via the Nuvio account).
//! Manifest declares resources/catalogs; catalog -> home rows; meta ->
//! title page + episodes; stream -> ranked sources; subtitles ->
//! Arabic first. One addon failing never fails the screen, and addon
//! URLs (which carry user config) are never logged.

use super::{enc, get_json, get_json_timeout, str_list};
use crate::data::{CompanyRef, Episode, RowData, Source, Title};
use serde_json::Value;

#[derive(Clone, Debug, Default)]
pub struct CatalogDef {
    pub typ: String,
    pub id: String,
    pub name: String,
    pub searchable: bool,
    pub needs_extra: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Addon {
    pub name: String,
    pub base: String,
    pub query: String,
    /// (resource, types, id prefixes)
    pub resources: Vec<(String, Vec<String>, Vec<String>)>,
    pub types: Vec<String>,
    pub prefixes: Vec<String>,
    pub catalogs: Vec<CatalogDef>,
}

impl Addon {
    /// Declares a `stream` resource at all. Every such addon is
    /// asked for sources; type/id-prefix hints never gate it out
    /// (the old prefix gate read as 8 addons out of more).
    pub fn has_stream(&self) -> bool {
        self.resources.iter().any(|(r, _, _)| r == "stream")
    }

    pub fn serves(&self, resource: &str, typ: &str, id: &str) -> bool {
        for (name, types, prefixes) in &self.resources {
            if name != resource {
                continue;
            }
            let types = if types.is_empty() { &self.types } else { types };
            let prefixes = if prefixes.is_empty() {
                &self.prefixes
            } else {
                prefixes
            };
            let type_ok = types.is_empty() || types.iter().any(|t| t == typ);
            let id_ok = prefixes.is_empty()
                || prefixes.iter().any(|p| id.starts_with(p.as_str()));
            if type_ok && id_ok {
                return true;
            }
        }
        false
    }

    fn url(&self, path: &str) -> String {
        if self.query.is_empty() {
            format!("{}{path}", self.base)
        } else {
            format!("{}{path}?{}", self.base, self.query)
        }
    }
}

fn manifest_url(url: &str) -> String {
    // Query-safe suffix: configured URLs carry config in the
    // query; appending after it broke their manifests.
    super::nuvio::ensure_manifest_suffix(url)
}

pub fn fetch_manifest(url: &str) -> Result<Addon, String> {
    let full = manifest_url(url);
    let (no_query, query) = match full.split_once('?') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (full.clone(), String::new()),
    };
    let base = no_query
        .trim_end_matches("/manifest.json")
        .trim_end_matches('/')
        .to_string();
    // Error carries host only: addon URLs embed user config.
    let host = full.split('/').nth(2).unwrap_or("إضافة").to_string();
    let v = get_json_timeout(&full, 8).map_err(|e| {
        let kind = if e.contains("timed out") || e.contains("timeout") { "انتهت المهلة" }
            else if e.contains("404") { "404" }
            else if e.contains("403") { "403" }
            else { "تعذّر الاتصال" };
        format!("{host}: {kind}")
    })?;
    let mut resources = Vec::new();
    if let Some(list) = v["resources"].as_array() {
        for r in list {
            if let Some(name) = r.as_str() {
                resources.push((name.to_string(), Vec::new(), Vec::new()));
            } else if let Some(name) = r["name"].as_str() {
                resources.push((
                    name.to_string(),
                    str_list(&r["types"]),
                    str_list(&r["idPrefixes"]),
                ));
            }
        }
    }
    let mut catalogs = Vec::new();
    if let Some(list) = v["catalogs"].as_array() {
        for c in list {
            let extras = c["extra"].as_array().cloned().unwrap_or_default();
            let needs_extra = extras
                .iter()
                .any(|e| e["isRequired"].as_bool() == Some(true))
                || !str_list(&c["extraRequired"]).is_empty();
            let searchable = extras.iter().any(|e| e["name"].as_str() == Some("search"))
                || str_list(&c["extraSupported"]).iter().any(|e| e == "search");
            catalogs.push(CatalogDef {
                typ: c["type"].as_str().unwrap_or("movie").to_string(),
                id: c["id"].as_str().unwrap_or("").to_string(),
                name: c["name"].as_str().unwrap_or("").to_string(),
                searchable,
                needs_extra,
            });
        }
    }
    Ok(Addon {
        name: v["name"].as_str().unwrap_or("إضافة").to_string(),
        base,
        query,
        resources,
        types: str_list(&v["types"]),
        prefixes: str_list(&v["idPrefixes"]),
        catalogs,
    })
}

/// Companies from addon meta when carried: strings, or objects with
/// id/name/logo under the common key spellings. Ids stay 0 unless the
/// object itself carries a numeric id.
fn parse_companies(m: &Value) -> Vec<CompanyRef> {
    for key in ["productionCompanies", "production_companies", "companies"] {
        if let Some(list) = m[key].as_array() {
            let out: Vec<CompanyRef> = list
                .iter()
                .filter_map(|c| {
                    if let Some(name) = c.as_str() {
                        return (!name.is_empty()).then(|| CompanyRef {
                            kind: "company".to_string(),
                            name: name.to_string(),
                            ..Default::default()
                        });
                    }
                    let name = c["name"].as_str().unwrap_or("");
                    (!name.is_empty()).then(|| CompanyRef {
                        id: c["id"].as_i64().unwrap_or(0),
                        kind: "company".to_string(),
                        name: name.to_string(),
                        logo: c["logo"]
                            .as_str()
                            .or_else(|| c["logo_path"].as_str())
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect();
            if !out.is_empty() {
                return out;
            }
        }
    }
    Vec::new()
}

fn meta_to_title(m: &Value, addon_name: &str) -> Option<Title> {
    let id = m["id"].as_str()?.to_string();
    let name = m["name"].as_str().unwrap_or("").to_string();
    if name.is_empty() {
        return None;
    }
    Some(Title {
        id,
        typ: m["type"].as_str().unwrap_or("movie").to_string(),
        name,
        original: m["originalName"]
            .as_str()
            .or_else(|| m["original_name"].as_str())
            .or_else(|| m["originalTitle"].as_str())
            .or_else(|| m["original_title"].as_str())
            .unwrap_or("")
            .to_string(),
        poster: m["poster"].as_str().unwrap_or("").to_string(),
        background: m["background"]
            .as_str()
            .or_else(|| m["poster"].as_str())
            .unwrap_or("")
            .to_string(),
        year: m["releaseInfo"]
            .as_str()
            .or_else(|| m["year"].as_i64().map(|_| ""))
            .unwrap_or("")
            .chars()
            .take(4)
            .collect(),
        rating: m["imdbRating"].as_str().unwrap_or("").to_string(),
        overview: m["description"].as_str().unwrap_or("").to_string(),
        genres: str_list(&m["genres"]),
        addon: addon_name.to_string(),
        progress: 0.0,
        direct_url: String::new(),
        cast: str_list(&m["cast"]),
        director: str_list(&m["director"]),
        writer: str_list(&m["writer"]),
        imdb_id: m["imdb_id"]
            .as_str()
            .or_else(|| m["imdbId"].as_str())
            .or_else(|| m["ids"]["imdb"].as_str())
            .unwrap_or("")
            .to_string(),
        tmdb_id: m["moviedb_id"]
            .as_i64()
            .or_else(|| m["tmdb_id"].as_i64())
            .or_else(|| m["ids"]["tmdb"].as_i64())
            .unwrap_or(0),
        companies: parse_companies(m),
    })
}

/// Catalog row with its failure announced, never swallowed:
/// Ok(None) = the catalog answered but carried no usable metas,
/// Err = the fetch itself failed (host + kind only, no config).
pub fn catalog_row_result(addon: &Addon, def: &CatalogDef) -> Result<Option<RowData>, String> {
    let url = addon.url(&format!("/catalog/{}/{}.json", def.typ, enc(&def.id)));
    let v = get_json(&url).map_err(|e| {
        let kind = if e.contains("timed out") || e.contains("timeout") { "انتهت المهلة" }
            else if e.contains("404") { "404" }
            else if e.contains("403") { "403" }
            else { "تعذّر الاتصال" };
        format!("{}: {kind}", addon.name)
    })?;
    let Some(metas) = v["metas"].as_array() else {
        return Ok(None);
    };
    let titles: Vec<Title> = metas
        .iter()
        .filter_map(|m| meta_to_title(m, &addon.name))
        .take(24)
        .collect();
    if titles.is_empty() {
        return Ok(None);
    }
    let title = arabic_catalog_title(&def.name, &def.typ);
    Ok(Some(RowData { title, titles }))
}

/// Meta for one work from the first addon serving it, as a Title
/// (continue-watching rows whose work sits outside the loaded
/// catalogs). None when no addon serves meta for it.
pub fn meta_title(addons: &[Addon], typ: &str, id: &str) -> Option<Title> {
    let probe = Title { id: id.to_string(), typ: typ.to_string(), ..Default::default() };
    let (addon_name, m) = fetch_meta(addons, &probe)?;
    meta_to_title(&m, &addon_name)
}

/// Clean Arabic section title; never the raw English catalog
/// name plus addon name («Trending Series — Nuvio Catalog Addon»
/// on the tablet). Unknown names pass through trimmed, alone.
pub fn arabic_catalog_title(name: &str, typ: &str) -> String {
    let n = name.trim().to_lowercase();
    let known: &[(&str, &str)] = &[
        ("trending", "الرائج الآن"),
        ("popular movies", "أفلام شائعة"),
        ("popular series", "مسلسلات شائعة"),
        ("popular", "الشائع"),
        ("top rated", "الأعلى تقييمًا"),
        ("critically acclaimed", "إشادة النقاد"),
        ("new and upcoming", "جديد وقادم"),
        ("new and returning", "جديد وعائد"),
        ("documentar", "وثائقيات"),
        ("international", "عالمي"),
        ("independent", "مستقل ومهرجانات"),
        ("christmas", "أجواء الميلاد"),
        ("anime", "أنمي"),
        ("kids", "عائلي"),
        ("family", "عائلي"),
        ("action", "حركة"),
        ("comedy", "كوميديا"),
        ("drama", "دراما"),
        ("horror", "رعب"),
        ("romance", "رومانسي"),
        ("sci-fi", "خيال علمي"),
        ("science fiction", "خيال علمي"),
        ("thriller", "إثارة"),
        ("crime", "جريمة"),
        ("mystery", "غموض"),
        ("animation", "رسوم متحركة"),
        ("recent", "الأحدث"),
        ("latest", "الأحدث"),
        ("featured", "مختارات"),
        ("recommended", "مقترح"),
        ("discover", "اكتشاف"),
        ("catalog", "الكتالوج"),
        ("movies", "أفلام"),
        ("series", "مسلسلات"),
        ("shows", "مسلسلات"),
    ];
    for (k, ar) in known {
        if n.contains(k) {
            return ar.to_string();
        }
    }
    if name.trim().is_empty() {
        return if typ == "series" { "مسلسلات" } else { "أفلام" }.to_string();
    }
    name.trim().to_string()
}

pub fn search_in(addon: &Addon, query: &str) -> Vec<Title> {
    let mut out = Vec::new();
    for def in addon.catalogs.iter().filter(|c| c.searchable) {
        let url = addon.url(&format!(
            "/catalog/{}/{}/search={}.json",
            def.typ,
            enc(&def.id),
            enc(query)
        ));
        if let Ok(v) = get_json(&url) {
            if let Some(metas) = v["metas"].as_array() {
                out.extend(metas.iter().filter_map(|m| meta_to_title(m, &addon.name)));
            }
        }
    }
    out
}

/// Meta object from the first addon that serves it: (addon name, meta).
fn fetch_meta(addons: &[Addon], title: &Title) -> Option<(String, Value)> {
    for addon in addons {
        if !addon.serves("meta", &title.typ, &title.id) {
            continue;
        }
        let url = addon.url(&format!("/meta/{}/{}.json", title.typ, enc(&title.id)));
        let Ok(v) = get_json(&url) else { continue };
        if v["meta"].is_null() {
            continue;
        }
        return Some((addon.name.clone(), v["meta"].clone()));
    }
    None
}

/// Dated episodes of a followed series from addon meta
/// `videos[].released`: (label, release days, season, episode).
/// Window covers two catch-up days back (episode alerts) through
/// the upcoming horizon; undated videos never invent a date.
pub fn parse_episode_dates(m: &Value, today: i64) -> Vec<(String, i64, i64, i64)> {
    let mut out: Vec<(String, i64, i64, i64)> = Vec::new();
    if let Some(videos) = m["videos"].as_array() {
        for vid in videos.iter().take(600) {
            let Some(days) = vid["released"]
                .as_str()
                .and_then(super::upcoming::parse_date_days)
            else {
                continue;
            };
            if days < today - 2 || days > today + super::upcoming::HORIZON_DAYS {
                continue;
            }
            let season = vid["season"].as_i64().unwrap_or(0);
            let episode = vid["episode"].as_i64().unwrap_or(0);
            let mut label = if season > 0 {
                format!("الموسم {season} · الحلقة {episode}")
            } else {
                format!("الحلقة {episode}")
            };
            if let Some(name) = vid["title"].as_str().or_else(|| vid["name"].as_str()) {
                if !name.is_empty() {
                    label = format!("{label} — {name}");
                }
            }
            if episode > 0
                && out.iter().any(|(_, _, s, e)| *s == season && *e == episode)
            {
                continue;
            }
            out.push((label, days, season, episode));
        }
    }
    out.sort_by_key(|(_, days, _, _)| *days);
    out
}

/// All dated episodes of a followed series from the first addon
/// serving its meta, plus whether meta was actually fetched.
pub fn episode_dates(
    addons: &[Addon],
    title: &Title,
    today: i64,
) -> (Vec<(String, i64, i64, i64)>, Option<String>) {
    let Some((addon_name, m)) = fetch_meta(addons, title) else {
        return (Vec::new(), None);
    };
    (parse_episode_dates(&m, today), Some(addon_name))
}

/// Enrich a title from the first addon that serves its meta; returns
/// episodes for series/anime.
pub fn meta(addons: &[Addon], title: &mut Title) -> Vec<Episode> {
    if let Some((addon_name, m)) = fetch_meta(addons, title) {
        let m = &m;
        if let Some(full) = meta_to_title(m, &addon_name) {
            if title.poster.is_empty() {
                title.poster = full.poster;
            }
            if !full.background.is_empty() {
                title.background = full.background;
            }
            if title.overview.is_empty() {
                title.overview = full.overview;
            }
            if title.original.is_empty() {
                title.original = full.original;
            }
            if title.year.is_empty() {
                title.year = full.year;
            }
            if title.rating.is_empty() {
                title.rating = full.rating;
            }
            if title.genres.is_empty() {
                title.genres = full.genres;
            }
            if title.cast.is_empty() {
                title.cast = full.cast;
            }
            if title.director.is_empty() {
                title.director = full.director;
            }
            if title.writer.is_empty() {
                title.writer = full.writer;
            }
            if title.tmdb_id == 0 {
                title.tmdb_id = full.tmdb_id;
            }
            if title.imdb_id.is_empty() {
                title.imdb_id = full.imdb_id;
            }
            if title.companies.is_empty() {
                title.companies = full.companies;
            }
        }
        let mut episodes = Vec::new();
        if let Some(videos) = m["videos"].as_array() {
            for vid in videos.iter().take(400) {
                let Some(id) = vid["id"].as_str() else { continue };
                let season = vid["season"].as_i64().unwrap_or(0);
                let episode = vid["episode"].as_i64().unwrap_or(0);
                let name = vid["title"].as_str().or_else(|| vid["name"].as_str()).unwrap_or("");
                let released = vid["released"].as_str().unwrap_or("").chars().take(10).collect::<String>();
                let name = if released.is_empty() { name.to_string() } else { format!("{name} · {released}") };
                let name = name.as_str();
                let label = if season > 0 {
                    format!("الموسم {season} · الحلقة {episode}")
                } else {
                    format!("الحلقة {episode}")
                };
                episodes.push(Episode {
                    id: id.to_string(),
                    label,
                    meta: name.to_string(),
                });
            }
        }
        return episodes;
    }
    Vec::new()
}

fn score_source(text: &str, bytes: u64) -> i64 {
    let t = text.to_lowercase();
    let mut score: i64 = 0;
    if t.contains("2160") || t.contains("4k") {
        score += 400;
    } else if t.contains("1080") {
        score += 300;
    } else if t.contains("720") {
        score += 200;
    } else if t.contains("480") {
        score += 100;
    }
    if t.contains("⚡") || t.contains("cached") || t.contains("instant") {
        score += 500; // debrid cached first
    }
    if t.contains("arabic") || t.contains("عربي") || t.contains(" ar ") {
        score += 60;
    }
    if t.contains("hdr") || t.contains("dolby vision") || t.contains(" dv ") {
        score += 30;
    }
    if t.contains(" cam") || t.contains("camrip") || t.contains(" ts") || t.contains("telesync") {
        score -= 1000; // hidden by ranking, never first
    }
    if bytes > 0 {
        // reasonable size for the tablet: prefer 1-15 GB
        let gb = bytes as f64 / 1e9;
        if (0.8..=15.0).contains(&gb) {
            score += 20;
        }
    }
    score
}

fn fmt_size(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    let gb = bytes as f64 / 1e9;
    if gb >= 1.0 {
        format!("{gb:.1} غيغابايت")
    } else {
        format!("{:.0} ميغابايت", bytes as f64 / 1e6)
    }
}

/// Streams from one addon. infoHash/external-only streams are counted,
/// not offered as playable (no P2P engine in Falcon).
pub fn streams(
    addon: &Addon,
    typ: &str,
    video_id: &str,
) -> (Vec<Source>, usize, Option<String>) {
    let url = addon.url(&format!("/stream/{}/{}.json", typ, enc(video_id)));
    let v = match get_json_timeout(&url, 12) {
        Ok(v) => v,
        Err(e) => return (Vec::new(), 0, Some(e)),
    };
    let mut out = Vec::new();
    let mut unplayable = 0usize;
    if let Some(list) = v["streams"].as_array() {
        for st in list {
            let name = st["name"].as_str().unwrap_or("");
            let desc = st["title"].as_str().or_else(|| st["description"].as_str()).unwrap_or("");
            let hints = &st["behaviorHints"];
            let filename = hints["filename"].as_str().unwrap_or("");
            let bytes = hints["videoSize"]
                .as_u64()
                .or_else(|| hints["videoSize"].as_str().and_then(|s| s.parse().ok()))
                .unwrap_or(0);
            let mut headers = Vec::new();
            if let Some(req) = hints["proxyHeaders"]["request"].as_object() {
                for (k, val) in req {
                    // Mawj sanitizePlaybackHeaders: trim, drop
                    // empty and Range (mpv sets its own ranges).
                    let (k, val) = (k.trim(), val.as_str().unwrap_or("").trim());
                    if !k.is_empty() && !val.is_empty() && !k.eq_ignore_ascii_case("range") {
                        headers.push((k.to_string(), val.to_string()));
                    }
                }
            }
            let mut response_headers = Vec::new();
            if let Some(resp) = hints["proxyHeaders"]["response"].as_object() {
                for (k, val) in resp {
                    let (k, val) = (k.trim(), val.as_str().unwrap_or("").trim());
                    if !k.is_empty() && !val.is_empty() {
                        response_headers.push((k.to_string(), val.to_string()));
                    }
                }
            }
            let text = format!("{name} {desc} {filename}");
            let lower = text.to_lowercase();
            let label = if !name.is_empty() {
                name.lines().next().unwrap_or(name).to_string()
            } else if !filename.is_empty() {
                filename.to_string()
            } else {
                addon.name.clone()
            };
            let quality = if lower.contains("2160") || lower.contains("4k") {
                "4K"
            } else if lower.contains("1080") {
                "1080p"
            } else if lower.contains("720") {
                "720p"
            } else if lower.contains("480") {
                "480p"
            } else {
                ""
            }
            .to_string();
            // Badges: quality / HDR / codec / audio / size / debrid.
            let mut badges: Vec<String> = Vec::new();
            if !quality.is_empty() {
                badges.push(quality.clone());
            }
            if lower.contains("dolby vision") || lower.contains(" dv ") || lower.contains("hdr") {
                badges.push("HDR".to_string());
            }
            for (needle, badge) in [
                ("hevc", "HEVC"), ("x265", "HEVC"), ("h.265", "HEVC"),
                ("av1", "AV1"), ("x264", "H.264"), ("h.264", "H.264"),
                ("atmos", "Atmos"), ("truehd", "TrueHD"),
                ("dts", "DTS"), ("aac", "AAC"), ("opus", "Opus"),
            ] {
                if lower.contains(needle) && !badges.iter().any(|b| b == badge) {
                    badges.push(badge.to_string());
                }
            }
            let size = fmt_size(bytes);
            if !size.is_empty() {
                badges.push(size);
            }
            if text.contains('\u{26a1}') {
                badges.push("ديبريد \u{26a1}".to_string());
            }
            if hints["notWebReady"].as_bool() == Some(true) {
                badges.push("تشغيل أصلي".to_string());
            }
            // Playable forms: direct url, ytId. Everything else is
            // shown greyed with its reason, never silently dropped
            // and never offered as playable.
            let direct = st["url"].as_str().filter(|u| u.starts_with("http")).map(|u| u.to_string());
            let yt = st["ytId"].as_str().filter(|u| !u.is_empty())
                .map(|id| format!("https://www.youtube.com/watch?v={id}"));
            // notWebReady only means "not for a web player":
            // Mawj/Nuvio play it natively with its proxyHeaders,
            // and so does libmpv here. Greying it out removed
            // exactly the debrid sources that do play.
            let (stream_url, unplayable_reason) = match (direct, yt) {
                (Some(u), _) => (u, String::new()),
                (_, Some(u)) => (u, String::new()),
                _ => {
                    unplayable += 1;
                    let reason = if st["infoHash"].as_str().is_some_and(|h| !h.is_empty()) {
                        "تورنت بلا ديبريد — لا محرك P2P داخل Falcon"
                    } else if st["externalUrl"].as_str().is_some() {
                        "رابط خارجي لا يُشغَّل داخل Falcon"
                    } else {
                        "لا رابط تشغيل في رد الإضافة"
                    };
                    (String::new(), reason.to_string())
                }
            };
            let mut detail_parts = vec![addon.name.clone()];
            detail_parts.extend(badges);
            if !unplayable_reason.is_empty() {
                detail_parts.push(unplayable_reason.clone());
            }
            out.push(Source {
                url: stream_url,
                label,
                detail: detail_parts.join(" · "),
                addon: addon.name.clone(),
                headers,
                response_headers,
                score: if unplayable_reason.is_empty() {
                    score_source(&text, bytes)
                } else {
                    -10_000
                },
                arabic: lower.contains("arabic") || text.contains("عربي"),
                instant: text.contains('\u{26a1}')
                    || lower.contains("cached")
                    || lower.contains("instant"),
                quality,
                binge_group: hints["bingeGroup"].as_str().unwrap_or("").to_string(),
                unplayable_reason,
            });
        }
    }
    (out, unplayable, None)
}

/// (type, id) pairs to try for streams, most specific first.
/// Catalog ids are often tmdb:/kitsu: while stream addons key on
/// the IMDb id, and anime is served as series by most addons;
/// trying only the catalog pair read as «المصادر لا تُقرأ».
pub fn stream_candidates(typ: &str, video_id: &str, imdb_id: &str) -> Vec<(String, String)> {
    let mut ids = vec![video_id.to_string()];
    if !imdb_id.is_empty() {
        // episode suffix :season:episode rides onto the imdb id
        // Trailing :season:episode rides onto the imdb id, from
        // tt123:1:2 and tmdb:456:1:2 alike.
        let parts: Vec<&str> = video_id.split(':').collect();
        let suffix = if (parts.len() >= 4 || parts[0].starts_with("tt"))
            && parts.len() >= 3
            && parts[parts.len() - 1].chars().all(|c| c.is_ascii_digit())
            && parts[parts.len() - 2].chars().all(|c| c.is_ascii_digit())
        {
            format!(":{}:{}", parts[parts.len() - 2], parts[parts.len() - 1])
        } else {
            String::new()
        };
        let cand = format!("{imdb_id}{suffix}");
        if !ids.contains(&cand) {
            ids.push(cand);
        }
    }
    let mut types = vec![typ.to_string()];
    if typ == "anime" {
        types.push("series".to_string());
    }
    let mut out = Vec::new();
    for id in &ids {
        for t in &types {
            out.push((t.clone(), id.clone()));
        }
    }
    out
}

/// The one (type, id) to ask this addon: first candidate its
/// manifest declares support for (supportsResource), else the
/// first candidate (asked anyway, announced). One request per
/// addon — trying every candidate sequentially at 25s each is
/// how a group took a minute to appear.
pub fn best_candidate<'a>(
    addon: &Addon,
    candidates: &'a [(String, String)],
) -> Option<&'a (String, String)> {
    candidates
        .iter()
        .find(|(t, id)| addon.serves("stream", t, id))
        .or_else(|| candidates.first())
}

/// Subtitle URLs from one addon: (lang, url). Arabic sorted first by caller.
pub fn subtitles(addon: &Addon, typ: &str, video_id: &str) -> Vec<(String, String)> {
    let url = addon.url(&format!("/subtitles/{}/{}.json", typ, enc(video_id)));
    let Ok(v) = get_json_timeout(&url, 5) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(list) = v["subtitles"].as_array() {
        for sub in list {
            if let Some(u) = sub["url"].as_str().filter(|u| u.starts_with("http")) {
                let lang = sub["lang"].as_str().unwrap_or("").to_lowercase();
                out.push((lang, u.to_string()));
            }
        }
    }
    out
}

pub fn is_arabic_lang(lang: &str) -> bool {
    matches!(lang, "ar" | "ara" | "arabic" | "العربية")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranking_prefers_cached_1080_over_cam_4k() {
        let cached = score_source("Torrentio ⚡ 1080p", 4_000_000_000);
        let cam = score_source("2160p CAM", 8_000_000_000);
        assert!(cached > cam);
    }

    #[test]
    fn episode_dates_window_and_dedup() {
        let today = super::super::upcoming::parse_date_days("2026-12-16").unwrap();
        let m = serde_json::json!({"videos":[
            {"season":2,"episode":5,"released":"2026-12-20T11:00:00.000Z","title":"العودة"},
            {"season":2,"episode":5,"released":"2026-12-20"},
            {"season":2,"episode":4,"released":"2026-12-15"},
            {"season":2,"episode":3,"released":"2026-12-01"},
            {"season":2,"episode":6}
        ]});
        let out = parse_episode_dates(&m, today);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].1, today - 1);
        assert_eq!(out[1].0, "الموسم 2 · الحلقة 5 — العودة");
        assert_eq!(out[1].1, today + 4);
    }

    #[test]
    fn stream_candidates_cover_imdb_and_anime() {
        let c = stream_candidates("anime", "kitsu:123:1", "tt999");
        assert!(c.contains(&("series".into(), "tt999".into())));
        assert!(c.contains(&("anime".into(), "kitsu:123:1".into())));
        let e = stream_candidates("series", "tt111:2:3", "tt111");
        assert_eq!(e, vec![("series".into(), "tt111:2:3".into())]);
        let m = stream_candidates("series", "tmdb:456:2:3", "tt111");
        assert!(m.contains(&("series".into(), "tt111:2:3".into())));
    }

    #[test]
    fn manifest_url_keeps_config_query() {
        assert_eq!(manifest_url("https://a/cfg?k=1"), "https://a/cfg/manifest.json?k=1");
        assert_eq!(manifest_url("https://a/manifest.json?k=1"), "https://a/manifest.json?k=1");
    }

    #[test]
    fn has_stream_ignores_prefix_hints() {
        let a = Addon {
            resources: vec![("stream".into(), vec!["series".into()], vec!["kitsu:".into()])],
            ..Default::default()
        };
        assert!(a.has_stream());
        let b = Addon {
            resources: vec![("catalog".into(), vec![], vec![]), ("meta".into(), vec![], vec![])],
            ..Default::default()
        };
        assert!(!b.has_stream());
    }

    #[test]
    fn best_candidate_picks_supported_id_once() {
        let a = Addon {
            resources: vec![("stream".into(), vec!["movie".into()], vec!["tt".into()])],
            ..Default::default()
        };
        let c = vec![
            ("movie".to_string(), "tmdb:1".to_string()),
            ("movie".to_string(), "tt9".to_string()),
        ];
        assert_eq!(best_candidate(&a, &c).unwrap().1, "tt9");
        let b = Addon::default();
        assert_eq!(best_candidate(&b, &c).unwrap().1, "tmdb:1");
    }

    #[test]
    fn serves_checks_prefix() {
        let a = Addon {
            resources: vec![("stream".into(), vec!["movie".into()], vec!["tt".into()])],
            ..Default::default()
        };
        assert!(a.serves("stream", "movie", "tt123"));
        assert!(!a.serves("stream", "series", "tt123"));
        assert!(!a.serves("meta", "movie", "tt123"));
    }
}
