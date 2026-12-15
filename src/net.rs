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

// ---------------- TMDB (Arabic-first, owner's key) ----------------
pub fn tmdb_catalogue(key: &str) -> Result<Vec<Title>, String> {
    let mut out = Vec::new();
    let mut id = 1000;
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
                id += 1;
                let name = r["title"].as_str().or(r["name"].as_str()).unwrap_or("").to_string();
                if name.is_empty() {
                    continue;
                }
                let date = r["release_date"].as_str().or(r["first_air_date"].as_str()).unwrap_or("");
                out.push(Title {
                    id,
                    name,
                    kind: if kind == "movie" { "movie" } else if kind == "anime" { "anime" } else { "series" },
                    year: date.get(..4).and_then(|y| y.parse().ok()).unwrap_or(0),
                    rating: r["vote_average"].as_f64().unwrap_or(0.0) as f32,
                    genres: String::new(),
                    story: r["overview"].as_str().unwrap_or("").to_string(),
                    hue: 0x24304d,
                    imdb: String::new(),
                    tmdb_id: r["id"].as_i64().unwrap_or(0),
                    poster: r["poster_path"].as_str().unwrap_or("").to_string(),
                    cast: Vec::new(),
                    studio: String::new(),
                    episodes: Vec::new(),
                    progress: 0.0,
                    upcoming: String::new(),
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
    let mut id = 5000;
    if let Some(rows) = v["results"].as_array() {
        for r in rows.iter().take(25) {
            let mt = r["media_type"].as_str().unwrap_or("");
            if mt != "movie" && mt != "tv" {
                continue;
            }
            id += 1;
            out.push(Title {
                id,
                name: r["title"].as_str().or(r["name"].as_str()).unwrap_or("").into(),
                kind: if mt == "movie" { "movie" } else { "series" },
                year: r["release_date"].as_str().or(r["first_air_date"].as_str())
                    .and_then(|d| d.get(..4)).and_then(|y| y.parse().ok()).unwrap_or(0),
                rating: r["vote_average"].as_f64().unwrap_or(0.0) as f32,
                genres: String::new(),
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
    let text = get_text(&format!("https://iptv-org.github.io/iptv/countries/{code}.m3u"))?;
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

// ---------------- Gemini companion (owner's key) ----------------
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
        .unwrap_or("لا رد من الرفيق")
        .to_string())
}

// ---------------- YouTube Data (owner's key) ----------------
pub fn youtube_trending(key: &str) -> Result<Vec<(String, String, String)>, String> {
    let v = get_json(&format!(
        "https://www.googleapis.com/youtube/v3/videos?part=snippet&chart=mostPopular&regionCode=SA&maxResults=25&key={key}"
    ))?;
    let mut out = Vec::new();
    if let Some(rows) = v["items"].as_array() {
        for r in rows {
            out.push((
                r["snippet"]["title"].as_str().unwrap_or("").into(),
                r["snippet"]["channelTitle"].as_str().unwrap_or("").into(),
                r["id"].as_str().unwrap_or("").into(),
            ));
        }
    }
    Ok(out)
}

// ---------------- Simkl linking + sync (Trakt ignored by owner's order) ----------------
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
