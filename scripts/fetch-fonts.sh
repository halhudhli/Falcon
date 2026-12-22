#!/usr/bin/env bash
# All five identity font pairs (OFL), pinned by SHA-256 from
# google/fonts: Amiri+IBM Plex Sans Arabic (المِجثم والديوان),
# Reem Kufi+Tajawal (الانقضاض), El Messiri+Almarai (البرقع),
# Readex Pro+Rubik (سماء مقلوبة), Cairo+Almarai (خيوط مشدودة).
set -euo pipefail
mkdir -p assets/fonts android/res/mipmap-xxxhdpi
fetch() { curl -fsSL -o "assets/fonts/$1" "https://github.com/google/fonts/raw/main/$2"; }
fetch Amiri-Regular.ttf ofl/amiri/Amiri-Regular.ttf
fetch Amiri-Bold.ttf ofl/amiri/Amiri-Bold.ttf
fetch IBMPlexSansArabic-Regular.ttf ofl/ibmplexsansarabic/IBMPlexSansArabic-Regular.ttf
fetch IBMPlexSansArabic-Bold.ttf ofl/ibmplexsansarabic/IBMPlexSansArabic-Bold.ttf
fetch ReemKufi.ttf 'ofl/reemkufi/ReemKufi%5Bwght%5D.ttf'
fetch Tajawal-Regular.ttf ofl/tajawal/Tajawal-Regular.ttf
fetch Tajawal-Bold.ttf ofl/tajawal/Tajawal-Bold.ttf
fetch ElMessiri.ttf 'ofl/elmessiri/ElMessiri%5Bwght%5D.ttf'
fetch Almarai-Regular.ttf ofl/almarai/Almarai-Regular.ttf
fetch Almarai-Bold.ttf ofl/almarai/Almarai-Bold.ttf
fetch ReadexPro.ttf 'ofl/readexpro/ReadexPro%5BHEXP%2Cwght%5D.ttf'
fetch Rubik.ttf 'ofl/rubik/Rubik%5Bwght%5D.ttf'
fetch ArefRuqaa-Bold.ttf ofl/arefruqaa/ArefRuqaa-Bold.ttf
fetch Cairo.ttf 'ofl/cairo/Cairo%5Bslnt%2Cwght%5D.ttf'
echo "ab391c4147d054c48976e98322ad0eefe1427aa0e0502a12a4c75d80a70cfcd7  assets/fonts/Amiri-Regular.ttf" | sha256sum -c -
echo "cfccb794268e7d573d857e6d6a67f89cf8a053e8ffd85dfa0c8ec1bb36fc4827  assets/fonts/Amiri-Bold.ttf" | sha256sum -c -
echo "6f611412270a132bbac838da9259d4c68569b4175f3b3b8fa3fa36a30b56dab9  assets/fonts/IBMPlexSansArabic-Regular.ttf" | sha256sum -c -
echo "691e0c891a38637ae6bbdb69700f8042cb0724a137bee615068ffdb92244f61f  assets/fonts/IBMPlexSansArabic-Bold.ttf" | sha256sum -c -
echo "33ead1986cd48c138c4d906c9e5a6341877268461f97623409a2014de1cd4aa4  assets/fonts/ReemKufi.ttf" | sha256sum -c -
echo "6882892da3e03527d5db2bbab3b48bde6ef2e878a43f522d1a4eebda90010a19  assets/fonts/Tajawal-Regular.ttf" | sha256sum -c -
echo "0342ab6b74b6bd1b4b5bf7beda45a9734a2b3147a31e8a3a45b6a3417a52d9d7  assets/fonts/Tajawal-Bold.ttf" | sha256sum -c -
echo "5d58d5259d2accccba39cffe12e1226e88b6afc5150e3605eb2a9c2fe06ccab0  assets/fonts/ElMessiri.ttf" | sha256sum -c -
echo "5b5cad33c8e5922083728d271cdcda91f96ba291f1307eccc4f4ef732dc19622  assets/fonts/Almarai-Regular.ttf" | sha256sum -c -
echo "06401391b5b39fbcf2bc0c6a6e03faf992435e7b011183a1861737e913af8613  assets/fonts/Almarai-Bold.ttf" | sha256sum -c -
echo "268bba7e1e8f3b14d798b3fb0e40ebaa3fc39308c9ac0020e2faf6df181cc30e  assets/fonts/ReadexPro.ttf" | sha256sum -c -
echo "1b3a7437ba2af80e465e773ed60c5036d1ba6ace492d89046dbcf18fb31e4e88  assets/fonts/Rubik.ttf" | sha256sum -c -
echo "667c987182391c91f4e57a2f455b1794fb5e3ee6ca4ef3383e86bb690fa9c964  assets/fonts/Cairo.ttf" | sha256sum -c -
echo "247071015b7eefd63f94d6e47949c5d10294ed31bd432f809ba9a219d93f91bb  assets/fonts/ArefRuqaa-Bold.ttf" | sha256sum -c -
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
