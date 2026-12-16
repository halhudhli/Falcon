//! Simkl + MDBList sync (read side). Credentials are entered inside the
//! app only and stored Keystore-encrypted with the other keys; nothing
//! is baked in. No key / no link => an honest state line, never fake
//! counts. Simkl links with the PIN flow (client_id from the app, code
//! approved at simkl.com/pin); the access token is kept as the
//! `simkl_token` key. MDBList uses its API key directly.

use super::{agent_status, enc, error_message};
use crate::data::Title;
use serde_json::Value;

#[derive(Clone, Debug, Default)]
pub struct TrackerSync {
    /// Honest Arabic status/counter line for settings + diagnostics.
    pub line: String,
    /// Watching / plan-to-watch (Simkl) or watchlist (MDBList) titles,
    /// merged into «مكتبتي» by the caller (deduped there).
    pub titles: Vec<Title>,
    /// `typ:id` keys of completed items, merged into the watched set.
    pub watched: Vec<String>,
}

fn get(url: &str, bearer: &str) -> Result<Value, String> {
    let mut req = agent_status().get(url);
    if !bearer.is_empty() {
        req = req.header("Authorization", format!("Bearer {bearer}"));
    }
    let mut r = req.call().map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r
        .body_mut()
        .read_json()
        .map_err(|_| format!("رد غير مفهوم ({status})"))?;
    if status >= 400 {
        return Err(format!("{status}: {}", error_message(&v, "رُفض الطلب")));
    }
    Ok(v)
}

// ---------------- Simkl ----------------

const SIMKL: &str = "https://api.simkl.com";

fn simkl_q(client_id: &str) -> String {
    format!(
        "client_id={}&app-name=falcon&app-version={}",
        enc(client_id),
        env!("CARGO_PKG_VERSION")
    )
}

#[derive(Clone, Debug)]
pub struct SimklPin {
    pub user_code: String,
    pub verification_url: String,
    pub expires_in: u64,
    pub interval: u64,
}

pub fn simkl_pin_start(client_id: &str) -> Result<SimklPin, String> {
    let v = get(
        &format!("{SIMKL}/oauth/pin?{}", simkl_q(client_id)),
        "",
    )?;
    parse_pin(&v)
}

fn parse_pin(v: &Value) -> Result<SimklPin, String> {
    let user_code = v["user_code"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| error_message(v, "لم يُرجع Simkl رمزًا"))?
        .to_string();
    Ok(SimklPin {
        user_code,
        verification_url: v["verification_url"]
            .as_str()
            .unwrap_or("https://simkl.com/pin")
            .to_string(),
        expires_in: v["expires_in"].as_u64().unwrap_or(900),
        interval: v["interval"].as_u64().unwrap_or(5).max(2),
    })
}

/// One poll: Ok(Some(token)) once approved, Ok(None) while pending.
pub fn simkl_pin_poll(client_id: &str, user_code: &str) -> Result<Option<String>, String> {
    let v = get(
        &format!(
            "{SIMKL}/oauth/pin/{}?{}",
            enc(user_code),
            simkl_q(client_id)
        ),
        "",
    )?;
    Ok(parse_pin_poll(&v))
}

fn parse_pin_poll(v: &Value) -> Option<String> {
    v["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn simkl_poster(path: &Value) -> String {
    match path.as_str() {
        Some(p) if p.starts_with("http") => p.to_string(),
        Some(p) if !p.is_empty() => {
            format!("https://wsrv.nl/?url=https://simkl.in/posters/{p}_m.webp&q=90")
        }
        _ => String::new(),
    }
}

/// Full library read: counts per status, watching/plan titles for the
/// library, completed ids for the watched set.
pub fn simkl_sync(client_id: &str, token: &str) -> Result<TrackerSync, String> {
    let v = get(
        &format!("{SIMKL}/sync/all-items/all/all?{}", simkl_q(client_id)),
        token,
    )?;
    Ok(parse_simkl(&v))
}

fn parse_simkl(v: &Value) -> TrackerSync {
    let (mut watching, mut plan, mut completed, mut hold, mut dropped) = (0, 0, 0, 0, 0);
    let mut out = TrackerSync::default();
    for (key, typ, block) in [
        ("shows", "series", "show"),
        ("movies", "movie", "movie"),
        ("anime", "anime", "anime"),
    ] {
        let Some(items) = v[key].as_array() else { continue };
        for item in items {
            let status = item["status"].as_str().unwrap_or("");
            match status {
                "watching" => watching += 1,
                "plantowatch" => plan += 1,
                "completed" => completed += 1,
                "hold" => hold += 1,
                "dropped" => dropped += 1,
                _ => {}
            }
            let m = &item[block];
            let name = m["title"].as_str().unwrap_or("").to_string();
            let ids = &m["ids"];
            let id = ids["imdb"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .or_else(|| {
                    ids["tmdb"]
                        .as_i64()
                        .map(|n| format!("tmdb:{n}"))
                        .or_else(|| ids["simkl"].as_i64().map(|n| format!("simkl:{n}")))
                })
                .unwrap_or_default();
            if name.is_empty() || id.is_empty() {
                continue;
            }
            if status == "completed" {
                out.watched.push(format!("{typ}:{id}"));
            }
            if status == "watching" || status == "plantowatch" {
                let watched_eps = item["watched_episodes_count"].as_i64().unwrap_or(0);
                let total_eps = item["total_episodes_count"].as_i64().unwrap_or(0);
                out.titles.push(Title {
                    id,
                    typ: typ.to_string(),
                    name,
                    poster: simkl_poster(&m["poster"]),
                    year: m["year"]
                        .as_i64()
                        .map(|y| y.to_string())
                        .unwrap_or_default(),
                    addon: "Simkl".to_string(),
                    progress: if total_eps > 0 {
                        (watched_eps as f32 / total_eps as f32).clamp(0.0, 1.0)
                    } else {
                        0.0
                    },
                    ..Default::default()
                });
            }
        }
    }
    let total = watching + plan + completed + hold + dropped;
    out.line = format!(
        "Simkl مربوط — {total} عملًا: {watching} قيد المشاهدة، {plan} مخطط، {completed} مكتمل، {hold} متوقف، {dropped} متروك"
    );
    out
}

// ---------------- MDBList ----------------

const MDB: &str = "https://api.mdblist.com";

/// Owned lists + watchlist read: list names/counts in the line,
/// watchlist titles merged into the library.
pub fn mdblist_sync(key: &str) -> Result<TrackerSync, String> {
    let lists = get(&format!("{MDB}/lists/user?apikey={}", enc(key)), "")?;
    let watch = get(
        &format!("{MDB}/watchlist/items?apikey={}&limit=200", enc(key)),
        "",
    )?;
    Ok(parse_mdblist(&lists, &watch))
}

fn as_items<'a>(v: &'a Value, key: &str) -> Vec<&'a Value> {
    if let Some(a) = v.as_array() {
        return a.iter().collect();
    }
    v[key]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

fn mdb_title(m: &Value, typ: &str) -> Option<Title> {
    let name = m["title"].as_str().filter(|s| !s.is_empty())?.to_string();
    let id = m["imdb_id"]
        .as_str()
        .or_else(|| m["ids"]["imdb"].as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            m["tmdb_id"]
                .as_i64()
                .or_else(|| m["ids"]["tmdb"].as_i64())
                .map(|n| format!("tmdb:{n}"))
        })
        .or_else(|| m["id"].as_i64().map(|n| format!("mdblist:{n}")))?;
    Some(Title {
        id,
        typ: typ.to_string(),
        name,
        poster: m["poster"]
            .as_str()
            .filter(|s| s.starts_with("http"))
            .unwrap_or("")
            .to_string(),
        year: m["release_year"]
            .as_i64()
            .or_else(|| m["year"].as_i64())
            .map(|y| y.to_string())
            .unwrap_or_default(),
        rating: m["score"]
            .as_f64()
            .map(|r| format!("{r:.0}"))
            .unwrap_or_default(),
        addon: "MDBList".to_string(),
        ..Default::default()
    })
}

fn parse_mdblist(lists: &Value, watch: &Value) -> TrackerSync {
    let mut out = TrackerSync::default();
    let owned = as_items(lists, "lists");
    let mut names: Vec<String> = Vec::new();
    let mut listed = 0i64;
    for l in &owned {
        let name = l["name"].as_str().unwrap_or("");
        let n = l["items_count"]
            .as_i64()
            .or_else(|| l["items"].as_i64())
            .unwrap_or(0);
        listed += n;
        if !name.is_empty() && names.len() < 6 {
            names.push(if n > 0 {
                format!("{name} ({n})")
            } else {
                name.to_string()
            });
        }
    }
    for (key, typ) in [("movies", "movie"), ("shows", "series")] {
        for m in as_items(watch, key) {
            if let Some(t) = mdb_title(m, typ) {
                out.titles.push(t);
            }
        }
    }
    // unified watchlist shape fallback: one flat array with mediatype
    if out.titles.is_empty() {
        for m in as_items(watch, "items") {
            let typ = match m["mediatype"].as_str().unwrap_or("") {
                "movie" => "movie",
                _ => "series",
            };
            if let Some(t) = mdb_title(m, typ) {
                out.titles.push(t);
            }
        }
    }
    out.line = format!(
        "MDBList مربوط — {} قائمة ({} عملًا مدرجًا)، قائمة المشاهدة {} عملًا{}",
        owned.len(),
        listed,
        out.titles.len(),
        if names.is_empty() {
            String::new()
        } else {
            format!(": {}", names.join("، "))
        }
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn simkl_parse_counts_titles_watched() {
        let v = json!({
            "shows": [
                {"status": "watching", "watched_episodes_count": 3, "total_episodes_count": 10,
                 "show": {"title": "Show A", "year": 2020, "poster": "74/abc",
                          "ids": {"imdb": "tt111", "simkl": 1}}},
                {"status": "completed",
                 "show": {"title": "Show B", "ids": {"imdb": "tt222"}}}
            ],
            "movies": [
                {"status": "plantowatch",
                 "movie": {"title": "Film C", "year": 2024, "ids": {"tmdb": 42}}}
            ],
            "anime": []
        });
        let s = parse_simkl(&v);
        assert!(s.line.contains("3 عملًا"), "{}", s.line);
        assert_eq!(s.titles.len(), 2);
        assert_eq!(s.titles[0].id, "tt111");
        assert!(s.titles[0].poster.contains("simkl.in/posters/74/abc_m.webp"));
        assert!((s.titles[0].progress - 0.3).abs() < 0.01);
        assert_eq!(s.titles[1].id, "tmdb:42");
        assert_eq!(s.watched, vec!["series:tt222".to_string()]);
    }

    #[test]
    fn simkl_pin_parse_and_poll() {
        let p = parse_pin(&json!({"user_code": "ABC12", "verification_url": "https://simkl.com/pin",
                                  "expires_in": 900, "interval": 5})).unwrap();
        assert_eq!(p.user_code, "ABC12");
        assert_eq!(parse_pin_poll(&json!({"result": "KO"})), None);
        assert_eq!(
            parse_pin_poll(&json!({"access_token": "tok"})),
            Some("tok".to_string())
        );
        assert!(parse_pin(&json!({"error": "bad client"})).is_err());
    }

    #[test]
    fn mdblist_parse_lists_and_watchlist() {
        let lists = json!([
            {"name": "المفضلة", "items_count": 12},
            {"name": "لاحقًا", "items": 3}
        ]);
        let watch = json!({
            "movies": [{"title": "Film", "imdb_id": "tt999", "release_year": 2023,
                        "poster": "https://x/y.jpg"}],
            "shows": [{"title": "Show", "ids": {"tmdb": 7}, "year": 2021}]
        });
        let s = parse_mdblist(&lists, &watch);
        assert!(s.line.contains("2 قائمة"), "{}", s.line);
        assert!(s.line.contains("15 عملًا مدرجًا"), "{}", s.line);
        assert_eq!(s.titles.len(), 2);
        assert_eq!(s.titles[0].id, "tt999");
        assert_eq!(s.titles[1].id, "tmdb:7");
        assert_eq!(s.titles[1].typ, "series");
    }

    #[test]
    fn mdblist_empty_is_honest_zero() {
        let s = parse_mdblist(&json!([]), &json!({"movies": [], "shows": []}));
        assert!(s.line.contains("0 قائمة"), "{}", s.line);
        assert!(s.titles.is_empty());
    }
}
