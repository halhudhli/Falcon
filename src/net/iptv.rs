//! Live TV basics for stage A: iptv-org Arabic/Saudi channels and M3U
//! parsing (M3U/Xtream/Stalker playlists + EPG arrive in stage E, the
//! Tuvora layer). Channel headers from #EXTVLCOPT are honoured.

use super::{get_json, get_text};
use crate::data::Channel;

pub fn parse_m3u(text: &str) -> Vec<Channel> {
    let mut out = Vec::new();
    let mut name = String::new();
    let mut logo = String::new();
    let mut group = String::new();
    let mut headers: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("#EXTINF:") {
            name = rest
                .rsplit(',')
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            logo = attr(rest, "tvg-logo");
            group = attr(rest, "group-title");
            headers.clear();
        } else if let Some(rest) = line.strip_prefix("#EXTVLCOPT:") {
            if let Some((k, v)) = rest.split_once('=') {
                let key = match k.trim() {
                    "http-user-agent" => "User-Agent",
                    "http-referrer" => "Referer",
                    other => other,
                };
                headers.push((key.to_string(), v.trim().to_string()));
            }
        } else if line.starts_with("http") && !name.is_empty() {
            out.push(Channel {
                name: std::mem::take(&mut name),
                logo: std::mem::take(&mut logo),
                url: line.to_string(),
                group: std::mem::take(&mut group),
                headers: std::mem::take(&mut headers),
            });
            if out.len() >= 400 {
                break;
            }
        }
    }
    out
}

fn attr(text: &str, key: &str) -> String {
    let needle = format!("{key}=\"");
    if let Some(start) = text.find(&needle) {
        let rest = &text[start + needle.len()..];
        if let Some(end) = rest.find('"') {
            return rest[..end].to_string();
        }
    }
    String::new()
}

/// Xtream Codes live streams via player_api.php.
/// Input format: xtream://host:port|username|password
pub fn xtream_live(spec: &str) -> Result<Vec<Channel>, String> {
    let rest = spec.strip_prefix("xtream://").unwrap_or(spec);
    let parts: Vec<&str> = rest.split('|').collect();
    if parts.len() != 3 {
        return Err("صيغة Xtream: xtream://الخادم|المستخدم|كلمة المرور".to_string());
    }
    let (host, user, pass) = (parts[0].trim_end_matches('/'), parts[1], parts[2]);
    let base = if host.starts_with("http") { host.to_string() } else { format!("http://{host}") };
    let cats = get_json(&format!("{base}/player_api.php?username={user}&password={pass}&action=get_live_categories")).unwrap_or_default();
    let mut cat_names = std::collections::HashMap::new();
    if let Some(rows) = cats.as_array() {
        for row in rows {
            if let (Some(id), Some(name)) = (row["category_id"].as_str(), row["category_name"].as_str()) {
                cat_names.insert(id.to_string(), name.to_string());
            }
        }
    }
    let v = get_json(&format!("{base}/player_api.php?username={user}&password={pass}&action=get_live_streams"))?;
    let rows = v.as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for row in &rows {
        let id = row["stream_id"].as_i64().map(|n| n.to_string())
            .or_else(|| row["stream_id"].as_str().map(|s| s.to_string())).unwrap_or_default();
        if id.is_empty() { continue; }
        out.push(Channel {
            name: row["name"].as_str().unwrap_or("").to_string(),
            logo: row["stream_icon"].as_str().unwrap_or("").to_string(),
            url: format!("{base}/live/{user}/{pass}/{id}.m3u8"),
            group: cat_names.get(row["category_id"].as_str().unwrap_or("")).cloned().unwrap_or_default(),
            headers: Vec::new(),
        });
        if out.len() >= 600 { break; }
    }
    if out.is_empty() { return Err("لا قنوات Xtream".to_string()); }
    Ok(out)
}

pub fn playlist_url(url: &str) -> Result<Vec<Channel>, String> {
    if url.starts_with("xtream://") {
        return xtream_live(url);
    }
    let text = get_text(url)?;
    let channels = parse_m3u(&text);
    if channels.is_empty() {
        return Err("لا قنوات في القائمة".to_string());
    }
    Ok(channels)
}

pub fn iptv_org_country(code: &str) -> Result<Vec<Channel>, String> {
    let text = get_text(&format!(
        "https://iptv-org.github.io/iptv/countries/{code}.m3u"
    ))?;
    Ok(parse_m3u(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_m3u_with_headers() {
        let text = "#EXTM3U\n#EXTINF:-1 tvg-logo=\"http://x/l.png\" group-title=\"أخبار\",قناة الاختبار\n#EXTVLCOPT:http-user-agent=TestAgent\nhttps://example.com/live.m3u8\n";
        let ch = parse_m3u(text);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].name, "قناة الاختبار");
        assert_eq!(ch[0].headers[0].0, "User-Agent");
    }
}
