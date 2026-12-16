//! TMDB, Arabic first. The key is entered inside the app only
//! (Keystore-encrypted), never baked in. Attribution in About.

use super::{enc, get_json};
use crate::data::{RowData, Title, Upcoming};
use serde_json::Value;

fn poster(path: &Value, size: &str) -> String {
    match path.as_str() {
        Some(p) if !p.is_empty() => format!("https://image.tmdb.org/t/p/{size}{p}"),
        _ => String::new(),
    }
}

fn to_title(m: &Value, typ: &str) -> Option<Title> {
    let id = m["id"].as_i64()?;
    let name = m["title"]
        .as_str()
        .or_else(|| m["name"].as_str())
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        return None;
    }
    let date = m["release_date"]
        .as_str()
        .or_else(|| m["first_air_date"].as_str())
        .unwrap_or("");
    Some(Title {
        id: format!("tmdb:{id}"),
        typ: typ.to_string(),
        name,
        poster: poster(&m["poster_path"], "w342"),
        background: poster(&m["backdrop_path"], "w1280"),
        year: date.chars().take(4).collect(),
        rating: m["vote_average"]
            .as_f64()
            .map(|r| format!("{r:.1}"))
            .unwrap_or_default(),
        overview: m["overview"].as_str().unwrap_or("").to_string(),
        genres: Vec::new(),
        addon: "TMDB".to_string(),
        progress: 0.0,
        direct_url: String::new(),
        cast: Vec::new(),
        director: Vec::new(),
    })
}

pub fn trending_rows(key: &str) -> Vec<RowData> {
    let mut rows = Vec::new();
    for (path, typ, label) in [
        ("trending/movie/week", "movie", "رائج الأفلام — TMDB"),
        ("trending/tv/week", "series", "رائج المسلسلات — TMDB"),
    ] {
        let url = format!(
            "https://api.themoviedb.org/3/{path}?api_key={}&language=ar-SA",
            enc(key)
        );
        if let Ok(v) = get_json(&url) {
            if let Some(list) = v["results"].as_array() {
                let titles: Vec<Title> =
                    list.iter().filter_map(|m| to_title(m, typ)).take(30).collect();
                if !titles.is_empty() {
                    rows.push(RowData {
                        title: label.to_string(),
                        titles,
                    });
                }
            }
        }
    }
    rows
}

/// Upcoming releases with the owner's in-app key: movies from
/// `movie/upcoming`, new series premieres from `discover/tv` by first
/// air date. Only real source dates inside the horizon; Err only if
/// both calls fail.
pub fn upcoming(key: &str, today: i64) -> Result<Vec<Upcoming>, String> {
    let from = super::upcoming::format_date(today);
    let to = super::upcoming::format_date(today + super::upcoming::HORIZON_DAYS);
    let mut out = Vec::new();
    let mut any_ok = false;
    for (path, typ, label, date_field) in [
        (
            "movie/upcoming".to_string(),
            "movie",
            "فيلم قادم",
            "release_date",
        ),
        (
            format!(
                "discover/tv?first_air_date.gte={from}&first_air_date.lte={to}\
                 &sort_by=first_air_date.asc"
            ),
            "series",
            "مسلسل جديد — الحلقة الأولى",
            "first_air_date",
        ),
    ] {
        let sep = if path.contains('?') { "&" } else { "?" };
        let url = format!(
            "https://api.themoviedb.org/3/{path}{sep}api_key={}&language=ar-SA&page=1",
            enc(key)
        );
        let Ok(v) = get_json(&url) else { continue };
        any_ok = true;
        if let Some(list) = v["results"].as_array() {
            for m in list.iter().take(40) {
                let Some(days) = m[date_field]
                    .as_str()
                    .and_then(super::upcoming::parse_date_days)
                else {
                    continue;
                };
                if days < today || days > today + super::upcoming::HORIZON_DAYS {
                    continue;
                }
                if let Some(title) = to_title(m, typ) {
                    out.push(Upcoming {
                        title,
                        label: label.to_string(),
                        days,
                        source: "TMDB".to_string(),
                    });
                }
            }
        }
    }
    if any_ok {
        Ok(out)
    } else {
        Err("tmdb upcoming failed".to_string())
    }
}
