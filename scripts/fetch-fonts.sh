#!/usr/bin/env bash
# Stage-A font pair (OFL): Amiri display + IBM Plex Sans Arabic body,
# pinned by SHA-256 from google/fonts. Other identity pairs return in
# phase H, one at a time, measured.
set -euo pipefail
mkdir -p assets/fonts android/res/mipmap-xxxhdpi
for f in ofl/amiri/Amiri-Regular.ttf ofl/amiri/Amiri-Bold.ttf \
         ofl/ibmplexsansarabic/IBMPlexSansArabic-Regular.ttf \
         ofl/ibmplexsansarabic/IBMPlexSansArabic-Bold.ttf; do
  curl -fsSL -o "assets/fonts/$(basename "$f")" "https://github.com/google/fonts/raw/main/$f"
done
echo "ab391c4147d054c48976e98322ad0eefe1427aa0e0502a12a4c75d80a70cfcd7  assets/fonts/Amiri-Regular.ttf" | sha256sum -c -
echo "cfccb794268e7d573d857e6d6a67f89cf8a053e8ffd85dfa0c8ec1bb36fc4827  assets/fonts/Amiri-Bold.ttf" | sha256sum -c -
echo "6f611412270a132bbac838da9259d4c68569b4175f3b3b8fa3fa36a30b56dab9  assets/fonts/IBMPlexSansArabic-Regular.ttf" | sha256sum -c -
echo "691e0c891a38637ae6bbdb69700f8042cb0724a137bee615068ffdb92244f61f  assets/fonts/IBMPlexSansArabic-Bold.ttf" | sha256sum -c -
ls -lh assets/fonts/
python3 - <<'PY'
import struct, zlib
w = h = 192
# agate disc with gold pupil: the falcon eye, generated, no asset risk
rows = []
for y in range(h):
    row = bytearray(b"\x00")
    for x in range(w):
        dx, dy = x - w / 2, y - h / 2
        d = (dx * dx + dy * dy) ** 0.5
        if d < 26:
            px = bytes([212, 175, 55, 255])
        elif d < 74:
            px = bytes([13, 16, 23, 255])
        elif d < 82:
            px = bytes([212, 175, 55, 255])
        else:
            px = bytes([8, 10, 14, 255])
        row += px
    rows.append(bytes(row))
raw = b"".join(rows)
def chunk(t, d):
    return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
png = (b"\x89PNG\r\n\x1a\n"
       + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
       + chunk(b"IDAT", zlib.compress(raw))
       + chunk(b"IEND", b""))
open("android/res/mipmap-xxxhdpi/ic_launcher.png", "wb").write(png)
PY
