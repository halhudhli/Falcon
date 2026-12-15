//! Real network integrations. Keyless public paths first (iptv-org, ESPN,
//! Deezer); account/key paths wired for Nuvio, TMDB, Gemini, YouTube.
use crate::data::{Channel, Match, Source, Title, Track};
use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .user_agent("Falcon/1.0 (Android tablet; Rust)")
        .build()
        .into()
}

/// Agent that returns error responses instead of Err, so callers can read
/// the provider's error body and status code themselves.
fn agent_status() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .user_agent("Falcon/1.0 (Android tablet; Rust)")
        .http_status_as_error(false)
        .build()
        .into()
}

fn error_message(v: &Value, fallback: &str) -> String {
    v["error"]["message"].as_str()
        .or_else(|| v["error_description"].as_str())
        .or_else(|| v["msg"].as_str())
        .or_else(|| v["message"].as_str())
        .or_else(|| v["error"].as_str())
        .unwrap_or(fallback)
        .to_string()
}

pub fn get_text(url: &str) -> Result<String, String> {
    let mut r = agent().get(url).call().map_err(|e| e.to_string())?;
    r.body_mut().read_to_string().map_err(|e| e.to_string())
}

pub fn get_json(url: &str) -> Result<Value, String> {
    let mut r = agent().get(url).call().map_err(|e| e.to_string())?;
    r.body_mut().read_json().map_err(|e| e.to_string())
}

pub fn get_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut r = agent().get(url).call().map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    r.body_mut().as_reader().read_to_end(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Stream health: ranged GET, any 2xx/3xx with bytes counts as alive.
pub fn check_stream(url: &str, headers: &[(String, String)]) -> bool {
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .user_agent("Falcon/1.0")
        .build();
    let a: ureq::Agent = cfg.into();
    let mut req = a.get(url).header("Range", "bytes=0-2047");
    for (k, v) in headers {
        if !k.eq_ignore_ascii_case("range") { req = req.header(k, v); }
    }
    match req.call() {
        Ok(mut r) => {
            let code = r.status().as_u16();
            if !(200..400).contains(&code) {
                return false;
            }
            let mut buf = [0u8; 512];
            r.body_mut().as_reader().read(&mut buf).map(|n| n > 0).unwrap_or(false)
        }
        Err(_) => false,
    }
}

// ---------------- Nuvio ----------------
pub struct NuvioSession {
    pub backend: String,
    pub publishable_key: String,
    pub access_token: String,
    pub refresh_token: String,
    pub user_id: String,
    pub email: String,
}

// Official Nuvio server is baked in (mawj ServerConfiguration); the
// /.well-known/nuvio discovery document is only for self-hosted servers.
const NUVIO_BACKEND: &str = "https://api.nuvio.tv";
const NUVIO_PUBLISHABLE_KEY: &str = "sb_publishable_1Clq8rlTVACkdcZuqr6_AD__xUUC_EN";

pub fn nuvio_login(email: &str, password: &str) -> Result<NuvioSession, String> {
    let backend = NUVIO_BACKEND.to_string();
    let key = NUVIO_PUBLISHABLE_KEY.to_string();
    let mut r = agent_status()
        .post(format!("{backend}/auth/v1/token?grant_type=password"))
        .header("apikey", &key)
        .header("Authorization", format!("Bearer {key}"))
        .header("Content-Type", "application/json")
        .send_json(json!({"email": email, "password": password}))
        .map_err(|e| format!("فشل تسجيل الدخول: {e}"))?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let access = v["access_token"].as_str().ok_or_else(|| {
        format!("فشل تسجيل الدخول ({status}): {}", error_message(&v, "بيانات الدخول غير صحيحة"))
    })?;
    Ok(NuvioSession {
        backend,
        publishable_key: key,
        access_token: access.to_string(),
        refresh_token: v["refresh_token"].as_str().unwrap_or("").to_string(),
        user_id: v["user"]["id"].as_str().unwrap_or("").to_string(),
        email: email.to_string(),
    })
}

/// Addon manifest URLs from the owner's Nuvio account (sources via Nuvio only).
pub fn nuvio_addons(s: &NuvioSession) -> Result<Vec<String>, String> {
    let mut r = agent_status()
        .get(format!("{}/rest/v1/addons?select=url,sort_order&profile_id=eq.1&order=sort_order.asc", s.backend))
        .header("apikey", &s.publishable_key)
        .header("Authorization", format!("Bearer {}", s.access_token))
        .call()
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        // Status-prefixed so the caller refreshes only on 401/403.
        return Err(format!("{status}: {}", error_message(&v, "تعذّر جلب إضافات Nuvio")));
    }
    let mut out = Vec::new();
    if let Some(rows) = v.as_array() {
        for row in rows {
            for k in ["url", "manifest_url", "manifestUrl", "addon_url"] {
                if let Some(u) = row[k].as_str() {
                    if u.starts_with("http") && !out.contains(&u.to_string()) {
                        out.push(u.to_string());
                    }
                    break;
                }
            }
        }
    }
    Ok(out)
}


// ---------------- Addon engine (Stremio protocol via Nuvio) ----------------
// The owner's 17 addons are pulled live: manifests first (resources,
// types, id prefixes, catalogs), then every catalog that needs no extra
// becomes a home row, search hits searchable catalogs, meta enriches a
// title with real episodes, and streams/subtitles are asked of every
// addon that serves the video id, in parallel.
#[derive(Clone, Debug, Default)]
pub struct CatalogDef {
    pub addon: usize,
    pub typ: String,
    pub id: String,
    pub name: String,
    pub searchable: bool,
    pub needs_extra: bool,
}

#[derive(Clone, Debug, Default)]
pub struct AddonInfo {
    pub name: String,
    pub manifest_url: String,
    pub base: String,
    pub query: String, // manifest URL query (config), appended to every request
    pub resources: Vec<(String, Vec<String>, Vec<String>)>,
    pub types: Vec<String>,
    pub prefixes: Vec<String>,
    pub catalogs: Vec<CatalogDef>,
}

impl AddonInfo {
    fn serves(&self, resource: &str, typ: &str, id: &str) -> bool {
        for (name, types, prefixes) in &self.resources {
            if name != resource { continue; }
            let types = if types.is_empty() { &self.types } else { types };
            let prefixes = if prefixes.is_empty() { &self.prefixes } else { prefixes };
            let type_ok = types.is_empty() || types.iter().any(|t| t == typ);
            let id_ok = prefixes.is_empty() || prefixes.iter().any(|p| id.starts_with(p.as_str()));
            if type_ok && id_ok { return true; }
        }
        false
    }
}

fn str_list(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default()
}

fn addon_base(manifest: &str) -> String {
    let no_query = manifest.split('?').next().unwrap_or(manifest);
    no_query.trim_end_matches("/manifest.json").trim_end_matches('/').to_string()
}

fn addon_url(addon: &AddonInfo, path: &str) -> String {
    if addon.query.is_empty() {
        format!("{}{path}", addon.base)
    } else {
        format!("{}{path}?{}", addon.base, addon.query)
    }
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' =>
            (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect()
}

fn parallel<T: Send>(jobs: Vec<impl FnOnce() -> T + Send>) -> Vec<T> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = jobs.into_iter().map(|j| scope.spawn(j)).collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    })
}

/// Fetch and parse every addon manifest in parallel. Failed manifests are
/// reported by name in the second return value, never silently dropped.
pub fn fetch_addons(urls: &[String]) -> (Vec<AddonInfo>, Vec<String>) {
    let jobs: Vec<_> = urls.iter().cloned().enumerate().map(|(idx, url)| move || {
        let manifest_url = if url.ends_with("/manifest.json") || url.contains("/manifest.json?") {
            url.clone()
        } else {
            format!("{}/manifest.json", url.trim_end_matches('/'))
        };
        match get_json(&manifest_url) {
            Ok(v) => {
                let mut resources = Vec::new();
                if let Some(rows) = v["resources"].as_array() {
                    for r in rows {
                        if let Some(name) = r.as_str() {
                            resources.push((name.to_string(), Vec::new(), Vec::new()));
                        } else if let Some(name) = r["name"].as_str() {
                            resources.push((name.to_string(), str_list(&r["types"]), str_list(&r["idPrefixes"])));
                        }
                    }
                }
                let mut catalogs = Vec::new();
                if let Some(rows) = v["catalogs"].as_array() {
                    for c in rows {
                        let (Some(typ), Some(id)) = (c["type"].as_str(), c["id"].as_str()) else { continue };
                        let extras = c["extra"].as_array().cloned().unwrap_or_default();
                        let needs_extra = extras.iter().any(|e| e["isRequired"].as_bool() == Some(true))
                            || !str_list(&c["extraRequired"]).is_empty();
                        let searchable = extras.iter().any(|e| e["name"].as_str() == Some("search"))
                            || str_list(&c["extraSupported"]).iter().any(|e| e == "search");
                        catalogs.push(CatalogDef {
                            addon: idx, typ: typ.into(), id: id.into(),
                            name: c["name"].as_str().unwrap_or("").into(),
                            searchable, needs_extra,
                        });
                    }
                }
                Ok(AddonInfo {
                    name: v["name"].as_str().unwrap_or("إضافة").into(),
                    base: addon_base(&manifest_url),
                    query: manifest_url.split_once('?').map(|(_, q)| q.to_string()).unwrap_or_default(),
                    manifest_url,
                    resources,
                    types: str_list(&v["types"]),
                    prefixes: str_list(&v["idPrefixes"]),
                    catalogs,
                })
            }
            Err(e) => Err(format!("{url}: {e}")),
        }
    }).collect();
    let mut addons = Vec::new();
    let mut failed = Vec::new();
    for r in parallel(jobs) {
        match r { Ok(a) => addons.push(a), Err(e) => failed.push(e) }
    }
    // catalog addon indices must point into the compacted vec
    let order: Vec<String> = addons.iter().map(|a| a.manifest_url.clone()).collect();
    for (i, a) in addons.iter_mut().enumerate() {
        for c in a.catalogs.iter_mut() { c.addon = i; }
        let _ = &order;
    }
    (addons, failed)
}

fn title_id(typ: &str, content_id: &str) -> i32 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in format!("{typ}:{content_id}").bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    (h % 900_000_000) as i32 + 1
}

fn preview_title(m: &Value, fallback_type: &str, addon_name: &str) -> Option<Title> {
    let content_id = m["id"].as_str().or(m["imdb_id"].as_str()).unwrap_or("").to_string();
    let name = m["name"].as_str().unwrap_or("").to_string();
    if content_id.is_empty() || name.is_empty() { return None; }
    let typ = m["type"].as_str().unwrap_or(fallback_type);
    let kind: &'static str = match typ {
        "movie" => "movie",
        "anime" => "anime",
        _ => "series",
    };
    let year_text = m["releaseInfo"].as_str().or(m["year"].as_str()).unwrap_or("");
    let year: u32 = year_text.chars().take(4).collect::<String>().parse().unwrap_or(0);
    let rating: f32 = m["imdbRating"].as_str().and_then(|r| r.parse().ok())
        .or_else(|| m["imdbRating"].as_f64().map(|r| r as f32)).unwrap_or(0.0);
    let genres = {
        let g = str_list(&m["genres"]);
        if g.is_empty() { str_list(&m["genre"]).join(" · ") } else { g.join(" · ") }
    };
    Some(Title {
        id: title_id(typ, &content_id),
        name: name.clone(),
        original: name,
        kind,
        year,
        rating,
        genres,
        story: m["description"].as_str().unwrap_or("").into(),
        hue: 0x1c2438,
        imdb: if content_id.starts_with("tt") { content_id.clone() } else { String::new() },
        tmdb_id: 0,
        poster: m["poster"].as_str().unwrap_or("").into(),
        background: m["background"].as_str().unwrap_or("").into(),
        logo: m["logo"].as_str().unwrap_or("").into(),
        content_id,
        source: addon_name.into(),
        cast: Vec::new(),
        studio: String::new(),
        episodes: Vec::new(),
        progress: 0.0,
        upcoming: String::new(),
        last_watched: 0,
        resume_secs: 0.0,
        resume_video_id: String::new(),
    })
}

/// Pull every no-extra catalog from every addon in parallel. Returns the
/// deduped titles, home rows (row title, title ids) in addon order, and
/// how many catalogs answered.
pub fn addon_catalogue(addons: &[AddonInfo]) -> (Vec<Title>, Vec<(String, Vec<i32>)>, usize) {
    let defs: Vec<CatalogDef> = addons.iter()
        .flat_map(|a| a.catalogs.iter().filter(|c| !c.needs_extra).cloned())
        .take(28)
        .collect();
    let jobs: Vec<_> = defs.iter().cloned().map(|def| {
        let addon = addons[def.addon].clone();
        move || {
            let url = addon_url(&addon, &format!("/catalog/{}/{}.json", def.typ, enc(&def.id)));
            let titles = get_json(&url).ok()
                .and_then(|v| v["metas"].as_array().cloned())
                .map(|rows| rows.iter().take(40)
                    .filter_map(|m| preview_title(m, &def.typ, &addon.name)).collect::<Vec<_>>())
                .unwrap_or_default();
            (def, addon.name.clone(), titles)
        }
    }).collect();
    let mut titles: Vec<Title> = Vec::new();
    let mut rows: Vec<(String, Vec<i32>)> = Vec::new();
    let mut answered = 0usize;
    for (def, addon_name, found) in parallel(jobs) {
        if found.is_empty() { continue; }
        answered += 1;
        let mut ids = Vec::new();
        for t in found {
            if let Some(existing) = titles.iter_mut().find(|x| x.id == t.id) {
                if existing.poster.is_empty() { existing.poster = t.poster.clone(); }
                if existing.background.is_empty() { existing.background = t.background.clone(); }
                if existing.story.is_empty() { existing.story = t.story.clone(); }
            } else {
                titles.push(t.clone());
            }
            if !ids.contains(&t.id) { ids.push(t.id); }
        }
        let row_name = if def.name.is_empty() { addon_name.clone() } else { def.name.clone() };
        rows.push((format!("{row_name} · {addon_name}"), ids));
    }
    (titles, rows, answered)
}

/// Search every searchable addon catalog in parallel.
pub fn addon_search(addons: &[AddonInfo], q: &str) -> Vec<Title> {
    let defs: Vec<CatalogDef> = addons.iter()
        .flat_map(|a| a.catalogs.iter().filter(|c| c.searchable).cloned())
        .collect();
    let jobs: Vec<_> = defs.into_iter().map(|def| {
        let addon = addons[def.addon].clone();
        let q = q.to_string();
        move || {
            let url = addon_url(&addon, &format!("/catalog/{}/{}/search={}.json",
                def.typ, enc(&def.id), enc(&q)));
            get_json(&url).ok()
                .and_then(|v| v["metas"].as_array().cloned())
                .map(|rows| rows.iter().take(25)
                    .filter_map(|m| preview_title(m, &def.typ, &addon.name)).collect::<Vec<_>>())
                .unwrap_or_default()
        }
    }).collect();
    let mut out: Vec<Title> = Vec::new();
    for found in parallel(jobs) {
        for t in found {
            if !out.iter().any(|x| x.id == t.id) { out.push(t); }
        }
    }
    out
}

/// Enrich a title from the first addon that serves its meta: real
/// episodes with video ids, cast, directors, runtime, artwork.
pub fn addon_meta(addons: &[AddonInfo], title: &mut Title) -> bool {
    let typ = title.kind; // movie | series | anime, requested as-is
    let id = if title.content_id.is_empty() { title.imdb.clone() } else { title.content_id.clone() };
    if id.is_empty() { return false; }
    for addon in addons.iter().filter(|a| a.serves("meta", typ, &id)) {
        let url = addon_url(addon, &format!("/meta/{}/{}.json", typ, enc(&id)));
        let Ok(v) = get_json(&url) else { continue };
        let m = &v["meta"];
        if m.is_null() { continue; }
        // An empty meta (no episodes/cast/story/art) is not an answer:
        // keep asking the next addon instead of stopping here.
        let useful = m["videos"].as_array().is_some_and(|a| !a.is_empty())
            || !str_list(&m["cast"]).is_empty()
            || m["description"].as_str().is_some_and(|d| !d.is_empty())
            || m["poster"].as_str().is_some_and(|d| !d.is_empty())
            || m["background"].as_str().is_some_and(|d| !d.is_empty());
        if !useful { continue; }
        if let Some(p) = preview_title(m, typ, &addon.name) {
            title.kind = p.kind;
            if title.name.is_empty() || title.name == title.content_id { title.name = p.name; }
            if title.story.is_empty() { title.story = p.story; }
            if title.poster.is_empty() { title.poster = p.poster; }
            if title.background.is_empty() { title.background = p.background; }
            if title.logo.is_empty() { title.logo = p.logo; }
            if title.rating == 0.0 { title.rating = p.rating; }
            if title.genres.is_empty() { title.genres = p.genres; }
            if title.year == 0 { title.year = p.year; }
        }
        let cast = str_list(&m["cast"]);
        if !cast.is_empty() && title.cast.is_empty() {
            title.cast = cast.into_iter().take(16).map(|n| (n, String::new())).collect();
        }
        if title.studio.is_empty() {
            let directors = str_list(&m["director"]);
            if !directors.is_empty() { title.studio = directors.join("، "); }
        }
        if let Some(videos) = m["videos"].as_array() {
            let mut eps: Vec<crate::data::Episode> = videos.iter().filter_map(|e| {
                let vid = e["id"].as_str()?.to_string();
                Some(crate::data::Episode {
                    video_id: vid,
                    season: e["season"].as_u64().unwrap_or(0) as u32,
                    n: e["episode"].as_u64().or(e["number"].as_u64()).unwrap_or(0) as u32,
                    name: e["name"].as_str().or(e["title"].as_str()).unwrap_or("").into(),
                    rating: 0.0,
                    filler: false,
                    aired: e["released"].as_str().unwrap_or("").get(..10).unwrap_or("").into(),
                })
            }).collect();
            eps.sort_by_key(|e| (if e.season == 0 { 999 } else { e.season }, e.n));
            if !eps.is_empty() { title.episodes = eps; }
        }
        return true;
    }
    false
}

fn parse_size_bytes(text: &str) -> u64 {
    let lower = text.to_lowercase();
    for (unit, mult) in [("gb", 1e9f64), ("gib", 1073741824.0), ("mb", 1e6), ("mib", 1048576.0)] {
        if let Some(pos) = lower.find(unit) {
            let before = &lower[..pos];
            let num: String = before.chars().rev()
                .skip_while(|c| *c == ' ')
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect::<String>().chars().rev().collect();
            if let Ok(n) = num.parse::<f64>() { return (n * mult) as u64; }
        }
    }
    0
}

fn parse_stream(addon_name: &str, st: &Value) -> Option<Source> {
    let url = st["url"].as_str()?.to_string();
    if !url.starts_with("http") { return None; }
    let name = st["name"].as_str().unwrap_or(addon_name).replace('\n', " ");
    let title = st["title"].as_str().or(st["description"].as_str()).unwrap_or("")
        .replace('\n', " · ");
    let hints = &st["behaviorHints"];
    let filename = hints["filename"].as_str().unwrap_or("");
    let text = format!("{name} {title} {filename}").to_lowercase();
    let quality = ["2160p", "4k", "1440p", "1080p", "720p", "480p", "360p"].iter()
        .find(|q| text.contains(**q))
        .map(|q| if *q == "4k" { "2160p".to_string() } else { q.to_string() })
        .unwrap_or_default();
    let bytes = hints["videoSize"].as_u64()
        .or_else(|| hints["videoSize"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or_else(|| parse_size_bytes(&text));
    let size = if bytes > 0 {
        if bytes >= 1_000_000_000 { format!("{:.1} GB", bytes as f64 / 1e9) }
        else { format!("{:.0} MB", bytes as f64 / 1e6) }
    } else { String::new() };
    let mut headers = Vec::new();
    if let Some(req) = hints["proxyHeaders"]["request"].as_object() {
        for (k, v) in req {
            if let Some(v) = v.as_str() { headers.push((k.clone(), v.to_string())); }
        }
    }
    let cached = text.contains('⚡') || text.contains("instant") || text.contains("cached")
        || ["[rd+]", "[tb+]", "[ad+]", "[pm+]", "[dl+]", "[ed+]", "[oc+]", "[pp+]"]
            .iter().any(|m| text.contains(m));
    let arabic = text.contains("arabic") || text.contains("عرب");
    Some(Source {
        name, title, url, quality, size,
        addon: addon_name.into(), headers, cached, arabic,
    })
}

/// Streams from every addon serving this video, in parallel, best first:
/// quality, then cached, then Arabic, then size.
/// Returns (playable sources, count of infoHash/externalUrl-only streams
/// that cannot play in-app, so the UI can say so honestly).
pub fn addon_streams(addons: &[AddonInfo], typ: &str, video_id: &str) -> (Vec<Source>, usize) {
    let serving: Vec<AddonInfo> = addons.iter()
        .filter(|a| a.serves("stream", typ, video_id)).cloned().collect();
    let jobs: Vec<_> = serving.into_iter().map(|addon| {
        let (typ, video_id) = (typ.to_string(), video_id.to_string());
        move || {
            let url = addon_url(&addon, &format!("/stream/{}/{}.json", typ, enc(&video_id)));
            let rows = get_json(&url).ok()
                .and_then(|v| v["streams"].as_array().cloned())
                .unwrap_or_default();
            let unplayable = rows.iter().filter(|st| {
                st["url"].as_str().is_none_or(|u| !u.starts_with("http"))
                    && (st["infoHash"].as_str().is_some_and(|h| !h.is_empty())
                        || st["externalUrl"].as_str().is_some_and(|u| !u.is_empty()))
            }).count();
            (rows.iter().filter_map(|st| parse_stream(&addon.name, st)).collect::<Vec<_>>(),
             unplayable)
        }
    }).collect();
    let results = parallel(jobs);
    let unplayable: usize = results.iter().map(|(_, n)| *n).sum();
    let mut out: Vec<Source> = results.into_iter().flat_map(|(v, _)| v).collect();
    let rank = |s: &Source| match s.quality.as_str() {
        "2160p" => 0, "1440p" => 1, "1080p" => 2, "720p" => 3, "480p" => 4, _ => 5,
    };
    out.sort_by(|a, b| rank(a).cmp(&rank(b))
        .then(b.cached.cmp(&a.cached))
        .then(b.arabic.cmp(&a.arabic)));
    out.truncate(120);
    (out, unplayable)
}

/// Subtitles from every serving addon: (url, lang, addon). Arabic first.
pub fn addon_subtitles(addons: &[AddonInfo], typ: &str, video_id: &str) -> Vec<(String, String, String)> {
    let serving: Vec<AddonInfo> = addons.iter()
        .filter(|a| a.serves("subtitles", typ, video_id)).cloned().collect();
    let jobs: Vec<_> = serving.into_iter().map(|addon| {
        let (typ, video_id) = (typ.to_string(), video_id.to_string());
        move || {
            let url = addon_url(&addon, &format!("/subtitles/{}/{}.json", typ, enc(&video_id)));
            get_json(&url).ok()
                .and_then(|v| v["subtitles"].as_array().cloned())
                .map(|rows| rows.iter().filter_map(|s| {
                    let u = s["url"].as_str()?.to_string();
                    let lang = s["lang"].as_str().unwrap_or("").to_string();
                    Some((u, lang, addon.name.clone()))
                }).collect::<Vec<_>>())
                .unwrap_or_default()
        }
    }).collect();
    let mut out: Vec<(String, String, String)> = parallel(jobs).into_iter().flatten().collect();
    out.sort_by_key(|(_, lang, _)| {
        let l = lang.to_lowercase();
        if l.starts_with("ar") || l.contains("arab") { 0 } else if l.starts_with("en") { 1 } else { 2 }
    });
    out.truncate(60);
    out
}

/// Refresh a Nuvio session with its refresh token. Returns the new pair.
pub fn nuvio_refresh(s: &NuvioSession) -> Result<(String, String), String> {
    if s.refresh_token.is_empty() { return Err("لا رمز تجديد محفوظ".into()); }
    let mut r = agent_status()
        .post(format!("{}/auth/v1/token?grant_type=refresh_token", s.backend))
        .header("apikey", &s.publishable_key)
        .header("Authorization", format!("Bearer {}", s.publishable_key))
        .header("Content-Type", "application/json")
        .send_json(json!({"refresh_token": s.refresh_token}))
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let access = v["access_token"].as_str().ok_or_else(|| {
        format!("انتهت جلسة Nuvio ({status}): {} — يُسجَّل الدخول مجددًا",
            error_message(&v, "رمز التجديد غير صالح"))
    })?;
    Ok((access.to_string(),
        v["refresh_token"].as_str().unwrap_or(&s.refresh_token).to_string()))
}

/// Continue-watching from the account (profile 1): (content_id, type,
/// video_id, progress 0..1, last_watched).
pub fn nuvio_progress(s: &NuvioSession) -> Vec<(String, String, String, f32, i64, f64)> {
    let Ok(mut r) = agent()
        .post(format!("{}/rest/v1/rpc/sync_pull_watch_progress", s.backend))
        .header("apikey", &s.publishable_key)
        .header("Authorization", format!("Bearer {}", s.access_token))
        .header("Content-Type", "application/json")
        .send_json(json!({"p_profile_id": 1, "p_limit": 80}))
    else { return Vec::new() };
    let Ok(v) = r.body_mut().read_json::<Value>() else { return Vec::new() };
    let Some(rows) = v.as_array() else { return Vec::new() };
    let num = |row: &Value, k: &str| row[k].as_f64()
        .or_else(|| row[k].as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0);
    let mut best: std::collections::HashMap<String, (String, String, String, f32, i64, f64)> =
        std::collections::HashMap::new();
    for row in rows {
        let (pos, dur) = (num(row, "position"), num(row, "duration"));
        if dur <= 0.0 || pos <= 30_000.0 || pos >= dur * 0.92 { continue; }
        let cid = row["content_id"].as_str().unwrap_or("").to_string();
        if cid.is_empty() { continue; }
        let at = num(row, "last_watched") as i64;
        // position/duration share a unit; >10000 means milliseconds.
        let pos_secs = if dur > 10_000.0 { pos / 1000.0 } else { pos };
        let entry = (cid.clone(),
            row["content_type"].as_str().unwrap_or("movie").to_string(),
            row["video_id"].as_str().unwrap_or(&cid).to_string(),
            (pos / dur) as f32, at, pos_secs);
        match best.get(&cid) {
            Some(old) if old.4 >= at => {}
            _ => { best.insert(cid, entry); }
        }
    }
    let mut out: Vec<_> = best.into_values().collect();
    out.sort_by_key(|e| std::cmp::Reverse(e.4));
    out.truncate(20);
    out
}

fn genre_names(ids: Option<&Vec<Value>>) -> String {
    let Some(ids)=ids else { return String::new() };
    ids.iter().map(|g| match g.as_i64().unwrap_or(0) {
        28|10759=>"أكشن",12=>"مغامرة",16=>"أنمي",35=>"كوميديا",80=>"جريمة",
        99=>"وثائقي",18=>"دراما",10751=>"عائلة",14|10765=>"خيال",36=>"تاريخ",
        27=>"رعب",10402=>"موسيقى",9648=>"غموض",10749=>"رومانسي",878=>"خيال علمي",
        53=>"إثارة",10752=>"حرب",37=>"غربي",_=>""}).filter(|s|!s.is_empty())
        .collect::<Vec<_>>().join(" · ")
}
fn stable_id(tmdb:i64, kind:&str)->i32{ let base=if kind=="movie"{0}else{1_000_000}; base + (tmdb % 900_000) as i32 + 100_000 }

// ---------------- TMDB (Arabic-first, owner's key) ----------------
pub fn tmdb_catalogue(key: &str) -> Result<Vec<Title>, String> {
    let mut out = Vec::new();
    for (path, kind) in [
        ("trending/movie/week", "movie"),
        ("trending/tv/week", "series"),
        ("discover/tv?with_genres=16&with_original_language=ja&sort_by=popularity.desc", "anime"),
    ] {
        let sep = if path.contains('?') { '&' } else { '?' };
        let v = get_json(&format!(
            "https://api.themoviedb.org/3/{path}{sep}api_key={key}&language=ar-SA"
        ))?;
        if let Some(rows) = v["results"].as_array() {
            for r in rows.iter().take(20) {
                let name = r["title"].as_str().or(r["name"].as_str()).unwrap_or("").to_string();
                if name.is_empty() {
                    continue;
                }
                let date = r["release_date"].as_str().or(r["first_air_date"].as_str()).unwrap_or("");
                out.push(Title {
                    id: stable_id(r["id"].as_i64().unwrap_or(0), kind),
                    original: r["original_title"].as_str()
                        .or(r["original_name"].as_str()).unwrap_or(&name).to_string(),
                    name,
                    kind: if kind == "movie" { "movie" } else if kind == "anime" { "anime" } else { "series" },
                    year: date.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0),
                    rating: r["vote_average"].as_f64().unwrap_or(0.0) as f32,
                    genres: genre_names(r["genre_ids"].as_array()),
                    story: r["overview"].as_str().unwrap_or("").to_string(),
                    hue: 0x24304d,
                    imdb: String::new(),
                    tmdb_id: r["id"].as_i64().unwrap_or(0),
                    poster: r["poster_path"].as_str().unwrap_or("").to_string(),
                    background: r["backdrop_path"].as_str().map(|b| format!("https://image.tmdb.org/t/p/w1280{b}")).unwrap_or_default(),
                    logo: String::new(), content_id: String::new(), source: "TMDB".into(),
                    cast: Vec::new(),
                    studio: String::new(),
                    episodes: Vec::new(),
                    progress: 0.0,
                    upcoming: if date > "2026-12-15" { date.to_string() } else { String::new() },
                    last_watched: 0, resume_secs: 0.0, resume_video_id: String::new(),
                });
            }
        }
    }
    if out.is_empty() {
        return Err("لم يرجع TMDB بيانات — يُتحقق من المفتاح".into());
    }
    Ok(out)
}

pub fn tmdb_details(key: &str, title: &mut Title) {
    let kind = if title.kind == "movie" { "movie" } else { "tv" };
    let url = format!(
        "https://api.themoviedb.org/3/{kind}/{}?api_key={key}&language=ar-SA&append_to_response=external_ids,credits",
        title.tmdb_id
    );
    if let Ok(v) = get_json(&url) {
        if let Some(imdb) = v["external_ids"]["imdb_id"].as_str().or(v["imdb_id"].as_str()) {
            title.imdb = imdb.to_string();
        }
        if let Some(o) = v["original_title"].as_str().or(v["original_name"].as_str()) {
            if !o.is_empty() { title.original = o.to_string(); }
        }
        if title.story.is_empty() {
            title.story = v["overview"].as_str().unwrap_or("").to_string();
        }
        if title.genres.is_empty() {
            if let Some(gs) = v["genres"].as_array() {
                title.genres = gs.iter().filter_map(|g| g["name"].as_str()).collect::<Vec<_>>().join(" · ");
            }
        }
        if title.cast.is_empty() {
          if let Some(cast) = v["credits"]["cast"].as_array() {
            title.cast = cast
                .iter()
                .take(12)
                .map(|c| (c["name"].as_str().unwrap_or("").into(), c["character"].as_str().unwrap_or("").into()))
                .collect();
          }
        }
        if title.studio.is_empty() {
            if let Some(co) = v["production_companies"].as_array().and_then(|a| a.first()) {
                title.studio = co["name"].as_str().unwrap_or("").to_string();
            }
        }
        // No fabricated episodes: real episodes (with video ids) come from
        // addon meta; TMDB season counts alone cannot address a stream.
    }
}

pub fn tmdb_search(key: &str, q: &str) -> Result<Vec<Title>, String> {
    let enc: String = q.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect();
    let v = get_json(&format!(
        "https://api.themoviedb.org/3/search/multi?api_key={key}&language=ar-SA&query={enc}"
    ))?;
    let mut out = Vec::new();
    if let Some(rows) = v["results"].as_array() {
        for r in rows.iter().take(25) {
            let mt = r["media_type"].as_str().unwrap_or("");
            if mt != "movie" && mt != "tv" {
                continue;
            }
            out.push(Title {
                id: stable_id(r["id"].as_i64().unwrap_or(0), &mt),
                name: r["title"].as_str().or(r["name"].as_str()).unwrap_or("").into(),
                original: r["original_title"].as_str()
                    .or(r["original_name"].as_str()).unwrap_or("").into(),
                kind: if mt == "movie" { "movie" }
                    else if r["original_language"].as_str() == Some("ja")
                        && r["genre_ids"].as_array().is_some_and(|g| g.iter().any(|x| x.as_i64() == Some(16)))
                    { "anime" } else { "series" },
                year: r["release_date"].as_str().or(r["first_air_date"].as_str())
                    .and_then(|d| d.get(..4)).and_then(|y| y.parse().ok()).unwrap_or(0),
                rating: r["vote_average"].as_f64().unwrap_or(0.0) as f32,
                genres: genre_names(r["genre_ids"].as_array()),
                story: r["overview"].as_str().unwrap_or("").into(),
                hue: 0x2c2350,
                imdb: String::new(),
                tmdb_id: r["id"].as_i64().unwrap_or(0),
                poster: r["poster_path"].as_str().unwrap_or("").into(),
                background: r["backdrop_path"].as_str().map(|b| format!("https://image.tmdb.org/t/p/w1280{b}")).unwrap_or_default(),
                logo: String::new(), content_id: String::new(), source: "TMDB".into(),
                cast: Vec::new(), studio: String::new(), episodes: Vec::new(),
                progress: 0.0, upcoming: String::new(),
                last_watched: 0, resume_secs: 0.0, resume_video_id: String::new(),
            });
        }
    }
    Ok(out)
}

// ---------------- Live TV: iptv-org ----------------
pub fn iptv_country(code: &str) -> Result<Vec<Channel>, String> {
    let url = if code.is_empty() { "https://iptv-org.github.io/iptv/index.m3u".to_string() } else { format!("https://iptv-org.github.io/iptv/countries/{code}.m3u") };
    let text = get_text(&url)?;
    Ok(parse_m3u(&text))
}

fn set_header(headers: &mut Vec<(String, String)>, key: &str, value: &str) {
    let (key, value) = (key.trim(), value.trim());
    if key.is_empty() || value.is_empty() { return; }
    if let Some(slot) = headers.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
        slot.1 = value.to_string();
    } else {
        headers.push((key.to_string(), value.to_string()));
    }
}

pub fn parse_m3u(text: &str) -> Vec<Channel> {
    let mut out = Vec::new();
    let mut cur = Channel::default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("#EXTVLCOPT:") {
            // e.g. #EXTVLCOPT:http-referrer=https://… / http-user-agent=…
            if let Some((k, v)) = rest.split_once('=') {
                let key = match k.trim().to_lowercase().as_str() {
                    "http-referrer" | "http-referer" => "Referer",
                    "http-user-agent" => "User-Agent",
                    _ => "",
                };
                if !key.is_empty() { set_header(&mut cur.headers, key, v); }
            }
        } else if let Some(rest) = line.strip_prefix("#EXTINF:") {
            // EXTVLCOPT may precede EXTINF; keep its headers.
            let pending = if cur.name.is_empty() {
                std::mem::take(&mut cur.headers)
            } else { Vec::new() };
            cur = Channel::default();
            cur.headers = pending;
            cur.name = rest.rsplit(',').next().unwrap_or("").trim().to_string();
            for attr in ["tvg-id", "tvg-logo", "group-title"] {
                if let Some(pos) = rest.find(&format!("{attr}=\"")) {
                    let tail = &rest[pos + attr.len() + 2..];
                    if let Some(end) = tail.find('"') {
                        let val = tail[..end].to_string();
                        match attr {
                            "tvg-id" => cur.tvg_id = val,
                            "tvg-logo" => cur.logo = val,
                            _ => cur.group = val,
                        }
                    }
                }
            }
            for (attr, key) in [("http-referrer", "Referer"), ("http-referer", "Referer"),
                                ("http-user-agent", "User-Agent")] {
                if let Some(pos) = rest.find(&format!("{attr}=\"")) {
                    let tail = &rest[pos + attr.len() + 2..];
                    if let Some(end) = tail.find('"') {
                        set_header(&mut cur.headers, key, &tail[..end]);
                    }
                }
            }
            let lower = rest.to_lowercase();
            cur.region_locked = lower.contains("geo-blocked") || lower.contains("not 24/7");
        } else if line.starts_with("http") && !cur.name.is_empty() {
            cur.url = line.to_string();
            out.push(std::mem::take(&mut cur));
            if out.len() >= 400 {
                break;
            }
        }
    }
    out
}

/// Minimal XMLTV now/next parser for a user-supplied guide URL (.xml or .xml.gz).
/// (channel, title, start, stop) with raw XMLTV timestamps; the caller
/// picks now/next by actual start/stop against the current time.
pub fn epg_now_next(url: &str) -> Result<Vec<(String, String, String, String)>, String> {
    let bytes = get_bytes(url)?;
    let text = if url.ends_with(".gz") {
        let mut s = String::new();
        flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut s).map_err(|e| e.to_string())?;
        s
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let mut out = Vec::new();
    for chunk in text.split("<programme ").skip(1).take(4000) {
        let attr = |name: &str| -> String {
            chunk.find(&format!("{name}=\""))
                .and_then(|p| chunk[p + name.len() + 2..].find('"').map(|e| chunk[p + name.len() + 2..p + name.len() + 2 + e].to_string()))
                .unwrap_or_default()
        };
        let title = chunk
            .split("<title")
            .nth(1)
            .and_then(|t| t.split('>').nth(1))
            .and_then(|t| t.split('<').next())
            .unwrap_or("")
            .to_string();
        out.push((attr("channel"), title, attr("start"), attr("stop")));
    }
    Ok(out)
}

// ---------------- Sports: ESPN public scoreboard ----------------
pub fn espn_scores(league_path: &str) -> Result<Vec<Match>, String> {
    let v = get_json(&format!(
        "https://site.api.espn.com/apis/site/v2/sports/{league_path}/scoreboard"
    ))?;
    let mut out = Vec::new();
    if let Some(events) = v["events"].as_array() {
        for e in events.iter().take(30) {
            let comp = &e["competitions"][0];
            let mut sides = Vec::new();
            if let Some(cs) = comp["competitors"].as_array() {
                for c in cs {
                    sides.push(format!(
                        "{} {}",
                        c["team"]["displayName"].as_str().unwrap_or(""),
                        c["score"].as_str().unwrap_or("-")
                    ));
                }
            }
            let state = e["status"]["type"]["state"].as_str().unwrap_or("");
            out.push(Match {
                title: if sides.is_empty() {
                    e["name"].as_str().unwrap_or("مباراة").to_string()
                } else {
                    sides.join("  ×  ")
                },
                sub: e["status"]["type"]["detail"].as_str().unwrap_or("").to_string(),
                meta: e["date"].as_str().unwrap_or("").get(..16).unwrap_or("").replace('T', " "),
                live: state == "in",
            });
        }
    }
    Ok(out)
}

// ---------------- Music: Deezer chart/search (preview playback) ----------------
pub fn deezer_tracks(query: Option<&str>) -> Result<Vec<Track>, String> {
    let url = match query {
        Some(q) => {
            let enc: String = q.bytes().map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => (b as char).to_string(),
                b' ' => "%20".into(),
                _ => format!("%{b:02X}"),
            }).collect();
            format!("https://api.deezer.com/search?q={enc}&limit=30")
        }
        None => "https://api.deezer.com/chart/0/tracks?limit=30".to_string(),
    };
    let v = get_json(&url)?;
    let rows = v["data"].as_array().cloned().unwrap_or_default();
    Ok(rows
        .iter()
        .map(|r| Track {
            title: r["title"].as_str().unwrap_or("").into(),
            artist: r["artist"]["name"].as_str().unwrap_or("").into(),
            preview: r["preview"].as_str().unwrap_or("").into(),
            album: r["album"]["title"].as_str().unwrap_or("").into(),
        })
        .collect())
}

// ---------------- Gemini — Falcon assistant (owner's key) ----------------
pub fn gemini_ask(key: &str, prompt: &str) -> Result<String, String> {
    let mut r = agent_status()
        .post("https://generativelanguage.googleapis.com/v1beta/models/gemini-3.6-flash:generateContent")
        .header("Content-Type", "application/json")
        .header("x-goog-api-key", key)
        .send_json(json!({"contents": [{"parts": [{"text": prompt}]}]}))
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!("Gemini ({status}): {}", error_message(&v, "رفض الطلب")));
    }
    v["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .map(|t| t.to_string())
        .ok_or_else(|| error_message(&v, "لا رد من مساعد Falcon"))
}

// ---------------- YouTube keyless (Stream Tube experience, MIT) ----------------
// Search and trending run on Innertube with no Data API key at all; the
// in-app key field stays optional and is never required. Trending uses a
// view-count-sorted Innertube search (FEtrending browse is rejected).
fn yt_search_innertube(q: &str, params: Option<&str>) -> Result<Vec<(String, String, String)>, String> {
    let mut body = json!({"context": {"client": {
        "clientName": "WEB", "clientVersion": "2.20251120.01.00",
        "hl": "ar", "gl": "SA"}}, "query": q});
    if let Some(p) = params { body["params"] = json!(p); }
    let mut r = agent()
        .post("https://www.youtube.com/youtubei/v1/search?prettyPrint=false")
        .header("Content-Type", "application/json")
        .send_json(body).map_err(|e| e.to_string())?;
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    fn runs(v: &Value) -> String {
        v["runs"].as_array().map(|rs| rs.iter()
            .filter_map(|r| r["text"].as_str()).collect::<Vec<_>>().join(""))
            .unwrap_or_default()
    }
    fn walk(v: &Value, out: &mut Vec<(String, String, String)>) {
        match v {
            Value::Object(map) => {
                if let Some(vr) = map.get("videoRenderer") {
                    let id = vr["videoId"].as_str().unwrap_or("");
                    if !id.is_empty() && !out.iter().any(|(_, _, i)| i == id) {
                        out.push((runs(&vr["title"]), runs(&vr["ownerText"]), id.into()));
                    }
                }
                for x in map.values() { walk(x, out); }
            }
            Value::Array(rows) => for x in rows { walk(x, out); },
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(&v, &mut out);
    if out.is_empty() { return Err("لا نتائج يوتيوب".into()); }
    Ok(out)
}

/// Keyless YouTube search (Innertube). Verified live: "One piece".
pub fn youtube_search(q: &str) -> Result<Vec<(String, String, String)>, String> {
    yt_search_innertube(q, Some("EgIQAQ%3D%3D"))
}

/// Keyless trending: view-count-sorted Innertube search, Arabic first.
pub fn youtube_trending() -> Result<Vec<(String, String, String)>, String> {
    yt_search_innertube("الرائج اليوم السعودية", Some("CAMSAhAB"))
        .or_else(|_| yt_search_innertube("trending today", Some("CAMSAhAB")))
}

// ---------------- Simkl linking + sync ----------------
// The owner's SIMKL_CLIENT_ID comes from the same registration Mawj uses
// (AUTH V1 PIN flow: GET /oauth/pin, poll /oauth/pin/{code}). AUTH V2
// registrations refuse V1, so V2 device flow is tried as a fallback.
fn simkl_params(client_id: &str) -> String {
    format!("client_id={client_id}&app-name=falcon&app-version=1.0")
}

/// Link Simkl: `show` receives the Arabic instruction with the user code as
/// soon as it exists; then polls until approval or expiry and returns the
/// access token. Blocks the calling thread (call from a worker).
pub fn simkl_link(client_id: &str, show: impl Fn(String)) -> Result<String, String> {
    // --- AUTH V1 PIN ---
    let v1 = agent_status()
        .get(format!("https://api.simkl.com/oauth/pin?{}", simkl_params(client_id)))
        .call()
        .map_err(|e| e.to_string())
        .and_then(|mut r| {
            let code = r.status().as_u16();
            let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
            if (200..300).contains(&code) && v["user_code"].as_str().is_some() {
                Ok(v)
            } else {
                Err(format!("V1 {code}"))
            }
        });
    if let Ok(v) = v1 {
        let user_code = v["user_code"].as_str().unwrap_or_default().to_string();
        let url = v["verification_uri"].as_str().unwrap_or("https://simkl.com/pin");
        let interval = v["interval"].as_u64().unwrap_or(5).max(3);
        let expires = v["expires_in"].as_u64().unwrap_or(900);
        show(format!("رمز ربط Simkl {user_code} — يُدخل في {url} ويُنتظر الاعتماد"));
        let deadline = std::time::Instant::now() + Duration::from_secs(expires);
        while std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_secs(interval));
            let Ok(mut r) = agent_status()
                .get(format!(
                    "https://api.simkl.com/oauth/pin/{user_code}?{}",
                    simkl_params(client_id)
                ))
                .call()
            else { continue };
            let Ok(v) = r.body_mut().read_json::<Value>() else { continue };
            if let Some(tok) = v["access_token"].as_str().filter(|s| !s.is_empty()) {
                return Ok(tok.to_string());
            }
            if v["result"].as_str() == Some("KO") && v["message"].as_str().is_some_and(|m| m.contains("expired")) {
                break;
            }
        }
        return Err("انتهت مهلة رمز Simkl قبل الاعتماد".into());
    }
    // --- AUTH V2 device flow (fallback for V2 registrations) ---
    let mut r = agent_status()
        .post("https://api.simkl.com/oauth2/device")
        .send_json(json!({"client_id": client_id, "scope": "media:read media:write"}))
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let device_code = v["device_code"].as_str().unwrap_or_default().to_string();
    if !(200..300).contains(&status) || device_code.is_empty() {
        return Err(format!(
            "رفض Simkl بدء الربط ({status}): {}",
            v["error_description"].as_str().or(v["error"].as_str()).unwrap_or("معرّف عميل غير صالح")
        ));
    }
    let user_code = v["user_code"].as_str().unwrap_or_default();
    let url = v["verification_uri_complete"].as_str()
        .or_else(|| v["verification_uri"].as_str()).unwrap_or("https://simkl.com/pin");
    let mut interval = v["interval"].as_u64().unwrap_or(5).max(3);
    let expires = v["expires_in"].as_u64().unwrap_or(900);
    show(format!("رمز ربط Simkl {user_code} — يُفتح {url} ويُنتظر الاعتماد"));
    let deadline = std::time::Instant::now() + Duration::from_secs(expires);
    while std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_secs(interval));
        let Ok(mut r) = agent_status()
            .post("https://api.simkl.com/oauth2/token")
            .send_json(json!({
                "client_id": client_id,
                "device_code": device_code,
                "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
            }))
        else { continue };
        let Ok(v) = r.body_mut().read_json::<Value>() else { continue };
        if let Some(tok) = v["access_token"].as_str().filter(|s| !s.is_empty()) {
            return Ok(tok.to_string());
        }
        match v["error"].as_str() {
            Some("slow_down") => interval += 5,
            Some("expired_token") | Some("access_denied") => break,
            _ => {}
        }
    }
    Err("انتهت مهلة رمز Simkl قبل الاعتماد".into())
}

/// Read the linked Simkl library (all-items) and summarise counts.
pub fn simkl_sync(client_id: &str, token: &str) -> Result<String, String> {
    let mut r = agent_status()
        .get(format!("https://api.simkl.com/sync/all-items?{}", simkl_params(client_id)))
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!("رفض Simkl المزامنة ({status}) — يُعاد الربط برمز جهاز"));
    }
    let count = |k: &str| v[k].as_array().map(|a| a.len()).unwrap_or(0);
    let (movies, shows, anime) = (count("movies"), count("shows"), count("anime"));
    Ok(format!(
        "قُرئت مكتبة Simkl (عدّ فقط، لم تُدمج في مكتبة Falcon بعد): المجموع {} — أفلام {movies} · مسلسلات {shows} · أنمي {anime}",
        movies + shows + anime
    ))
}

// ---------------- MDBList sync (owner's API key) ----------------
fn mdblist_get(key: &str, path: &str) -> Result<Value, String> {
    let mut r = agent_status()
        .get(format!("https://api.mdblist.com{path}?apikey={key}"))
        .call()
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if (200..300).contains(&status) {
        Ok(v)
    } else {
        Err(format!(
            "رفض MDBList الطلب ({status}): {}",
            v["error"].as_str().unwrap_or("مفتاح غير صالح")
        ))
    }
}

fn mdblist_count(v: &Value) -> usize {
    if let Some(a) = v.as_array() {
        return a.len();
    }
    // Sum every typed array present (movies+shows+anime+episodes);
    // generic containers are only a fallback to avoid double counting.
    let typed: usize = ["movies", "shows", "anime", "episodes"].iter()
        .map(|k| v[k].as_array().map(|a| a.len()).unwrap_or(0)).sum();
    if typed > 0 { return typed; }
    for k in ["items", "watchlist", "watched"] {
        if let Some(a) = v[k].as_array() {
            return a.len();
        }
    }
    0
}

/// Verify the MDBList key against /user, then read watched + playback sync
/// lists and summarise. Read-only; nothing is written back.
pub fn mdblist_sync(key: &str) -> Result<String, String> {
    let user = mdblist_get(key, "/user")?;
    let name = user["username"].as_str().unwrap_or("حساب MDBList");
    let watched = mdblist_get(key, "/sync/watched").map(|v| mdblist_count(&v));
    let playback = mdblist_get(key, "/sync/playback").map(|v| mdblist_count(&v));
    match (watched, playback) {
        (Ok(w), Ok(p)) => Ok(format!(
            "قُرئت مزامنة MDBList ({name}) (عدّ فقط، لم تُدمج في مكتبة Falcon بعد): شاهد {w} · قيد المشاهدة {p} · المجموع {}",
            w + p
        )),
        (Ok(w), Err(_)) => Ok(format!(
            "قُرئت مزامنة MDBList ({name}) (عدّ فقط، لم تُدمج في مكتبة Falcon بعد): شاهد {w}")),
        (Err(e), _) => Err(format!("مفتاح MDBList صالح ({name}) لكن تعذّرت قراءة المزامنة: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_m3u() {
        let text = "#EXTM3U\n#EXTINF:-1 tvg-id=\"A.sa\" tvg-logo=\"l.png\" group-title=\"News\",Channel A\nhttps://x/a.m3u8\n#EXTINF:-1 group-title=\"Sport\",Channel B\nhttps://x/b.m3u8\n";
        let chans = parse_m3u(text);
        assert_eq!(chans.len(), 2);
        assert_eq!(chans[0].name, "Channel A");
        assert_eq!(chans[0].tvg_id, "A.sa");
        assert_eq!(chans[1].group, "Sport");
    }
    #[test]
    fn parses_m3u_headers() {
        let text = "#EXTM3U\n#EXTINF:-1 http-referrer=\"https://ref.example\" http-user-agent=\"UA/1\",A\n#EXTVLCOPT:http-user-agent=UA/2\nhttps://x/a.m3u8\n";
        let chans = parse_m3u(text);
        assert_eq!(chans.len(), 1);
        assert!(chans[0].headers.iter().any(|(k, v)| k == "Referer" && v == "https://ref.example"));
        assert!(chans[0].headers.iter().any(|(k, v)| k == "User-Agent" && v == "UA/2"));
    }
}

// ---------------- YouTube ad-free (Stream-Tube method, MIT) ----------------
// Adapted functionally from Avaneesh-Inamdar/Stream-Tube-Desktop (MIT):
// the visionOS Innertube client returns an HLS manifest that needs neither
// a PO token nor JS challenge solving, so libmpv plays it with no ads.
// iOS client is the fallback. SponsorBlock segments skip in-video sponsors.
fn yt_visitor_data() -> String {
    let body = json!({"context": {"client": {
        "clientName": "WEB", "clientVersion": "2.20251120.01.00",
        "hl": "ar", "gl": "SA"}}});
    let Ok(mut r) = agent()
        .post("https://www.youtube.com/youtubei/v1/visitor_id?prettyPrint=false")
        .header("Content-Type", "application/json")
        .send_json(body)
    else { return String::new() };
    let Ok(v) = r.body_mut().read_json::<Value>() else { return String::new() };
    v["responseContext"]["visitorData"].as_str().unwrap_or("").to_string()
}

fn yt_hls_client(video_id: &str, name: &str, version: &str, id: &str, ua: &str,
                 device: Value, visitor: &str) -> Result<String, String> {
    let mut client = json!({
        "clientName": name, "clientVersion": version,
        "hl": "ar", "gl": "SA", "userAgent": ua});
    if let (Some(c), Some(d)) = (client.as_object_mut(), device.as_object()) {
        for (k, v) in d { c.insert(k.clone(), v.clone()); }
    }
    if !visitor.is_empty() {
        client["visitorData"] = json!(visitor);
    }
    let body = json!({"videoId": video_id, "contentCheckOk": true,
        "racyCheckOk": true, "context": {"client": client}});
    let mut req = agent()
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .header("Content-Type", "application/json")
        .header("User-Agent", ua)
        .header("X-YouTube-Client-Name", id)
        .header("X-YouTube-Client-Version", version)
        .header("Origin", "https://www.youtube.com");
    if !visitor.is_empty() {
        req = req.header("X-Goog-Visitor-Id", visitor);
    }
    let mut r = req.send_json(body).map_err(|e| e.to_string())?;
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if let Some(hls) = v["streamingData"]["hlsManifestUrl"].as_str() {
        if !hls.is_empty() { return Ok(hls.to_string()); }
    }
    let reason = v["playabilityStatus"]["reason"].as_str()
        .unwrap_or("لا بث متاح لهذا المقطع");
    Err(reason.to_string())
}

/// Ad-free HLS stream for a YouTube video id (visionOS, then iOS).
pub fn youtube_hls(video_id: &str) -> Result<String, String> {
    let visitor = yt_visitor_data();
    yt_hls_client(video_id, "VISIONOS", "1.02", "101",
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15",
        json!({"deviceMake": "Apple", "deviceModel": "RealityDevice17,1",
               "osName": "visionOS", "osVersion": "26.5.23O471"}),
        &visitor)
    .or_else(|_| yt_hls_client(video_id, "IOS", "20.10.4", "5",
        "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
        json!({"deviceMake": "Apple", "deviceModel": "iPhone16,2",
               "osName": "iPhone", "osVersion": "18.3.2.22D82"}),
        ""))
}

/// SponsorBlock skip segments (start, end) in seconds; empty on any failure.
pub fn sponsor_segments(video_id: &str) -> Vec<(f64, f64)> {
    use sha2::{Digest, Sha256};
    let hash = format!("{:x}", Sha256::digest(video_id.as_bytes()));
    let cats = "%5B%22sponsor%22%2C%22selfpromo%22%2C%22interaction%22%2C%22intro%22%2C%22outro%22%5D";
    let url = format!("https://sponsor.ajay.app/api/skipSegments/{}?categories={cats}",
                      &hash[..4]);
    let Ok(v) = get_json(&url) else { return Vec::new() };
    let Some(rows) = v.as_array() else { return Vec::new() };
    for row in rows {
        if row["videoID"].as_str() != Some(video_id) { continue; }
        let mut out = Vec::new();
        if let Some(segs) = row["segments"].as_array() {
            for s in segs {
                if s["actionType"].as_str() != Some("skip") { continue; }
                if let (Some(a), Some(b)) = (s["segment"][0].as_f64(), s["segment"][1].as_f64()) {
                    if b > a { out.push((a, b)); }
                }
            }
        }
        out.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
        return out;
    }
    Vec::new()
}

// ---------------- Work music: AnimeThemes + soundtrack ----------------
/// One playable work-music row: (label, sub, url, audio_only).
pub type OstRow = (String, String, String, bool);

fn url_escape(s: &str) -> String {
    s.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' =>
            (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect()
}

/// Anime opening/ending themes from AnimeThemes (free, no key):
/// search the anime, then expand themes -> entries -> videos (+audio).
fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Exact-title match only: normalized original name must equal the result
/// name (or a synonym), and the year must agree when both are known.
pub fn anime_themes(name: &str, year: u32) -> Result<Vec<OstRow>, String> {
    let search = get_json(&format!(
        "https://api.animethemes.moe/search?q={}&include[anime]=animesynonyms",
        url_escape(name)))?;
    let want = norm(name);
    let slug = search["search"]["anime"].as_array()
        .and_then(|rows| rows.iter().find(|r| {
            let name_ok = norm(r["name"].as_str().unwrap_or("")) == want
                || r["animesynonyms"].as_array().map(|syns| syns.iter().any(|s|
                    norm(s["text"].as_str().unwrap_or("")) == want)).unwrap_or(false);
            let y = r["year"].as_u64().unwrap_or(0) as u32;
            name_ok && (year == 0 || y == 0 || y == year)
        }))
        .and_then(|r| r["slug"].as_str())
        .ok_or("لا مطابقة موثوقة في AnimeThemes لهذا العمل")?.to_string();
    let v = get_json(&format!(
        "https://api.animethemes.moe/anime/{slug}?include=animethemes.animethemeentries.videos.audio,animethemes.song.artists"))?;
    let mut out = Vec::new();
    if let Some(themes) = v["anime"]["animethemes"].as_array() {
        for th in themes {
            let kind = match th["type"].as_str().unwrap_or("") {
                "OP" => "أوپنينق", "ED" => "إندينق", other => other,
            };
            let seq = th["sequence"].as_u64().unwrap_or(1);
            let song = th["song"]["title"].as_str().unwrap_or("");
            let artists = th["song"]["artists"].as_array()
                .map(|a| a.iter().filter_map(|x| x["name"].as_str())
                    .collect::<Vec<_>>().join("، "))
                .unwrap_or_default();
            let label = format!("{kind} {seq} — {song}");
            if let Some(entries) = th["animethemeentries"].as_array() {
                for e in entries {
                    if let Some(videos) = e["videos"].as_array() {
                        // best resolution first
                        let mut vids: Vec<&Value> = videos.iter().collect();
                        vids.sort_by_key(|x| std::cmp::Reverse(
                            x["resolution"].as_u64().unwrap_or(0)));
                        if let Some(vid) = vids.first() {
                            if let Some(link) = vid["link"].as_str() {
                                out.push((label.clone(),
                                    format!("فيديو · {artists}"), link.into(), false));
                            }
                            if let Some(link) = vid["audio"]["link"].as_str() {
                                out.push((label.clone(),
                                    format!("صوت فقط · {artists}"), link.into(), true));
                            }
                        }
                    }
                }
            }
        }
    }
    if out.is_empty() { return Err("لا أوپنينق أو إندينق متاح لهذا العمل".into()); }
    Ok(out)
}

/// Soundtrack songs for a movie/show. Tunefind's API is paid-only, so its
/// public page is tried first; iTunes Search (free, no key) is the fallback
/// with 30s previews. Rows link onward to ad-free YouTube playback by title.
pub fn soundtrack(title: &str, year: u32) -> Result<Vec<OstRow>, String> {
    if let Ok(rows) = tunefind_page(title, year) {
        if !rows.is_empty() { return Ok(rows); }
    }
    let q = url_escape(&format!("{title} soundtrack"));
    let v = get_json(&format!(
        "https://itunes.apple.com/search?term={q}&media=music&entity=song&limit=25"))?;
    let mut out = Vec::new();
    if let Some(rows) = v["results"].as_array() {
        for r in rows {
            let track = r["trackName"].as_str().unwrap_or("");
            let artist = r["artistName"].as_str().unwrap_or("");
            let album = r["collectionName"].as_str().unwrap_or("");
            if track.is_empty() { continue; }
            // precise: album must name this work and be its soundtrack,
            // release year must agree when known; no generic results
            let album_n = norm(album);
            let title_n = norm(title);
            let is_ost = album_n.contains("soundtrack")
                || album_n.contains("motionpicture")
                || album_n.contains("originalscore")
                || album_n.contains("musicscore");
            if title_n.is_empty() || !album_n.contains(&title_n) || !is_ost { continue; }
            let rel = r["releaseDate"].as_str().unwrap_or("")
                .get(..4).and_then(|y| y.parse::<u32>().ok()).unwrap_or(0);
            if year != 0 && rel != 0 && rel.abs_diff(year) > 1 { continue; }
            // url carries the YouTube query; playback resolves it ad-free
            out.push((track.into(), format!("{artist} · {album}"),
                      format!("ytq:{track} {artist}"), false));
        }
    }
    if out.is_empty() { return Err("لا مطابقة ساوند تراك موثوقة لهذا العمل".into()); }
    Ok(out)
}

fn tunefind_page(title: &str, year: u32) -> Result<Vec<OstRow>, String> {
    let slug: String = title.to_lowercase().chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let slug = slug.trim_matches('-').replace("--", "-");
    for url in [format!("https://www.tunefind.com/movie/{slug}-{year}"),
                format!("https://www.tunefind.com/show/{slug}")] {
        let Ok(html) = get_text(&url) else { continue };
        let mut out = Vec::new();
        // song rows: <a ... href="/song/...">Title</a> near artist links
        for part in html.split("href=\"/song/").skip(1).take(40) {
            let Some(end) = part.find("</a>") else { continue };
            let text = part[..end].rsplit('>').next().unwrap_or("").trim();
            if text.is_empty() || text.len() > 120 { continue; }
            out.push((text.to_string(), "Tunefind".into(),
                      format!("ytq:{text} {title} soundtrack"), false));
        }
        if !out.is_empty() { return Ok(out); }
    }
    Err("Tunefind غير متاح".into())
}
