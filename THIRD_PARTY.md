# Third-party attribution

Falcon is GPL-3.0-only. Its feature set was designed by studying two
GPL-3.0 projects and reimplementing their behaviour in Rust (no code copied):

- **Mawj** — https://github.com/halhudhli/mawj (GPL-3.0): Nuvio account
  integration, catalogue, profiles, taste board, Falcon assistant, live TV.
- **Stream Goat** — https://github.com/sherazi5110/stream-goat (GPL-3.0):
  iptv-org live TV with health checks, sports scores, music, local files.
  Its CloudStream/Stremio addon systems are deliberately not used; sources
  come through the owner's Nuvio account only.

Runtime data/services (accessed live, not bundled):
iptv-org (channel lists), ESPN public scoreboard, Deezer (chart/search and
30s previews), Nuvio (owner account), TMDB / Gemini / Simkl / MDBList / YouTube Data
(owner-entered keys), XMLTV guide (owner-entered URL).

Bundled: Slint (GPL-3.0 / royalty-free / commercial tri-license), ureq,
serde_json, flate2, image, jni — see Cargo.lock. Fonts: Noto Kufi Arabic and
Noto Sans Arabic (SIL OFL 1.1).

Bundled player: libmpv + FFmpeg via mpv-android-lib 0.1.1
(io.github.aryan447:mpv-android-lib-android, Maven Central), GPL-3.0-or-later,
with cacert.pem and subfont.ttf assets. Kotlin stdlib / coroutines / atomicfu
(Apache-2.0) for its wrapper. The platform VideoView remains as fallback.

- **Stream-Tube-Desktop** — https://github.com/Avaneesh-Inamdar/Stream-Tube-Desktop
  (MIT, Copyright (c) 2026 Avaneesh Inamdar): full ad-free YouTube experience adapted
  functionally inside Falcon — keyless Innertube search and trending,
  visionOS/iOS Innertube HLS manifest played in libmpv, plus
  SponsorBlock skip segments (data: sponsor.ajay.app, CC BY-NC-SA 4.0).
