//! Sports centre inside the live page (owner decision: no separate
//! destination). Source: ESPN's public scoreboard JSON — verified live
//! 2026-12-16 with no key at all (TheSportsDB's old free test key is
//! disabled, so it was rejected). Saudi Pro League is `ksa.1` there.
//! Live scores come from status.state ("in") + displayClock. No fake
//! fixtures: an empty day renders an honest empty state.

use super::UA;
use crate::data::Channel;
use crate::sched::parallel_map;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Match {
    pub league_code: String,
    pub league: String, // Arabic league name
    pub home: String,
    pub away: String,
    pub home_score: String,
    pub away_score: String,
    pub state: String, // pre | in | post
    pub clock: String, // displayClock while live, e.g. 67'
    pub kickoff: i64,  // epoch seconds, UTC
    pub broadcasts: Vec<String>,
}

const LEAGUES: &[(&str, &str)] = &[
    ("ksa.1", "دوري روشن السعودي"),
    ("eng.1", "الدوري الإنجليزي"),
    ("esp.1", "الدوري الإسباني"),
    ("ita.1", "الدوري الإيطالي"),
    ("ger.1", "الدوري الألماني"),
    ("fra.1", "الدوري الفرنسي"),
    ("uefa.champions", "دوري أبطال أوروبا"),
    ("afc.champions", "دوري أبطال آسيا"),
];

fn get_json(url: &str) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(12)))
        .user_agent(UA)
        .build()
        .into();
    let mut r = agent.get(url).call().map_err(|e| e.to_string())?;
    r.body_mut().read_json().map_err(|e| e.to_string())
}

pub fn now_epoch() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// Civil date conversions (Howard Hinnant's algorithms), no chrono dep.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// "2026-12-16T14:30Z" (seconds optional) -> epoch.
pub fn parse_kickoff(s: &str) -> i64 {
    let p: Vec<i64> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter(|x| !x.is_empty())
        .filter_map(|x| x.parse().ok())
        .collect();
    if p.len() < 5 {
        return 0;
    }
    days_from_civil(p[0], p[1], p[2]) * 86400 + p[3] * 3600 + p[4] * 60 + p.get(5).copied().unwrap_or(0)
}

/// Riyadh (UTC+3, no DST) day label + HH:MM for a kickoff epoch.
pub fn riyadh_label(kickoff: i64, now: i64) -> String {
    let local = kickoff + 3 * 3600;
    let (days, rem) = (local.div_euclid(86400), local.rem_euclid(86400));
    let today = (now + 3 * 3600).div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let day = match days - today {
        0 => "اليوم".to_string(),
        1 => "غدًا".to_string(),
        2 => "بعد غد".to_string(),
        _ => {
            // 1970-01-01 was a Thursday.
            let wd = ["الخميس", "الجمعة", "السبت", "الأحد", "الاثنين", "الثلاثاء", "الأربعاء"]
                [days.rem_euclid(7) as usize];
            format!("{wd} {d:02}/{m:02}/{y}")
        }
    };
    format!("{day} {:02}:{:02}", rem / 3600, (rem % 3600) / 60)
}

pub fn arabic_team(name: &str) -> String {
    let ar = match name {
        "Al Hilal" => "الهلال",
        "Al Nassr" => "النصر",
        "Al Ittihad" => "الاتحاد",
        "Al Ahli" => "الأهلي",
        "Al Shabab" => "الشباب",
        "Al Ettifaq" => "الاتفاق",
        "Al Taawoun" => "التعاون",
        "Al Fateh" => "الفتح",
        "Al Raed" => "الرائد",
        "Damac" => "ضمك",
        "Al Khaleej" => "الخليج",
        "Al Fayha" => "الفيحاء",
        "Al Wehda" => "الوحدة",
        "Al Okhdood" => "الأخدود",
        "Al Riyadh" => "الرياض",
        "Al Orobah" => "العروبة",
        "Al Kholood" => "الخلود",
        "Al Qadsiah" => "القادسية",
        "Neom" => "نيوم",
        "Al Hazem" => "الحزم",
        "Al Najma" => "النجمة",
        "Al Diriyah" => "الدرعية",
        "Real Madrid" => "ريال مدريد",
        "Barcelona" => "برشلونة",
        "Atlético Madrid" => "أتلتيكو مدريد",
        "Manchester City" => "مانشستر سيتي",
        "Manchester United" => "مانشستر يونايتد",
        "Liverpool" => "ليفربول",
        "Arsenal" => "آرسنال",
        "Chelsea" => "تشيلسي",
        "Tottenham Hotspur" => "توتنهام",
        "Bayern Munich" => "بايرن ميونخ",
        "Paris Saint-Germain" => "باريس سان جيرمان",
        "Inter" => "إنتر",
        "AC Milan" => "ميلان",
        "Juventus" => "يوفنتوس",
        "Borussia Dortmund" => "دورتموند",
        _ => return name.to_string(),
    };
    ar.to_string()
}

pub fn parse_scoreboard(v: &Value, code: &str, league_ar: &str) -> Vec<Match> {
    let mut out = Vec::new();
    let Some(events) = v["events"].as_array() else { return out };
    for e in events {
        let comp = &e["competitions"][0];
        let Some(teams) = comp["competitors"].as_array() else { continue };
        let pick = |side: &str| {
            teams
                .iter()
                .find(|t| t["homeAway"].as_str() == Some(side))
                .cloned()
                .unwrap_or(Value::Null)
        };
        let (home, away) = (pick("home"), pick("away"));
        let home_name = home["team"]["displayName"].as_str().unwrap_or("");
        let away_name = away["team"]["displayName"].as_str().unwrap_or("");
        if home_name.is_empty() || away_name.is_empty() {
            continue;
        }
        let mut broadcasts = Vec::new();
        if let Some(rows) = comp["broadcasts"].as_array() {
            for b in rows {
                if let Some(names) = b["names"].as_array() {
                    for n in names {
                        if let Some(n) = n.as_str() {
                            broadcasts.push(n.to_string());
                        }
                    }
                }
            }
        }
        out.push(Match {
            league_code: code.to_string(),
            league: league_ar.to_string(),
            home: home_name.to_string(),
            away: away_name.to_string(),
            home_score: home["score"].as_str().unwrap_or("0").to_string(),
            away_score: away["score"].as_str().unwrap_or("0").to_string(),
            state: e["status"]["type"]["state"].as_str().unwrap_or("pre").to_string(),
            clock: e["status"]["displayClock"].as_str().unwrap_or("").to_string(),
            kickoff: parse_kickoff(e["date"].as_str().unwrap_or("")),
            broadcasts,
        });
    }
    out
}

/// Today + upcoming across the followed leagues. One scoreboard call per
/// league per UTC day (yesterday..+3 covers Riyadh today through the
/// next three days), bounded fan-out of 6. Err only if every call fails.
pub fn fetch_matches() -> Result<Vec<Match>, String> {
    let now = now_epoch();
    let today_utc = now.div_euclid(86400);
    let mut jobs: Vec<(String, String, String)> = Vec::new();
    for (code, ar) in LEAGUES {
        for offset in -1..=3i64 {
            let (y, m, d) = civil_from_days(today_utc + offset);
            jobs.push((
                code.to_string(),
                ar.to_string(),
                format!("{y:04}{m:02}{d:02}"),
            ));
        }
    }
    let results = parallel_map(jobs, 6, |(code, ar, date)| {
        let url = format!(
            "https://site.api.espn.com/apis/site/v2/sports/soccer/{code}/scoreboard?dates={date}"
        );
        get_json(&url).map(|v| parse_scoreboard(&v, &code, &ar))
    });
    let mut ok = 0usize;
    let mut matches: Vec<Match> = Vec::new();
    for r in results {
        if let Ok(list) = r {
            ok += 1;
            matches.extend(list);
        }
    }
    if ok == 0 {
        return Err("تعذّر الاتصال بمصدر المباريات".to_string());
    }
    matches.retain(|m| m.kickoff >= now - 3 * 3600 && m.kickoff <= now + 4 * 86400);
    matches.sort_by(|a, b| {
        let rank = |m: &Match| match m.state.as_str() {
            "in" => 0,
            "pre" => 1,
            _ => 2,
        };
        rank(a).cmp(&rank(b)).then(a.kickoff.cmp(&b.kickoff))
    });
    matches.dedup_by(|a, b| {
        a.league_code == b.league_code && a.home == b.home && a.away == b.away && a.kickoff == b.kickoff
    });
    matches.truncate(60);
    Ok(matches)
}

fn norm(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Link a match to one of the user's channels, honestly:
/// (index, true)  = the channel name matches a listed broadcaster or a
///                  team name — presented as where it is shown.
/// (index, false) = a known carrier keyword for the league (beIN for
///                  Europe, SSC/ثمانية for the Saudi league) exists in
///                  the list — presented only as a candidate to check.
/// None           = no honest link; the UI says so.
pub fn match_channel(m: &Match, channels: &[Channel]) -> Option<(usize, bool)> {
    let names: Vec<String> = channels.iter().map(|c| norm(&c.name)).collect();
    for bc in &m.broadcasts {
        let bc = norm(bc);
        if bc.len() >= 3 {
            if let Some(i) = names.iter().position(|n| n.contains(&bc)) {
                return Some((i, true));
            }
        }
    }
    for team in [&m.home, &m.away] {
        let team = norm(team);
        if team.len() >= 5 {
            if let Some(i) = names.iter().position(|n| n.contains(&team)) {
                return Some((i, true));
            }
        }
    }
    let carriers: &[&str] = match m.league_code.as_str() {
        "ksa.1" => &["ssc", "ثمانية", "thmanyah"],
        "afc.champions" => &["bein", "بي ان", "الكاس", "alkass"],
        _ => &["bein", "بي ان"],
    };
    let mut best: Option<(usize, i32)> = None;
    for (i, ch) in channels.iter().enumerate() {
        let hay = format!("{} {}", names[i], norm(&ch.group));
        if !carriers.iter().any(|k| hay.contains(&norm(k))) {
            continue;
        }
        let mut score = 0;
        if hay.contains("sport") || hay.contains("رياض") {
            score += 2;
        }
        if hay.contains(" 1") || hay.ends_with('1') {
            score += 1;
        }
        if best.map(|(_, s)| score > s).unwrap_or(true) {
            best = Some((i, score));
        }
    }
    best.map(|(i, _)| (i, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        serde_json::json!({"events":[{
            "date":"2026-12-16T14:30Z",
            "status":{"displayClock":"67'","type":{"state":"in"}},
            "competitions":[{
                "broadcasts":[{"names":["beIN SPORTS 1"]}],
                "competitors":[
                    {"homeAway":"home","score":"2","team":{"displayName":"Al Hilal"}},
                    {"homeAway":"away","score":"1","team":{"displayName":"Al Nassr"}}
                ]
            }]
        }]})
    }

    #[test]
    fn parses_live_match() {
        let list = parse_scoreboard(&fixture(), "ksa.1", "دوري روشن السعودي");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].state, "in");
        assert_eq!(list[0].home_score, "2");
        assert_eq!(arabic_team(&list[0].home), "الهلال");
        assert_eq!(list[0].kickoff, parse_kickoff("2026-12-16T14:30:00Z"));
    }

    #[test]
    fn riyadh_time_and_day() {
        let kickoff = parse_kickoff("2026-12-16T14:30Z"); // 17:30 Riyadh
        assert_eq!(riyadh_label(kickoff, kickoff), "اليوم 17:30");
        assert_eq!(riyadh_label(kickoff + 86400, kickoff), "غدًا 17:30");
        assert!(riyadh_label(kickoff + 3 * 86400, kickoff).starts_with("السبت"));
    }

    #[test]
    fn channel_linking_is_honest() {
        let m = parse_scoreboard(&fixture(), "ksa.1", "دوري روشن السعودي").remove(0);
        let ch = |name: &str| Channel { name: name.to_string(), ..Default::default() };
        // Listed broadcaster present -> confident.
        assert_eq!(match_channel(&m, &[ch("beIN Sports 1 HD")]), Some((0, true)));
        // Only a league carrier -> candidate, never claimed as certain.
        let mut m2 = m.clone();
        m2.broadcasts.clear();
        assert_eq!(match_channel(&m2, &[ch("SSC Sports 1"), ch("قناة أخبار")]), Some((0, false)));
        // Nothing relevant -> no invented link.
        assert_eq!(match_channel(&m2, &[ch("قناة أخبار")]), None);
    }
}
