//! Nuvio account: login, addon list, watch progress, session refresh.
//! Read-only first; write-back is a later phase behind a switch.
//! The publishable key is the public client key of the official server
//! (same one every Nuvio client ships); user tokens never leave the
//! device except to api.nuvio.tv and are stored Keystore-encrypted.

use super::{agent_status, error_message};
use serde_json::{json, Value};

const BACKEND: &str = "https://api.nuvio.tv";
const PUBLISHABLE_KEY: &str = "sb_publishable_1Clq8rlTVACkdcZuqr6_AD__xUUC_EN";

#[derive(Clone, Debug, Default)]
pub struct Session {
    pub access_token: String,
    pub refresh_token: String,
    pub user_id: String,
    pub email: String,
}

pub fn login(email: &str, password: &str) -> Result<Session, String> {
    let mut r = agent_status()
        .post(format!("{BACKEND}/auth/v1/token?grant_type=password"))
        .header("apikey", PUBLISHABLE_KEY)
        .header("Authorization", format!("Bearer {PUBLISHABLE_KEY}"))
        .header("Content-Type", "application/json")
        .send_json(json!({ "email": email, "password": password }))
        .map_err(|e| format!("تعذّر تسجيل الدخول: {e}"))?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let access = v["access_token"].as_str().ok_or_else(|| {
        format!(
            "تعذّر تسجيل الدخول ({status}): {}",
            error_message(&v, "بيانات الدخول غير صحيحة")
        )
    })?;
    Ok(Session {
        access_token: access.to_string(),
        refresh_token: v["refresh_token"].as_str().unwrap_or("").to_string(),
        user_id: v["user"]["id"].as_str().unwrap_or("").to_string(),
        email: email.to_string(),
    })
}

/// Refresh once; refresh tokens rotate, so callers must persist the new
/// pair immediately and never refresh concurrently.
pub fn refresh(s: &Session) -> Result<Session, String> {
    let mut r = agent_status()
        .post(format!("{BACKEND}/auth/v1/token?grant_type=refresh_token"))
        .header("apikey", PUBLISHABLE_KEY)
        .header("Authorization", format!("Bearer {PUBLISHABLE_KEY}"))
        .header("Content-Type", "application/json")
        .send_json(json!({ "refresh_token": s.refresh_token }))
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let access = v["access_token"].as_str().ok_or_else(|| {
        format!("{status}: {}", error_message(&v, "انتهت الجلسة"))
    })?;
    Ok(Session {
        access_token: access.to_string(),
        refresh_token: v["refresh_token"]
            .as_str()
            .unwrap_or(&s.refresh_token)
            .to_string(),
        user_id: s.user_id.clone(),
        email: s.email.clone(),
    })
}

/// Addon manifest URLs from the account, in account order. Sources come
/// via Nuvio only. Status-prefixed error so callers refresh on 401/403.
pub fn addon_urls(s: &Session) -> Result<Vec<String>, String> {
    let mut r = agent_status()
        .get(format!(
            "{BACKEND}/rest/v1/addons?select=url,sort_order&profile_id=eq.1&order=sort_order.asc"
        ))
        .header("apikey", PUBLISHABLE_KEY)
        .header("Authorization", format!("Bearer {}", s.access_token))
        .call()
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "{status}: {}",
            error_message(&v, "تعذّر جلب إضافات Nuvio")
        ));
    }
    let mut out: Vec<String> = Vec::new();
    if let Some(rows) = v.as_array() {
        for row in rows {
            for k in ["url", "manifest_url", "manifestUrl", "addon_url"] {
                if let Some(u) = row[k].as_str() {
                    if u.starts_with("http") && !out.iter().any(|x| x == u) {
                        out.push(u.to_string());
                    }
                    break;
                }
            }
        }
    }
    Ok(out)
}

/// Watch progress rows: (content_id, content_type, video_id, fraction,
/// position_secs, duration_secs). Defensive about field names.
pub fn watch_progress(s: &Session) -> Vec<(String, String, String, f32, f64, f64)> {
    let Ok(mut r) = agent_status()
        .post(format!("{BACKEND}/rest/v1/rpc/sync_pull_watch_progress"))
        .header("apikey", PUBLISHABLE_KEY)
        .header("Authorization", format!("Bearer {}", s.access_token))
        .header("Content-Type", "application/json")
        .send_json(json!({}))
    else {
        return Vec::new();
    };
    let Ok(v) = r.body_mut().read_json::<Value>() else {
        return Vec::new();
    };
    let rows = v.as_array().cloned().unwrap_or_default();
    rows.iter()
        .filter_map(|row| {
            let id = row["content_id"].as_str()?.to_string();
            let typ = row["content_type"].as_str().unwrap_or("movie").to_string();
            let video = row["video_id"].as_str().unwrap_or(&id).to_string();
            let pos = row["position"].as_f64().or_else(|| row["position_secs"].as_f64()).unwrap_or(0.0);
            let dur = row["duration"].as_f64().or_else(|| row["duration_secs"].as_f64()).unwrap_or(0.0);
            let frac = if dur > 0.0 {
                (pos / dur).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            Some((id, typ, video, frac, pos, dur))
        })
        .collect()
}

fn rpc(s: &Session, name: &str, body: Value) -> Result<Value, String> {
    let mut r = agent_status()
        .post(format!("{BACKEND}/rest/v1/rpc/{name}"))
        .header("apikey", PUBLISHABLE_KEY)
        .header("Authorization", format!("Bearer {}", s.access_token))
        .header("Content-Type", "application/json")
        .send_json(body)
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        Ok(v)
    } else {
        Err(format!("{status}: {}", error_message(&v, "تعذّرت مزامنة المكتبة")))
    }
}

/// Library items: (content_id, content_type, name, poster, background).
pub fn library_pull(s: &Session) -> Vec<(String, String, String, String, String)> {
    let Ok(v) = rpc(s, "sync_pull_library", json!({"p_profile_id": 1, "p_limit": 500, "p_offset": 0})) else {
        return Vec::new();
    };
    let rows = v.as_array().cloned().unwrap_or_default();
    rows.iter()
        .filter_map(|row| {
            Some((
                row["content_id"].as_str()?.to_string(),
                row["content_type"].as_str().unwrap_or("movie").to_string(),
                row["name"].as_str().unwrap_or("").to_string(),
                row["poster"].as_str().unwrap_or("").to_string(),
                row["background"].as_str().unwrap_or("").to_string(),
            ))
        })
        .collect()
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

pub fn progress_push(s: &Session, id: &str, typ: &str, video: &str, pos_ms: i64, dur_ms: i64) -> Result<(), String> {
    rpc(s, "sync_push_watch_progress", json!({
        "p_profile_id": 1,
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

pub fn watched_push(s: &Session, id: &str, typ: &str) -> Result<(), String> {
    rpc(s, "sync_push_watched_items", json!({"p_profile_id": 1, "p_items": [{
        "content_id": id, "content_type": typ,
    }]}))?;
    Ok(())
}

pub fn profiles(s: &Session) -> Vec<String> {
    let Ok(v) = rpc(s, "sync_pull_profiles", json!({})) else { return Vec::new() };
    let rows = v.as_array().cloned().unwrap_or_default();
    rows.iter().filter_map(|r| r["name"].as_str().map(|n| n.to_string())).collect()
}
