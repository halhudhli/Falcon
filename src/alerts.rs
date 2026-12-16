//! Episode alerts planning: real release dates only (addon meta
//! `videos[].released` for followed series, TMDB next/last episode
//! with the owner's in-app key). Rust decides *what* and *when*;
//! the thin Java layer (EpisodeAlerts) owns AlarmManager, the
//! notification channel, quiet hours and the daily cap at post
//! time, and a notified set that makes repeats impossible.
//!
//! Fire time is 09:00 Riyadh on release day. An episode discovered
//! within two days after release fires at the next allowed moment
//! (catch-up); older than that is stale news and is dropped. Quiet
//! hours 23:00-07:00 Riyadh defer to 07:00, and at most 5 alerts
//! are planned per Riyadh day, the rest deferring a day at a time.

use crate::data::{RawAlert, Title};
use crate::net::{sports, tmdb, upcoming};
use crate::sched::parallel_map;
use std::collections::{HashMap, HashSet};

pub const DAILY_CAP: usize = 5;
pub const MAX_ALERTS: usize = 80;
const CATCH_UP_DAYS: i64 = 2;

#[derive(Clone, Debug)]
pub struct Alert {
    pub key: String,
    pub typ: String,
    pub id: String,
    pub name: String,
    pub label: String,
    pub days: i64,
    pub fire_at: i64, // epoch seconds, UTC
}

pub fn alert_key(r: &RawAlert) -> String {
    if r.episode > 0 {
        format!("{}:{}:s{}e{}", r.typ, r.id, r.season, r.episode)
    } else {
        format!("{}:{}:{}:{}", r.typ, r.id, r.days, r.label)
    }
}

/// Riyadh civil day containing an epoch second (UTC+3, no DST).
pub fn riyadh_days(epoch: i64) -> i64 {
    (epoch + 3 * 3600).div_euclid(86400)
}

pub fn in_quiet_hours(epoch: i64) -> bool {
    let hour = (epoch + 3 * 3600).rem_euclid(86400) / 3600;
    hour >= 23 || hour < 7
}

/// Epoch second of a Riyadh civil day at a Riyadh hour.
pub fn riyadh_time(days: i64, hour: i64) -> i64 {
    days * 86400 - 3 * 3600 + hour * 3600
}

/// The moment itself when allowed, else the next 07:00 Riyadh.
pub fn next_allowed(epoch: i64) -> i64 {
    if !in_quiet_hours(epoch) {
        return epoch;
    }
    let today = riyadh_days(epoch);
    let end_today = riyadh_time(today, 7);
    if end_today > epoch {
        end_today
    } else {
        riyadh_time(today + 1, 7)
    }
}

/// Turn dated episodes into a schedule: muted series removed,
/// duplicates (same episode from an addon and TMDB) merged, stale
/// episodes dropped, quiet hours and the daily cap applied.
pub fn plan(raw: &[RawAlert], muted: &HashSet<String>, now: i64) -> Vec<Alert> {
    let today = upcoming::today_days_at(now);
    let mut seen = HashSet::new();
    let mut items: Vec<&RawAlert> = raw
        .iter()
        .filter(|r| !muted.contains(&format!("{}:{}", r.typ, r.id)))
        .filter(|r| r.days >= today - CATCH_UP_DAYS && r.days <= today + upcoming::HORIZON_DAYS)
        .filter(|r| seen.insert(alert_key(r)))
        .collect();
    items.sort_by(|a, b| a.days.cmp(&b.days).then_with(|| a.name.cmp(&b.name)));

    let mut per_day: HashMap<i64, usize> = HashMap::new();
    let mut out = Vec::new();
    for r in items {
        // 09:00 Riyadh on release day; catch-up fires soon after
        // discovery, never inside quiet hours.
        let mut fire_at = riyadh_time(r.days, 9);
        if fire_at <= now {
            fire_at = next_allowed(now + 60);
        }
        // Daily cap: defer whole days until a day has room.
        loop {
            let day = riyadh_days(fire_at);
            let count = per_day.entry(day).or_insert(0);
            if *count < DAILY_CAP {
                *count += 1;
                break;
            }
            fire_at = riyadh_time(day + 1, 9);
        }
        out.push(Alert {
            key: alert_key(r),
            typ: r.typ.clone(),
            id: r.id.clone(),
            name: r.name.clone(),
            label: r.label.clone(),
            days: r.days,
            fire_at,
        });
        if out.len() >= MAX_ALERTS {
            break;
        }
    }
    out
}

/// JSON plan for the Java layer. Titles/labels/ids only - no keys,
/// no addon URLs, nothing secret crosses into SharedPreferences.
pub fn plan_json(alerts: &[Alert]) -> String {
    serde_json::json!(alerts
        .iter()
        .map(|a| serde_json::json!({
            "key": a.key,
            "typ": a.typ,
            "id": a.id,
            "name": a.name,
            "label": a.label,
            "days": a.days,
            "fire_at_ms": a.fire_at * 1000,
        }))
        .collect::<Vec<_>>())
    .to_string()
}

/// TMDB supplement: next/last episode dates for followed series the
/// owner has a TMDB id for (addon meta `moviedb_id` or `tmdb:N`).
/// Empty without the in-app key; addon dates already cover the rest.
pub fn tmdb_raw(seeds: &[Title], tmdb_key: &str) -> Vec<RawAlert> {
    if tmdb_key.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let targets: Vec<(Title, i64)> = seeds
        .iter()
        .filter(|t| t.typ == "series" || t.typ == "anime")
        .filter(|t| seen.insert(format!("{}:{}", t.typ, t.id)))
        .filter_map(|t| {
            let id = if t.tmdb_id > 0 {
                t.tmdb_id
            } else {
                t.id.strip_prefix("tmdb:")?.parse().ok()?
            };
            Some((t.clone(), id))
        })
        .take(24)
        .collect();
    let key = tmdb_key.to_string();
    parallel_map(targets, 6, |(title, tmdb_id)| {
        tmdb::episode_air_dates(&key, tmdb_id)
            .into_iter()
            .map(|(label, days, season, episode)| RawAlert {
                typ: title.typ.clone(),
                id: title.id.clone(),
                name: title.name.clone(),
                label,
                days,
                season,
                episode,
                source: "TMDB".to_string(),
            })
            .collect::<Vec<_>>()
    })
    .into_iter()
    .flatten()
    .collect()
}

pub fn now_epoch() -> i64 {
    sports::now_epoch()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(id: &str, season: i64, episode: i64, days: i64) -> RawAlert {
        RawAlert {
            typ: "series".to_string(),
            id: id.to_string(),
            name: format!("عمل {id}"),
            label: format!("الموسم {season} · الحلقة {episode}"),
            days,
            season,
            episode,
            source: "إضافة".to_string(),
        }
    }

    // 2026-12-16 12:00 Riyadh = 09:00 UTC.
    fn noon() -> i64 {
        let days = upcoming::parse_date_days("2026-12-16").unwrap();
        riyadh_time(days, 12)
    }

    #[test]
    fn quiet_hours_and_next_allowed() {
        let days = upcoming::parse_date_days("2026-12-16").unwrap();
        assert!(!in_quiet_hours(riyadh_time(days, 12)));
        assert!(!in_quiet_hours(riyadh_time(days, 22)));
        assert!(in_quiet_hours(riyadh_time(days, 23)));
        assert!(in_quiet_hours(riyadh_time(days, 3)));
        assert!(!in_quiet_hours(riyadh_time(days, 7)));
        // 23:30 defers to 07:00 next day; 03:00 to 07:00 same day.
        assert_eq!(
            next_allowed(riyadh_time(days, 23) + 1800),
            riyadh_time(days + 1, 7)
        );
        assert_eq!(next_allowed(riyadh_time(days, 3)), riyadh_time(days, 7));
        assert_eq!(next_allowed(noon()), noon());
    }

    #[test]
    fn plan_dedups_mutes_and_drops_stale() {
        let today = upcoming::parse_date_days("2026-12-16").unwrap();
        let mut dup = raw("tt1", 2, 5, today + 3);
        dup.source = "TMDB".to_string();
        let items = vec![
            raw("tt1", 2, 5, today + 3),
            dup,                              // same episode, other source
            raw("tt2", 1, 1, today + 1),      // muted below
            raw("tt3", 1, 9, today - 5),      // stale, dropped
            raw("tt4", 1, 2, today - 1),      // catch-up, kept
            raw("tt5", 1, 3, today + 400),    // beyond horizon, dropped
        ];
        let muted: HashSet<String> = ["series:tt2".to_string()].into_iter().collect();
        let planned = plan(&items, &muted, noon());
        let keys: Vec<&str> = planned.iter().map(|a| a.key.as_str()).collect();
        assert_eq!(keys, ["series:tt4:s1e2", "series:tt1:s2e5"]);
        // Future episode fires 09:00 Riyadh on release day.
        assert_eq!(planned[1].fire_at, riyadh_time(today + 3, 9));
        // Catch-up fires a minute after discovery (outside quiet).
        assert_eq!(planned[0].fire_at, noon() + 60);
    }

    #[test]
    fn plan_daily_cap_defers() {
        let today = upcoming::parse_date_days("2026-12-16").unwrap();
        let items: Vec<RawAlert> = (0..7)
            .map(|i| raw(&format!("tt{i}"), 1, 1, today + 2))
            .collect();
        let planned = plan(&items, &HashSet::new(), noon());
        assert_eq!(planned.len(), 7);
        let day0 = planned.iter().filter(|a| a.fire_at == riyadh_time(today + 2, 9)).count();
        let day1 = planned.iter().filter(|a| a.fire_at == riyadh_time(today + 3, 9)).count();
        assert_eq!((day0, day1), (DAILY_CAP, 2));
    }

    #[test]
    fn plan_catch_up_inside_quiet_hours_defers_to_morning() {
        let today = upcoming::parse_date_days("2026-12-16").unwrap();
        let late = riyadh_time(today, 23) + 1800; // 23:30 Riyadh
        let planned = plan(&[raw("tt1", 1, 4, today)], &HashSet::new(), late);
        assert_eq!(planned[0].fire_at, riyadh_time(today + 1, 7));
    }
}
