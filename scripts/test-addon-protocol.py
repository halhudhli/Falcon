#!/usr/bin/env python3
"""Live Stremio/Nuvio addon protocol gate against public addons.

Proves the exact model Falcon implements: manifest declares resources,
catalog rows carry posters, meta fills the work page, subtitles return
Arabic tracks. Streams need the owner's configured addons, so stream
parsing is covered by the emulator player gate instead.
"""
import json, sys, urllib.request

UA = {"User-Agent": "Falcon/1.0 (Android tablet; Rust)"}

def get(url):
    req = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.load(r)

def main():
    manifest = get("https://v3-cinemeta.strem.io/manifest.json")
    resources = manifest.get("resources", [])
    assert "catalog" in resources and "meta" in resources, resources
    catalogs = manifest.get("catalogs", [])
    assert catalogs, "no catalogs declared"
    print("manifest OK:", manifest["name"], "catalogs:", len(catalogs))

    cat = get("https://v3-cinemeta.strem.io/catalog/movie/top.json")
    metas = cat.get("metas", [])
    assert len(metas) >= 10, len(metas)
    assert all(m.get("poster") for m in metas[:10]), "posters missing"
    print("catalog OK:", len(metas), "metas with posters, first:", metas[0]["name"])

    first = metas[0]
    meta = get(f"https://v3-cinemeta.strem.io/meta/movie/{first['id']}.json")["meta"]
    assert meta.get("name") and meta.get("background"), meta.keys()
    print("meta OK:", meta["name"], "cast:", len(meta.get("cast", [])))

    sub_manifest = get("https://opensubtitles-v3.strem.io/manifest.json")
    assert "subtitles" in sub_manifest.get("resources", [])
    arabic = 0
    for m in metas[:5]:
        subs = get(f"https://opensubtitles-v3.strem.io/subtitles/movie/{m['id']}.json").get("subtitles", [])
        arabic += sum(1 for s in subs if (s.get("lang") or "").startswith("ar"))
    assert arabic > 0, "no Arabic subtitles returned"
    print("subtitles OK: Arabic tracks:", arabic)
    print("ADDON_PROTOCOL_OK")

if __name__ == "__main__":
    sys.exit(main())
