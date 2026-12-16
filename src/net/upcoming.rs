//! «القادم»: real upcoming episodes/releases only, from sources the
//! user already has — addon meta `released` dates for followed series
//! (continue-watching + library from the Nuvio account) and TMDB
//! upcoming/premieres with the owner's in-app key. No baked key, no
//! invented dates: an item exists only with a source date >= today
//! (Riyadh) and within the horizon.

use super::{addons, sports, tmdb};
use crate::data::{RawAlert, Title, Upcoming};
use crate::sched::parallel_map;
use std::collections::HashSet;

pub const HORIZON_DAYS: i64 = 180;
const MAX_SEEDS: usize = 24;
const MAX_ITEMS: usize = 60;

/// Today in Riyadh (UTC+3, no DST) as civil days since epoch.
pub fn today_days() -> i64 {
    today_days_at(sports::now_epoch())
}

/// Riyadh civil day containing an epoch second (UTC+3, no DST).
pub fn today_days_at(epoch: i64) -> i64 {
    (epoch + 3 * 3600).div_euclid(86400)
}

/// "2026-12-20" or "2026-12-20T11:00:00.000Z" -> civil days.
pub fn parse_date_days(s: &str) -> Option<i64> {
    let p: Vec<i64> = s
        .get(..10)?
        .split('-')
        .filter_map(|x| x.parse().ok())
        .collect();
    if p.len() != 3 || !(1..=12).contains(&p[1]) || !(1..=31).contains(&p[2]) || p[0] < 1900 {
        return None;
    }
    let days = sports::days_from_civil(p[0], p[1], p[2]);
    // round-trip rejects impossible dates like 2026-02-31
    (sports::civil_from_days(days) == (p[0], p[1], p[2])).then_some(days)
}

pub fn format_date(days: i64) -> String {
    let (y, m, d) = sports::civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Arabic countdown from a day difference (0 = today).
pub fn countdown(diff: i64) -> String {
    match diff {
        i64::MIN..=-1 => "صدر".to_string(),
        0 => "اليوم".to_string(),
        1 => "غدًا".to_string(),
        2 => "بعد غد".to_string(),
        3..=10 => format!("بعد {diff} أيام"),
        _ => format!("بعد {diff} يومًا"),
    }
}

/// "السبت 20 ديسمبر 2026"
pub fn date_label(days: i64) -> String {
    let (y, m, d) = sports::civil_from_days(days);
    // 1970-01-01 was a Thursday.
    let wd = ["الخميس", "الجمعة", "السبت", "الأحد", "الاثنين", "الثلاثاء", "الأربعاء"]
        [days.rem_euclid(7) as usize];
    let month = [
        "يناير", "فبراير", "مارس", "أبريل", "مايو", "يونيو", "يوليو", "أغسطس", "سبتمبر",
        "أكتوبر", "نوفمبر", "ديسمبر",
    ][(m - 1) as usize];
    format!("{wd} {d} {month} {y}")
}

pub struct Outcome {
    pub items: Vec<Upcoming>,
    /// Honest empty-state / source line, passive Arabic.
    pub note: String,
    /// Every dated episode of the followed seeds from the same meta
    /// fetch (episode alerts plan from these, no second fetch).
    pub episodes: Vec<RawAlert>,
}

/// Collect upcoming from followed series (addon meta) + TMDB.
/// `seeds` = continue-watching then library titles (series/anime).
pub fn collect(addons_list: &[addons::Addon], seeds: Vec<Title>, tmdb_key: &str) -> Outcome {
    let today = today_days();
    let mut seen = HashSet::new();
    let seeds: Vec<Title> = seeds
        .into_iter()
        .filter(|t| t.typ == "series" || t.typ == "anime")
        .filter(|t| seen.insert(format!("{}:{}", t.typ, t.id)))
        .take(MAX_SEEDS)
        .collect();
    let has_seed_source = !seeds.is_empty() && !addons_list.is_empty();
    let has_tmdb = !tmdb_key.is_empty();

    let mut items: Vec<Upcoming> = Vec::new();
    let mut episodes: Vec<RawAlert> = Vec::new();
    let mut meta_ok = 0usize;
    if has_seed_source {
        let results = parallel_map(seeds, 6, |seed| {
            let (dates, source) = addons::episode_dates(addons_list, &seed, today);
            (seed, dates, source)
        });
        for (seed, dates, source) in results {
            let Some(source) = source else { continue };
            meta_ok += 1;
            for (label, days, season, episode) in &dates {
                episodes.push(RawAlert {
                    typ: seed.typ.clone(),
                    id: seed.id.clone(),
                    name: seed.name.clone(),
                    label: label.clone(),
                    days: *days,
                    season: *season,
                    episode: *episode,
                    source: source.clone(),
                });
            }
            if let Some((label, days, _, _)) =
                dates.iter().find(|(_, days, _, _)| *days >= today)
            {
                items.push(Upcoming {
                    title: seed,
                    label: label.clone(),
                    days: *days,
                    source,
                });
            }
        }
    }

    let mut tmdb_ok = false;
    if has_tmdb {
        match tmdb::upcoming(tmdb_key, today) {
            Ok(list) => {
                tmdb_ok = true;
                items.extend(list);
            }
            Err(_) => {}
        }
    }

    items.retain(|u| u.days >= today && u.days <= today + HORIZON_DAYS);
    items.sort_by(|a, b| a.days.cmp(&b.days).then_with(|| a.title.name.cmp(&b.title.name)));
    let mut seen = HashSet::new();
    items.retain(|u| seen.insert(format!("{}:{}:{}", u.title.typ, u.title.id, u.days)));
    items.truncate(MAX_ITEMS);

    let note = if !items.is_empty() {
        let mut sources = Vec::new();
        if meta_ok > 0 {
            sources.push("حلقات الأعمال المتابَعة من إضافات الحساب");
        }
        if tmdb_ok {
            sources.push("إصدارات TMDB القادمة");
        }
        format!("{} عنصرًا قادمًا — المصدر: {}", items.len(), sources.join(" و"))
    } else if !has_seed_source && !has_tmdb {
        "لا مصدر للقادم بعد — يُسجَّل الدخول إلى Nuvio لتُتابَع الأعمال من الحساب، أو يُدخل مفتاح TMDB من الإعدادات".to_string()
    } else if meta_ok == 0 && !tmdb_ok {
        "تعذّر جلب القادم من المصادر حاليًا — تُعاد المحاولة بالتحديث".to_string()
    } else {
        "لا حلقات أو أعمال قادمة معلَنة في الأعمال المتابَعة خلال الأشهر الستة القادمة".to_string()
    };
    Outcome { items, note, episodes }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_countdown() {
        let today = parse_date_days("2026-12-16").unwrap();
        assert_eq!(parse_date_days("2026-12-20T11:00:00.000Z"), Some(today + 4));
        assert_eq!(parse_date_days("2026-02-31"), None);
        assert_eq!(parse_date_days(""), None);
        assert_eq!(format_date(today), "2026-12-16");
        assert_eq!(countdown(0), "اليوم");
        assert_eq!(countdown(1), "غدًا");
        assert_eq!(countdown(2), "بعد غد");
        assert_eq!(countdown(5), "بعد 5 أيام");
        assert_eq!(countdown(45), "بعد 45 يومًا");
        // 2026-12-16 is a Wednesday.
        assert_eq!(date_label(today), "الأربعاء 16 ديسمبر 2026");
    }

    #[test]
    fn no_source_is_honest_empty() {
        let out = collect(&[], Vec::new(), "");
        assert!(out.items.is_empty());
        assert!(out.note.contains("لا مصدر للقادم بعد"));
    }
}
