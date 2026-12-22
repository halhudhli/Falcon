//! Plain data types shared by network, state and screens.

#[derive(Clone, Debug, Default)]
pub struct Title {
    pub id: String,
    pub typ: String, // movie | series | anime | channel
    pub name: String,
    /// Original-language title when a source carries it (TMDB
    /// original_title/original_name, addon meta); used for precise
    /// music matching. Empty = unknown.
    pub original: String,
    pub poster: String,
    pub background: String,
    pub year: String,
    pub rating: String,
    pub overview: String,
    pub genres: Vec<String>,
    pub addon: String,
    pub progress: f32,
    pub direct_url: String,
    pub cast: Vec<String>,
    pub director: Vec<String>,
    pub writer: Vec<String>,
    /// TMDB numeric id when a source carries it (addon meta
    /// `moviedb_id`, TMDB rows, Simkl/MDBList ids); 0 = unknown.
    pub tmdb_id: i64,
    /// IMDb id (tt…) when a source carries it; stream addons key
    /// on it even when the catalog id is tmdb:/kitsu:/other.
    pub imdb_id: String,
    /// Production companies named by addon meta, when present.
    pub companies: Vec<CompanyRef>,
}

/// A person named on a title page or a collaborator list. `id` is the
/// TMDB person id; 0 means only the name is known (addon meta), and
/// the page resolves it by search once a TMDB key exists.
#[derive(Clone, Debug, Default)]
pub struct PersonRef {
    pub id: i64,
    pub name: String,
    pub role: String,
    pub photo: String,
}

/// A production company or TV network. `kind`: company | network.
#[derive(Clone, Debug, Default)]
pub struct CompanyRef {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub logo: String,
}

/// One work on a person/company page, with the numbers the depth
/// sections (gems, genres, timeline) are computed from — all real
/// TMDB fields, never invented.
#[derive(Clone, Debug, Default)]
pub struct EntityWork {
    pub title: Title,
    pub role: String,
    pub year_num: i32,
    pub rating_f: f64,
    pub votes: i64,
    pub popularity: f64,
    pub genre_ids: Vec<i64>,
}

/// A full person/company page (phase D, Mawj depth).
#[derive(Clone, Debug, Default)]
pub struct EntityPage {
    pub kind: String, // person | company | network
    pub id: i64,
    pub name: String,
    pub image: String,
    pub meta_line: String,
    pub stats_line: String,
    pub bio: String,
    pub note: String,
    pub works: Vec<EntityWork>,
    pub collaborators: Vec<(PersonRef, usize)>,
    /// (genre label, fraction of the top genre, work count)
    pub genre_bars: Vec<(String, f32, usize)>,
}

impl Title {
    pub fn meta_line(&self) -> String {
        self.meta(true)
    }

    /// Card meta without the rating: the poster card shows the
    /// rating in its falcon-eye badge instead of repeating it.
    pub fn card_meta(&self) -> String {
        self.meta(false)
    }

    fn meta(&self, with_rating: bool) -> String {
        let mut parts: Vec<String> = Vec::new();
        if with_rating && !self.rating.is_empty() {
            parts.push(format!("◉ {}", self.rating));
        }
        if !self.year.is_empty() {
            parts.push(self.year.clone());
        }
        let kind = match self.typ.as_str() {
            "movie" => "فيلم",
            "series" => "مسلسل",
            "anime" => "أنمي",
            _ => "",
        };
        if !kind.is_empty() {
            parts.push(kind.to_string());
        }
        if !self.genres.is_empty() {
            parts.push(self.genres.iter().take(3).cloned().collect::<Vec<_>>().join(" · "));
        }
        parts.join("  ·  ")
    }
}

#[derive(Clone, Debug, Default)]
pub struct RowData {
    pub title: String,
    pub titles: Vec<Title>,
}

#[derive(Clone, Debug, Default)]
pub struct Episode {
    pub id: String, // video id, e.g. tt123:1:2
    pub label: String,
    pub meta: String,
}

#[derive(Clone, Debug, Default)]
pub struct Source {
    pub url: String,
    pub label: String,
    pub detail: String,
    pub addon: String,
    pub headers: Vec<(String, String)>,
    /// behaviorHints.proxyHeaders.response (Mawj PlayerLaunch
    /// responseHeaders); carried and logged, mpv needs request only.
    pub response_headers: Vec<(String, String)>,
    pub score: i64,
    pub quality: String, // 4K | 1080p | 720p | …
    pub arabic: bool,
    pub instant: bool,
    /// behaviorHints.bingeGroup, passed to the player meta.
    pub binge_group: String,
    /// Non-empty = shown greyed with this reason, never played
    /// (infoHash without debrid, externalUrl, notWebReady).
    pub unplayable_reason: String,
}

/// One upcoming episode/release with a real source date (civil days).
#[derive(Clone, Debug, Default)]
pub struct Upcoming {
    pub title: Title,
    pub label: String,  // e.g. الموسم 2 · الحلقة 5 / فيلم قادم
    pub days: i64,      // release day, civil days since epoch
    pub source: String, // addon name or TMDB
}

#[derive(Clone, Debug, Default)]
pub struct Channel {
    pub name: String,
    pub epg_id: String,
    pub now: String,
    pub logo: String,
    pub url: String,
    pub group: String,
    pub headers: Vec<(String, String)>,
}

/// One dated episode of a followed series, before alert planning.
/// `season`/`episode` are 0 when a source dates an episode without
/// numbering it; dedup then falls back to day + label.
#[derive(Clone, Debug, Default)]
pub struct RawAlert {
    pub typ: String,
    pub id: String,
    pub name: String,
    pub label: String, // الموسم 2 · الحلقة 5 — اسم الحلقة
    pub days: i64,     // release day, civil days since epoch
    pub season: i64,
    pub episode: i64,
    pub source: String, // addon name or TMDB
}

/// One watch provider for the Saudi region («أين يُعرض»), from TMDB
/// watch/providers (JustWatch data). `kinds` merges every way the
/// provider offers the title, e.g. «اشتراك · شراء».
#[derive(Clone, Debug, Default)]
pub struct WatchProvider {
    pub id: i64,
    pub name: String,
    pub logo: String,
    pub kinds: String,
    pub priority: i64,
}

/// Phase D title-page extras from real TMDB data only: the work's
/// collection (ordered parts), verified facts («عن العمل») and
/// Saudi watch providers («أين يُعرض»). Empty parts stay empty and
/// the UI hides or honestly notes them; nothing is invented.
#[derive(Clone, Debug, Default)]
pub struct TitleExtras {
    pub collection_name: String,
    pub collection: Vec<Title>,
    /// (fact label, value) rows, already in Arabic.
    pub facts: Vec<(String, String)>,
    pub providers: Vec<WatchProvider>,
    /// Honest note for the providers section (attribution, region,
    /// or why no data is shown).
    pub providers_note: String,
    /// Partial-failure note (e.g. collection fetch failed), if any.
    pub note: String,
}

/// Taste board («لوحة ذوق») computed from the user's real library,
/// continue-watching and watched titles. Bars are
/// (label, fraction of the top bar, title count).
#[derive(Clone, Debug, Default)]
pub struct TasteBoard {
    pub total: usize,
    pub summary: String,
    pub note: String,
    pub genres: Vec<(String, f32, usize)>,
    pub decades: Vec<(String, f32, usize)>,
    pub ratings: Vec<(String, f32, usize)>,
}
