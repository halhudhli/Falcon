//! Live TV basics for stage A: iptv-org Arabic/Saudi channels and M3U
//! parsing (M3U/Xtream/Stalker playlists + EPG arrive in stage E, the
//! Tuvora layer). Channel headers from #EXTVLCOPT are honoured.

use super::get_text;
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

pub fn playlist_url(url: &str) -> Result<Vec<Channel>, String> {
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
