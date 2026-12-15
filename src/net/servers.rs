//! Jellyfin / Emby personal servers (Tuvora layer). Spec entered inside
//! the app only: jellyfin://host:8096|username|password

use super::{agent, enc};
use crate::data::{RowData, Title};
use serde_json::{json, Value};

pub fn jellyfin_row(spec: &str) -> Result<RowData, String> {
    let rest = spec.strip_prefix("jellyfin://").unwrap_or(spec);
    let parts: Vec<&str> = rest.split('|').collect();
    if parts.len() != 3 {
        return Err("صيغة الخادم: jellyfin://الخادم|المستخدم|كلمة المرور".to_string());
    }
    let host = parts[0].trim_end_matches('/');
    let base = if host.starts_with("http") { host.to_string() } else { format!("http://{host}") };
    let mut r = agent()
        .post(format!("{base}/Users/AuthenticateByName"))
        .header("Content-Type", "application/json")
        .header("X-Emby-Authorization", "MediaBrowser Client=\"Falcon\", Device=\"Tablet\", DeviceId=\"falcon\", Version=\"2.0\"")
        .send_json(json!({"Username": parts[1], "Pw": parts[2]}))
        .map_err(|e| e.to_string())?;
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let token = v["AccessToken"].as_str().ok_or("تعذّر دخول الخادم")?.to_string();
    let user = v["User"]["Id"].as_str().ok_or("تعذّر دخول الخادم")?.to_string();
    let url = format!("{base}/Users/{user}/Items?Recursive=true&IncludeItemTypes=Movie,Series&Limit=60&Fields=Overview,ProductionYear,CommunityRating&api_key={}", enc(&token));
    let mut r = agent().get(url).call().map_err(|e| e.to_string())?;
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let mut titles = Vec::new();
    if let Some(items) = v["Items"].as_array() {
        for item in items {
            let Some(id) = item["Id"].as_str() else { continue };
            let typ = if item["Type"].as_str() == Some("Series") { "series" } else { "movie" };
            titles.push(Title {
                id: format!("jellyfin:{id}"),
                typ: typ.to_string(),
                name: item["Name"].as_str().unwrap_or("").to_string(),
                poster: format!("{base}/Items/{id}/Images/Primary?api_key={}", enc(&token)),
                background: format!("{base}/Items/{id}/Images/Backdrop?api_key={}", enc(&token)),
                year: item["ProductionYear"].as_i64().map(|y| y.to_string()).unwrap_or_default(),
                rating: item["CommunityRating"].as_f64().map(|r| format!("{r:.1}")).unwrap_or_default(),
                overview: item["Overview"].as_str().unwrap_or("").to_string(),
                genres: Vec::new(),
                addon: "Jellyfin".to_string(),
                progress: 0.0,
                direct_url: format!("{base}/Videos/{id}/stream?static=true&api_key={}", enc(&token)),
                cast: Vec::new(),
                director: Vec::new(),
            });
        }
    }
    if titles.is_empty() { return Err("لا عناصر في الخادم".to_string()); }
    Ok(RowData { title: "خادمي — Jellyfin".to_string(), titles })
}
