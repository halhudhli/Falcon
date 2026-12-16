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
        original: m["original_title"]
            .as_str()
            .or_else(|| m["original_name"].as_str())
            .unwrap_or("")
            .to_string(),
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
        tmdb_id: id,
        ..Default::default()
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

/// Next/last episode air dates of one followed series, for episode
/// alerts: (label, release days, season, episode). Owner's in-app
/// key only; an undated episode contributes nothing.
pub fn parse_episode_air_dates(v: &Value) -> Vec<(String, i64, i64, i64)> {
    let mut out = Vec::new();
    for field in ["last_episode_to_air", "next_episode_to_air"] {
        let ep = &v[field];
        let Some(days) = ep["air_date"]
            .as_str()
            .and_then(super::upcoming::parse_date_days)
        else {
            continue;
        };
        let season = ep["season_number"].as_i64().unwrap_or(0);
        let episode = ep["episode_number"].as_i64().unwrap_or(0);
        let mut label = if season > 0 {
            format!("الموسم {season} · الحلقة {episode}")
        } else {
            format!("الحلقة {episode}")
        };
        if let Some(name) = ep["name"].as_str().filter(|n| !n.is_empty()) {
            label = format!("{label} — {name}");
        }
        if episode > 0 && out.iter().any(|(_, _, s, e)| *s == season && *e == episode) {
            continue;
        }
        out.push((label, days, season, episode));
    }
    out
}

pub fn episode_air_dates(key: &str, tmdb_id: i64) -> Vec<(String, i64, i64, i64)> {
    let url = format!(
        "https://api.themoviedb.org/3/tv/{tmdb_id}?api_key={}&language=ar-SA",
        enc(key)
    );
    match get_json(&url) {
        Ok(v) => parse_episode_air_dates(&v),
        Err(_) => Vec::new(),
    }
}

// ================= Phase D: person & company pages =================
// Mawj depth from real TMDB data only, with the owner's in-app key:
// biography, chronological career timeline, poster works, hidden
// gems (highly rated, little voted), best collaborators (counted
// from the credits of the person's most popular works) and a genre
// distribution. Nothing is invented: empty fields stay honestly
// empty and the UI says so.

use crate::data::{CompanyRef, EntityPage, EntityWork, PersonRef};
use std::collections::HashMap;

fn api(key: &str, path: &str) -> Result<Value, String> {
    let sep = if path.contains('?') { "&" } else { "?" };
    get_json(&format!(
        "https://api.themoviedb.org/3/{path}{sep}api_key={}&language=ar-SA",
        enc(key)
    ))
}

/// TMDB genre ids (movie + TV lists) in Arabic.
pub fn genre_name(id: i64) -> Option<&'static str> {
    Some(match id {
        28 => "حركة",
        12 => "مغامرة",
        16 => "رسوم متحركة",
        35 => "كوميديا",
        80 => "جريمة",
        99 => "وثائقي",
        18 => "دراما",
        10751 => "عائلي",
        14 => "خيال",
        36 => "تاريخي",
        27 => "رعب",
        10402 => "موسيقى",
        9648 => "غموض",
        10749 => "رومانسي",
        878 => "خيال علمي",
        10770 => "فيلم تلفزيوني",
        53 => "إثارة",
        10752 => "حرب",
        37 => "غربي",
        10759 => "حركة ومغامرة",
        10762 => "أطفال",
        10763 => "أخبار",
        10764 => "واقعي",
        10765 => "خيال علمي وفانتازيا",
        10766 => "مسلسل يومي",
        10767 => "حواري",
        10768 => "حرب وسياسة",
        _ => return None,
    })
}

fn department_ar(d: &str) -> String {
    match d {
        "Acting" => "تمثيل",
        "Directing" => "إخراج",
        "Writing" => "تأليف",
        "Production" => "إنتاج",
        "Camera" => "تصوير",
        "Editing" => "مونتاج",
        "Sound" => "صوت",
        "Art" => "فن وديكور",
        "Costume & Make-Up" => "أزياء ومكياج",
        "Visual Effects" => "مؤثرات بصرية",
        "Creator" => "ابتكار",
        other => other,
    }
    .to_string()
}

fn job_ar(job: &str) -> String {
    match job {
        "Director" => "إخراج",
        "Writer" | "Screenplay" | "Story" | "Novel" | "Author" => "تأليف",
        "Producer" => "إنتاج",
        "Executive Producer" => "إنتاج تنفيذي",
        "Creator" => "ابتكار",
        "Original Music Composer" | "Music" => "موسيقى",
        "Director of Photography" => "تصوير",
        "Editor" => "مونتاج",
        "Casting" => "اختيار طاقم",
        other => other,
    }
    .to_string()
}

fn work_from(m: &Value, media_type: &str, role: &str) -> Option<EntityWork> {
    if m["adult"].as_bool() == Some(true) {
        return None;
    }
    let typ = match media_type {
        "movie" => "movie",
        "tv" | "series" => "series",
        _ => return None,
    };
    let mut title = to_title(m, typ)?;
    title.genres = m["genre_ids"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|g| g.as_i64())
                .filter_map(genre_name)
                .take(3)
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    Some(EntityWork {
        year_num: title.year.parse().unwrap_or(0),
        rating_f: m["vote_average"].as_f64().unwrap_or(0.0),
        votes: m["vote_count"].as_i64().unwrap_or(0),
        popularity: m["popularity"].as_f64().unwrap_or(0.0),
        genre_ids: m["genre_ids"]
            .as_array()
            .map(|a| a.iter().filter_map(|g| g.as_i64()).collect())
            .unwrap_or_default(),
        role: role.to_string(),
        title,
    })
}

/// Merge duplicate works (same title, several roles) keeping every
/// role label, e.g. «إخراج · تأليف».
fn dedupe_works(works: Vec<EntityWork>) -> Vec<EntityWork> {
    let mut out: Vec<EntityWork> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for w in works {
        let key = format!("{}:{}", w.title.typ, w.title.id);
        if let Some(&i) = index.get(&key) {
            if !w.role.is_empty()
                && !out[i].role.split(" · ").any(|r| r == w.role)
            {
                if out[i].role.is_empty() {
                    out[i].role = w.role;
                } else {
                    out[i].role = format!("{} · {}", out[i].role, w.role);
                }
            }
        } else {
            index.insert(key, out.len());
            out.push(w);
        }
    }
    out
}

/// Most popular works first (poster row).
pub fn famous(works: &[EntityWork], take: usize) -> Vec<EntityWork> {
    let mut v: Vec<EntityWork> = works.to_vec();
    v.sort_by(|a, b| {
        b.popularity
            .partial_cmp(&a.popularity)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.votes.cmp(&a.votes))
    });
    v.truncate(take);
    v
}

/// Hidden gems: highly rated but little voted, and not already in
/// the famous row. Empty when nothing qualifies — the section then
/// hides instead of padding with ordinary titles.
pub fn gems(works: &[EntityWork], take: usize) -> Vec<EntityWork> {
    let famous_ids: Vec<String> = famous(works, 6)
        .iter()
        .map(|w| format!("{}:{}", w.title.typ, w.title.id))
        .collect();
    let mut v: Vec<EntityWork> = works
        .iter()
        .filter(|w| {
            w.rating_f >= 7.5
                && (40..=3000).contains(&w.votes)
                && !famous_ids.contains(&format!("{}:{}", w.title.typ, w.title.id))
        })
        .cloned()
        .collect();
    v.sort_by(|a, b| {
        b.rating_f
            .partial_cmp(&a.rating_f)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(b.votes.cmp(&a.votes))
    });
    v.truncate(take);
    v
}

/// Career timeline, newest first; undated works last.
pub fn timeline(works: &[EntityWork], take: usize) -> Vec<EntityWork> {
    let mut v: Vec<EntityWork> = works.to_vec();
    v.sort_by(|a, b| {
        let ay = if a.year_num == 0 { -1 } else { a.year_num };
        let by = if b.year_num == 0 { -1 } else { b.year_num };
        by.cmp(&ay).then(
            b.popularity
                .partial_cmp(&a.popularity)
                .unwrap_or(std::cmp::Ordering::Equal),
        )
    });
    v.truncate(take);
    v
}

/// Genre distribution bars: (label, fraction of top, count), top 6.
pub fn genre_bars(works: &[EntityWork]) -> Vec<(String, f32, usize)> {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for w in works {
        for g in &w.genre_ids {
            if genre_name(*g).is_some() {
                *counts.entry(*g).or_default() += 1;
            }
        }
    }
    let mut v: Vec<(i64, usize)> = counts.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let top = v.first().map(|(_, c)| *c).unwrap_or(1) as f32;
    v.into_iter()
        .take(6)
        .map(|(id, c)| {
            (
                genre_name(id).unwrap_or("").to_string(),
                c as f32 / top,
                c,
            )
        })
        .collect()
}

fn stats_line(works: &[EntityWork]) -> String {
    let years: Vec<i32> = works.iter().map(|w| w.year_num).filter(|y| *y > 0).collect();
    let rated: Vec<&EntityWork> = works.iter().filter(|w| w.votes >= 10).collect();
    let mut parts = vec![format!("الأعمال: {}", works.len())];
    if let (Some(first), Some(last)) = (years.iter().min(), years.iter().max()) {
        if first == last {
            parts.push(format!("السنة: {first}"));
        } else {
            parts.push(format!("سنوات المسيرة: {first} – {last}"));
        }
    }
    if !rated.is_empty() {
        let avg = rated.iter().map(|w| w.rating_f).sum::<f64>() / rated.len() as f64;
        parts.push(format!(
            "متوسط تقييم الأعمال المقيّمة: {avg:.1} ({} عملًا)",
            rated.len()
        ));
    }
    parts.join("  ·  ")
}

/// Count repeat collaborators across credit lists (self excluded).
pub fn count_collaborators(
    self_id: i64,
    credit_lists: Vec<Vec<PersonRef>>,
) -> Vec<(PersonRef, usize)> {
    let mut map: HashMap<i64, (PersonRef, usize)> = HashMap::new();
    for list in credit_lists {
        let mut seen: Vec<i64> = Vec::new();
        for p in list {
            if p.id == 0 || p.id == self_id || seen.contains(&p.id) {
                continue;
            }
            seen.push(p.id);
            let e = map.entry(p.id).or_insert_with(|| (p.clone(), 0));
            if e.0.photo.is_empty() {
                e.0.photo = p.photo.clone();
            }
            if e.0.role.is_empty() {
                e.0.role = p.role.clone();
            }
            e.1 += 1;
        }
    }
    let mut v: Vec<(PersonRef, usize)> = map.into_values().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.name.cmp(&b.0.name)));
    // Repeat collaborators are the point; single meetings only fill
    // the row when nobody repeats.
    let repeat: Vec<(PersonRef, usize)> =
        v.iter().filter(|(_, n)| *n >= 2).cloned().collect();
    let mut out = if repeat.is_empty() { v } else { repeat };
    out.truncate(10);
    out
}

fn person_ref(p: &Value, role: String) -> Option<PersonRef> {
    let name = p["name"].as_str().unwrap_or("").to_string();
    if name.is_empty() {
        return None;
    }
    Some(PersonRef {
        id: p["id"].as_i64().unwrap_or(0),
        name,
        role,
        photo: poster(&p["profile_path"], "w185"),
    })
}

/// People + companies of one title from its TMDB details+credits:
/// directors/writers/creators first, then cast by billing order;
/// production companies and (for series) networks.
pub fn parse_title_credits(v: &Value) -> (Vec<PersonRef>, Vec<CompanyRef>) {
    let mut people: Vec<PersonRef> = Vec::new();
    let push_person = |p: PersonRef, people: &mut Vec<PersonRef>| {
        if let Some(e) = people.iter_mut().find(|x| x.id != 0 && x.id == p.id) {
            if !p.role.is_empty() && !e.role.split(" · ").any(|r| r == p.role) {
                e.role = format!("{} · {}", e.role, p.role);
            }
        } else {
            people.push(p);
        }
    };
    if let Some(crew) = v["credits"]["crew"].as_array() {
        for job in ["Director", "Writer", "Screenplay", "Creator"] {
            for c in crew.iter().filter(|c| c["job"].as_str() == Some(job)) {
                if let Some(p) = person_ref(c, job_ar(job)) {
                    push_person(p, &mut people);
                }
            }
        }
    }
    if let Some(created) = v["created_by"].as_array() {
        for c in created {
            if let Some(p) = person_ref(c, "ابتكار".to_string()) {
                push_person(p, &mut people);
            }
        }
    }
    if let Some(cast) = v["credits"]["cast"].as_array() {
        let mut cast: Vec<&Value> = cast.iter().collect();
        cast.sort_by_key(|c| c["order"].as_i64().unwrap_or(999));
        for c in cast.into_iter().take(14) {
            let character = c["character"].as_str().unwrap_or("");
            let role = if character.is_empty() {
                "تمثيل".to_string()
            } else {
                format!("بدور {character}")
            };
            if let Some(p) = person_ref(c, role) {
                push_person(p, &mut people);
            }
        }
    }
    people.truncate(18);
    let mut companies: Vec<CompanyRef> = Vec::new();
    for (field, kind) in [("production_companies", "company"), ("networks", "network")] {
        if let Some(list) = v[field].as_array() {
            for c in list {
                let name = c["name"].as_str().unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                companies.push(CompanyRef {
                    id: c["id"].as_i64().unwrap_or(0),
                    kind: kind.to_string(),
                    name: name.to_string(),
                    logo: poster(&c["logo_path"], "w300"),
                });
            }
        }
    }
    (people, companies)
}

/// Resolve a title's TMDB id: carried id, `tmdb:` id, or IMDb find.
fn resolve_title_id(key: &str, title: &Title) -> Option<i64> {
    if title.tmdb_id != 0 {
        return Some(title.tmdb_id);
    }
    if let Some(rest) = title.id.strip_prefix("tmdb:") {
        if let Ok(n) = rest.parse::<i64>() {
            return Some(n);
        }
    }
    if title.id.starts_with("tt") {
        let v = api(
            key,
            &format!("find/{}?external_source=imdb_id", enc(&title.id)),
        )
        .ok()?;
        for field in ["movie_results", "tv_results"] {
            if let Some(id) = v[field][0]["id"].as_i64() {
                return Some(id);
            }
        }
    }
    None
}

/// Original title + year + anime flag from TMDB details, for precise
/// work-music matching. Anime = Animation genre (16) with Japanese
/// original language, so western cartoons stay on the soundtrack path.
pub fn original_info(key: &str, title: &Title) -> Option<(String, i32, bool)> {
    let id = resolve_title_id(key, title)?;
    let kind = if title.typ == "movie" { "movie" } else { "tv" };
    let v = api(key, &format!("{kind}/{id}")).ok()?;
    let original = v["original_title"]
        .as_str()
        .or_else(|| v["original_name"].as_str())
        .unwrap_or("")
        .to_string();
    if original.is_empty() {
        return None;
    }
    let date = v["release_date"]
        .as_str()
        .or_else(|| v["first_air_date"].as_str())
        .unwrap_or("");
    let year = date.get(..4).and_then(|y| y.parse::<i32>().ok()).unwrap_or(0);
    let animation = v["genres"]
        .as_array()
        .is_some_and(|gs| gs.iter().any(|g| g["id"].as_i64() == Some(16)));
    let anime = animation && v["original_language"].as_str() == Some("ja");
    Some((original, year, anime))
}

pub fn title_credits(
    key: &str,
    title: &Title,
) -> Result<(Vec<PersonRef>, Vec<CompanyRef>), String> {
    let id = resolve_title_id(key, title)
        .ok_or_else(|| "لا معرّف TMDB لهذا العمل".to_string())?;
    let kind = if title.typ == "movie" { "movie" } else { "tv" };
    let v = api(key, &format!("{kind}/{id}?append_to_response=credits"))?;
    Ok(parse_title_credits(&v))
}

/// Resolve a name-only person/company (addon meta) by TMDB search:
/// exact name match wins, else the most popular result.
pub fn search_entity(key: &str, kind: &str, name: &str) -> Option<i64> {
    let endpoint = if kind == "person" { "person" } else { "company" };
    let v = api(
        key,
        &format!("search/{endpoint}?query={}&include_adult=false", enc(name)),
    )
    .ok()?;
    let results = v["results"].as_array()?;
    let exact = results.iter().find(|r| {
        r["name"]
            .as_str()
            .is_some_and(|n| n.eq_ignore_ascii_case(name.trim()))
    });
    exact
        .or_else(|| results.first())
        .and_then(|r| r["id"].as_i64())
}

pub fn parse_person(v: &Value) -> EntityPage {
    let mut works: Vec<EntityWork> = Vec::new();
    if let Some(cast) = v["combined_credits"]["cast"].as_array() {
        for c in cast {
            let character = c["character"].as_str().unwrap_or("");
            let role = if character.is_empty() {
                "تمثيل".to_string()
            } else {
                format!("بدور {character}")
            };
            if let Some(w) = work_from(c, c["media_type"].as_str().unwrap_or(""), &role) {
                works.push(w);
            }
        }
    }
    if let Some(crew) = v["combined_credits"]["crew"].as_array() {
        for c in crew {
            let role = job_ar(c["job"].as_str().unwrap_or(""));
            if let Some(w) = work_from(c, c["media_type"].as_str().unwrap_or(""), &role) {
                works.push(w);
            }
        }
    }
    let works = dedupe_works(works);
    let mut meta: Vec<String> = Vec::new();
    let dept = v["known_for_department"].as_str().unwrap_or("");
    if !dept.is_empty() {
        meta.push(department_ar(dept));
    }
    let birthday = v["birthday"].as_str().unwrap_or("");
    let deathday = v["deathday"].as_str().unwrap_or("");
    let place = v["place_of_birth"].as_str().unwrap_or("");
    if !birthday.is_empty() {
        meta.push(if place.is_empty() {
            format!("وُلد في {birthday}")
        } else {
            format!("وُلد في {birthday} — {place}")
        });
    } else if !place.is_empty() {
        meta.push(place.to_string());
    }
    if !deathday.is_empty() {
        meta.push(format!("تُوفي في {deathday}"));
    }
    EntityPage {
        kind: "person".to_string(),
        id: v["id"].as_i64().unwrap_or(0),
        name: v["name"].as_str().unwrap_or("").to_string(),
        image: poster(&v["profile_path"], "w500"),
        meta_line: meta.join("  ·  "),
        stats_line: stats_line(&works),
        bio: v["biography"].as_str().unwrap_or("").trim().to_string(),
        note: String::new(),
        genre_bars: genre_bars(&works),
        works,
        collaborators: Vec::new(),
    }
}

fn person_page(key: &str, id: i64) -> Result<EntityPage, String> {
    let v = api(key, &format!("person/{id}?append_to_response=combined_credits"))?;
    let mut page = parse_person(&v);
    if page.name.is_empty() {
        return Err("لا بيانات لهذا الشخص في TMDB".to_string());
    }
    if page.bio.is_empty() {
        // Arabic biography is often missing; fall back honestly.
        if let Ok(en) = get_json(&format!(
            "https://api.themoviedb.org/3/person/{id}?api_key={}&language=en-US",
            enc(key)
        )) {
            let bio = en["biography"].as_str().unwrap_or("").trim().to_string();
            if !bio.is_empty() {
                page.bio = bio;
                page.note =
                    "النبذة بالإنجليزية من TMDB لعدم توفر نسخة عربية بعد.".to_string();
            }
        }
    }
    // Best collaborators: credits of the 8 most popular works,
    // counted for repeats. Real data, bounded fan-out.
    let seeds = famous(&page.works, 8);
    if seeds.len() >= 2 {
        let key_owned = key.to_string();
        let lists = crate::sched::parallel_map(seeds, 6, move |w| {
            let kind = if w.title.typ == "movie" { "movie" } else { "tv" };
            let mut people: Vec<PersonRef> = Vec::new();
            if let Ok(v) = api(&key_owned, &format!("{kind}/{}/credits", w.title.tmdb_id)) {
                if let Some(cast) = v["cast"].as_array() {
                    let mut cast: Vec<&Value> = cast.iter().collect();
                    cast.sort_by_key(|c| c["order"].as_i64().unwrap_or(999));
                    for c in cast.into_iter().take(12) {
                        if let Some(p) = person_ref(c, "تمثيل".to_string()) {
                            people.push(p);
                        }
                    }
                }
                if let Some(crew) = v["crew"].as_array() {
                    for c in crew.iter().filter(|c| {
                        matches!(
                            c["job"].as_str(),
                            Some("Director" | "Writer" | "Screenplay" | "Creator")
                        )
                    }) {
                        if let Some(p) =
                            person_ref(c, job_ar(c["job"].as_str().unwrap_or("")))
                        {
                            people.push(p);
                        }
                    }
                }
            }
            people
        });
        page.collaborators = count_collaborators(id, lists);
    }
    Ok(page)
}

pub fn parse_company(v: &Value, kind: &str, works: Vec<EntityWork>) -> EntityPage {
    let works = dedupe_works(works);
    let mut meta: Vec<String> = Vec::new();
    let hq = v["headquarters"].as_str().unwrap_or("");
    if !hq.is_empty() {
        meta.push(format!("المقر: {hq}"));
    }
    let origin = v["origin_country"].as_str().unwrap_or("");
    if !origin.is_empty() {
        meta.push(format!("بلد المنشأ: {origin}"));
    }
    let homepage = v["homepage"].as_str().unwrap_or("");
    if !homepage.is_empty() {
        meta.push(homepage.to_string());
    }
    EntityPage {
        kind: kind.to_string(),
        id: v["id"].as_i64().unwrap_or(0),
        name: v["name"].as_str().unwrap_or("").to_string(),
        image: poster(&v["logo_path"], "w500"),
        meta_line: meta.join("  ·  "),
        stats_line: stats_line(&works),
        bio: v["description"].as_str().unwrap_or("").trim().to_string(),
        note: "الأعمال المعروضة أشهر أعمالها في TMDB (حتى ٤٠ عملًا)، والمسيرة والجواهر والأنواع محسوبة منها."
            .to_string(),
        genre_bars: genre_bars(&works),
        works,
        collaborators: Vec::new(),
    }
}

fn company_page(key: &str, id: i64, kind: &str) -> Result<EntityPage, String> {
    let details = api(key, &format!("{kind}/{id}"))?;
    let mut works: Vec<EntityWork> = Vec::new();
    let queries: Vec<(String, &str, &str)> = if kind == "network" {
        vec![(
            format!("discover/tv?with_networks={id}&sort_by=popularity.desc"),
            "tv",
            "عرض",
        )]
    } else {
        vec![
            (
                format!("discover/movie?with_companies={id}&sort_by=popularity.desc"),
                "movie",
                "إنتاج",
            ),
            (
                format!("discover/tv?with_companies={id}&sort_by=popularity.desc"),
                "tv",
                "إنتاج",
            ),
        ]
    };
    let mut any_ok = false;
    for (path, media, role) in queries {
        if let Ok(v) = api(key, &path) {
            any_ok = true;
            if let Some(list) = v["results"].as_array() {
                for m in list.iter().take(20) {
                    if let Some(w) = work_from(m, media, role) {
                        works.push(w);
                    }
                }
            }
        }
    }
    if !any_ok {
        return Err("تعذّر جلب أعمال الشركة من TMDB".to_string());
    }
    let page = parse_company(&details, kind, works);
    if page.name.is_empty() {
        return Err("لا بيانات لهذه الشركة في TMDB".to_string());
    }
    Ok(page)
}

pub fn entity_page(key: &str, kind: &str, id: i64) -> Result<EntityPage, String> {
    match kind {
        "person" => person_page(key, id),
        "company" | "network" => company_page(key, id, kind),
        _ => Err("نوع صفحة غير معروف".to_string()),
    }
}

#[cfg(test)]
mod entity_tests {
    use super::*;
    use serde_json::json;

    fn work(id: i64, year: i32, rating: f64, votes: i64, pop: f64) -> EntityWork {
        EntityWork {
            title: Title {
                id: format!("tmdb:{id}"),
                typ: "movie".to_string(),
                name: format!("عمل {id}"),
                year: year.to_string(),
                tmdb_id: id,
                ..Default::default()
            },
            year_num: year,
            rating_f: rating,
            votes,
            popularity: pop,
            genre_ids: vec![18],
            ..Default::default()
        }
    }

    #[test]
    fn person_parse_dedupes_roles_and_timeline_sorts() {
        let v = json!({
            "id": 525, "name": "Christopher Nolan",
            "known_for_department": "Directing",
            "birthday": "1970-07-30", "place_of_birth": "London, England, UK",
            "biography": "نبذة", "profile_path": "/x.jpg",
            "combined_credits": {
                "cast": [{"id": 27205, "media_type": "movie", "title": "Inception",
                          "release_date": "2010-07-15", "character": "Man",
                          "vote_average": 8.4, "vote_count": 36000,
                          "popularity": 90.0, "genre_ids": [28, 878]}],
                "crew": [
                    {"id": 27205, "media_type": "movie", "title": "Inception",
                     "release_date": "2010-07-15", "job": "Director",
                     "vote_average": 8.4, "vote_count": 36000,
                     "popularity": 90.0, "genre_ids": [28, 878]},
                    {"id": 872585, "media_type": "movie", "title": "Oppenheimer",
                     "release_date": "2023-07-19", "job": "Director",
                     "vote_average": 8.1, "vote_count": 9000,
                     "popularity": 80.0, "genre_ids": [18, 36]}
                ]
            }
        });
        let page = parse_person(&v);
        assert_eq!(page.works.len(), 2);
        let inception = page.works.iter().find(|w| w.title.tmdb_id == 27205).unwrap();
        assert!(inception.role.contains("بدور Man"));
        assert!(inception.role.contains("إخراج"));
        assert!(page.meta_line.contains("إخراج"));
        assert!(page.meta_line.contains("1970-07-30"));
        let tl = timeline(&page.works, 10);
        assert_eq!(tl[0].year_num, 2023);
        assert_eq!(page.genre_bars[0].2, 1);
    }

    #[test]
    fn gems_are_highly_rated_little_voted_and_not_famous() {
        let mut works: Vec<EntityWork> = (0..6)
            .map(|i| work(100 + i, 2020, 8.9, 500, 100.0 - i as f64))
            .collect();
        works.push(work(7, 1999, 8.7, 800, 5.0)); // gem
        works.push(work(8, 2001, 8.9, 90000, 4.0)); // too voted
        works.push(work(9, 2002, 6.0, 800, 3.0)); // too low
        works.push(work(10, 2003, 9.1, 5, 2.0)); // too few votes
        let g = gems(&works, 10);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].title.tmdb_id, 7);
    }

    #[test]
    fn collaborators_count_repeats_and_exclude_self() {
        let p = |id: i64, name: &str| PersonRef {
            id,
            name: name.to_string(),
            role: "تمثيل".to_string(),
            photo: String::new(),
        };
        let lists = vec![
            vec![p(1, "أنا"), p(2, "رفيق"), p(3, "عابر")],
            vec![p(1, "أنا"), p(2, "رفيق"), p(4, "آخر")],
            vec![p(2, "رفيق"), p(2, "رفيق")],
        ];
        let out = count_collaborators(1, lists);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0.id, 2);
        assert_eq!(out[0].1, 3);
    }

    #[test]
    fn title_credits_order_and_companies() {
        let v = json!({
            "credits": {
                "cast": [
                    {"id": 6193, "name": "Leonardo DiCaprio", "character": "Cobb",
                     "order": 0, "profile_path": "/leo.jpg"},
                    {"id": 24045, "name": "Joseph Gordon-Levitt", "character": "Arthur",
                     "order": 1, "profile_path": null}
                ],
                "crew": [
                    {"id": 525, "name": "Christopher Nolan", "job": "Director"},
                    {"id": 525, "name": "Christopher Nolan", "job": "Writer"},
                    {"id": 999, "name": "Someone", "job": "Gaffer"}
                ]
            },
            "production_companies": [
                {"id": 923, "name": "Legendary Pictures", "logo_path": "/leg.png"}
            ],
            "networks": [{"id": 49, "name": "HBO", "logo_path": "/hbo.png"}]
        });
        let (people, companies) = parse_title_credits(&v);
        assert_eq!(people[0].name, "Christopher Nolan");
        assert_eq!(people[0].role, "إخراج · تأليف");
        assert_eq!(people[1].role, "بدور Cobb");
        assert_eq!(people.len(), 3);
        assert_eq!(companies.len(), 2);
        assert_eq!(companies[0].kind, "company");
        assert_eq!(companies[1].kind, "network");
    }
    #[test]
    fn episode_air_dates_parse() {
        let v = json!({
            "last_episode_to_air": {"air_date": "2026-12-15", "season_number": 2,
                "episode_number": 4, "name": "قبل الأخير"},
            "next_episode_to_air": {"air_date": "2026-12-22", "season_number": 2,
                "episode_number": 5, "name": ""}
        });
        let out = parse_episode_air_dates(&v);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, "الموسم 2 · الحلقة 4 — قبل الأخير");
        assert_eq!(out[1].2, 2);
        assert_eq!(out[1].3, 5);
        assert!(parse_episode_air_dates(&json!({})).is_empty());
    }
}


// ================= Phase D rest: collection, facts, providers =====
// «سلاسل» (TMDB collection, parts in release order), «عن العمل»
// (verified facts from the same details response) and «أين يُعرض»
// (TMDB watch/providers for Saudi Arabia; the data is JustWatch's
// and is attributed as such wherever it is shown). Owner's in-app
// key only; absent data stays absent and is noted honestly.

use crate::data::{TitleExtras, WatchProvider};

fn language_ar(code: &str) -> String {
    match code {
        "ar" => "العربية",
        "en" => "الإنجليزية",
        "ja" => "اليابانية",
        "ko" => "الكورية",
        "hi" => "الهندية",
        "fr" => "الفرنسية",
        "de" => "الألمانية",
        "es" => "الإسبانية",
        "it" => "الإيطالية",
        "tr" => "التركية",
        "zh" | "cn" => "الصينية",
        "ru" => "الروسية",
        "pt" => "البرتغالية",
        "ur" => "الأردية",
        "fa" => "الفارسية",
        "th" => "التايلاندية",
        "id" => "الإندونيسية",
        "nl" => "الهولندية",
        "sv" => "السويدية",
        "da" => "الدنماركية",
        "no" => "النرويجية",
        "fi" => "الفنلندية",
        "pl" => "البولندية",
        other => other,
    }
    .to_string()
}

fn country_ar(code: &str) -> String {
    match code {
        "SA" => "السعودية",
        "AE" => "الإمارات",
        "KW" => "الكويت",
        "QA" => "قطر",
        "BH" => "البحرين",
        "OM" => "عُمان",
        "EG" => "مصر",
        "LB" => "لبنان",
        "SY" => "سوريا",
        "JO" => "الأردن",
        "IQ" => "العراق",
        "PS" => "فلسطين",
        "YE" => "اليمن",
        "MA" => "المغرب",
        "DZ" => "الجزائر",
        "TN" => "تونس",
        "LY" => "ليبيا",
        "SD" => "السودان",
        "US" => "الولايات المتحدة",
        "GB" => "المملكة المتحدة",
        "CA" => "كندا",
        "AU" => "أستراليا",
        "JP" => "اليابان",
        "KR" => "كوريا الجنوبية",
        "IN" => "الهند",
        "FR" => "فرنسا",
        "DE" => "ألمانيا",
        "ES" => "إسبانيا",
        "IT" => "إيطاليا",
        "TR" => "تركيا",
        "CN" => "الصين",
        "HK" => "هونغ كونغ",
        "TW" => "تايوان",
        "MX" => "المكسيك",
        "BR" => "البرازيل",
        "RU" => "روسيا",
        "SE" => "السويد",
        "DK" => "الدنمارك",
        "NO" => "النرويج",
        "NL" => "هولندا",
        "NZ" => "نيوزيلندا",
        "ZA" => "جنوب أفريقيا",
        other => other,
    }
    .to_string()
}

fn status_ar(status: &str) -> String {
    match status {
        "Released" => "صدر",
        "Post Production" => "في مرحلة ما بعد الإنتاج",
        "In Production" => "قيد الإنتاج",
        "Planned" => "مخطط له",
        "Rumored" => "إشاعة غير مؤكدة",
        "Canceled" => "أُلغي",
        "Returning Series" => "يعرض مواسم جديدة",
        "Ended" => "انتهى",
        "Pilot" => "حلقة تجريبية",
        other => other,
    }
    .to_string()
}

/// TMDB money is whole US dollars; 0 means unknown there, and the
/// caller omits it rather than printing a fake zero budget.
pub fn format_money(v: i64) -> String {
    if v >= 1_000_000_000 {
        format!("{:.2} مليار دولار", v as f64 / 1_000_000_000.0)
    } else if v >= 1_000_000 {
        format!("{:.1} مليون دولار", v as f64 / 1_000_000.0)
    } else if v >= 1_000 {
        format!("{:.0} ألف دولار", v as f64 / 1_000.0)
    } else {
        format!("{v} دولارًا")
    }
}

fn names_of(v: &Value, field: &str) -> Vec<String> {
    v[field]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x["name"].as_str())
                .filter(|n| !n.is_empty())
                .map(|n| n.to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// Verified facts («عن العمل») from one TMDB details response.
/// Only fields TMDB actually carries become rows.
pub fn parse_facts(v: &Value, typ: &str) -> Vec<(String, String)> {
    let mut facts: Vec<(String, String)> = Vec::new();
    let mut push = |label: &str, value: String| {
        if !value.trim().is_empty() {
            facts.push((label.to_string(), value));
        }
    };
    let original = v["original_title"]
        .as_str()
        .or_else(|| v["original_name"].as_str())
        .unwrap_or("");
    push("الاسم الأصلي", original.to_string());
    push(
        "الشعار",
        v["tagline"].as_str().unwrap_or("").trim().to_string(),
    );
    let status = v["status"].as_str().unwrap_or("");
    if !status.is_empty() {
        push("الحالة", status_ar(status));
    }
    if typ == "movie" {
        push(
            "تاريخ الإصدار",
            v["release_date"].as_str().unwrap_or("").to_string(),
        );
        let runtime = v["runtime"].as_i64().unwrap_or(0);
        if runtime > 0 {
            push("المدة", format!("{runtime} دقيقة"));
        }
        let budget = v["budget"].as_i64().unwrap_or(0);
        if budget > 0 {
            push("الميزانية", format_money(budget));
        }
        let revenue = v["revenue"].as_i64().unwrap_or(0);
        if revenue > 0 {
            push("الإيرادات", format_money(revenue));
        }
        let collection = v["belongs_to_collection"]["name"].as_str().unwrap_or("");
        push("السلسلة", collection.to_string());
    } else {
        push(
            "أول عرض",
            v["first_air_date"].as_str().unwrap_or("").to_string(),
        );
        push(
            "آخر عرض",
            v["last_air_date"].as_str().unwrap_or("").to_string(),
        );
        let seasons = v["number_of_seasons"].as_i64().unwrap_or(0);
        let episodes = v["number_of_episodes"].as_i64().unwrap_or(0);
        if seasons > 0 || episodes > 0 {
            push(
                "المواسم والحلقات",
                format!("{seasons} موسمًا · {episodes} حلقة"),
            );
        }
        if let Some(run) = v["episode_run_time"].as_array().and_then(|a| a.first()) {
            if let Some(mins) = run.as_i64().filter(|m| *m > 0) {
                push("مدة الحلقة", format!("{mins} دقيقة تقريبًا"));
            }
        }
        let creators = names_of(v, "created_by");
        if !creators.is_empty() {
            push("الابتكار", creators.join(" · "));
        }
        for (field, label) in [
            ("last_episode_to_air", "آخر حلقة عُرضت"),
            ("next_episode_to_air", "الحلقة القادمة"),
        ] {
            let ep = &v[field];
            let air = ep["air_date"].as_str().unwrap_or("");
            if !air.is_empty() {
                let s = ep["season_number"].as_i64().unwrap_or(0);
                let e = ep["episode_number"].as_i64().unwrap_or(0);
                let name = ep["name"].as_str().unwrap_or("");
                let mut value = format!("الموسم {s} · الحلقة {e} — {air}");
                if !name.is_empty() {
                    value = format!("{value} · {name}");
                }
                push(label, value);
            }
        }
    }
    let genres = names_of(v, "genres");
    if !genres.is_empty() {
        push("الأنواع", genres.join(" · "));
    }
    let vote = v["vote_average"].as_f64().unwrap_or(0.0);
    let votes = v["vote_count"].as_i64().unwrap_or(0);
    if vote > 0.0 && votes > 0 {
        push(
            "تقييم TMDB",
            format!("{vote:.1} من 10 · {votes} صوتًا"),
        );
    }
    let lang = v["original_language"].as_str().unwrap_or("");
    if !lang.is_empty() {
        push("اللغة الأصلية", language_ar(lang));
    }
    let spoken: Vec<String> = v["spoken_languages"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x["iso_639_1"].as_str())
                .map(language_ar)
                .collect()
        })
        .unwrap_or_default();
    if spoken.len() > 1 {
        push("لغات العمل", spoken.join(" · "));
    }
    let mut countries: Vec<String> = v["production_countries"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x["iso_3166_1"].as_str())
                .map(country_ar)
                .collect()
        })
        .unwrap_or_default();
    if countries.is_empty() {
        countries = v["origin_country"]
            .as_array()
            .map(|a| a.iter().filter_map(|x| x.as_str()).map(country_ar).collect())
            .unwrap_or_default();
    }
    if !countries.is_empty() {
        push("بلد الإنتاج", countries.join(" · "));
    }
    let companies = names_of(v, "production_companies");
    if !companies.is_empty() {
        push("شركات الإنتاج", companies.join(" · "));
    }
    let networks = names_of(v, "networks");
    if !networks.is_empty() {
        push("شبكات العرض", networks.join(" · "));
    }
    let imdb = v["imdb_id"].as_str().unwrap_or("");
    push("معرّف IMDb", imdb.to_string());
    facts
}

/// Collection parts in release order (undated last), adult parts
/// dropped, duplicates merged. Returns (collection name, parts).
pub fn parse_collection(v: &Value) -> (String, Vec<Title>) {
    let name = v["name"].as_str().unwrap_or("").to_string();
    let mut parts: Vec<(String, Title)> = Vec::new();
    if let Some(list) = v["parts"].as_array() {
        for m in list {
            if m["adult"].as_bool() == Some(true) {
                continue;
            }
            if let Some(mut t) = to_title(m, "movie") {
                t.genres = m["genre_ids"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|g| g.as_i64())
                            .filter_map(genre_name)
                            .take(3)
                            .map(|s| s.to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                if parts.iter().any(|(_, x)| x.id == t.id) {
                    continue;
                }
                let date = m["release_date"].as_str().unwrap_or("").to_string();
                parts.push((date, t));
            }
        }
    }
    parts.sort_by(|a, b| {
        let ka = if a.0.is_empty() { "9999" } else { a.0.as_str() };
        let kb = if b.0.is_empty() { "9999" } else { b.0.as_str() };
        ka.cmp(kb).then(a.1.name.cmp(&b.1.name))
    });
    parts.truncate(40);
    (name, parts.into_iter().map(|(_, t)| t).collect())
}

/// Saudi watch providers from a details response carrying
/// `watch/providers`. One row per provider, every offer kind merged
/// («اشتراك · إيجار · شراء»), TMDB display priority order. Empty
/// when TMDB/JustWatch has no Saudi data for the title.
pub fn parse_watch_providers(v: &Value) -> Vec<WatchProvider> {
    let region = &v["watch/providers"]["results"]["SA"];
    let mut out: Vec<WatchProvider> = Vec::new();
    for (field, kind) in [
        ("flatrate", "اشتراك"),
        ("free", "مجاني"),
        ("ads", "بإعلانات"),
        ("rent", "إيجار"),
        ("buy", "شراء"),
    ] {
        if let Some(list) = region[field].as_array() {
            for p in list {
                let name = p["provider_name"].as_str().unwrap_or("");
                if name.is_empty() {
                    continue;
                }
                let id = p["provider_id"].as_i64().unwrap_or(0);
                if let Some(e) = out
                    .iter_mut()
                    .find(|x| (id != 0 && x.id == id) || x.name == name)
                {
                    if !e.kinds.split(" · ").any(|k| k == kind) {
                        e.kinds = format!("{} · {kind}", e.kinds);
                    }
                } else {
                    out.push(WatchProvider {
                        id,
                        name: name.to_string(),
                        logo: poster(&p["logo_path"], "w185"),
                        kinds: kind.to_string(),
                        priority: p["display_priority"].as_i64().unwrap_or(999),
                    });
                }
            }
        }
    }
    out.sort_by(|a, b| a.priority.cmp(&b.priority).then(a.name.cmp(&b.name)));
    out
}

/// Light genre/year/rating info for taste-board enrichment of
/// library titles whose stored copy carries none of it.
pub fn title_genre_info(key: &str, title: &Title) -> Option<(Vec<String>, String, String)> {
    let id = resolve_title_id(key, title)?;
    let kind = if title.typ == "movie" { "movie" } else { "tv" };
    let v = api(key, &format!("{kind}/{id}")).ok()?;
    let genres = names_of(&v, "genres");
    let date = v["release_date"]
        .as_str()
        .or_else(|| v["first_air_date"].as_str())
        .unwrap_or("");
    let year = date.chars().take(4).collect::<String>();
    let rating = v["vote_average"]
        .as_f64()
        .filter(|r| *r > 0.0)
        .map(|r| format!("{r:.1}"))
        .unwrap_or_default();
    if genres.is_empty() && year.is_empty() && rating.is_empty() {
        None
    } else {
        Some((genres, year, rating))
    }
}

/// All phase-D extras for one title in at most two TMDB calls:
/// details+watch/providers, plus its collection when it has one.
pub fn title_extras(key: &str, title: &Title) -> Result<TitleExtras, String> {
    let id = resolve_title_id(key, title)
        .ok_or_else(|| "لا معرّف TMDB لهذا العمل".to_string())?;
    let kind = if title.typ == "movie" { "movie" } else { "tv" };
    let v = api(key, &format!("{kind}/{id}?append_to_response=watch/providers"))?;
    let mut extras = TitleExtras {
        facts: parse_facts(&v, &title.typ),
        providers: parse_watch_providers(&v),
        ..Default::default()
    };
    extras.providers_note = if extras.providers.is_empty() {
        "لا بيانات موفري مشاهدة للسعودية لهذا العمل في TMDB بعد — بيانات «أين يُعرض» من JustWatch عبر TMDB، وقد تتغير التوفرات".to_string()
    } else {
        "موفرو المشاهدة في السعودية — البيانات من JustWatch عبر TMDB، وقد تتغير التوفرات والأسعار".to_string()
    };
    if let Some(cid) = v["belongs_to_collection"]["id"].as_i64() {
        match api(key, &format!("collection/{cid}")) {
            Ok(cv) => {
                let (name, parts) = parse_collection(&cv);
                // A one-part "collection" is just the title itself.
                if parts.len() > 1 {
                    extras.collection_name = name;
                    extras.collection = parts;
                }
            }
            Err(e) => {
                extras.note =
                    format!("تعذّر جلب أجزاء السلسلة من TMDB: {e}");
            }
        }
    }
    Ok(extras)
}

#[cfg(test)]
mod extras_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn collection_parts_sorted_deduped_adult_dropped() {
        let v = json!({
            "name": "سلسلة الاختبار",
            "parts": [
                {"id": 3, "title": "الثالث", "release_date": "2012-07-20",
                 "vote_average": 8.0, "genre_ids": [28]},
                {"id": 1, "title": "الأول", "release_date": "2005-06-15",
                 "vote_average": 7.7, "genre_ids": [28, 80]},
                {"id": 1, "title": "الأول مكرر", "release_date": "2005-06-15"},
                {"id": 9, "title": "للكبار", "release_date": "2001-01-01", "adult": true},
                {"id": 4, "title": "قادم بلا تاريخ", "release_date": ""}
            ]
        });
        let (name, parts) = parse_collection(&v);
        assert_eq!(name, "سلسلة الاختبار");
        let ids: Vec<i64> = parts.iter().map(|t| t.tmdb_id).collect();
        assert_eq!(ids, vec![1, 3, 4]);
        assert_eq!(parts[0].genres, vec!["حركة".to_string(), "جريمة".to_string()]);
        assert_eq!(parts[0].id, "tmdb:1");
    }

    #[test]
    fn facts_movie_money_and_tv_seasons() {
        let movie = json!({
            "original_title": "Inception", "status": "Released",
            "release_date": "2010-07-15", "runtime": 148,
            "budget": 160000000, "revenue": 825532764,
            "belongs_to_collection": null,
            "genres": [{"id": 28, "name": "حركة"}],
            "vote_average": 8.4, "vote_count": 36000,
            "original_language": "en",
            "spoken_languages": [{"iso_639_1": "en"}, {"iso_639_1": "ja"}],
            "production_countries": [{"iso_3166_1": "US"}, {"iso_3166_1": "GB"}],
            "production_companies": [{"id": 923, "name": "Legendary Pictures"}],
            "imdb_id": "tt1375666"
        });
        let facts = parse_facts(&movie, "movie");
        let get = |label: &str| {
            facts
                .iter()
                .find(|(l, _)| l == label)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(get("الحالة"), "صدر");
        assert_eq!(get("الميزانية"), "160.0 مليون دولار");
        assert_eq!(get("الإيرادات"), "825.5 مليون دولار");
        assert_eq!(get("اللغة الأصلية"), "الإنجليزية");
        assert_eq!(get("بلد الإنتاج"), "الولايات المتحدة · المملكة المتحدة");
        assert_eq!(get("معرّف IMDb"), "tt1375666");
        assert_eq!(format_money(1_500_000_000), "1.50 مليار دولار");

        // zero budget/revenue in TMDB means unknown: omitted, not faked
        let unknown = json!({"status": "Planned", "budget": 0, "revenue": 0});
        let facts = parse_facts(&unknown, "movie");
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].1, "مخطط له");

        let tv = json!({
            "original_name": "Breaking Bad", "status": "Ended",
            "first_air_date": "2008-01-20", "last_air_date": "2013-09-29",
            "number_of_seasons": 5, "number_of_episodes": 62,
            "episode_run_time": [47],
            "created_by": [{"id": 66633, "name": "Vince Gilligan"}],
            "networks": [{"id": 174, "name": "AMC"}],
            "origin_country": ["US"], "original_language": "en",
            "last_episode_to_air": {"air_date": "2013-09-29",
                "season_number": 5, "episode_number": 16, "name": "Felina"}
        });
        let facts = parse_facts(&tv, "series");
        let get = |label: &str| {
            facts
                .iter()
                .find(|(l, _)| l == label)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(get("الحالة"), "انتهى");
        assert_eq!(get("المواسم والحلقات"), "5 موسمًا · 62 حلقة");
        assert_eq!(get("شبكات العرض"), "AMC");
        assert!(get("آخر حلقة عُرضت").contains("Felina"));
        assert_eq!(get("بلد الإنتاج"), "الولايات المتحدة");
    }

    #[test]
    fn watch_providers_saudi_merged_and_sorted() {
        let v = json!({
            "watch/providers": {"results": {
                "US": {"flatrate": [{"provider_id": 8, "provider_name": "Netflix",
                                     "display_priority": 0}]},
                "SA": {
                    "link": "https://www.themoviedb.org/movie/27205/watch?locale=SA",
                    "flatrate": [
                        {"provider_id": 119, "provider_name": "Amazon Prime Video",
                         "logo_path": "/prime.jpg", "display_priority": 5},
                        {"provider_id": 8, "provider_name": "Netflix",
                         "logo_path": "/netflix.jpg", "display_priority": 1}
                    ],
                    "rent": [{"provider_id": 2, "provider_name": "Apple TV",
                              "display_priority": 3}],
                    "buy": [
                        {"provider_id": 2, "provider_name": "Apple TV",
                         "display_priority": 3},
                        {"provider_id": 8, "provider_name": "Netflix",
                         "display_priority": 1}
                    ]
                }
            }}
        });
        let providers = parse_watch_providers(&v);
        assert_eq!(providers.len(), 3);
        assert_eq!(providers[0].name, "Netflix");
        assert_eq!(providers[0].kinds, "اشتراك · شراء");
        assert!(providers[0].logo.contains("/netflix.jpg"));
        assert_eq!(providers[1].name, "Apple TV");
        assert_eq!(providers[1].kinds, "إيجار · شراء");
        // no Saudi region = honestly empty, never another region's data
        let no_sa = json!({"watch/providers": {"results": {
            "US": {"flatrate": [{"provider_id": 8, "provider_name": "Netflix"}]}
        }}});
        assert!(parse_watch_providers(&no_sa).is_empty());
        assert!(parse_watch_providers(&json!({})).is_empty());
    }
}
