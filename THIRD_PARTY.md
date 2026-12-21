# Third-party attribution

Falcon is GPL-3.0. Source is available in this repository.

## Functional references (rebuilt in Rust, no code copied)

- **Mawj** (`halhudhli/mawj`, GPL-3.0) — the owner's app; the complete
  functional/visual reference for Falcon (divisions, living backgrounds,
  page depth, Nuvio integration). Its repository is never modified.
- **Tuvora** (`paradox-kush/TuvoraMobile`, GPL-3.0, https://tuvora.co) —
  IPTV (M3U/Xtream/Stalker), EPG, sports centre, Jellyfin/Emby/Plex.
  Tuvora is built on **Nuvio** by NuvioMedia (GPL-3.0).
- **Stream-Tube-Desktop** (MIT, Avaneesh Inamdar) — functional reference
  only, no code copied: the ad-free YouTube method (Innertube visionOS
  client returning HLS with no PO token, iOS fallback, libmpv playback,
  SponsorBlock auto-skip) rebuilt in Rust in `src/net/youtube.rs`.
- **SponsorBlock** (sponsor.ajay.app, CC BY-NC-SA 4.0 data) — segment
  lookup by hashed video-id prefix; segments skipped in the player.
- **NuvioMobile** (`NuvioMedia/NuvioMobile`, GPL-3.0) — the official
  Nuvio client; Falcon's account login/session/addons/progress/library
  flow is rebuilt in Rust following its AuthRepository,
  AddonRepository and sync adapters (Supabase Auth password grant,
  session validation, profile-scoped addon/progress/library pulls).
- **Stremio addon protocol** — manifest/catalog/meta/stream/subtitles
  shapes implemented from the public protocol documentation.

## Bundled components

- **libmpv / FFmpeg** via `mpv-android-lib` AAR (Maven Central, pinned
  version + SHA-256 in `scripts/build-apk.sh`). mpv and FFmpeg are
  GPL/LGPL; the AAR wrapper classes are a binary dependency only — no
  Kotlin is written in this project.
- **Slint** (GPL-3.0) — UI toolkit.
- Identity font pairs (SIL OFL 1.1), fetched in CI from google/fonts
  with pinned SHA-256 (`scripts/fetch-fonts.sh`): **Amiri** + **IBM
  Plex Sans Arabic**, **Reem Kufi** + **Tajawal**, **El Messiri** +
  **Almarai**, **Readex Pro** + **Rubik**, **Cairo** + **Almarai**.
- Rust crates: ureq (MIT/Apache-2.0), serde_json (MIT/Apache-2.0),
  flate2 (MIT/Apache-2.0), sha2 (MIT/Apache-2.0), image (MIT/Apache-2.0),
  jni (MIT/Apache-2.0).

## Data services (user-configured, keys entered in-app only)

- **Nuvio** account/addons; **TMDB** metadata (this product uses the
  TMDB API but is not endorsed or certified by TMDB; JustWatch
  attribution applies where watch providers are shown).
- **iptv-org** public channel lists.
- **YouTube** via Innertube with no key (search, trending order,
  playback); an optional user-entered YouTube Data API key only upgrades
  trending to the official most-popular chart. Not endorsed by YouTube.
- **ESPN** public scoreboard JSON (no key) for the sports centre inside
  the live page: fixtures, live scores and listed broadcasters.
- **AnimeThemes** (animethemes.moe, GraphQL endpoint, no key) — anime
  opening/ending themes matched by original name + year + format;
  video/audio files stream from their CDN in the player.
- **Tunefind** (tunefind.com public pages; paid API not used) and
  **iTunes Search** (Apple, free, no key) — movie/series soundtrack
  track lists matched by original name + year + type; playback via
  the ad-free YouTube path, iTunes 30s previews as labelled fallback.
  Not endorsed by Apple or Tunefind.
