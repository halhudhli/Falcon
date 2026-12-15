//! Live TV basics for stage A: iptv-org Arabic/Saudi channels and M3U
//! parsing (M3U/Xtream/Stalker playlists + EPG arrive in stage E, the
//! Tuvora layer). Channel headers from #EXTVLCOPT are honoured.

use super::{agent_status, get_json, get_text};
use crate::data::Channel;

pub fn parse_m3u(text: &str) -> Vec<Channel> {
    let mut out = Vec::new();
    let mut name = String::new();
    let mut logo = String::new();
    let mut group = String::new();
    let mut epg_id = String::new();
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
            epg_id = attr(rest, "tvg-id");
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
                epg_id: std::mem::take(&mut epg_id),
                now: String::new(),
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
            epg_id: row["epg_channel_id"].as_str().unwrap_or("").to_string(),
            now: String::new(),
            name: row["name"].as_str().unwrap_or("").to_string(),
            logo: row["stream_icon"].as_str().unwrap_or("").to_string(),
            url: format!("{base}/live/{user}/{pass}/{id}.m3u8"),
            group: cat_names.get(row["category_id"].as_str().unwrap_or("")).cloned().unwrap_or_default(),
            headers: Vec::new(),
        });
        if out.len() >= 600 { break; }
    }
    if out.is_empty() { return Err("لا قنوات Xtream".to_string()); }
    let epg = xmltv_now(&format!("{base}/xmltv.php?username={user}&password={pass}"));
    if !epg.is_empty() {
        for ch in &mut out {
            if let Some(t) = epg.get(&ch.epg_id) { ch.now = t.clone(); }
        }
    }
    Ok(out)
}

/// XMLTV now/next titles keyed by channel id. Times are UTC
/// "YYYYMMDDHHMMSS +0000"; compared against current UTC.
pub fn xmltv_now(url: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let Ok(text) = get_text(url) else { return out };
    let now = chrono_utc_now();
    for chunk in text.split("<programme ").skip(1) {
        let Some(end) = chunk.find("</programme>") else { continue };
        let prog = &chunk[..end];
        let start = attr(prog, "start");
        let stop = attr(prog, "stop");
        let channel = attr(prog, "channel");
        if channel.is_empty() || start.len() < 14 || stop.len() < 14 { continue; }
        if start[..14].to_string() <= now && now < stop[..14].to_string() {
            if let Some(t) = prog.split("<title").nth(1).and_then(|r| r.split('>').nth(1)).and_then(|r| r.split('<').next()) {
                out.entry(channel).or_insert_with(|| t.trim().to_string());
            }
        }
        if out.len() >= 2000 { break; }
    }
    out
}

fn chrono_utc_now() -> String {
    // days-from-epoch civil conversion, no chrono dependency
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let (h, mi, sec) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}{m:02}{d:02}{h:02}{mi:02}{sec:02}")
}

/// Stalker portal (MAG): stalker://host|MAC
fn stalker_token(base: &str, mac: &str) -> Result<String, String> {
    let mut r = agent_status()
        .get(format!("{base}/portal.php?type=stb&action=handshake&token=&JsHttpRequest=1-xml"))
        .header("Cookie", format!("mac={mac}; stb_lang=en; timezone=Asia/Riyadh"))
        .header("User-Agent", "Mozilla/5.0 (QtEmbedded; U; Linux; C) AppleWebKit/533.3 (KHTML, like Gecko) MAG200 stbapp ver: 2 rev: 250 Safari/533.3")
        .header("X-User-Agent", "Model: MAG250; Link: WiFi")
        .call().map_err(|e| e.to_string())?;
    let v: serde_json::Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    v["js"]["token"].as_str().map(|t| t.to_string()).ok_or_else(|| "تعذّر اتصال Stalker".to_string())
}

pub fn stalker_live(spec: &str) -> Result<Vec<Channel>, String> {
    let rest = spec.strip_prefix("stalker://").unwrap_or(spec);
    let parts: Vec<&str> = rest.split('|').collect();
    if parts.len() != 2 { return Err("صيغة Stalker: stalker://الخادم|MAC".to_string()); }
    let host = parts[0].trim_end_matches('/');
    let base = if host.starts_with("http") { host.to_string() } else { format!("http://{host}") };
    let mac = parts[1];
    let token = stalker_token(&base, mac)?;
    let mut r = agent_status()
        .get(format!("{base}/portal.php?type=itv&action=get_all_channels&JsHttpRequest=1-xml"))
        .header("Cookie", format!("mac={mac}; stb_lang=en; timezone=Asia/Riyadh"))
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "Mozilla/5.0 (QtEmbedded; U; Linux; C) AppleWebKit/533.3 (KHTML, like Gecko) MAG200 stbapp ver: 2 rev: 250 Safari/533.3")
        .call().map_err(|e| e.to_string())?;
    let v: serde_json::Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let rows = v["js"]["data"].as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for row in &rows {
        let cmd = row["cmd"].as_str().unwrap_or("");
        if cmd.is_empty() { continue; }
        out.push(Channel {
            epg_id: row["xmltv_id"].as_str().unwrap_or("").to_string(),
            now: String::new(),
            name: row["name"].as_str().unwrap_or("").to_string(),
            logo: row["logo"].as_str().unwrap_or("").to_string(),
            url: format!("stalker-cmd:{base}|{mac}|{cmd}"),
            group: row["tv_genre_id"].as_str().unwrap_or("").to_string(),
            headers: Vec::new(),
        });
        if out.len() >= 600 { break; }
    }
    if out.is_empty() { return Err("لا قنوات Stalker".to_string()); }
    Ok(out)
}

pub fn stalker_resolve(url: &str) -> Result<String, String> {
    let rest = url.strip_prefix("stalker-cmd:").unwrap_or(url);
    let parts: Vec<&str> = rest.splitn(3, '|').collect();
    if parts.len() != 3 { return Err("رابط Stalker غير صالح".to_string()); }
    let (base, mac, cmd) = (parts[0], parts[1], parts[2]);
    let token = stalker_token(base, mac)?;
    let enc_cmd = super::enc(cmd);
    let mut r = agent_status()
        .get(format!("{base}/portal.php?type=itv&action=create_link&cmd={enc_cmd}&JsHttpRequest=1-xml"))
        .header("Cookie", format!("mac={mac}; stb_lang=en; timezone=Asia/Riyadh"))
        .header("Authorization", format!("Bearer {token}"))
        .header("User-Agent", "Mozilla/5.0 (QtEmbedded; U; Linux; C) AppleWebKit/533.3 (KHTML, like Gecko) MAG200 stbapp ver: 2 rev: 250 Safari/533.3")
        .call().map_err(|e| e.to_string())?;
    let v: serde_json::Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    let link = v["js"]["cmd"].as_str().unwrap_or("");
    let link = link.split_whitespace().last().unwrap_or(link);
    if link.starts_with("http") { Ok(link.to_string()) } else { Err("تعذّر إنشاء رابط Stalker".to_string()) }
}

pub fn playlist_url(url: &str) -> Result<Vec<Channel>, String> {
    if url.starts_with("xtream://") {
        return xtream_live(url);
    }
    if url.starts_with("stalker://") {
        return stalker_live(url);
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
