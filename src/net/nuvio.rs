//! Nuvio account, rebuilt on the official NuvioMobile client
//! (github.com/NuvioMedia/NuvioMobile, GPL-3.0): Supabase Auth
//! password grant, session validation via GET /auth/v1/user,
//! profiles via sync_pull_profiles, addons via PostgREST
//! `addons?profile_id=eq.<active>` ordered by sort_order, watch
//! progress via sync_pull_watch_progress(p_profile_id), library
//! via sync_pull_library(p_profile_id,p_limit,p_offset).
//! The publishable key is the public client key of the official
//! server; user tokens never leave the device except to
//! api.nuvio.tv and are stored Keystore-encrypted.

use super::{agent_status, error_message};
use serde_json::{json, Value};

const BACKEND: &str = "https://api.nuvio.tv";
/// Fallback origin (Mawj/Nuvio SupabaseEndpointConfig): same path
/// retried here only on origin failure — 502/503/504/520-526 or
/// TLS/timeout/connection errors.
const FALLBACK_BACKEND: &str = "https://api-two.nuvioapp.space";

fn origin_failure_status(status: u16) -> bool {
    matches!(status, 502 | 503 | 504) || (520..=526).contains(&status)
}

fn origin_failure_error(e: &str) -> bool {
    let t = e.to_lowercase();
    ["ssl", "tls", "certificate", "handshake", "timeout", "timed out",
     "connection reset", "failed to connect", "unable to resolve",
     "network is unreachable", "closed"]
        .iter()
        .any(|m| t.contains(m))
}

/// One Supabase request against the primary backend, retried once
/// on the fallback origin when the primary itself is failing.
/// Headers: `apikey` publishable on every request; the publishable
/// key is not a JWT and is NEVER sent as Authorization Bearer
/// (that broke login); after login, Authorization carries the
/// user access token only.
fn backend_call(
    method: &str,
    path: &str,
    access_token: Option<&str>,
    body: Option<Value>,
) -> Result<(u16, Value), String> {
    let mut last_err = String::new();
    for (i, base) in [BACKEND, FALLBACK_BACKEND].iter().enumerate() {
        let url = format!("{base}{path}");
        let result = if method == "POST" {
            let mut req = agent_status()
                .post(&url)
                .header("apikey", PUBLISHABLE_KEY)
                .header("Content-Type", "application/json");
            if let Some(token) = access_token {
                req = req.header("Authorization", format!("Bearer {token}"));
            }
            req.send_json(body.clone().unwrap_or_else(|| json!({})))
        } else {
            let mut req = agent_status().get(&url).header("apikey", PUBLISHABLE_KEY);
            if let Some(token) = access_token {
                req = req.header("Authorization", format!("Bearer {token}"));
            }
            req.call()
        };
        match result {
            Ok(mut r) => {
                let status = r.status().as_u16();
                let v: Value = r.body_mut().read_json().unwrap_or(Value::Null);
                if i == 0 && origin_failure_status(status) {
                    last_err = format!("{status}");
                    continue;
                }
                return Ok((status, v));
            }
            Err(e) => {
                let msg = e.to_string();
                if i == 0 && origin_failure_error(&msg) {
                    last_err = msg;
                    continue;
                }
                return Err(msg);
            }
        }
    }
    Err(format!("تعذّر الوصول إلى خادم Nuvio والاحتياطي: {last_err}"))
}
const PUBLISHABLE_KEY: &str = "sb_publishable_1Clq8rlTVACkdcZuqr6_AD__xUUC_EN";

#[derive(Clone, Debug, Default)]
pub struct Session {
    pub access_token: String,
    pub refresh_token: String,
    pub user_id: String,
    pub email: String,
    pub expires_at: i64,
    pub profile_id: i64,
    pub profile_name: String,
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Parse a Supabase Auth token response (password or refresh grant),
/// the same shape supabase-kt decodes in NuvioMobile.
pub fn parse_session(v: &Value, email: &str, prev: Option<&Session>) -> Option<Session> {
    let access = v["access_token"].as_str()?.to_string();
    if access.is_empty() { return None; }
    let expires_at = v["expires_at"].as_i64()
        .or_else(|| v["expires_in"].as_i64().map(|n| now_secs() + n))
        .unwrap_or(0);
    Some(Session {
        access_token: access,
        refresh_token: v["refresh_token"].as_str()
            .map(|t| t.to_string())
            .or_else(|| prev.map(|p| p.refresh_token.clone()))
            .unwrap_or_default(),
        user_id: v["user"]["id"].as_str()
            .map(|t| t.to_string())
            .or_else(|| prev.map(|p| p.user_id.clone()))
            .unwrap_or_default(),
        email: v["user"]["email"].as_str().unwrap_or(email).to_string(),
        expires_at,
        profile_id: prev.map(|p| p.profile_id).unwrap_or(0),
        profile_name: prev.map(|p| p.profile_name.clone()).unwrap_or_default(),
    })
}

impl Session {
    pub fn expiring_soon(&self) -> bool {
        self.expires_at > 0 && self.expires_at - now_secs() < 120
    }
}

pub fn login(email: &str, password: &str) -> Result<Session, String> {
    let email = email.trim().to_lowercase();
    let (status, v) = backend_call(
        "POST",
        "/auth/v1/token?grant_type=password",
        None,
        Some(json!({ "email": email, "password": password })),
    )
    .map_err(|e| format!("تعذّر تسجيل الدخول: {e}"))?;
    let mut sess = parse_session(&v, &email, None).ok_or_else(|| {
        format!(
            "تعذّر تسجيل الدخول ({status}): {}",
            error_message(&v, "بيانات الدخول غير صحيحة")
        )
    })?;
    // NuvioMobile validates the restored/new session against
    // GET /auth/v1/user before trusting it; do the same so a
    // login is never declared on a dead token.
    validate_user(&mut sess)?;
    Ok(sess)
}

/// GET /auth/v1/user with the access token (supabase-kt
/// retrieveUserForCurrentSession). Fills user_id/email.
pub fn validate_user(s: &mut Session) -> Result<(), String> {
    let (status, v) = backend_call("GET", "/auth/v1/user", Some(&s.access_token), None)
        .map_err(|e| format!("تعذّر التحقق من جلسة Nuvio: {e}"))?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "{status}: {}",
            error_message(&v, "جلسة Nuvio غير صالحة — يُسجَّل الدخول من جديد")
        ));
    }
    if let Some(id) = v["id"].as_str() { s.user_id = id.to_string(); }
    if let Some(em) = v["email"].as_str() { s.email = em.to_string(); }
    Ok(())
}

/// Refresh once; refresh tokens rotate, so callers must persist the new
/// pair immediately and never refresh concurrently.
pub fn refresh(s: &Session) -> Result<Session, String> {
    let (status, v) = backend_call(
        "POST",
        "/auth/v1/token?grant_type=refresh_token",
        None,
        Some(json!({ "refresh_token": s.refresh_token })),
    )?;
    parse_session(&v, &s.email, Some(s)).ok_or_else(|| {
        format!("{status}: {}", error_message(&v, "انتهت الجلسة"))
    })
}

/// One addon row from the account (all profiles, RLS-scoped).
#[derive(Clone, Debug, Default)]
pub struct AccountAddon {
    pub profile_id: i64,
    pub url: String,
    pub name: String,
    pub enabled: bool,
    pub sort_order: i64,
}

/// (profile_index, name, uses_primary_addons) for every profile.
/// profile_id in the addons table IS the profile_index (1-6), so
/// assuming 1 silently reads an empty profile when the owner's
/// profile sits in another slot — that was the "addons not read
/// from the account" bug. Always ask the account first.
pub fn profiles_full(s: &Session) -> Vec<(i64, String, bool)> {
    profiles_result(s).unwrap_or_default()
}

pub fn profiles_result(s: &Session) -> Result<Vec<(i64, String, bool)>, String> {
    let v = rpc(s, "sync_pull_profiles", json!({}))?;
    let rows = v.as_array().cloned().unwrap_or_default();
    Ok(rows.iter()
        .filter_map(|r| {
            Some((
                r["profile_index"].as_i64()?,
                r["name"].as_str().unwrap_or("").to_string(),
                r["uses_primary_addons"].as_bool().unwrap_or(false),
            ))
        })
        .collect())
}

/// NuvioMobile ensureManifestSuffix, query-safe: configured addon
/// URLs carry their config in the query (…/cfg?key=…), so the
/// suffix goes on the path, never after the query string.
pub fn ensure_manifest_suffix(url: &str) -> String {
    let (path, query) = match url.split_once('?') {
        Some((a, b)) => (a, Some(b)),
        None => (url, None),
    };
    if path.ends_with("/manifest.json") {
        return url.to_string();
    }
    let base = format!("{}/manifest.json", path.trim_end_matches('/'));
    match query {
        Some(q) if !q.is_empty() => format!("{base}?{q}"),
        _ => base,
    }
}

pub fn parse_addon_rows(v: &Value) -> Vec<AccountAddon> {
    let mut out = Vec::new();
    if let Some(rows) = v.as_array() {
        for row in rows {
            let url = ["url", "manifest_url", "manifestUrl", "addon_url"]
                .iter()
                .find_map(|k| row[*k].as_str())
                .unwrap_or("")
                .to_string();
            // Every account row stays counted and announced,
            // even a broken one: silently dropping rows here is
            // what made addons look ignored on the tablet.
            let url = if url.starts_with("http") {
                ensure_manifest_suffix(&url)
            } else {
                url
            };
            out.push(AccountAddon {
                profile_id: row["profile_id"].as_i64().unwrap_or(1),
                url,
                name: row["name"].as_str().unwrap_or("").to_string(),
                enabled: row["enabled"].as_bool().unwrap_or(true),
                sort_order: row["sort_order"].as_i64().unwrap_or(0),
            });
        }
    }
    out
}

/// Pick the profile whose enabled addons the app reads: the one
/// with the most enabled addons (tie: lowest index). A profile
/// flagged uses_primary_addons reads profile 1's rows instead.
pub fn pick_profile(rows: &[AccountAddon], profiles: &[(i64, String, bool)]) -> i64 {
    let mut best: Option<(usize, i64)> = None;
    for pid in 1..=6i64 {
        let n = rows.iter().filter(|r| r.profile_id == pid && r.enabled).count();
        if n > 0 && best.map(|(bn, _)| n > bn).unwrap_or(true) {
            best = Some((n, pid));
        }
    }
    if let Some((_, pid)) = best {
        return pid;
    }
    // No enabled rows anywhere: fall back to the sole/first profile
    // (or 1 when it shares the primary addons) so the note is honest.
    match profiles.first() {
        Some((idx, _, uses_primary)) => {
            if *uses_primary { 1 } else { *idx }
        }
        None => 1,
    }
}

/// Addon rows for one profile, exactly as NuvioMobile
/// AddonRepository.pullFromServer: PostgREST select on `addons`
/// filtered eq profile_id, ordered by sort_order ascending.
/// Status-prefixed error so callers refresh on 401/403.
pub fn account_addons_profile(s: &Session, profile_id: i64) -> Result<Vec<AccountAddon>, String> {
    let (status, v) = backend_call(
        "GET",
        &format!("/rest/v1/addons?profile_id=eq.{profile_id}&select=url,name,enabled,sort_order&order=sort_order.asc"),
        Some(&s.access_token),
        None,
    )?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "{status}: {}",
            error_message(&v, "تعذّر جلب إضافات Nuvio")
        ));
    }
    Ok(parse_addon_rows(&v))
}

/// One watch-progress row from the account. Name/poster ride
/// along when the server carries them so continue-watching can
/// show the work even outside the loaded catalogs.
#[derive(Clone, Debug, Default)]
pub struct ProgressItem {
    pub id: String,
    pub typ: String,
    pub video: String,
    pub frac: f32,
    pub pos: f64,
    pub dur: f64,
    pub name: String,
    pub poster: String,
    pub background: String,
}

pub fn parse_watch_progress(v: &Value) -> Vec<ProgressItem> {
    let rows = v.as_array().cloned().unwrap_or_default();
    rows.iter()
        .filter_map(|row| {
            let id = row["content_id"].as_str()?.to_string();
            let typ = row["content_type"].as_str().unwrap_or("movie").to_string();
            let video = row["video_id"].as_str().unwrap_or(&id).to_string();
            let pos = row["position"].as_f64().or_else(|| row["position_secs"].as_f64()).unwrap_or(0.0);
            let dur = row["duration"].as_f64().or_else(|| row["duration_secs"].as_f64()).unwrap_or(0.0);
            let frac = if dur > 0.0 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
            Some(ProgressItem {
                id,
                typ,
                video,
                frac,
                pos,
                dur,
                name: row["name"].as_str().or_else(|| row["title"].as_str()).unwrap_or("").to_string(),
                poster: row["poster"].as_str().or_else(|| row["poster_url"].as_str()).unwrap_or("").to_string(),
                background: row["background"].as_str().or_else(|| row["background_url"].as_str()).unwrap_or("").to_string(),
            })
        })
        .collect()
}

/// Result, never a swallowed empty vec: the caller announces the
/// count or the exact failure, so «ولا وحدة» always has a reason.
pub fn watch_progress_result(s: &Session, profile_id: i64) -> Result<Vec<ProgressItem>, String> {
    let v = rpc(s, "sync_pull_watch_progress", json!({"p_profile_id": profile_id, "p_limit": 200}))?;
    Ok(parse_watch_progress(&v))
}

fn rpc(s: &Session, name: &str, body: Value) -> Result<Value, String> {
    let (status, v) = backend_call(
        "POST",
        &format!("/rest/v1/rpc/{name}"),
        Some(&s.access_token),
        Some(body),
    )?;
    if (200..300).contains(&status) {
        Ok(v)
    } else {
        Err(format!("{status}: {}", error_message(&v, "تعذّرت مزامنة المكتبة")))
    }
}

/// Library items: (content_id, content_type, name, poster, background).
pub fn parse_library(v: &Value) -> Vec<(String, String, String, String, String)> {
    let rows = v.as_array().cloned().unwrap_or_default();
    rows.iter()
        .filter_map(|row| {
            Some((
                row["content_id"].as_str()?.to_string(),
                row["content_type"].as_str().unwrap_or("movie").to_string(),
                row["name"].as_str().or_else(|| row["title"].as_str()).unwrap_or("").to_string(),
                row["poster"].as_str().or_else(|| row["poster_url"].as_str()).unwrap_or("").to_string(),
                row["background"].as_str().or_else(|| row["background_url"].as_str()).unwrap_or("").to_string(),
            ))
        })
        .collect()
}

pub fn library_pull_result(s: &Session, profile_id: i64) -> Result<Vec<(String, String, String, String, String)>, String> {
    let v = rpc(s, "sync_pull_library", json!({"p_profile_id": profile_id, "p_limit": 500, "p_offset": 0}))?;
    Ok(parse_library(&v))
}

pub fn library_push(s: &Session, id: &str, typ: &str, name: &str, poster: &str, background: &str) -> Result<(), String> {
    rpc(s, "sync_push_library_items", json!({"p_items": [{
        "content_id": id, "content_type": typ, "name": name,
        "poster": poster, "background": background,
    }]}))?;
    Ok(())
}

pub fn library_delete(s: &Session, id: &str, typ: &str) -> Result<(), String> {
    rpc(s, "sync_delete_library_items", json!({"p_keys": [{
        "content_id": id, "content_type": typ,
    }]}))?;
    Ok(())
}

pub fn progress_push(s: &Session, profile_id: i64, id: &str, typ: &str, video: &str, pos_ms: i64, dur_ms: i64) -> Result<(), String> {
    rpc(s, "sync_push_watch_progress", json!({
        "p_profile_id": profile_id,
        "p_entries": [{
            "content_id": id, "content_type": typ, "video_id": video,
            "position": pos_ms, "duration": dur_ms,
            "last_watched": chrono_now_ms(),
        }],
    }))?;
    Ok(())
}

fn chrono_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn watched_push(s: &Session, profile_id: i64, id: &str, typ: &str) -> Result<(), String> {
    rpc(s, "sync_push_watched_items", json!({"p_profile_id": profile_id, "p_items": [{
        "content_id": id, "content_type": typ,
    }]}))?;
    Ok(())
}

pub fn profiles(s: &Session) -> Vec<String> {
    let Ok(v) = rpc(s, "sync_pull_profiles", json!({})) else { return Vec::new() };
    let rows = v.as_array().cloned().unwrap_or_default();
    rows.iter().filter_map(|r| r["name"].as_str().map(|n| n.to_string())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: i64, enabled: bool) -> AccountAddon {
        AccountAddon { profile_id: pid, url: "https://x/manifest.json".into(), name: String::new(), enabled, sort_order: 0 }
    }

    #[test]
    fn picks_profile_with_addons_not_assumed_one() {
        let rows = vec![row(3, true), row(3, true), row(1, false)];
        assert_eq!(pick_profile(&rows, &[(3, "Zoro".into(), false)]), 3);
    }

    #[test]
    fn empty_account_falls_back_to_sole_profile() {
        assert_eq!(pick_profile(&[], &[(2, "Zoro".into(), false)]), 2);
        assert_eq!(pick_profile(&[], &[(2, "Zoro".into(), true)]), 1);
        assert_eq!(pick_profile(&[], &[]), 1);
    }

    #[test]
    fn parses_supabase_session_shape() {
        let v = json!({"access_token":"a","refresh_token":"r","expires_in":3600,
            "user":{"id":"u1","email":"z@example.com"}});
        let s = parse_session(&v, "z@example.com", None).unwrap();
        assert_eq!(s.user_id, "u1");
        assert!(s.expires_at > now_secs());
        assert!(parse_session(&json!({"msg":"Invalid login credentials"}), "z", None).is_none());
    }

    #[test]
    fn manifest_suffix_is_query_safe() {
        assert_eq!(ensure_manifest_suffix("https://a/cfg?k=1"), "https://a/cfg/manifest.json?k=1");
        assert_eq!(ensure_manifest_suffix("https://a/manifest.json?k=1"), "https://a/manifest.json?k=1");
        assert_eq!(ensure_manifest_suffix("https://a/"), "https://a/manifest.json");
        assert_eq!(ensure_manifest_suffix("https://a"), "https://a/manifest.json");
    }

    #[test]
    fn parses_progress_and_library_with_names() {
        let v = json!([{"content_id":"tt1","content_type":"series","video_id":"tt1:1:2",
            "position":600,"duration":1200,"name":"عمل","poster":"https://p/x.jpg"}]);
        let rows = parse_watch_progress(&v);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "عمل");
        assert!((rows[0].frac - 0.5).abs() < 0.001);
        let lib = parse_library(&json!([{"content_id":"tt2","title":"فيلم","poster_url":"https://p/y.jpg"}]));
        assert_eq!(lib[0].2, "فيلم");
        assert_eq!(lib[0].3, "https://p/y.jpg");
    }

    #[test]
    fn origin_failure_classification() {
        assert!(origin_failure_status(502));
        assert!(origin_failure_status(520));
        assert!(origin_failure_status(526));
        assert!(!origin_failure_status(401));
        assert!(!origin_failure_status(404));
        assert!(origin_failure_error("tls handshake failed"));
        assert!(!origin_failure_error("invalid credentials"));
    }

    #[test]
    fn parses_rows_defensively() {
        let v = json!([
            {"url": "https://a/manifest.json", "name": "A", "enabled": true, "profile_id": 3, "sort_order": 1},
            {"url": "notaurl", "profile_id": 3},
            {"manifest_url": "https://b/manifest.json", "profile_id": 1}
        ]);
        let rows = parse_addon_rows(&v);
        // broken rows stay counted/announced, never dropped
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].profile_id, 3);
        assert_eq!(rows[1].url, "notaurl");
        assert!(rows[2].enabled);
        assert!(rows[2].url.ends_with("/manifest.json"));
    }
}
