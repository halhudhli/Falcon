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
pub fn check_stream(url: &str) -> bool {
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(8)))
        .user_agent("Falcon/1.0")
        .build();
    let a: ureq::Agent = cfg.into();
    match a.get(url).header("Range", "bytes=0-2047").call() {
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
    let mut r = agent()
        .post(format!("{backend}/auth/v1/token?grant_type=password"))
        .header("apikey", &key)
        .header("Authorization", format!("Bearer {{key}}"))
        .header("Content-Type", "application/json")
        .send_json(json!({"email": email, "password": password}))
        .map_err(|e| format!("فشل تسجيل الدخول: {e}"))?;
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let access = v["access_token"].as_str().ok_or_else(|| {
        v["error_description"].as_str().or(v["msg"].as_str()).unwrap_or("بيانات الدخول غير صحيحة").to_string()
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
    let mut r = agent()
        .get(format!("{}/rest/v1/addons?select=url,name,enabled,sort_order&profile_id=eq.1&order=sort_order.asc", s.backend))
        .header("apikey", &s.publishable_key)
        .header("Authorization", format!("Bearer {}", s.access_token))
        .call()
        .map_err(|e| e.to_string())?;
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    if let Some(rows) = v.as_array() {
        for row in rows {
            if row["enabled"].as_bool() == Some(false) {
                continue;
            }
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

/// Query every Nuvio addon for streams of an IMDb id (Stremio protocol
/// served through the owner's Nuvio account configuration).
pub fn addon_streams(addons: &[String], kind: &str, imdb: &str, season: u32, episode: u32) -> Vec<Source> {
    let mut out = Vec::new();
    let id = if kind == "series" || kind == "anime" {
        format!("{imdb}:{season}:{episode}")
    } else {
        imdb.to_string()
    };
    let typ = if kind == "movie" { "movie" } else { "series" };
    for manifest in addons {
        let base = manifest.trim_end_matches("/manifest.json").trim_end_matches('/');
        let url = format!("{base}/stream/{typ}/{id}.json");
        if let Ok(v) = get_json(&url) {
            if let Some(streams) = v["streams"].as_array() {
                for st in streams {
                    let Some(u) = st["url"].as_str() else { continue };
                    let name = st["name"].as_str().unwrap_or("مصدر").to_string();
                    let title = st["title"].as_str().or(st["description"].as_str()).unwrap_or("").replace('\n', " · ");
                    let quality = ["2160p", "4K", "1080p", "720p", "480p"]
                        .iter()
                        .find(|q| name.contains(**q) || title.contains(**q))
                        .map(|q| q.to_string())
                        .unwrap_or_default();
                    out.push(Source { name, title, url: u.to_string(), quality, size: String::new() });
                    if out.len() >= 60 {
                        return out;
                    }
                }
            }
        }
    }
    out.sort_by_key(|s| match s.quality.as_str() {
        "2160p" | "4K" => 0,
        "1080p" => 1,
        "720p" => 2,
        _ => 3,
    });
    out
}


fn genre_names(ids: Option<&Vec<Value>>) -> String {
    let Some(ids)=ids else { return String::new() };
    ids.iter().filter_map(|g| match g.as_i64().unwrap_or(0) {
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
                    cast: Vec::new(),
                    studio: String::new(),
                    episodes: Vec::new(),
                    progress: 0.0,
                    upcoming: if date > "2026-12-15" { date.to_string() } else { String::new() },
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
        if let Some(gs) = v["genres"].as_array() {
            title.genres = gs.iter().filter_map(|g| g["name"].as_str()).collect::<Vec<_>>().join(" · ");
        }
        if let Some(cast) = v["credits"]["cast"].as_array() {
            title.cast = cast
                .iter()
                .take(12)
                .map(|c| (c["name"].as_str().unwrap_or("").into(), c["character"].as_str().unwrap_or("").into()))
                .collect();
        }
        if let Some(co) = v["production_companies"].as_array().and_then(|a| a.first()) {
            title.studio = co["name"].as_str().unwrap_or("").to_string();
        }
        if kind == "tv" {
            if let Some(seasons) = v["seasons"].as_array() {
                let count: u32 = seasons
                    .iter()
                    .filter(|s| s["season_number"].as_u64().unwrap_or(0) > 0)
                    .map(|s| s["episode_count"].as_u64().unwrap_or(0) as u32)
                    .sum();
                title.episodes = (1..=count.min(200))
                    .map(|n| crate::data::Episode {
                        n,
                        name: format!("الحلقة {n}"),
                        rating: title.rating,
                        filler: false,
                        aired: String::new(),
                    })
                    .collect();
            }
        }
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
                kind: if mt == "movie" { "movie" } else { "series" },
                year: r["release_date"].as_str().or(r["first_air_date"].as_str())
                    .and_then(|d| d.get(..4)).and_then(|y| y.parse().ok()).unwrap_or(0),
                rating: r["vote_average"].as_f64().unwrap_or(0.0) as f32,
                genres: genre_names(r["genre_ids"].as_array()),
                story: r["overview"].as_str().unwrap_or("").into(),
                hue: 0x2c2350,
                imdb: String::new(),
                tmdb_id: r["id"].as_i64().unwrap_or(0),
                poster: r["poster_path"].as_str().unwrap_or("").into(),
                cast: Vec::new(), studio: String::new(), episodes: Vec::new(),
                progress: 0.0, upcoming: String::new(),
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

pub fn parse_m3u(text: &str) -> Vec<Channel> {
    let mut out = Vec::new();
    let mut cur = Channel::default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            cur = Channel::default();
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
pub fn epg_now_next(url: &str) -> Result<Vec<(String, String, String)>, String> {
    let bytes = get_bytes(url)?;
    let text = if url.ends_with(".gz") {
        let mut s = String::new();
        flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut s).map_err(|e| e.to_string())?;
        s
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    // (channel, title, start) — caller picks now/next by order per channel.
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
        out.push((attr("channel"), title, attr("start")));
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
    let mut r = agent()
        .post(format!(
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.0-flash:generateContent?key={key}"
        ))
        .header("Content-Type", "application/json")
        .send_json(json!({"contents": [{"parts": [{"text": prompt}]}]}))
        .map_err(|e| e.to_string())?;
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    Ok(v["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .unwrap_or("لا رد من مساعد Falcon")
        .to_string())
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
fn agent_status() -> ureq::Agent {
    // Parse error bodies ourselves (polling answers 400 while pending).
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .user_agent("Falcon/1.0 (Android tablet; Rust)")
        .http_status_as_error(false)
        .build()
        .into()
}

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
    Ok(format!(
        "اكتملت مزامنة Simkl: أفلام {} · مسلسلات {} · أنمي {}",
        count("movies"), count("shows"), count("anime")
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
    for k in ["movies", "shows", "items", "watchlist", "watched"] {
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
            "اكتملت مزامنة MDBList ({name}): شاهد {w} · قيد المشاهدة {p}"
        )),
        (Ok(w), Err(_)) => Ok(format!("اكتملت مزامنة MDBList ({name}): شاهد {w}")),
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
