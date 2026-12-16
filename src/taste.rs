//! Taste board («لوحة ذوق»): distributions computed only from the
//! user's real library / continue-watching / watched titles.
//! Sparse library copies are enriched from richer known copies of
//! the same title; a dimension with no data stays empty and the
//! note says how much of the sample actually carries it. No number
//! is invented and no catalogue title the user never picked counts.

use crate::data::{TasteBoard, Title};
use std::collections::HashMap;

/// Fill empty fields of `base` from a richer copy of the same title.
pub fn enrich(base: &mut Title, rich: &Title) {
    if base.name.is_empty() {
        base.name = rich.name.clone();
    }
    if base.poster.is_empty() {
        base.poster = rich.poster.clone();
    }
    if base.year.is_empty() {
        base.year = rich.year.clone();
    }
    if base.rating.is_empty() {
        base.rating = rich.rating.clone();
    }
    if base.genres.is_empty() {
        base.genres = rich.genres.clone();
    }
    if base.tmdb_id == 0 {
        base.tmdb_id = rich.tmdb_id;
    }
}

/// Dedupe by typ:id, merging richer copies into the first sighting.
pub fn dedupe(titles: Vec<Title>) -> Vec<Title> {
    let mut out: Vec<Title> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for t in titles {
        if t.id.is_empty() || t.name.is_empty() {
            continue;
        }
        let key = format!("{}:{}", t.typ, t.id);
        if let Some(&i) = index.get(&key) {
            enrich(&mut out[i], &t);
        } else {
            index.insert(key, out.len());
            out.push(t);
        }
    }
    out
}

/// Ratings arrive on two scales: TMDB/IMDb 0–10 and MDBList score
/// 0–100. Normalize to 0–10; anything else is unknown, not guessed.
pub fn rating10(raw: &str) -> Option<f64> {
    let r: f64 = raw.trim().parse().ok()?;
    if r > 0.0 && r <= 10.0 {
        Some(r)
    } else if r > 10.0 && r <= 100.0 {
        Some(r / 10.0)
    } else {
        None
    }
}

fn year_num(t: &Title) -> Option<i32> {
    let y: i32 = t.year.trim().get(..4)?.parse().ok()?;
    (1888..=2100).contains(&y).then_some(y)
}

fn bars(mut counts: Vec<(String, usize)>, take: usize) -> Vec<(String, f32, usize)> {
    counts.retain(|(_, c)| *c > 0);
    let top = counts.iter().map(|(_, c)| *c).max().unwrap_or(1) as f32;
    counts.truncate(take);
    counts
        .into_iter()
        .map(|(label, c)| (label, c as f32 / top, c))
        .collect()
}

/// Compute the board. `watched` is the real watched-set size, shown
/// in the summary only; distributions come from `titles` alone.
pub fn board(titles: &[Title], watched: usize) -> TasteBoard {
    let total = titles.len();
    if total == 0 {
        return TasteBoard {
            total: 0,
            summary: String::new(),
            note: "لا أعمال في المكتبة أو المتابعة بعد — تُبنى لوحة الذوق من الأعمال المضافة إلى «مكتبتي» والمتابَعة والمشاهَدة، وتظهر هنا عند توفرها".to_string(),
            ..Default::default()
        };
    }
    let movies = titles.iter().filter(|t| t.typ == "movie").count();
    let series = titles.iter().filter(|t| t.typ == "series").count();
    let anime = titles.iter().filter(|t| t.typ == "anime").count();

    // genres: each genre once per title
    let mut genre_counts: HashMap<String, usize> = HashMap::new();
    let mut with_genres = 0usize;
    for t in titles {
        let mut seen: Vec<String> = Vec::new();
        for g in &t.genres {
            let g = g.trim().to_string();
            if !g.is_empty() && !seen.contains(&g) {
                seen.push(g);
            }
        }
        if !seen.is_empty() {
            with_genres += 1;
        }
        for g in seen {
            *genre_counts.entry(g).or_default() += 1;
        }
    }
    let mut genre_vec: Vec<(String, usize)> = genre_counts.into_iter().collect();
    genre_vec.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let top_genre = genre_vec.first().map(|(g, _)| g.clone());
    let genres = bars(genre_vec, 6);

    // decades, newest first; pre-1970 grouped honestly
    let mut decade_counts: HashMap<i32, usize> = HashMap::new();
    let mut years: Vec<i32> = Vec::new();
    for t in titles {
        if let Some(y) = year_num(t) {
            years.push(y);
            let d = if y < 1970 { 0 } else { y / 10 * 10 };
            *decade_counts.entry(d).or_default() += 1;
        }
    }
    let mut decade_vec: Vec<(i32, usize)> = decade_counts.into_iter().collect();
    decade_vec.sort_by(|a, b| b.0.cmp(&a.0));
    let decades = bars(
        decade_vec
            .into_iter()
            .map(|(d, c)| {
                (
                    if d == 0 {
                        "قبل 1970".to_string()
                    } else {
                        format!("عقد {d}")
                    },
                    c,
                )
            })
            .collect(),
        6,
    );

    // rating bands, best first, nonzero only
    let bands: [(&str, f64, f64); 5] = [
        ("9 فأعلى", 9.0, 10.01),
        ("8 – 8.9", 8.0, 9.0),
        ("7 – 7.9", 7.0, 8.0),
        ("6 – 6.9", 6.0, 7.0),
        ("دون 6", 0.0, 6.0),
    ];
    let rated: Vec<f64> = titles.iter().filter_map(|t| rating10(&t.rating)).collect();
    let ratings = bars(
        bands
            .iter()
            .map(|(label, lo, hi)| {
                (
                    label.to_string(),
                    rated.iter().filter(|r| **r >= *lo && **r < *hi).count(),
                )
            })
            .collect(),
        5,
    );

    let mut parts = vec![format!("{total} عملًا في العيّنة")];
    let mut kinds: Vec<String> = Vec::new();
    if movies > 0 {
        kinds.push(format!("{movies} فيلمًا"));
    }
    if series > 0 {
        kinds.push(format!("{series} مسلسلًا"));
    }
    if anime > 0 {
        kinds.push(format!("{anime} أنمي"));
    }
    if !kinds.is_empty() {
        parts.push(kinds.join(" · "));
    }
    if watched > 0 {
        parts.push(format!("{watched} موسومًا مشاهَدًا"));
    }
    if let Some(g) = &top_genre {
        parts.push(format!("النوع الأبرز: {g}"));
    }
    if !rated.is_empty() {
        let avg = rated.iter().sum::<f64>() / rated.len() as f64;
        parts.push(format!(
            "متوسط تقييم الأعمال المقيّمة {avg:.1} ({} عملًا)",
            rated.len()
        ));
    }
    if let (Some(first), Some(last)) = (years.iter().min(), years.iter().max()) {
        parts.push(if first == last {
            format!("سنة الإصدار {first}")
        } else {
            format!("سنوات الإصدار {first} – {last}")
        });
    }

    let mut note = "تُحسب اللوحة من مكتبة المستخدم ومتابعته ومشاهَداته فقط، لا من الكتالوج العام".to_string();
    if total < 3 {
        note.push_str(" — العيّنة صغيرة بعد، فتُقرأ الأعداد كما هي دون استنتاج واسع");
    }
    if with_genres < total {
        note.push_str(&format!(
            " — الأنواع معروفة لـ{with_genres} من {total} عملًا، وتُستكمل من TMDB بمفتاح المالك إن وُجد"
        ));
    }
    if years.len() < total {
        note.push_str(&format!(
            " — سنوات الإصدار معروفة لـ{} من {total}",
            years.len()
        ));
    }
    if rated.len() < total {
        note.push_str(&format!(
            " — التقييمات معروفة لـ{} من {total}",
            rated.len()
        ));
    }

    TasteBoard {
        total,
        summary: parts.join("  ·  "),
        note,
        genres,
        decades,
        ratings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, typ: &str, year: &str, rating: &str, genres: &[&str]) -> Title {
        Title {
            id: id.to_string(),
            typ: typ.to_string(),
            name: format!("عمل {id}"),
            year: year.to_string(),
            rating: rating.to_string(),
            genres: genres.iter().map(|g| g.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn board_counts_genres_decades_ratings_and_normalizes_mdb_score() {
        let titles = vec![
            t("tt1", "movie", "2010", "8.8", &["حركة", "خيال علمي"]),
            t("tt2", "movie", "2014", "85", &["حركة", "دراما"]), // MDBList 0–100
            t("tt3", "series", "2021", "9.2", &["دراما"]),
            t("tt4", "anime", "1999", "5.5", &["رسوم متحركة", "حركة", "حركة"]),
            t("tt5", "movie", "", "", &[]),
        ];
        let b = board(&titles, 2);
        assert_eq!(b.total, 5);
        assert_eq!(b.genres[0], ("حركة".to_string(), 1.0, 3));
        assert!(b.summary.contains("النوع الأبرز: حركة"));
        assert!(b.summary.contains("2 موسومًا مشاهَدًا"));
        // decades newest first
        assert_eq!(b.decades[0].0, "عقد 2020");
        assert_eq!(b.decades[1].0, "عقد 2010");
        assert_eq!(b.decades[1].2, 2);
        // ratings: 9.2 top band, 8.8 + 8.5 next, 5.5 bottom; empty skipped
        assert_eq!(b.ratings.len(), 3);
        assert_eq!(b.ratings[0], ("9 فأعلى".to_string(), 0.5, 1));
        assert_eq!(b.ratings[1].2, 2);
        assert_eq!(b.ratings[2].0, "دون 6");
        // coverage is stated, not hidden
        assert!(b.note.contains("الأنواع معروفة لـ4 من 5"));
        assert_eq!(rating10("0"), None);
        assert_eq!(rating10("101"), None);
        assert_eq!(rating10(""), None);
    }

    #[test]
    fn board_empty_and_sparse_are_honest() {
        let b = board(&[], 0);
        assert_eq!(b.total, 0);
        assert!(b.genres.is_empty() && b.decades.is_empty() && b.ratings.is_empty());
        assert!(b.note.contains("لا أعمال"));
        let one = board(&[t("tt1", "movie", "", "", &[])], 0);
        assert_eq!(one.total, 1);
        assert!(one.genres.is_empty());
        assert!(one.note.contains("العيّنة صغيرة"));
    }

    #[test]
    fn dedupe_merges_richer_copy() {
        let sparse = t("tt1", "movie", "", "", &[]);
        let rich = t("tt1", "movie", "2010", "8.8", &["حركة"]);
        let other = t("tt1", "series", "2020", "7.0", &["دراما"]);
        let out = dedupe(vec![sparse, rich, other]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].year, "2010");
        assert_eq!(out[0].genres, vec!["حركة".to_string()]);
    }
}
