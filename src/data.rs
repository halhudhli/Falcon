//! Plain data types shared by network, state and screens.

#[derive(Clone, Debug, Default)]
pub struct Title {
    pub id: String,
    pub typ: String, // movie | series | anime | channel
    pub name: String,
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
}

impl Title {
    pub fn meta_line(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.rating.is_empty() {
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
    pub score: i64,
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
