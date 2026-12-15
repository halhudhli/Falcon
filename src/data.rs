//! Catalogue model. Every title shown comes from a live source: the
//! owner's Nuvio addons, or TMDB with the owner's in-app key. There is
//! no sample catalogue; empty means an honest empty state.

#[derive(Clone, Debug)]
pub struct Episode {
    pub video_id: String,
    pub season: u32,
    pub n: u32,
    pub name: String,
    pub rating: f32,
    pub filler: bool,
    pub aired: String,
}

#[derive(Clone, Debug)]
pub struct Title {
    pub id: i32,
    pub name: String,
    pub original: String,
    pub kind: &'static str, // movie | series | anime
    pub year: u32,
    pub rating: f32,
    pub genres: String,
    pub story: String,
    pub hue: u32,
    pub imdb: String,
    pub tmdb_id: i64,
    pub poster: String, // TMDB poster path, or a full addon poster URL
    pub background: String, // full backdrop URL from an addon, or empty
    pub logo: String,
    pub content_id: String, // addon/meta id (usually IMDb id), or empty
    pub source: String, // which live source supplied this title
    pub cast: Vec<(String, String)>,
    pub studio: String,
    pub episodes: Vec<Episode>,
    pub progress: f32,
    pub upcoming: String,
    pub last_watched: i64,
    pub resume_secs: f64,
    pub resume_video_id: String,
}

#[derive(Clone, Debug, Default)]
pub struct Channel {
    pub name: String,
    pub url: String,
    pub group: String,
    pub logo: String,
    pub tvg_id: String,
    pub health: Option<bool>, // None = unchecked
    pub region_locked: bool,
    pub now: String,
    pub next: String,
    pub headers: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default)]
pub struct Source {
    pub name: String,
    pub title: String,
    pub url: String,
    pub quality: String,
    pub size: String,
    pub addon: String,
    pub headers: Vec<(String, String)>,
    pub cached: bool,
    pub arabic: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub preview: String,
    pub album: String,
}

#[derive(Clone, Debug, Default)]
pub struct Match {
    pub title: String,
    pub sub: String,
    pub meta: String,
    pub live: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Download {
    pub name: String,
    pub url: String,
    pub path: String,
    pub done: u64,
    pub total: u64,
    pub running: bool,
    pub finished: bool,
    pub headers: Vec<(String, String)>,
}
