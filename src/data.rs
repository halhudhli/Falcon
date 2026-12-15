//! Catalogue model + labelled sample data used until a TMDB key / Nuvio
//! account supplies the real catalogue.

#[derive(Clone, Debug)]
pub struct Episode {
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
    pub poster: String, // TMDB poster path or empty
    pub cast: Vec<(String, String)>,
    pub studio: String,
    pub episodes: Vec<Episode>,
    pub progress: f32,
    pub upcoming: String,
}

fn eps(count: u32, base: f32) -> Vec<Episode> {
    (1..=count)
        .map(|n| Episode {
            n,
            name: format!("الحلقة {n}"),
            rating: (base + ((n * 37 % 10) as f32) * 0.07).min(9.8),
            filler: n % 7 == 0,
            aired: format!("2026-{:02}-{:02}", 1 + n % 12, 1 + n % 27),
        })
        .collect()
}

fn t(
    id: i32, name: &str, kind: &'static str, year: u32, rating: f32, genres: &str,
    story: &str, hue: u32, imdb: &str, studio: &str, cast: &[(&str, &str)],
    ep_count: u32, progress: f32, upcoming: &str,
) -> Title {
    Title {
        id, name: name.into(), original: name.into(), kind, year, rating, genres: genres.into(),
        story: story.into(), hue, imdb: imdb.into(), tmdb_id: 0, poster: String::new(),
        cast: cast.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        studio: studio.into(),
        episodes: if ep_count > 0 { eps(ep_count, rating - 0.4) } else { Vec::new() },
        progress, upcoming: upcoming.into(),
    }
}

/// Sample catalogue, labelled as sample in-app. IMDb ids are real so that
/// Nuvio addon stream lookup works against them once logged in.
pub fn sample_catalogue() -> Vec<Title> {
    vec![
        t(1, "كثبان الرمال", "movie", 2024, 8.6, "خيال علمي · مغامرة", "رحلة عبر صحراء لا ترحم نحو مصدر القوة الأخير، حيث تُختبر الولاءات وتُولد الأساطير.", 0x8a5a1e, "tt15239678", "استوديو الرمال", &[("ليث الحربي", "البطل"), ("نورة القحطاني", "المرشدة")], 0, 0.62, ""),
        t(2, "الصقر الأخير", "movie", 2025, 8.9, "حركة · دراما", "صقّار عجوز وصقر لا يُروَّض، ومطاردة أخيرة فوق جبال السروات.", 0x6b4e12, "tt0111161", "Falcon Films", &[("فهد العتيبي", "الصقّار"), ("ريم الشمري", "الابنة")], 0, 0.0, "2027-01-15"),
        t(3, "ليالي الرياض", "series", 2025, 8.4, "دراما", "حيّ قديم تتقاطع فيه حكايات الجيران بين الطموح والحنين.", 0x24304d, "tt0903747", "استوديو العاصمة", &[("سارة الدوسري", "هند"), ("خالد المطيري", "أبو فهد")], 24, 0.35, "2026-12-20"),
        t(4, "موج البحر", "movie", 2023, 7.9, "دراما · رومانسي", "غوّاص لؤلؤ يعود إلى مدينته الساحلية بعد عشرين عامًا.", 0x14505c, "tt0068646", "استوديو الخليج", &[("عمر باجابر", "الغوّاص")], 0, 0.0, ""),
        t(5, "حرّاس النجوم", "series", 2026, 9.1, "خيال علمي", "طاقم محطة مدارية يكتشف إشارة لا ينبغي الرد عليها.", 0x2c2350, "tt4574334", "مدار للإنتاج", &[("دانة السبيعي", "القائدة")], 16, 0.8, "2026-12-18"),
        t(6, "سيف الصحراء", "anime", 2024, 8.8, "أنمي · حركة", "سيّاف شاب يحمل سيفًا يهمس بأسماء من سقطوا به.", 0x5c1a1a, "tt0409591", "استوديو كيوتو", &[("يوسف ناكامورا", "السيّاف")], 26, 0.5, ""),
        t(7, "مدينة الزجاج", "movie", 2025, 8.2, "جريمة · إثارة", "محققة تتبع جريمة في مدينة لا تخفي شيئًا، إلا الحقيقة.", 0x1e3a3a, "tt0468569", "استوديو الزجاج", &[("هيا الرشيدي", "المحققة")], 0, 0.0, ""),
        t(8, "قهوة الصباح", "series", 2024, 7.6, "كوميديا", "مقهى حيّ صغير، وروّاد لا يتغيرون، وحكايات تتغير كل يوم.", 0x6e4520, "tt0108778", "استوديو الحي", &[("ماجد العنزي", "صاحب المقهى")], 30, 0.0, ""),
        t(9, "أجنحة الليل", "anime", 2025, 9.0, "أنمي · دراما", "طيّارة ليلية تنقل رسائل بين مدن لا تنام.", 0x1d2b4f, "tt2560140", "استوديو الليل", &[("آية كوباياشي", "الطيّارة")], 13, 0.22, "2026-12-25"),
        t(10, "الكنز المفقود", "movie", 2022, 7.8, "مغامرة · عائلي", "خريطة قديمة وثلاثة أصدقاء وجزيرة لا تظهر على الخرائط.", 0x7a5c14, "tt0120737", "استوديو المغامرة", &[("زياد الحربي", "القبطان")], 0, 0.0, ""),
        t(11, "ظلال القصر", "series", 2023, 8.7, "جريمة · غموض", "قصر عائلي، ووصية مفقودة، وكل فرد مشتبه به.", 0x33241d, "tt1475582", "استوديو القصر", &[("لولوة السديري", "الوريثة")], 20, 0.0, ""),
        t(12, "روبوت الحديقة", "anime", 2023, 8.1, "أنمي · عائلي", "روبوت صغير يتعلم العناية بحديقة مهجورة وبأهل الحي.", 0x2e5c33, "tt0245429", "استوديو الحديقة", &[("تومو هانادا", "الروبوت")], 12, 0.0, ""),
        t(13, "طريق الحرير", "movie", 2026, 8.5, "تاريخي · مغامرة", "قافلة تعبر القارة تحمل حريرًا وسرًّا أثقل منه.", 0x71551f, "tt0167260", "استوديو الحرير", &[("طارق الشريف", "قائد القافلة")], 0, 0.0, "2027-02-01"),
        t(14, "نبض المدينة", "series", 2025, 8.0, "دراما · طبي", "مستشفى لا ينام، وأطباء يتعلمون أن الشفاء ليس دواءً فقط.", 0x274b5c, "tt0412142", "استوديو النبض", &[("جواهر القاضي", "الطبيبة")], 18, 0.44, ""),
        t(15, "فارس الرمال", "anime", 2026, 8.6, "أنمي · حركة", "فارس بلا راية يدافع عن واحات على حافة النسيان.", 0x8a6a1e, "tt0877056", "استوديو الواحة", &[("رين تاكاهاشي", "الفارس")], 24, 0.0, "2026-12-22"),
        t(16, "بيت العائلة", "movie", 2024, 7.7, "كوميديا · عائلي", "ثلاثة أجيال تحت سقف واحد وعشاء جمعة لا يمر بهدوء.", 0x5c4020, "tt0110912", "استوديو العائلة", &[("أم سعد", "الجدة")], 0, 0.0, ""),
        t(17, "إشارة مفقودة", "series", 2026, 8.3, "إثارة · خيال علمي", "مهندسة اتصالات تلتقط بثًّا من المستقبل القريب.", 0x20304a, "tt0816692", "استوديو الإشارة", &[("نايف الحربي", "المهندس")], 10, 0.0, ""),
        t(18, "حديقة الأسرار", "movie", 2023, 7.5, "غموض", "بستاني يعرف أسرار الحي كله، ويحتفظ بها في أحواض الورد.", 0x33512e, "tt0137523", "استوديو الورد", &[("سالم الغامدي", "البستاني")], 0, 0.0, ""),
        t(19, "مدرسة الأبطال", "anime", 2024, 8.4, "أنمي · حركة", "طلاب بقدرات غريبة يتعلمون أن البطولة مسؤولية.", 0x4a2a5c, "tt5626028", "استوديو الأبطال", &[("كايتو مورا", "الطالب")], 38, 0.67, ""),
        t(20, "ساعة الرمل", "movie", 2025, 8.8, "دراما · خيال", "ساعة رملية تعيد يومًا واحدًا، بثمن لا يُسترد.", 0x77622a, "tt1375666", "استوديو الرمل", &[("ريم الحربي", "صانعة الساعات")], 0, 0.0, ""),
        t(21, "أرض الثلج", "series", 2024, 8.9, "جريمة · دراما", "بلدة شمالية معزولة وجريمة تذيب صمت سنوات.", 0x39505e, "tt2802850", "استوديو الشمال", &[("إيفا لارسن", "المحققة")], 12, 0.0, ""),
        t(22, "نجوم المطبخ", "series", 2025, 7.4, "واقعي · طبخ", "طهاة هواة يتنافسون على لقب نجم المطبخ العربي.", 0x6e3a1a, "tt0903747", "استوديو النكهة", &[("الشيف عمر", "الحكم")], 14, 0.0, ""),
        t(23, "رحلة القمر", "anime", 2025, 8.7, "أنمي · خيال علمي", "أخوان يبنيان صاروخًا في فناء البيت، ويصلان أبعد مما توقعا.", 0x2a3560, "tt5311514", "استوديو القمر", &[("سورا يامادا", "الأخ الأكبر")], 12, 0.0, ""),
        t(24, "وادي الذهب", "movie", 2026, 8.1, "غربي · مغامرة", "منقّبون عن الذهب ووادٍ لا يرحم الطامعين.", 0x7d5a18, "tt0060196", "استوديو الوادي", &[("جاك هاريس", "المنقّب")], 0, 0.0, "2027-03-10"),
    ]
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
}

#[derive(Clone, Debug, Default)]
pub struct Source {
    pub name: String,
    pub title: String,
    pub url: String,
    pub quality: String,
    pub size: String,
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
}
