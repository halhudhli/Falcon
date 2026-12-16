//! Simkl + MDBList sync (read + write-back). Credentials are entered
//! inside the app only and stored Keystore-encrypted with the other
//! keys; nothing is baked in. No key / no link => an honest state
//! line, never fake counts. Simkl links with the PIN flow (client_id
//! from the app, code approved at simkl.com/pin); the access token is
//! kept as the `simkl_token` key. MDBList uses its API key directly.
//!
//! Write-back shapes are the documented ones only (checked
//! 2026-12-16): Simkl `POST /sync/add-to-list` (per-item `to`),
//! `POST /sync/history`, `POST /sync/history/remove` (api.simkl.org);
//! MDBList `POST /watchlist/items/{add,remove}` (direct `imdb`/`tmdb`
//! fields), `POST /sync/watched`, `POST /scrobble/start`
//! (official apiary blueprint, linaspurinis/api.mdblist.com).

use super::{agent_status, enc, error_message};
use crate::data::Title;
use serde_json::{json, Map, Value};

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

// ---------------- Write-back ----------------

/// One user action mirrored to the trackers. Only actions the app
/// actually has: library add/remove, playback start, mark watched,
/// playback completion. No rating action exists in the UI, so no
/// rating write is invented here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackerWrite {
    /// Added to «مكتبتي» => Simkl plantowatch / MDBList watchlist.
    Plan,
    /// Removed from «مكتبتي» => Simkl history/remove (canonical
    /// un-track) / MDBList watchlist remove.
    Remove,
    /// Playback started. Series/anime => Simkl watching; MDBList
    /// scrobble/start (movie too). A movie is never sent to Simkl
    /// watching: the server rewrites that to completed.
    Watching,
    /// Whole title marked watched (movie, or whole show).
    WatchedTitle,
    /// One episode finished (playback completion).
    WatchedEpisode { season: i64, episode: i64 },
}

impl TrackerWrite {
    pub fn label(self) -> &'static str {
        match self {
            TrackerWrite::Plan => "إضافة للمكتبة",
            TrackerWrite::Remove => "إزالة من المكتبة",
            TrackerWrite::Watching => "بدء تشغيل",
            TrackerWrite::WatchedTitle => "وسم مشاهَد",
            TrackerWrite::WatchedEpisode { .. } => "إكمال حلقة",
        }
    }
}

/// External ids a title actually carries: imdb (`tt…` id), tmdb
/// (`tmdb_id` field or `tmdb:N` id), simkl (`simkl:N` id). Empty map
/// => the write cannot be addressed and fails honestly.
fn title_ids(t: &Title) -> Map<String, Value> {
    let mut ids = Map::new();
    if t.id.starts_with("tt") {
        ids.insert("imdb".into(), json!(t.id));
    }
    let tmdb = if t.tmdb_id > 0 {
        t.tmdb_id
    } else {
        t.id.strip_prefix("tmdb:")
            .and_then(|n| n.parse::<i64>().ok())
            .unwrap_or(0)
    };
    if tmdb > 0 {
        ids.insert("tmdb".into(), json!(tmdb));
    }
    if let Some(n) = t
        .id
        .strip_prefix("simkl:")
        .and_then(|n| n.parse::<i64>().ok())
    {
        ids.insert("simkl".into(), json!(n));
    }
    ids
}

fn bucket(t: &Title) -> &'static str {
    match t.typ.as_str() {
        "movie" => "movies",
        "anime" => "anime",
        _ => "shows",
    }
}

fn post(url: &str, bearer: &str, body: &Value) -> Result<Value, String> {
    let mut req = agent_status().post(url);
    if !bearer.is_empty() {
        req = req.header("Authorization", format!("Bearer {bearer}"));
    }
    let mut r = req.send_json(body).map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let text = r
        .body_mut()
        .read_to_string()
        .map_err(|_| format!("رد غير مفهوم ({status})"))?;
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status >= 400 {
        return Err(format!("{status}: {}", error_message(&v, "رُفض الطلب")));
    }
    Ok(v)
}

/// Simkl answers 201 with `added`/`not_found` per type even on
/// partial failure; a non-empty not_found is a real failure here
/// (one item per call).
fn simkl_check(v: &Value) -> Result<(), String> {
    for key in ["movies", "shows", "anime", "episodes"] {
        if v["not_found"][key]
            .as_array()
            .map(|a| !a.is_empty())
            .unwrap_or(false)
        {
            return Err("لم يعرف Simkl هذا العمل بمعرّفاته".to_string());
        }
    }
    Ok(())
}

fn simkl_body(t: &Title, action: TrackerWrite) -> Result<(&'static str, Value), String> {
    let ids = title_ids(t);
    if ids.is_empty() {
        return Err("لا معرّف IMDb/TMDB/Simkl لهذا العمل".to_string());
    }
    let b = bucket(t);
    let mut item = Map::new();
    item.insert("ids".into(), Value::Object(ids));
    if !t.name.is_empty() {
        item.insert("title".into(), json!(t.name));
    }
    if let Ok(y) = t.year.parse::<i64>() {
        if y > 0 {
            item.insert("year".into(), json!(y));
        }
    }
    let path = match action {
        TrackerWrite::Plan => {
            item.insert("to".into(), json!("plantowatch"));
            "sync/add-to-list"
        }
        TrackerWrite::Watching => {
            if b == "movies" {
                return Err("الفيلم لا يُرسل «قيد المشاهدة» إلى Simkl حتى لا يُختم مكتملًا".into());
            }
            item.insert("to".into(), json!("watching"));
            "sync/add-to-list"
        }
        TrackerWrite::Remove => "sync/history/remove",
        TrackerWrite::WatchedTitle => "sync/history",
        TrackerWrite::WatchedEpisode { season, episode } => {
            item.insert(
                "seasons".into(),
                json!([{ "number": season, "episodes": [{ "number": episode }] }]),
            );
            "sync/history"
        }
    };
    let mut body = Map::new();
    body.insert(b.into(), json!([Value::Object(item)]));
    Ok((path, Value::Object(body)))
}

pub fn simkl_write(
    client_id: &str,
    token: &str,
    t: &Title,
    action: TrackerWrite,
) -> Result<(), String> {
    let (path, body) = simkl_body(t, action)?;
    let v = post(
        &format!("{SIMKL}/{path}?{}", simkl_q(client_id)),
        token,
        &body,
    )?;
    simkl_check(&v)
}

/// MDBList watchlist bodies carry direct `imdb`/`tmdb` fields (not a
/// nested ids object); sync/scrobble bodies carry nested `ids`
/// without the simkl slot.
fn mdb_ids(t: &Title) -> Map<String, Value> {
    let mut ids = title_ids(t);
    ids.remove("simkl");
    ids
}

fn mdb_body(
    t: &Title,
    action: TrackerWrite,
    episode: Option<(i64, i64)>,
    progress_pct: f64,
) -> Result<(&'static str, Value), String> {
    let ids = mdb_ids(t);
    if ids.is_empty() {
        return Err("لا معرّف IMDb/TMDB لهذا العمل".to_string());
    }
    let b = if t.typ == "movie" { "movies" } else { "shows" };
    match action {
        TrackerWrite::Plan | TrackerWrite::Remove => {
            let mut body = Map::new();
            body.insert(b.into(), json!([Value::Object(ids)]));
            Ok((
                if action == TrackerWrite::Plan {
                    "watchlist/items/add"
                } else {
                    "watchlist/items/remove"
                },
                Value::Object(body),
            ))
        }
        TrackerWrite::Watching => {
            let pct = progress_pct.clamp(0.0, 99.0);
            if t.typ == "movie" {
                Ok((
                    "scrobble/start",
                    json!({ "movie": { "ids": ids }, "progress": pct,
                            "app_version": env!("CARGO_PKG_VERSION") }),
                ))
            } else {
                let Some((season, ep)) = episode else {
                    return Err("لا رقم حلقة معروف لبدء تتبّع MDBList".to_string());
                };
                Ok((
                    "scrobble/start",
                    json!({ "show": { "ids": ids,
                                      "season": { "number": season,
                                                  "episode": { "number": ep } } },
                            "progress": pct,
                            "app_version": env!("CARGO_PKG_VERSION") }),
                ))
            }
        }
        TrackerWrite::WatchedTitle | TrackerWrite::WatchedEpisode { .. } => {
            let mut item = Map::new();
            item.insert("ids".into(), Value::Object(ids));
            if let TrackerWrite::WatchedEpisode { season, episode } = action {
                item.insert(
                    "seasons".into(),
                    json!([{ "number": season, "episodes": [{ "number": episode }] }]),
                );
            }
            let mut body = Map::new();
            body.insert(b.into(), json!([Value::Object(item)]));
            Ok(("sync/watched", Value::Object(body)))
        }
    }
}

/// MDBList counts: watchlist answers added/existing/not_found,
/// sync/watched answers updated{...}. All-zero means nothing landed.
fn mdb_check(action: TrackerWrite, v: &Value) -> Result<(), String> {
    let count = |obj: &Value| -> i64 {
        ["movies", "shows", "seasons", "episodes"]
            .iter()
            .map(|k| obj[*k].as_i64().unwrap_or(0))
            .sum()
    };
    match action {
        TrackerWrite::Plan | TrackerWrite::Remove => {
            if count(&v["not_found"]) > 0 {
                return Err("لم يعرف MDBList هذا العمل بمعرّفاته".to_string());
            }
            if count(&v["added"]) + count(&v["existing"]) + count(&v["removed"]) == 0
                && v.get("added").is_some()
            {
                return Err("لم يُسجَّل شيء في MDBList".to_string());
            }
            Ok(())
        }
        TrackerWrite::WatchedTitle | TrackerWrite::WatchedEpisode { .. } => {
            if v.get("updated").is_some() && count(&v["updated"]) == 0 {
                return Err("لم يُحدَّث شيء في سجل مشاهدة MDBList".to_string());
            }
            Ok(())
        }
        TrackerWrite::Watching => Ok(()),
    }
}

pub fn mdblist_write(
    key: &str,
    t: &Title,
    action: TrackerWrite,
    episode: Option<(i64, i64)>,
    progress_pct: f64,
) -> Result<(), String> {
    let (path, body) = mdb_body(t, action, episode, progress_pct)?;
    let v = post(&format!("{MDB}/{path}?apikey={}", enc(key)), "", &body)?;
    mdb_check(action, &v)
}

/// Parse `tt123:1:2` (or any `id:season:episode`) video ids.
pub fn parse_episode(video_id: &str) -> Option<(i64, i64)> {
    let mut parts = video_id.rsplit(':');
    let ep: i64 = parts.next()?.parse().ok()?;
    let season: i64 = parts.next()?.parse().ok()?;
    if season < 0 || ep < 1 {
        return None;
    }
    Some((season, ep))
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

    fn title(id: &str, typ: &str) -> Title {
        Title {
            id: id.into(),
            typ: typ.into(),
            name: "Work".into(),
            year: "2024".into(),
            ..Default::default()
        }
    }

    #[test]
    fn simkl_write_bodies() {
        let (path, body) = simkl_body(&title("tt111", "movie"), TrackerWrite::Plan).unwrap();
        assert_eq!(path, "sync/add-to-list");
        assert_eq!(body["movies"][0]["to"], "plantowatch");
        assert_eq!(body["movies"][0]["ids"]["imdb"], "tt111");

        let (path, body) = simkl_body(&title("tt222", "series"), TrackerWrite::Watching).unwrap();
        assert_eq!(path, "sync/add-to-list");
        assert_eq!(body["shows"][0]["to"], "watching");

        // a movie must never go to Simkl as watching (server would
        // rewrite it to completed)
        assert!(simkl_body(&title("tt111", "movie"), TrackerWrite::Watching).is_err());

        let (path, body) = simkl_body(
            &title("tt222", "series"),
            TrackerWrite::WatchedEpisode { season: 2, episode: 5 },
        )
        .unwrap();
        assert_eq!(path, "sync/history");
        assert_eq!(body["shows"][0]["seasons"][0]["number"], 2);
        assert_eq!(body["shows"][0]["seasons"][0]["episodes"][0]["number"], 5);

        let (path, _) = simkl_body(&title("tmdb:42", "movie"), TrackerWrite::Remove).unwrap();
        assert_eq!(path, "sync/history/remove");

        // no addressable id => honest error, no request built
        assert!(simkl_body(&title("local-1", "movie"), TrackerWrite::Plan).is_err());
        assert!(simkl_check(&json!({"added": {"movies": [{}]}, "not_found": {"movies": []}})).is_ok());
        assert!(simkl_check(&json!({"added": {}, "not_found": {"shows": [{}]}})).is_err());
    }

    #[test]
    fn mdblist_write_bodies() {
        // watchlist: direct imdb/tmdb fields, no nested ids
        let mut t = title("tt111", "movie");
        t.tmdb_id = 42;
        let (path, body) = mdb_body(&t, TrackerWrite::Plan, None, 0.0).unwrap();
        assert_eq!(path, "watchlist/items/add");
        assert_eq!(body["movies"][0]["imdb"], "tt111");
        assert_eq!(body["movies"][0]["tmdb"], 42);
        assert!(body["movies"][0].get("ids").is_none());

        let (path, _) = mdb_body(&t, TrackerWrite::Remove, None, 0.0).unwrap();
        assert_eq!(path, "watchlist/items/remove");

        // watched episode: nested ids + seasons/episodes
        let (path, body) = mdb_body(
            &title("tt222", "series"),
            TrackerWrite::WatchedEpisode { season: 1, episode: 3 },
            None,
            0.0,
        )
        .unwrap();
        assert_eq!(path, "sync/watched");
        assert_eq!(body["shows"][0]["ids"]["imdb"], "tt222");
        assert_eq!(body["shows"][0]["seasons"][0]["episodes"][0]["number"], 3);

        // scrobble start: movie shape and episode shape
        let (path, body) = mdb_body(&t, TrackerWrite::Watching, None, 12.5).unwrap();
        assert_eq!(path, "scrobble/start");
        assert_eq!(body["movie"]["ids"]["imdb"], "tt111");
        assert_eq!(body["progress"], 12.5);
        let (_, body) = mdb_body(
            &title("tt222", "anime"),
            TrackerWrite::Watching,
            Some((1, 7)),
            0.0,
        )
        .unwrap();
        assert_eq!(body["show"]["season"]["episode"]["number"], 7);
        // series scrobble without an episode number is not guessed
        assert!(mdb_body(&title("tt222", "series"), TrackerWrite::Watching, None, 0.0).is_err());
        assert!(mdb_body(&title("simkl:9", "movie"), TrackerWrite::Plan, None, 0.0).is_err());

        assert!(mdb_check(
            TrackerWrite::Plan,
            &json!({"added": {"movies": 1}, "existing": {}, "not_found": {}})
        )
        .is_ok());
        assert!(mdb_check(
            TrackerWrite::Plan,
            &json!({"added": {}, "existing": {}, "not_found": {"movies": 1}})
        )
        .is_err());
        assert!(mdb_check(
            TrackerWrite::WatchedTitle,
            &json!({"updated": {"movies": 1}})
        )
        .is_ok());
        assert!(mdb_check(
            TrackerWrite::WatchedTitle,
            &json!({"updated": {"movies": 0, "episodes": 0}})
        )
        .is_err());
    }

    #[test]
    fn episode_id_parse() {
        assert_eq!(parse_episode("tt123:1:2"), Some((1, 2)));
        assert_eq!(parse_episode("tt123"), None);
        assert_eq!(parse_episode("tt123:0:1"), Some((0, 1)));
        assert_eq!(parse_episode(""), None);
    }
}
